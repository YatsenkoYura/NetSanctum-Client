use reqwest::{Method, StatusCode};
use serde_json::{Value, json};

use super::*;
use crate::nsp2::NspWriter;
use crate::offline_gateway::{OfflineAccess, OfflineGateway, SESSION_COOKIE};

fn manifest(id: &str, permissions: &[&str]) -> Value {
    json!({"format": 1, "id": id, "title": "Проба", "version": "1.0",
        "entry": "/index.html", "permissions": permissions})
}

fn build(path: &Path, info: Value, url: &str) {
    let mut writer = NspWriter::create(path, false, None, None).unwrap();
    writer
        .add_bytes(url, b"<h1>hi</h1>", "text/html", "page", "content")
        .unwrap();
    writer.finish(info).unwrap();
}

struct Client {
    data: tempfile::TempDir,
    grants: Arc<Grants>,
}

impl Client {
    fn new() -> Self {
        let data = tempfile::tempdir().unwrap();
        let grants = Arc::new(Grants::load(data.path()));
        Self { data, grants }
    }

    fn offer(&self, module: Value) -> AppResult<(Pending, Offer)> {
        let source = self.data.path().join("source.nsp");
        build(&source, json!({ "client_module": module }), "/index.html");
        stage(self.data.path(), &source)
    }

    fn install(&self, module: Value) -> Offer {
        let (pending, offer) = self.offer(module).unwrap();
        install(self.data.path(), &self.grants, pending).unwrap();
        offer
    }

    fn allow(&self, id: &str, allowed: bool) {
        let storage = Permission::Storage;
        switch(self.data.path(), &self.grants, id, storage, allowed).unwrap();
    }

    fn list(&self) -> Vec<(String, Installed)> {
        list(self.data.path(), &self.grants)
    }

    async fn open(&self, gateway: &OfflineGateway, id: &str) -> OfflineAccess {
        let (path, api) = load(self.data.path(), &self.grants, id).unwrap();
        gateway.activate_module(path, api).await.unwrap()
    }
}

async fn call(
    access: &OfflineAccess,
    method: Method,
    path: &str,
    body: Option<Value>,
) -> (StatusCode, Value) {
    let mut request = reqwest::Client::new()
        .request(method, format!("{}{path}", access.origin))
        .header("Cookie", format!("{SESSION_COOKIE}={}", access.token));
    if let Some(body) = body {
        request = request.json(&body);
    }
    let response = request.send().await.unwrap();
    let status = response.status();
    (status, response.json().await.unwrap_or(Value::Null))
}

#[test]
fn an_offer_installs_updates_and_says_what_is_new() {
    let client = Client::new();
    let offer = client.install(manifest("proba", &[]));
    assert!(offer.installed_version.is_none() && offer.permissions.is_empty());

    let mut next = manifest("proba", &["storage"]);
    next["version"] = json!("2.0");
    let offer = client.install(next);
    assert_eq!(offer.installed_version.as_deref(), Some("1.0"));
    assert_eq!(offer.permissions, [Permission::Storage]);
    let installed = client.list();
    assert_eq!(installed.len(), 1);
    assert_eq!(installed[0].1.version, "2.0");
}

#[test]
fn a_declined_offer_leaves_nothing_behind() {
    let client = Client::new();
    let (pending, _) = client.offer(manifest("proba", &[])).unwrap();
    drop(pending);
    assert!(client.list().is_empty());
    let left = std::fs::read_dir(root(client.data.path())).unwrap().count();
    assert_eq!(left, 0);
}

#[test]
fn what_is_not_a_usable_module_is_refused() {
    let client = Client::new();
    for id in ["lan", "drive", "modules", "../up", "Proba", "a", "x_y", ""] {
        assert!(client.offer(manifest(id, &[])).is_err(), "{id}");
    }
    assert!(client.offer(manifest("proba", &["everything"])).is_err());
    let mut newer = manifest("proba", &[]);
    newer["format"] = json!(2);
    assert!(client.offer(newer).is_err());
    let mut lost = manifest("proba", &[]);
    lost["entry"] = json!("/other.html");
    assert!(client.offer(lost).is_err());

    let source = client.data.path().join("other.nsp");
    build(&source, json!({"package_id": "p"}), "/index.html");
    assert!(stage(client.data.path(), &source).is_err());
    let mut taken = manifest("proba", &[]);
    taken["entry"] = json!("/_client/v1/module");
    build(
        &source,
        json!({ "client_module": taken }),
        "/_client/v1/module",
    );
    assert!(stage(client.data.path(), &source).is_err());
}

