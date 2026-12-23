//! The proxy set in Windows. reqwest reads it too, but takes the common
//! per-protocol form (`http=a:1;https=b:2`) for one broken address and then
//! connects directly, so the app reads it itself.

/// What Windows says about the proxy.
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

/// None when Windows has no proxy or the environment decides. Other systems
/// are left to reqwest.
#[cfg(windows)]
pub fn read() -> Option<Result<SystemProxy, String>> {
    chosen(environment_decides(), settings_at(INTERNET_SETTINGS))
}

#[cfg(not(windows))]
pub fn read() -> Option<Result<SystemProxy, String>> {
    let _ = environment_decides;
    None
}

/// Windows is told to run a script that picks the proxy, which the app cannot
/// do; with no other proxy set it connects directly.
pub fn uses_script() -> bool {
    #[cfg(windows)]
    {
        only_script(environment_decides(), settings_at(INTERNET_SETTINGS))
    }
    #[cfg(not(windows))]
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
