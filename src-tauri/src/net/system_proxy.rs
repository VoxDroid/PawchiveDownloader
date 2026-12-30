//! The proxy set in Windows, macOS or a Linux desktop (GNOME and its
//! relatives, KDE). reqwest reads Windows too, but takes the common
//! per-protocol form (`http=a:1;https=b:2`) for one broken address, never sees
//! a SOCKS proxy of macOS and reads nothing of a Linux desktop, and then
//! connects directly, so the app reads it itself. Android's proxy is not read.

/// What the system says about the proxy.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SystemProxy {
    pub url: String,
    /// Hosts that are reached directly, as reqwest wants them.
    pub except: String,
}

/// Reads `ProxyServer`. The sites use https, so its entry comes first, then
/// SOCKS (which Windows uses for everything without an entry), then http.
/// An error is an entry that cannot be used: nothing may go around it.
pub fn parse_server(value: &str) -> Result<String, String> {
    let value = value.trim();
    let entry = |name: &str| {
        value.split([';', ' ']).find_map(|e| {
            let (key, address) = e.trim().split_once('=')?;
            (key.trim().eq_ignore_ascii_case(name) && !address.trim().is_empty())
                .then(|| address.trim().to_string())
        })
    };
    let (scheme, address) = if !value.contains('=') {
        ("http", value.to_string())
    } else if let Some(a) = entry("https") {
        ("http", a)
    } else if let Some(a) = entry("socks") {
        ("socks5h", a)
    } else if let Some(a) = entry("http") {
        ("http", a)
    } else {
        return Err("no usable proxy".into());
    };
    let url = if address.contains("://") {
        address
    } else {
        format!("{scheme}://{address}")
    };
    super::http::validate_proxy_url(&url)?;
    Ok(url)
}

/// `ProxyOverride` separates hosts with semicolons and marks subdomains with
/// a star; `<local>` (names without a dot) means nothing to the sites.
pub fn parse_except(value: &str) -> String {
    value
        .split(';')
        .map(|e| e.trim().trim_start_matches('*').trim_start_matches('.'))
        .filter(|e| !e.is_empty() && !e.contains(['*', '<']))
        .collect::<Vec<_>>()
        .join(",")
}

/// Whether environment variables name a proxy; they come first, as in every
/// other program, and reqwest reads them.
fn environment_decides() -> bool {
    names_proxy(|name| std::env::var(name).ok())
}

fn names_proxy(variable: impl Fn(&str) -> Option<String>) -> bool {
    ["ALL_PROXY", "HTTPS_PROXY", "HTTP_PROXY"]
        .iter()
        .flat_map(|v| [v.to_string(), v.to_lowercase()])
        .any(|v| variable(&v).is_some_and(|v| !v.is_empty()))
}

/// What the Internet settings of Windows hold about proxies.
#[cfg(windows)]
struct Internet {
    proxy_enabled: bool,
    server: String,
    except: String,
    script: String,
}

#[cfg(windows)]
const INTERNET_SETTINGS: &str = "Software\\Microsoft\\Windows\\CurrentVersion\\Internet Settings";

#[cfg(windows)]
fn settings_at(path: &str) -> Option<Internet> {
    let key = windows_registry::CURRENT_USER.open(path).ok()?;
    Some(Internet {
        proxy_enabled: key.get_u32("ProxyEnable").unwrap_or(0) != 0,
        server: key.get_string("ProxyServer").unwrap_or_default(),
        except: key.get_string("ProxyOverride").unwrap_or_default(),
        script: key.get_string("AutoConfigURL").unwrap_or_default(),
    })
}

#[cfg(windows)]
fn proxy_in(settings: &Internet) -> Option<Result<SystemProxy, String>> {
    if !settings.proxy_enabled || settings.server.trim().is_empty() {
        return None;
    }
    let except = parse_except(&settings.except);
    Some(parse_server(&settings.server).map(|url| SystemProxy { url, except }))
}

#[cfg(windows)]
fn chosen(environment: bool, settings: Option<Internet>) -> Option<Result<SystemProxy, String>> {
    if environment {
        return None;
    }
    proxy_in(&settings?)
}

