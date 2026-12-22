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
    ["ALL_PROXY", "HTTPS_PROXY", "HTTP_PROXY"]
        .iter()
        .flat_map(|v| [v.to_string(), v.to_lowercase()])
        .any(|v| std::env::var(v).is_ok_and(|v| !v.is_empty()))
}

/// None when Windows has no proxy or the environment decides. Other systems
/// are left to reqwest.
#[cfg(windows)]
pub fn read() -> Option<Result<SystemProxy, String>> {
    if environment_decides() {
        return None;
    }
    let key = windows_registry::CURRENT_USER
        .open("Software\\Microsoft\\Windows\\CurrentVersion\\Internet Settings")
        .ok()?;
    if key.get_u32("ProxyEnable").unwrap_or(0) == 0 {
        return None;
    }
    let server = key.get_string("ProxyServer").unwrap_or_default();
    if server.trim().is_empty() {
        return None;
    }
    let except = parse_except(&key.get_string("ProxyOverride").unwrap_or_default());
    Some(parse_server(&server).map(|url| SystemProxy { url, except }))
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
        !environment_decides()
            && read().is_none()
            && windows_registry::CURRENT_USER
                .open("Software\\Microsoft\\Windows\\CurrentVersion\\Internet Settings")
                .and_then(|k| k.get_string("AutoConfigURL"))
                .is_ok_and(|v| !v.trim().is_empty())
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
    fn reading_the_real_settings_works() {
        // Whatever this computer has set, it is read without a panic.
        let _ = (read(), uses_script());
    }
}
