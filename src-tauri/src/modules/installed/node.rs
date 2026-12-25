//! Requests of a module to the node the client is connected to. The client adds
//! the access token itself, and lets through only the paths the module named in
//! its manifest and the person has seen.

use reqwest::{Method, Response};
use url::Url;

use crate::error::{AppError, AppResult};
use crate::node::NodeClient;
use crate::state::DownloadSession;

type Session = Box<dyn Fn() -> AppResult<DownloadSession> + Send + Sync>;

pub struct NodeAccess {
    client: NodeClient,
    session: Session,
}

/// Whether a prefix may stand in a manifest: `/api/drive/`.
pub fn is_prefix(prefix: &str) -> bool {
    prefix.len() > 2
        && prefix.len() <= 100
        && prefix.starts_with('/')
        && prefix.ends_with('/')
        && !prefix.contains("//")
        && prefix
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || "/-_".contains(c))
}

/// The address on the node, or `None` if it is not under an allowed prefix.
/// Judged after the address is resolved, the way it will be sent.
fn resolve(node: &Url, allowed: &[String], path: &str) -> Option<Url> {
    if !path.starts_with('/') || path.starts_with("//") {
        return None;
    }
    let url = node.join(path).ok()?;
    let sent = url.path().to_ascii_lowercase();
    let hidden = ["%2f", "%5c", "%2e", "%25", "%00"];
    let plain = !hidden.iter().any(|code| sent.contains(code)) && !sent.contains("//");
    let named = allowed.iter().any(|prefix| url.path().starts_with(prefix));
    (url.origin() == node.origin() && url.fragment().is_none() && plain && named).then_some(url)
}

impl NodeAccess {
    pub fn new(session: Session) -> AppResult<Self> {
        Ok(Self {
            client: NodeClient::new()?,
            session,
        })
    }

    /// The address of the node, while the client is connected to one.
    pub fn origin(&self) -> Option<String> {
        let session = (self.session)().ok()?;
        Some(session.node_url.origin().ascii_serialization())
    }

    pub async fn send(
        &self,
        allowed: &[String],
        method: Method,
        path: &str,
        body: Option<(&str, reqwest::Body)>,
    ) -> AppResult<Response> {
        let session = (self.session)()?;
        let url = resolve(&session.node_url, allowed, path)
            .ok_or_else(|| AppError::InvalidModule(format!("адрес узла не заявлен: {path}")))?;
        self.client
            .send_for_module(method, url, &session.credential, body)
            .await
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_named_paths_are_reached() {
        let node = Url::parse("https://node.example/").unwrap();
        let allowed = ["/api/drive/".to_owned()];
        let good = "/api/drive/blobs/ab?x=%2F..";
        assert_eq!(
            resolve(&node, &allowed, good).unwrap().as_str(),
            "https://node.example/api/drive/blobs/ab?x=%2F.."
        );
        for path in [
            "/api/drive",
            "/api/driveway/x",
            "/api/vault/items",
            "/api/drive/../vault/items",
            "/api/drive/%2e%2e/vault/items",
            "/api/drive/..%2fvault/items",
            "/api/drive/%2e%2e%2fvault",
            "/api/drive/%252e%252e/vault",
            "/api/drive/..\\vault",
            "/api/drive/..%5cvault",
            "/api/drive//evil",
            "//evil.example/api/drive/x",
            "/\\evil.example/api/drive/x",
            "https://evil.example/api/drive/x",
            "/api/drive/x#y",
            "api/drive/x",
            "",
        ] {
            assert!(resolve(&node, &allowed, path).is_none(), "{path}");
        }
    }

    #[test]
    fn a_prefix_is_a_plain_directory() {
        assert!(is_prefix("/api/drive/"));
        for prefix in [
            "", "/", "//", "/api", "api/", "/a//b/", "/../", "/a%2f/", "/a?/",
        ] {
            assert!(!is_prefix(prefix), "{prefix}");
        }
    }
}