/// Whether a setup script is all that Windows has.
#[cfg(windows)]
fn only_script(environment: bool, settings: Option<Internet>) -> bool {
    !environment && settings.is_some_and(|s| proxy_in(&s).is_none() && !s.script.trim().is_empty())
}

/// What the network settings of macOS or a Linux desktop hold about proxies:
/// host and port of each kind that is switched on.
#[cfg(any(target_os = "macos", target_os = "linux", test))]
#[derive(Default)]
struct Network {
    https: Option<(String, Option<i32>)>,
    socks: Option<(String, Option<i32>)>,
    http: Option<(String, Option<i32>)>,
    except: Vec<String>,
    script: bool,
}

/// The proxy for the sites, chosen as on Windows: the https one, then SOCKS,
/// then http. An error is an entry that cannot be used: nothing may go around
/// it.
#[cfg(any(target_os = "macos", target_os = "linux", test))]
fn proxy_of(network: &Network) -> Option<Result<SystemProxy, String>> {
    let kinds = [
        (&network.https, "http"),
        (&network.socks, "socks5h"),
        (&network.http, "http"),
    ];
    let (scheme, host, port) = kinds.into_iter().find_map(|(entry, scheme)| {
        let (host, port) = entry.as_ref()?;
        let host = host.trim();
        (!host.is_empty()).then_some((scheme, host, *port))
    })?;
    // (An IPv6 address is written without its brackets there.)
    let mut url = match host {
        h if h.contains("://") => h.to_string(),
        h if h.matches(':').count() > 1 && !h.starts_with('[') => format!("{scheme}://[{h}]"),
        h => format!("{scheme}://{h}"),
    };
    if let Some(port) = port {
        url.push_str(&format!(":{port}"));
    }
    let except = parse_except(&network.except.join(";"));
    Some(super::http::validate_proxy_url(&url).map(|()| SystemProxy { url, except }))
}

#[cfg(any(target_os = "macos", target_os = "linux", test))]
fn chosen_of(environment: bool, network: Option<Network>) -> Option<Result<SystemProxy, String>> {
    if environment {
        return None;
    }
    proxy_of(&network?)
}

/// Whether a setup script is all there is.
#[cfg(any(target_os = "macos", target_os = "linux", test))]
fn only_script_of(environment: bool, network: Option<Network>) -> bool {
    !environment && network.is_some_and(|n| proxy_of(&n).is_none() && n.script)
}

/// The proxy settings of the desktop named by `XDG_CURRENT_DESKTOP`, as
/// Chromium reads them: with `gsettings` on GNOME and its relatives, from
/// `kioslaverc` on KDE. None on any other desktop.
#[cfg(any(target_os = "linux", test))]
fn desktop_network(
    desktop: &str,
    gsettings: impl Fn(&str, &str) -> Option<String>,
    kioslaverc: impl FnOnce() -> Option<String>,
) -> Option<Network> {
    let is = |names: &[&str]| {
        desktop
            .split(':')
            .any(|d| names.iter().any(|n| d.eq_ignore_ascii_case(n)))
    };
    const GNOMES: [&str; 8] = [
        "GNOME",
        "Unity",
        "Cinnamon",
        "X-Cinnamon",
        "MATE",
        "Budgie",
        "Pantheon",
        "Deepin",
    ];
    if is(&["KDE"]) {
        kde_network(&kioslaverc()?)
    } else if is(&GNOMES) {
        gnome_network(gsettings)
    } else {
        None
    }
}

/// `gsettings` writes texts in quotes and lists in brackets.
#[cfg(any(target_os = "linux", test))]
fn gnome_network(gsettings: impl Fn(&str, &str) -> Option<String>) -> Option<Network> {
    let text = |schema: &str, key: &str| {
        let value = gsettings(schema, key)?;
        Some(value.trim().trim_matches('\'').to_string())
    };
    const PROXY: &str = "org.gnome.system.proxy";
    let entry = |kind: &str| {
        let schema = format!("{PROXY}.{kind}");
        let port = text(&schema, "port").and_then(|p| p.parse().ok());
        Some((text(&schema, "host")?, port.filter(|p| *p > 0)))
    };
    match text(PROXY, "mode")?.as_str() {
        "manual" => Some(Network {
            https: entry("https"),
            socks: entry("socks"),
            http: entry("http"),
            except: text(PROXY, "ignore-hosts")
                .unwrap_or_default()
                .split(['[', ']', ',', '\'', ' '])
                .filter(|h| !h.is_empty() && *h != "@as")
                .map(str::to_string)
                .collect(),
            script: false,
        }),
        "auto" => Some(Network {
            script: true,
            ..Network::default()
        }),
        _ => None,
    }
}

