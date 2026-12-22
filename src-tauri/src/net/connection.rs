//! Help with the connection: can the sites be reached with these proxy
//! settings, and is there a proxy running on this computer? Both run only
//! when the user asks, and neither changes a setting: going from a proxy to a
//! direct connection is the user's decision alone.

use std::time::{Duration, Instant};

use futures_util::future::join_all;
use serde::Serialize;
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::TcpStream;
use tokio::time::timeout;

use super::http::{build_client, ProxyMode, ProxySettings, TOR_PROXY};

const SITE_TIME: Duration = Duration::from_secs(15);
const PROXY_TIME: Duration = Duration::from_secs(4);
/// This computer answers at once or not at all.
const PORT_TIME: Duration = Duration::from_millis(500);
const REPLY_TIME: Duration = Duration::from_secs(6);

/// Where Tor, VPN and proxy programs listen unless told otherwise.
const PORTS: [u16; 14] = [
    9050, 9150, 1080, 1086, 2080, 7890, 7891, 7897, 8080, 8118, 8888, 10808, 10809, 20170,
];

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum Problem {
    /// The proxy itself does not answer.
    Proxy,
    /// The proxy wants a name and password.
    Login,
    /// Nothing answered in time.
    Timeout,
    /// No connection could be made.
    Connect,
    /// The site answered and said no.
    Refused,
    /// The site answered that it has trouble itself.
    Busy,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct SiteCheck {
    pub site: &'static str,
    pub ms: u64,
    pub problem: Option<Problem>,
}

/// The whole check. `script` says that Windows picks its proxy with a script
/// the app cannot run.
#[derive(Debug, Clone, Serialize)]
pub struct Report {
    pub sites: Vec<SiteCheck>,
    pub script: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct FoundProxy {
    pub port: u16,
    pub url: String,
}

/// The address of the proxy these settings name, if they name one.
fn proxy_address(proxy: &ProxySettings) -> Option<(String, u16)> {
    let url = match proxy.mode {
        ProxyMode::Tor => TOR_PROXY,
        ProxyMode::Custom => proxy.url.trim(),
        ProxyMode::System | ProxyMode::None => return None,
    };
    let url = url::Url::parse(url).ok()?;
    let host = url.host_str()?.trim_matches(['[', ']']).to_string();
    let port = url.port_or_known_default().unwrap_or(1080);
    Some((host, port))
}

fn problem_of(status: reqwest::StatusCode) -> Option<Problem> {
    match status.as_u16() {
        407 => Some(Problem::Login),
        401 | 403 | 429 | 451 => Some(Problem::Refused),
        500.. => Some(Problem::Busy),
        _ => None,
    }
}

/// What went wrong with one site, if anything did.
fn problem_in(
    answer: Result<reqwest::Result<reqwest::Response>, tokio::time::error::Elapsed>,
) -> Option<Problem> {
    match answer {
        Ok(Ok(answer)) => problem_of(answer.status()),
        Ok(Err(e)) if e.is_timeout() => Some(Problem::Timeout),
        Ok(Err(_)) => Some(Problem::Connect),
        Err(_) => Some(Problem::Timeout),
    }
}

/// Asks every site for its front page through these settings.
pub async fn check(proxy: &ProxySettings, sites: &[(&'static str, String)]) -> Vec<SiteCheck> {
    let all = |problem: Problem| {
        sites
            .iter()
            .map(|(site, _)| SiteCheck {
                site,
                ms: 0,
                problem: Some(problem.clone()),
            })
            .collect()
    };
    let Ok(client) = build_client(proxy) else {
        return all(Problem::Proxy);
    };
    if let Some(address) = proxy_address(proxy) {
        if !matches!(
            timeout(PROXY_TIME, TcpStream::connect(address)).await,
            Ok(Ok(_))
        ) {
            return all(Problem::Proxy);
        }
    }
    join_all(sites.iter().map(|(site, url)| {
        let client = client.clone();
        async move {
            let start = Instant::now();
            let problem = problem_in(timeout(SITE_TIME, client.get(url).send()).await);
            SiteCheck {
                site,
                ms: start.elapsed().as_millis() as u64,
                problem,
            }
        }
    }))
    .await
}

async fn open(port: u16) -> Option<TcpStream> {
    timeout(PORT_TIME, TcpStream::connect(("127.0.0.1", port)))
        .await
        .ok()?
        .ok()
}

/// Sends `ask` and fills `reply` with what comes back.
async fn exchange(stream: &mut TcpStream, ask: &[u8], reply: &mut [u8]) -> std::io::Result<()> {
    stream.write_all(ask).await?;
    stream.read_exact(reply).await.map(drop)
}

/// A SOCKS5 proxy that lets anyone in answers a greeting with 5, 0.
async fn is_socks(port: u16) -> bool {
    let Some(mut stream) = open(port).await else {
        return false;
    };
    let mut reply = [0u8; 2];
    let talk = exchange(&mut stream, &[5, 1, 0], &mut reply);
    matches!(timeout(PORT_TIME, talk).await, Ok(Ok(_))) && reply == [5, 0]
}

/// An HTTP proxy opens a tunnel to the site; a web server refuses to.
async fn is_http_proxy(port: u16, target: &str) -> bool {
    let Some(mut stream) = open(port).await else {
        return false;
    };
    let mut reply = [0u8; 12];
    let ask = format!("CONNECT {target} HTTP/1.1\r\nHost: {target}\r\n\r\n");
    let talk = exchange(&mut stream, ask.as_bytes(), &mut reply);
    matches!(timeout(REPLY_TIME, talk).await, Ok(Ok(_)))
        && reply.starts_with(b"HTTP/1.")
        && reply.ends_with(b" 200")
}

async fn probe(port: u16, target: Option<&str>) -> Option<FoundProxy> {
    let scheme = if is_socks(port).await {
        // With "h" the names of the sites are looked up by the proxy too.
        "socks5h"
    } else if is_http_proxy(port, target?).await {
        "http"
    } else {
        return None;
    };
    Some(FoundProxy {
        port,
        url: format!("{scheme}://127.0.0.1:{port}"),
    })
}

/// The proxies running on this computer. `target` is the host and port an
/// HTTP proxy is asked to reach, to tell it from a web server. Without one
/// nothing leaves this computer and only SOCKS proxies are found: an unknown
/// program may connect directly, which must not happen to someone who chose
/// Tor or a proxy.
pub async fn find_local(target: Option<&str>) -> Vec<FoundProxy> {
    find_on(&PORTS, target).await
}

async fn find_on(ports: &[u16], target: Option<&str>) -> Vec<FoundProxy> {
    join_all(ports.iter().map(|p| probe(*p, target)))
        .await
        .into_iter()
        .flatten()
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use tokio::net::TcpListener;
    use wiremock::matchers::any;
    use wiremock::{Mock, MockServer, ResponseTemplate};

    /// A server that answers every connection with these bytes.
    async fn answers(reply: &'static [u8]) -> u16 {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let port = listener.local_addr().unwrap().port();
        tokio::spawn(async move {
            loop {
                let (mut stream, _) = listener.accept().await.unwrap();
                tokio::spawn(async move {
                    let mut buffer = [0u8; 512];
                    let _ = stream.read(&mut buffer).await;
                    let _ = stream.write_all(reply).await;
                });
            }
        });
        port
    }

    /// A port nothing listens on. It stays taken, or a server of another test
    /// could get it meanwhile.
    async fn closed_port() -> u16 {
        let socket = tokio::net::TcpSocket::new_v4().unwrap();
        socket.bind("127.0.0.1:0".parse().unwrap()).unwrap();
        let port = socket.local_addr().unwrap().port();
        std::mem::forget(socket);
        port
    }

    fn custom(url: String) -> ProxySettings {
        ProxySettings {
            mode: ProxyMode::Custom,
            url,
        }
    }

    const DIRECT: ProxySettings = ProxySettings {
        mode: ProxyMode::None,
        url: String::new(),
    };

    #[tokio::test]
    async fn finds_proxies_and_nothing_else() {
        let socks = answers(&[5, 0]).await;
        let locked = answers(&[5, 0xff]).await;
        let http = answers(b"HTTP/1.1 200 Connection established\r\n\r\n").await;
        let web = answers(b"HTTP/1.1 405 Method Not Allowed\r\n\r\n").await;
        let short = answers(b"hi").await;
        let closed = closed_port().await;
        let ports = [socks, locked, http, web, short, closed];
        let found = find_on(&ports, Some("example.com:443")).await;
        assert_eq!(
            found,
            [
                FoundProxy {
                    port: socks,
                    url: format!("socks5h://127.0.0.1:{socks}")
                },
                FoundProxy {
                    port: http,
                    url: format!("http://127.0.0.1:{http}")
                },
            ]
        );
        let quiet = find_on(&ports, None).await;
        assert_eq!(quiet.len(), 1, "an HTTP proxy is not asked to connect");
        assert_eq!(quiet[0].port, socks);
    }

    #[tokio::test]
    async fn says_what_is_wrong_with_a_site() {
        for (status, problem) in [
            (200, None),
            (404, None),
            (407, Some(Problem::Login)),
            (403, Some(Problem::Refused)),
            (503, Some(Problem::Busy)),
        ] {
            let server = MockServer::start().await;
            Mock::given(any())
                .respond_with(ResponseTemplate::new(status))
                .mount(&server)
                .await;
            let found = check(&DIRECT, &[("pawchive", server.uri())]).await;
            assert_eq!(found[0].problem, problem, "{status}");
        }
        let nobody = format!("http://127.0.0.1:{}", closed_port().await);
        let found = check(&DIRECT, &[("pawchive", nobody)]).await;
        assert_eq!(found[0].problem, Some(Problem::Connect));
    }

    #[tokio::test]
    async fn a_silent_proxy_is_told_from_a_silent_site() {
        let server = MockServer::start().await;
        Mock::given(any())
            .respond_with(ResponseTemplate::new(200))
            .mount(&server)
            .await;
        let sites = [("pawchive", server.uri()), ("kemono", server.uri())];
        let off = custom(format!("http://127.0.0.1:{}", closed_port().await));
        for proxy in [off, custom("nonsense".into())] {
            let found = check(&proxy, &sites).await;
            assert_eq!(found.len(), 2);
            assert!(found.iter().all(|s| s.problem == Some(Problem::Proxy)));
        }
        assert!(
            server.received_requests().await.unwrap().is_empty(),
            "a check through a proxy never goes around it"
        );
        // The server stands in for an HTTP proxy, which answers for the site.
        let found = check(
            &custom(server.uri()),
            &[("pawchive", "http://pawchive.test/".into())],
        )
        .await;
        assert_eq!(found[0].problem, None);
    }

    #[test]
    fn knows_the_address_of_a_proxy() {
        let address = |url: &str| proxy_address(&custom(url.into()));
        assert_eq!(address("socks5://h:9"), Some(("h".into(), 9)));
        assert_eq!(address("socks5://h"), Some(("h".into(), 1080)));
        assert_eq!(address("http://h"), Some(("h".into(), 80)));
        assert_eq!(address("http://[::1]:8"), Some(("::1".into(), 8)));
        assert_eq!(address("nope"), None);
        assert_eq!(address("mailto:someone"), None);
        assert_eq!(proxy_address(&DIRECT), None);
        let tor = ProxySettings {
            mode: ProxyMode::Tor,
            ..DIRECT
        };
        assert_eq!(proxy_address(&tor), Some(("127.0.0.1".into(), 9050)));
    }

    #[tokio::test]
    async fn a_site_that_never_answers_has_timed_out() {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let url = format!("http://{}", listener.local_addr().unwrap());
        let http = reqwest::Client::builder().no_proxy().build().unwrap();
        let slow = http.get(&url).timeout(Duration::from_millis(50)).send();
        let in_time = timeout(SITE_TIME, slow).await;
        assert_eq!(problem_in(in_time), Some(Problem::Timeout));
        let never = std::future::pending();
        let too_late = timeout(Duration::from_millis(1), never).await;
        assert_eq!(problem_in(too_late), Some(Problem::Timeout));
    }

    #[tokio::test]
    async fn looks_for_proxies_on_the_usual_ports_without_leaving_the_computer() {
        // Without a target only a SOCKS greeting is sent, to this computer.
        assert_eq!(find_local(None).await, find_on(&PORTS, None).await);
    }

    #[tokio::test]
    async fn a_program_that_hangs_up_is_no_proxy() {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let port = listener.local_addr().unwrap().port();
        tokio::spawn(async move {
            loop {
                drop(listener.accept().await.unwrap());
            }
        });
        // Nor is it one when not even the question can be sent.
        let mut stream = open(port).await.unwrap();
        stream.shutdown().await.unwrap();
        let mut reply = [0u8; 2];
        assert!(exchange(&mut stream, &[5], &mut reply).await.is_err());
        assert_eq!(probe(port, Some("example.com:443")).await, None);
    }
}
