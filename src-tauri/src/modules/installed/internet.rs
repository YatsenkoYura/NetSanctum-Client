//! Requests of a module to the sites its manifest names, past the page: the
//! content policy keeps the page itself to its own origin.
//!
//! Only `https`, only the origins in the manifest, only addresses on the public
//! internet: the name is resolved here, and the connection goes to what was
//! checked, so a name that points into the local network reaches nothing. A
//! redirect is not followed, no cookie is kept, and nothing of the client (the
//! node's token, its address) is added.

use std::net::{IpAddr, Ipv4Addr, SocketAddr};
use std::time::Duration;

use reqwest::Method;
use reqwest::header::{self, HeaderMap};
use url::{Host, Url};

use crate::error::{AppError, AppResult};

pub const MAX_REQUEST: usize = 16 * 1024 * 1024;

/// What a page may set on the request; the rest of what its engine sent is
/// about the page, not the site.
const PASSED: [header::HeaderName; 3] =
    [header::CONTENT_TYPE, header::ACCEPT, header::AUTHORIZATION];

/// Whether an entry of the manifest is a plain `https` origin with a name.
pub fn is_origin(origin: &str) -> bool {
    let Ok(url) = Url::parse(origin) else {
        return false;
    };
    let named = match url.host() {
        Some(Host::Domain(name)) => {
            let name = name.trim_end_matches('.');
            name.contains('.') && name != "localhost" && !name.ends_with(".localhost")
        }
        _ => false,
    };
    origin.len() <= 100
        && url.scheme() == "https"
        && named
        && url.username().is_empty()
        && url.password().is_none()
        && url.origin().ascii_serialization() == origin
}

/// An address that cannot be this device or its network.
pub fn is_public(ip: IpAddr) -> bool {
    match ip {
        IpAddr::V4(ip) => is_public_v4(ip),
        IpAddr::V6(ip) => {
            if let Some(mapped) = ip.to_ipv4_mapped() {
                return is_public_v4(mapped);
            }
            let segments = ip.segments();
            // 64:ff9b::/96 carries an IPv4 address through NAT64.
            if segments[..6] == [0x64, 0xff9b, 0, 0, 0, 0] {
                let [a, b] = segments[6].to_be_bytes();
                let [c, d] = segments[7].to_be_bytes();
                return is_public_v4(Ipv4Addr::new(a, b, c, d));
            }
            !(ip.is_loopback()
                || ip.is_unspecified()
                || ip.is_multicast()
                || ip.is_unique_local()
                || ip.is_unicast_link_local()
                || (segments[0] == 0x2001 && segments[1] == 0x0db8))
        }
    }
}

fn is_public_v4(ip: Ipv4Addr) -> bool {
    let [a, b, c, _] = ip.octets();
    !(ip.is_private()
        || ip.is_loopback()
        || ip.is_link_local()
        || ip.is_broadcast()
        || ip.is_documentation()
        || ip.is_unspecified()
        || ip.is_multicast()
        || a == 0
        || a >= 240
        || (a == 100 && (64..128).contains(&b))
        || (a == 192 && b == 0 && c == 0)
        || (a == 198 && (18..20).contains(&b)))
}

/// The address to send to, if it is under one of the allowed origins.
pub fn resolve(allowed: &[String], address: &str) -> Option<Url> {
    let url = Url::parse(address).ok()?;
    let origin = url.origin().ascii_serialization();
    (url.scheme() == "https"
        && url.username().is_empty()
        && url.password().is_none()
        && url.fragment().is_none()
        && allowed.contains(&origin))
    .then_some(url)
}

fn refused(reason: impl std::fmt::Display) -> AppError {
    AppError::InvalidModule(reason.to_string())
}

pub async fn send(
    allowed: &[String],
    method: Method,
    address: &str,
    headers: &HeaderMap,
    body: Vec<u8>,
) -> AppResult<reqwest::Response> {
    if method == Method::CONNECT || method == Method::TRACE {
        return Err(refused("этот метод не отправить"));
    }
    let url =
        resolve(allowed, address).ok_or_else(|| refused(format!("адрес не заявлен: {address}")))?;
    let host = url
        .host_str()
        .ok_or_else(|| refused("в адресе нет имени"))?
        .to_owned();
    let port = url.port_or_known_default().unwrap_or(443);
    let found: Vec<SocketAddr> = tokio::net::lookup_host((host.as_str(), port))
        .await
        .map_err(|error| AppError::Download(format!("{host}: {error}")))?
        .filter(|address| is_public(address.ip()))
        .collect();
    if found.is_empty() {
        return Err(refused(format!("{host} ведёт не в интернет")));
    }
    let client = crate::node::NodeClient::client_builder()
        .https_only(true)
        .no_proxy()
        .resolve_to_addrs(&host, &found)
        .connect_timeout(Duration::from_secs(10))
        .timeout(Duration::from_secs(60))
        .build()
        .map_err(|error| AppError::Internal(error.to_string()))?;
    let mut request = client.request(method, url);
    for name in PASSED {
        if let Some(value) = headers.get(&name) {
            request = request.header(name, value.clone());
        }
    }
    if !body.is_empty() {
        request = request.body(body);
    }
    request
        .send()
        .await
        .map_err(|error| AppError::Download(error.without_url().to_string()))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_origin_is_https_with_a_name_and_nothing_else() {
        assert!(is_origin("https://api.example.com"));
        assert!(is_origin("https://api.example.com:8443"));
        for origin in [
            "",
            "https://api.example.com/",
            "https://api.example.com/v1",
            "http://api.example.com",
            "https://user@api.example.com",
            "https://127.0.0.1",
            "https://[::1]",
            "https://localhost",
            "https://x.localhost",
            "https://intranet",
            "https://API.example.com",
            "https://api.example.com:443",
            "ftp://api.example.com",
        ] {
            assert!(!is_origin(origin), "{origin}");
        }
    }

    #[test]
    fn only_named_origins_are_reached() {
        let allowed = ["https://api.example.com".to_owned()];
        assert!(resolve(&allowed, "https://api.example.com/v1/x?y=1").is_some());
        for address in [
            "https://api.example.com.evil.example/",
            "https://evil.example/https://api.example.com",
            "http://api.example.com/",
            "https://api.example.com:444/",
            "https://u:p@api.example.com/",
            "https://api.example.com/#x",
            "/v1/x",
        ] {
            assert!(resolve(&allowed, address).is_none(), "{address}");
        }
    }

    #[test]
    fn nothing_local_is_public() {
        for ip in [
            "127.0.0.1",
            "10.1.2.3",
            "172.16.0.1",
            "192.168.1.1",
            "169.254.169.254",
            "100.64.0.1",
            "0.0.0.0",
            "255.255.255.255",
            "224.0.0.1",
            "::1",
            "::",
            "fe80::1",
            "fd00::1",
            "::ffff:192.168.1.1",
            "64:ff9b::a00:1",
        ] {
            assert!(!is_public(ip.parse().unwrap()), "{ip}");
        }
        for ip in [
            "1.1.1.1",
            "93.184.216.34",
            "2606:4700::1111",
            "64:ff9b::101:101",
        ] {
            assert!(is_public(ip.parse().unwrap()), "{ip}");
        }
    }
}