/// The `[Proxy Settings]` of KDE. `ProxyType` 1 names the proxies, 2 and 3
/// leave the choice to a script.
#[cfg(any(target_os = "linux", test))]
fn kde_network(file: &str) -> Option<Network> {
    let mut lines = file.lines().map(str::trim);
    lines.find(|l| *l == "[Proxy Settings]")?;
    let values: Vec<(&str, &str)> = lines
        .take_while(|l| !l.starts_with('['))
        .filter_map(|l| l.split_once('='))
        .collect();
    let value = |name: &str| values.iter().find(|(k, _)| *k == name).map(|(_, v)| *v);
    // (The list then names the only hosts that take the proxy: not the sites.)
    if value("ReversedException") == Some("true") {
        return None;
    }
    // `http://host 8080`, or with the port after a colon.
    let entry = |name: &str| {
        let mut parts = value(name)?.split_whitespace();
        let host = parts.next()?.trim_end_matches('/').to_string();
        Some((host, parts.next().and_then(|p| p.parse().ok())))
    };
    match value("ProxyType")? {
        "1" => Some(Network {
            https: entry("httpsProxy"),
            // (KDE writes `socks://`, which means SOCKS 5.)
            socks: entry("socksProxy").map(|(h, p)| (h.replace("socks://", "socks5h://"), p)),
            http: entry("httpProxy"),
            except: value("NoProxyFor")
                .unwrap_or_default()
                .split(',')
                .map(str::to_string)
                .collect(),
            script: false,
        }),
        "2" | "3" => Some(Network {
            script: true,
            ..Network::default()
        }),
        _ => None,
    }
}

#[cfg(target_os = "linux")]
fn network_settings() -> Option<Network> {
    let desktop = std::env::var("XDG_CURRENT_DESKTOP").unwrap_or_default();
    let gsettings = |schema: &str, key: &str| {
        let said = std::process::Command::new("gsettings")
            .args(["get", schema, key])
            .output()
            .ok()?;
        said.status
            .success()
            .then(|| String::from_utf8_lossy(&said.stdout).into_owned())
    };
    desktop_network(&desktop, gsettings, || {
        std::fs::read_to_string(dirs::config_dir()?.join("kioslaverc")).ok()
    })
}

/// Reads the settings; only reads, nothing is ever changed.
#[cfg(target_os = "macos")]
fn network_settings() -> Option<Network> {
    use system_configuration::core_foundation::array::CFArray;
    use system_configuration::core_foundation::base::{CFType, TCFType};
    use system_configuration::core_foundation::number::CFNumber;
    use system_configuration::core_foundation::string::{CFString, CFStringRef};
    use system_configuration::dynamic_store::SCDynamicStoreBuilder;
    use system_configuration::sys::schema_definitions as keys;

    let proxies = SCDynamicStoreBuilder::new("pawchive-downloader")
        .build()?
        .get_proxies()?;
    let number = |key: CFStringRef| proxies.find(key)?.downcast::<CFNumber>()?.to_i32();
    let text = |key: CFStringRef| Some(proxies.find(key)?.downcast::<CFString>()?.to_string());
    let on = |key: CFStringRef| number(key) == Some(1);
    let entry = |enabled, host, port| Some((text(host).filter(|_| on(enabled))?, number(port)));
    // SAFETY: the names of the settings are constants of the system.
    unsafe {
        let except = proxies
            .find(keys::kSCPropNetProxiesExceptionsList)
            .and_then(|list| list.downcast::<CFArray>())
            .map(|list| {
                list.iter()
                    .filter_map(|item| {
                        let item = CFType::wrap_under_get_rule(*item);
                        Some(item.downcast::<CFString>()?.to_string())
                    })
                    .collect()
            })
            .unwrap_or_default();
        Some(Network {
            https: entry(
                keys::kSCPropNetProxiesHTTPSEnable,
                keys::kSCPropNetProxiesHTTPSProxy,
                keys::kSCPropNetProxiesHTTPSPort,
            ),
            socks: entry(
                keys::kSCPropNetProxiesSOCKSEnable,
                keys::kSCPropNetProxiesSOCKSProxy,
                keys::kSCPropNetProxiesSOCKSPort,
            ),
            http: entry(
                keys::kSCPropNetProxiesHTTPEnable,
                keys::kSCPropNetProxiesHTTPProxy,
                keys::kSCPropNetProxiesHTTPPort,
            ),
            except,
            script: on(keys::kSCPropNetProxiesProxyAutoConfigEnable),
        })
    }
}