#[test]
fn a_damaged_file_is_refused_and_an_installed_one_is_marked() {
    let client = Client::new();
    client.install(manifest("proba", &[]));
    let path = program(client.data.path(), "proba").unwrap();
    let mut bytes = std::fs::read(&path).unwrap();
    bytes[34] ^= 1; // inside the page, which the index hash does not cover
    let broken = client.data.path().join("broken.nsp");
    std::fs::write(&broken, &bytes).unwrap();
    assert!(stage(client.data.path(), &broken).is_err());

    std::fs::write(&path, b"nothing").unwrap();
    assert!(client.list()[0].1.broken);
    uninstall(client.data.path(), &client.grants, "proba", true).unwrap();
    assert!(client.list().is_empty());
}

#[test]
fn a_module_does_not_get_into_the_library() {
    let client = Client::new();
    let source = client.data.path().join("module.nsp");
    build(
        &source,
        json!({ "client_module": manifest("proba", &[]) }),
        "/index.html",
    );
    assert!(matches!(
        crate::downloads::import_nsp_file(client.data.path(), &source),
        Err(AppError::ModuleInLibrary)
    ));
}

/// The file in the fixtures comes from `scripts/build-module.mjs`.
#[test]
fn a_package_from_the_build_script_installs() {
    let client = Client::new();
    let source = Path::new(env!("CARGO_MANIFEST_DIR")).join("../tests/fixtures/module/fixture.nsp");
    let (_, offer) = stage(client.data.path(), &source).unwrap();
    assert_eq!(
        (offer.id.as_str(), offer.version.as_str()),
        ("fixture", "1.0.0")
    );
    assert_eq!(offer.permissions, [Permission::Storage]);
}

#[tokio::test]
async fn a_module_keeps_records_that_outlive_an_update_and_removal() {
    let client = Client::new();
    let gateway = OfflineGateway::start(client.data.path()).await.unwrap();
    client.install(manifest("proba", &["storage"]));
    client.allow("proba", true);
    let access = client.open(&gateway, "proba").await;
    let path = "/_client/v1/records/tabs/one";

    assert_eq!(call(&access, Method::GET, path, None).await.0, 404);
    let (status, saved) = call(&access, Method::PUT, path, Some(json!({"a": 1}))).await;
    assert_eq!((status, &saved["data"]), (StatusCode::OK, &json!({"a": 1})));

    client.install(manifest("proba", &["storage"]));
    uninstall(client.data.path(), &client.grants, "proba", false).unwrap();
    client.install(manifest("proba", &["storage"]));
    client.allow("proba", true);
    let access = client.open(&gateway, "proba").await;
    let (_, page) = call(&access, Method::GET, "/_client/v1/records/tabs", None).await;
    assert_eq!(page["records"][0]["id"], "one");

    assert_eq!(call(&access, Method::DELETE, path, None).await.0, 200);
    assert_eq!(call(&access, Method::DELETE, path, None).await.0, 404);

    call(&access, Method::PUT, path, Some(json!(1))).await;
    uninstall(client.data.path(), &client.grants, "proba", true).unwrap();
    client.install(manifest("proba", &["storage"]));
    client.allow("proba", true);
    let access = client.open(&gateway, "proba").await;
    assert_eq!(call(&access, Method::GET, path, None).await.0, 404);
}