/// None when the system has no proxy or the environment decides.
#[cfg(windows)]
pub fn read() -> Option<Result<SystemProxy, String>> {
    chosen(environment_decides(), settings_at(INTERNET_SETTINGS))
}

#[cfg(any(target_os = "macos", target_os = "linux"))]
pub fn read() -> Option<Result<SystemProxy, String>> {
    chosen_of(environment_decides(), network_settings())
}

#[cfg(not(any(windows, target_os = "macos", target_os = "linux")))]
pub fn read() -> Option<Result<SystemProxy, String>> {
    let _ = environment_decides;
    None
}

/// The system is told to run a script that picks the proxy, which the app
/// cannot do; with no other proxy set it connects directly.
pub fn uses_script() -> bool {
    #[cfg(windows)]
    {
        only_script(environment_decides(), settings_at(INTERNET_SETTINGS))
    }
    #[cfg(any(target_os = "macos", target_os = "linux"))]
    {
        only_script_of(environment_decides(), network_settings())
    }
    #[cfg(not(any(windows, target_os = "macos", target_os = "linux")))]
    false
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_every_form_windows_stores() {
        for (value, url) in [
            ("127.0.0.1:8080", "http://127.0.0.1:8080"),
            ("http://proxy:3128", "http://proxy:3128"),
            ("http=a:1;https=b:2;socks=c:3", "http://b:2"),
            ("http=a:1;socks=c:3", "socks5h://c:3"),
            ("socks=127.0.0.1:1080", "socks5h://127.0.0.1:1080"),
            ("HTTP = a:1", "http://a:1"),
            ("ftp=c:3;http=a:1", "http://a:1"),
        ] {
            let read = parse_server(value);
            if value.contains(" = ") {
                // Not a form Windows writes; refused, never ignored.
                assert!(read.is_err());
            } else {
                assert_eq!(read.as_deref(), Ok(url), "{value}");
            }
        }
        for bad in ["ftp=a:1", "https=", "", "a b c://"] {
            assert!(parse_server(bad).is_err(), "{bad}");
        }
    }

    #[test]
    fn reads_the_exceptions() {
        assert_eq!(
            parse_except("localhost; *.corp.example;192.168.*;<local>;"),
            "localhost,corp.example"
        );
    }

    #[test]
    fn the_environment_comes_first() {
        let only = |name: &'static str, value: &'static str| {
            names_proxy(move |v| (v == name).then(|| value.to_string()))
        };
        assert!(only("HTTPS_PROXY", "http://a:1"));
        assert!(only("all_proxy", "socks5://a:1"));
        assert!(!only("HTTP_PROXY", ""));
        assert!(!only("NO_PROXY", "a"));
    }

    fn entry(host: &str, port: i32) -> Option<(String, Option<i32>)> {
        Some((host.into(), Some(port)))
    }

    #[test]
    fn takes_the_proxy_macos_has_switched_on() {
        let read = |network: Network| chosen_of(false, Some(network));
        let url = |network: Network| read(network).map(|r| r.map(|p| p.url));
        let all = || Network {
            https: entry("secure", 1),
            socks: entry("tunnel", 2),
            http: entry("plain", 3),
            except: vec!["*.local".into(), "169.254/16".into(), "corp.example".into()],
            script: true,
        };
        let expected = SystemProxy {
            url: "http://secure:1".into(),
            except: "local,169.254/16,corp.example".into(),
        };
        assert_eq!(read(all()), Some(Ok(expected)));
        // Only a SOCKS proxy, as for Tor or `ssh -D`: it is used.
        let socks = Network {
            https: None,
            ..all()
        };
        assert_eq!(url(socks), Some(Ok("socks5h://tunnel:2".into())));
        let http = Network {
            https: entry(" ", 1),
            socks: None,
            ..all()
        };
        assert_eq!(url(http), Some(Ok("http://plain:3".into())));
        for (host, port, written) in [
            ("::1", Some(9050), "socks5h://[::1]:9050"),
            ("[::1]", Some(9050), "socks5h://[::1]:9050"),
            ("socks5://near", Some(1080), "socks5://near:1080"),
            ("near", None, "socks5h://near"),
        ] {
            let network = Network {
                socks: Some((host.into(), port)),
                ..Network::default()
            };
            assert_eq!(url(network), Some(Ok(written.into())), "{host}");
        }
        // One that cannot be used is an error, never a direct connection.
        let odd = Network {
            socks: entry("two words", 1),
            ..Network::default()
        };
        assert!(matches!(read(odd), Some(Err(_))));
        assert_eq!(read(Network::default()), None);
        assert_eq!(chosen_of(false, None), None);
        assert_eq!(chosen_of(true, Some(all())), None);
    }

    #[test]
    fn a_setup_script_of_macos_counts_only_without_another_proxy() {
        let script = || Network {
            script: true,
            ..Network::default()
        };
        assert!(only_script_of(false, Some(script())));
        let proxied = Network {
            socks: entry("tunnel", 2),
            ..script()
        };
        assert!(!only_script_of(false, Some(proxied)));
        assert!(!only_script_of(false, Some(Network::default())));
        assert!(!only_script_of(true, Some(script())));
        assert!(!only_script_of(false, None));
    }

    #[test]
    fn reads_the_proxy_of_a_gnome_desktop() {
        let gnome = |mode: &'static str, hosts: [&'static str; 3]| {
            move |schema: &str, key: &str| {
                let at = ["https", "socks", "http"]
                    .iter()
                    .position(|k| schema.ends_with(&format!(".{k}")));
                Some(match (at, key) {
                    (None, "mode") => format!("'{mode}'\n"),
                    (None, _) => "['localhost', '127.0.0.0/8', 'corp.example']\n".into(),
                    (Some(i), "host") => format!("'{}'\n", hosts[i]),
                    (Some(i), _) => format!("{i}\n"),
                })
            }
        };
        let read =
            |desktop: &str, mode, hosts| desktop_network(desktop, gnome(mode, hosts), || None);
        let url = |network: Option<Network>| {
            chosen_of(false, network).map(|r| r.map(|p| (p.url, p.except)))
        };
        let except = "localhost,127.0.0.0/8,corp.example".to_string();
        // Port 0 is none.
        let all = read("ubuntu:GNOME", "manual", ["secure", "tunnel", "plain"]);
        assert_eq!(url(all), Some(Ok(("http://secure".into(), except.clone()))));
        let socks = read("X-Cinnamon", "manual", ["", "tunnel", "plain"]);
        assert_eq!(url(socks), Some(Ok(("socks5h://tunnel:1".into(), except))));
        let script = read("MATE", "auto", ["", "", ""]);
        assert!(only_script_of(false, script));
        assert!(read("Budgie:GNOME", "none", ["a", "", ""]).is_none());
        // Without `gsettings` there is nothing to read, and on a desktop of
        // another kind nobody asks it.
        assert!(desktop_network("GNOME", |_, _| None, || None).is_none());
        // Named proxies without a host are none.
        let bare = |_: &str, key: &str| (key == "mode").then(|| "'manual'".to_string());
        assert!(chosen_of(false, desktop_network("GNOME", bare, || None)).is_none());
        assert!(read("XFCE", "manual", ["a", "", ""]).is_none());
        assert!(read("", "manual", ["a", "", ""]).is_none());
    }

    #[test]
    fn reads_the_proxy_of_a_kde_desktop() {
        let read = |file: &str| desktop_network("KDE", |_, _| None, || Some(file.to_string()));
        let url = |file: &str| chosen_of(false, read(file)).map(|r| r.map(|p| (p.url, p.except)));
        let file = |body: &str| format!("[Other]\nProxyType=0\n[Proxy Settings]\n{body}\n[Next]\n");
        let manual = "ProxyType=1\nhttpProxy=http://plain 3\nNoProxyFor=localhost,corp.example";
        assert_eq!(
            url(&file(manual)),
            Some(Ok((
                "http://plain:3".into(),
                "localhost,corp.example".into()
            )))
        );
        for (line, address) in [
            ("httpsProxy=http://secure:8080", "http://secure:8080"),
            ("socksProxy=socks://tunnel 1080", "socks5h://tunnel:1080"),
            ("socksProxy=tunnel 1080", "socks5h://tunnel:1080"),
            ("httpProxy=http://plain/ 80", "http://plain:80"),
        ] {
            let read = url(&file(&format!("ProxyType=1\n{line}")));
            assert_eq!(read, Some(Ok((address.into(), String::new()))), "{line}");
        }
        for script in ["ProxyType=2", "ProxyType=3"] {
            assert!(only_script_of(false, read(&file(script))), "{script}");
        }
        for none in [
            "ProxyType=0\nhttpProxy=http://plain 3",
            "ProxyType=4",
            "httpProxy=http://plain 3",
            "ProxyType=1\nReversedException=true\nhttpProxy=http://plain 3",
            "ProxyType=1\nhttpProxy=",
        ] {
            assert_eq!(url(&file(none)), None, "{none}");
        }
        assert!(read("[Other]\n").is_none());
        assert!(desktop_network("KDE", |_, _| None, || None).is_none());
    }

    /// Only reads: the settings of this computer are never changed.
    #[cfg(any(target_os = "macos", target_os = "linux"))]
    #[test]
    fn reads_the_settings_of_this_computer_without_windows() {
        let environment = environment_decides();
        assert_eq!(read(), chosen_of(environment, network_settings()));
        let script = only_script_of(environment, network_settings());
        assert_eq!(uses_script(), script);
    }

    #[cfg(windows)]
    fn windows(enabled: bool, server: &str, script: &str) -> Internet {
        Internet {
            proxy_enabled: enabled,
            server: server.into(),
            except: "*.corp.example;<local>".into(),
            script: script.into(),
        }
    }

    #[cfg(windows)]
    #[test]
    fn takes_the_proxy_windows_has_switched_on() {
        let on = chosen(false, Some(windows(true, "a:1", "")));
        let expected = SystemProxy {
            url: "http://a:1".into(),
            except: "corp.example".into(),
        };
        assert_eq!(on, Some(Ok(expected)));
        let bad = chosen(false, Some(windows(true, "ftp=a:1", "")));
        assert!(matches!(bad, Some(Err(_))), "{bad:?}");
        assert_eq!(chosen(false, Some(windows(false, "a:1", ""))), None);
        assert_eq!(chosen(false, Some(windows(true, "  ", ""))), None);
        assert_eq!(chosen(false, None), None);
        assert_eq!(chosen(true, Some(windows(true, "a:1", ""))), None);
    }

    #[cfg(windows)]
    #[test]
    fn a_setup_script_counts_only_without_another_proxy() {
        let script = "http://wpad/proxy.pac";
        assert!(only_script(false, Some(windows(false, "", script))));
        assert!(!only_script(false, Some(windows(true, "a:1", script))));
        assert!(!only_script(false, Some(windows(false, "", " "))));
        assert!(!only_script(true, Some(windows(false, "", script))));
        assert!(!only_script(false, None));
    }

    /// Only reads: the settings of this computer are never changed.
    #[cfg(windows)]
    #[test]
    fn reads_the_settings_of_this_computer() {
        assert!(settings_at(INTERNET_SETTINGS).is_some());
        assert!(settings_at("Software\\PawchiveDownloader\\NoSuchKey").is_none());
        let environment = environment_decides();
        assert_eq!(read(), chosen(environment, settings_at(INTERNET_SETTINGS)));
        let script = only_script(environment, settings_at(INTERNET_SETTINGS));
        assert_eq!(uses_script(), script);
    }
}