#[tokio::test]
async fn a_module_reaches_only_its_own_records_and_only_if_allowed() {
    let client = Client::new();
    let gateway = OfflineGateway::start(client.data.path()).await.unwrap();
    client.install(manifest("first", &["storage"]));
    client.install(manifest("second", &["storage"]));
    client.install(manifest("third", &[]));
    client.allow("first", true);
    client.allow("second", true);
    let first = client.open(&gateway, "first").await;
    let second = client.open(&gateway, "second").await;
    let third = client.open(&gateway, "third").await;
    let path = "/_client/v1/records/c/x";

    assert_eq!(call(&first, Method::PUT, path, Some(json!(1))).await.0, 200);
    assert_eq!(call(&second, Method::GET, path, None).await.0, 404);
    assert_eq!(call(&third, Method::GET, path, None).await.0, 403);
    let (_, about) = call(&third, Method::GET, "/_client/v1/module", None).await;
    assert_eq!(about["id"], "third");

    // Files stay read-only, and names cannot climb out of their place.
    assert_eq!(
        call(&first, Method::PUT, "/index.html", Some(json!(1)))
            .await
            .0,
        405
    );
    let climb = "/_client/v1/records/c/..%2Fx";
    assert_eq!(call(&first, Method::GET, climb, None).await.0, 400);
    let large = json!("x".repeat(records::MAX_RECORD));
    assert_eq!(call(&first, Method::PUT, path, Some(large)).await.0, 413);

    gateway.close_module("first").await;
    let request = reqwest::get(format!("{}{path}", first.origin)).await;
    assert!(request.is_err(), "the address is gone");
}

#[tokio::test]
async fn pages_of_a_module_may_talk_only_to_the_client() {
    let client = Client::new();
    let gateway = OfflineGateway::start(client.data.path()).await.unwrap();
    client.install(manifest("proba", &[]));
    let access = client.open(&gateway, "proba").await;
    let page = reqwest::Client::new()
        .get(&access.url)
        .header("Cookie", format!("{SESSION_COOKIE}={}", access.token))
        .send()
        .await
        .unwrap();
    let policy = page.headers()["content-security-policy"].to_str().unwrap();
    assert!(policy.contains("connect-src 'self'"));
    assert_eq!(page.text().await.unwrap(), "<h1>hi</h1>");
}

#[tokio::test]
async fn nothing_works_until_it_is_switched_on_and_stops_when_switched_off() {
    let client = Client::new();
    let gateway = OfflineGateway::start(client.data.path()).await.unwrap();
    client.install(manifest("proba", &["storage"]));
    assert!(client.list()[0].1.granted.is_empty());
    let access = client.open(&gateway, "proba").await;
    let path = "/_client/v1/records/c/x";
    let database = client.data.path().join("modules/proba/data.sqlite");

    for method in [Method::GET, Method::PUT, Method::DELETE] {
        let (status, body) = call(&access, method, path, Some(json!(1))).await;
        assert_eq!(
            (status.as_u16(), &body["permission"]),
            (403, &json!("storage"))
        );
    }
    assert!(!database.exists());

    // The same open page, without reopening it.
    client.allow("proba", true);
    assert_eq!(
        call(&access, Method::PUT, path, Some(json!(1))).await.0,
        200
    );
    let (_, about) = call(&access, Method::GET, "/_client/v1/module", None).await;
    assert_eq!(about["granted"], json!(["storage"]));
    client.allow("proba", false);
    assert_eq!(call(&access, Method::GET, path, None).await.0, 403);
    assert_eq!(call(&access, Method::DELETE, path, None).await.0, 403);
    client.allow("proba", true);
    assert_eq!(call(&access, Method::GET, path, None).await.0, 200);
}

#[tokio::test]
async fn an_update_or_a_new_installation_starts_with_nothing_allowed() {
    let client = Client::new();
    client.install(manifest("proba", &["storage"]));
    client.allow("proba", true);
    assert_eq!(client.list()[0].1.granted, [Permission::Storage]);
    client.install(manifest("proba", &["storage"]));
    assert!(client.list()[0].1.granted.is_empty());

    // A file put in place of the installed one, past the installer.
    client.allow("proba", true);
    let mut other = manifest("proba", &["storage"]);
    other["version"] = json!("9");
    let path = program(client.data.path(), "proba").unwrap();
    build(&path, json!({ "client_module": other }), "/index.html");
    assert!(client.list()[0].1.granted.is_empty());

    client.allow("proba", true);
    uninstall(client.data.path(), &client.grants, "proba", false).unwrap();
    client.install(manifest("proba", &["storage"]));
    assert!(client.list()[0].1.granted.is_empty());
}

#[tokio::test]
async fn what_a_module_does_not_ask_for_cannot_be_switched_on() {
    let client = Client::new();
    client.install(manifest("proba", &[]));
    let storage = Permission::Storage;
    assert!(switch(client.data.path(), &client.grants, "proba", storage, true).is_err());
    assert!(switch(client.data.path(), &client.grants, "other", storage, true).is_err());

    // Not even with a grant written past the settings.
    let gateway = OfflineGateway::start(client.data.path()).await.unwrap();
    let print = package::fingerprint(&program(client.data.path(), "proba").unwrap()).unwrap();
    client.grants.set("proba", &print, storage, true).unwrap();
    let access = client.open(&gateway, "proba").await;
    let path = "/_client/v1/records/c/x";
    assert_eq!(call(&access, Method::GET, path, None).await.0, 403);
}

#[tokio::test]
async fn odd_spellings_of_an_address_do_not_pass_the_check() {
    let client = Client::new();
    let gateway = OfflineGateway::start(client.data.path()).await.unwrap();
    client.install(manifest("proba", &["storage"]));
    let access = client.open(&gateway, "proba").await;
    for path in [
        "/_client/v1/records/c/x/",
        "/_client/v1/records/c/x/y",
        "/_client/v1//records/c/x",
        "/_client/v1/Records/c/x",
        "/_client/v1/%72ecords/c/x",
        "/_client/v2/records/c/x",
        "/_client//v1/records/c/x",
        "/%5Fclient/v1/records/c/x",
        "/_client/v1/module/../records/c/x",
    ] {
        let (status, _) = call(&access, Method::PUT, path, Some(json!(1))).await;
        assert!(status.is_client_error(), "{path}: {status}");
    }
    assert!(
        !client
            .data
            .path()
            .join("modules/proba/data.sqlite")
            .exists()
    );
}

#[tokio::test]
async fn each_module_has_an_address_of_its_own_and_no_service_workers() {
    let client = Client::new();
    let gateway = OfflineGateway::start(client.data.path()).await.unwrap();
    client.install(manifest("first", &["storage"]));
    client.install(manifest("second", &["storage"]));
    client.allow("second", true);
    let first = client.open(&gateway, "first").await;
    let second = client.open(&gateway, "second").await;
    assert_ne!(first.origin, second.origin);

    // The session of one is worth nothing at the address of the other.
    let crossed = OfflineAccess {
        token: first.token.clone(),
        ..second.clone()
    };
    let path = "/_client/v1/records/c/x";
    assert_eq!(call(&crossed, Method::GET, path, None).await.0, 403);

    let worker = reqwest::Client::new()
        .get(&first.url)
        .header("Cookie", format!("{SESSION_COOKIE}={}", first.token))
        .header("Service-Worker", "script")
        .send()
        .await
        .unwrap();
    assert_eq!(worker.status(), 403);
}

#[tokio::test]
async fn a_request_for_another_site_sent_through_the_module_address_is_refused() {
    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    let client = Client::new();
    let gateway = OfflineGateway::start(client.data.path()).await.unwrap();
    client.install(manifest("proba", &[]));
    let access = client.open(&gateway, "proba").await;
    let own = access.origin.strip_prefix("http://").unwrap().to_owned();
    for (line, expected) in [
        (format!("GET http://{own}/index.html"), "200"),
        ("GET http://127.0.0.1:9/index.html".to_owned(), "403"),
        ("GET http://example.com/index.html".to_owned(), "403"),
        ("CONNECT example.com:443".to_owned(), "405"),
    ] {
        let mut stream = tokio::net::TcpStream::connect(&own).await.unwrap();
        let request = format!(
            "{line} HTTP/1.1\r\nHost: x\r\nCookie: {SESSION_COOKIE}={}\r\nConnection: close\r\n\r\n",
            access.token
        );
        stream.write_all(request.as_bytes()).await.unwrap();
        let mut answer = String::new();
        stream.read_to_string(&mut answer).await.unwrap();
        assert_eq!(answer.split(' ').nth(1), Some(expected), "{line}");
    }
}
