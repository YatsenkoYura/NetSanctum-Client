use reqwest::{Method, StatusCode};
use serde_json::{Value, json};

use super::*;
use crate::nsp2::NspWriter;
use crate::offline_gateway::{OfflineAccess, OfflineGateway, SESSION_COOKIE};

fn manifest(id: &str, permissions: &[&str]) -> Value {
    let permissions: serde_json::Map<_, _> = permissions
        .iter()
        .map(|name| ((*name).to_owned(), json!("нужно для пробы")))
        .collect();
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

    fn permit(&self, id: &str, permission: Permission) {
        switch(self.data.path(), &self.grants, id, permission, true).unwrap();
    }

    async fn open(&self, gateway: &OfflineGateway, id: &str) -> OfflineAccess {
        let (path, api) = load(self.data.path(), &self.grants, id).unwrap();
        gateway.activate_module(path, api).await.unwrap()
    }
}

/// What is switched on for the first module of the list.
fn granted(client: &Client) -> Vec<Permission> {
    let list = client.list();
    let asked = list[0].1.permissions.iter();
    asked.filter(|one| one.granted).map(|one| one.id).collect()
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
    assert!(offer.permissions.contains_key(&Permission::Storage));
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
    for id in ["lan", "node", "modules", "../up", "Proba", "a", "x_y", ""] {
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
    assert!(offer.permissions.contains_key(&Permission::Storage));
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

    // As the client does before it touches the files of a module: Windows does
    // not replace or delete an open one.
    gateway.close_module("proba").await;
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
    gateway.close_module("proba").await;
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
    assert!(granted(&client).is_empty());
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
    assert_eq!(granted(&client), [Permission::Storage]);
    client.install(manifest("proba", &["storage"]));
    assert!(granted(&client).is_empty());

    // A file put in place of the installed one, past the installer.
    client.allow("proba", true);
    let mut other = manifest("proba", &["storage"]);
    other["version"] = json!("9");
    let path = program(client.data.path(), "proba").unwrap();
    build(&path, json!({ "client_module": other }), "/index.html");
    assert!(granted(&client).is_empty());

    client.allow("proba", true);
    uninstall(client.data.path(), &client.grants, "proba", false).unwrap();
    client.install(manifest("proba", &["storage"]));
    assert!(granted(&client).is_empty());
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

/// A node that answers with what it was asked, and keeps one blob.
async fn node() -> url::Url {
    use axum::{Router, extract::Request, http::header};
    let router = Router::new().fallback(|request: Request| async move {
        let token = request.headers().get(header::AUTHORIZATION);
        if token.is_none_or(|token| token != "Bearer secret-token") {
            return (StatusCode::UNAUTHORIZED, String::new());
        }
        let line = format!("{} {}", request.method(), request.uri());
        if line == "GET /api/drive/blobs/one" {
            return (StatusCode::OK, "blob".to_owned());
        }
        if line == "GET /api/drive/away" {
            return (StatusCode::FOUND, String::new());
        }
        let body = axum::body::to_bytes(request.into_body(), 1 << 20)
            .await
            .unwrap();
        let body = String::from_utf8(body.to_vec()).unwrap();
        (
            StatusCode::OK,
            json!({ "line": line, "body": body }).to_string(),
        )
    });
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let url = format!("http://{}/", listener.local_addr().unwrap());
    tokio::spawn(async move { axum::serve(listener, router).await });
    url.parse().unwrap()
}

/// A module with the node and one chosen folder, everything asked for allowed
/// except `denied`.
async fn drive(
    client: &Client,
    gateway: &OfflineGateway,
    denied: Option<Permission>,
) -> (OfflineAccess, String, PathBuf, tempfile::TempDir) {
    let mut module = manifest(
        "proba",
        &["files.read", "files.write", "node.read", "node.write"],
    );
    module["node"] = json!(["/api/drive/"]);
    client.install(module);
    for permission in [
        Permission::FilesRead,
        Permission::FilesWrite,
        Permission::NodeRead,
        Permission::NodeWrite,
    ] {
        if Some(permission) != denied {
            client.permit("proba", permission);
        }
    }
    let url = node().await;
    let (path, mut api) = load(client.data.path(), &client.grants, "proba").unwrap();
    api.node = node::NodeAccess::new(Box::new(move || {
        Ok(crate::state::DownloadSession {
            node_url: url.clone(),
            credential: crate::node::SessionCredential::Bearer("secret-token".to_owned().into()),
            data_dir: PathBuf::new(),
            generation: 0,
        })
    }))
    .unwrap();
    let outside = tempfile::tempdir().unwrap();
    let root = outside.path().join("work");
    std::fs::create_dir(&root).unwrap();
    let id = api.folders.add(&root).unwrap().id;
    let access = gateway.activate_module(path, api).await.unwrap();
    (access, id, root, outside)
}

#[tokio::test]
async fn a_module_reaches_its_paths_on_the_node_without_seeing_the_token() {
    let client = Client::new();
    let gateway = OfflineGateway::start(client.data.path()).await.unwrap();
    let (access, ..) = drive(&client, &gateway, None).await;
    let path = "/_client/v1/node/api/drive/x?a=1";
    let (status, body) = call(&access, Method::POST, path, Some(json!({"b": 2}))).await;
    assert_eq!(status, 200);
    assert_eq!(body["line"], "POST /api/drive/x?a=1");
    assert_eq!(body["body"], r#"{"b":2}"#);
    let (_, about) = call(&access, Method::GET, "/_client/v1/node", None).await;
    assert!(!about.to_string().contains("secret"));

    for path in [
        "/_client/v1/node/api/vault",
        "/_client/v1/node/api/drive/%2e%2e%2fvault",
    ] {
        assert_eq!(
            call(&access, Method::GET, path, None).await.0,
            502,
            "{path}"
        );
    }
    // A redirect is not followed with the token in hand.
    let path = "/_client/v1/node/api/drive/away";
    assert_eq!(call(&access, Method::GET, path, None).await.0, 302);
}

#[tokio::test]
async fn files_go_between_a_chosen_folder_and_the_node() {
    use sha2::{Digest, Sha256};
    let client = Client::new();
    let gateway = OfflineGateway::start(client.data.path()).await.unwrap();
    let (access, folder, root, _outside) = drive(&client, &gateway, None).await;
    let send = |way: &str, body: Value| {
        let path = format!("/_client/v1/transfer/{way}");
        let access = &access;
        async move { call(access, Method::POST, &path, Some(body)).await }
    };

    let hash = folders::hex(&Sha256::digest(b"blob"));
    let mut wanted = json!({"folder": folder, "path": "a/b",
        "node": "/api/drive/blobs/one", "sha256": hash});
    assert_eq!(send("download", wanted.clone()).await.0, 200);
    assert_eq!(std::fs::read(root.join("a/b")).unwrap(), b"blob");
    let list = format!("/_client/v1/folders/{folder}");
    let (_, files) = call(&access, Method::GET, &list, None).await;
    assert_eq!(files[1]["sha256"], json!(hash));

    wanted["sha256"] = json!("");
    assert_eq!(send("download", wanted.clone()).await.0, 500);
    wanted["path"] = json!("../../escaped");
    assert_eq!(send("download", wanted.clone()).await.0, 500);
    wanted["folder"] = json!("unknown");
    assert_eq!(send("download", wanted).await.0, 500);
    let upload = json!({"folder": folder, "path": "a/b",
        "node": "/api/drive/blobs/two"});
    assert_eq!(send("upload", upload.clone()).await.0, 200);
    let mut wrong = upload;
    wrong["node"] = json!("/api/vault/x");
    assert_eq!(send("upload", wrong).await.0, 500);
}

#[tokio::test]
async fn a_transfer_takes_reading_on_one_side_and_changing_on_the_other() {
    let body = json!({"folder": "x", "path": "a", "node": "/api/drive/x"});
    for (denied, blocked) in [
        (Permission::FilesRead, "upload"),
        (Permission::NodeWrite, "upload"),
        (Permission::NodeRead, "download"),
        (Permission::FilesWrite, "download"),
    ] {
        let client = Client::new();
        let gateway = OfflineGateway::start(client.data.path()).await.unwrap();
        let (access, ..) = drive(&client, &gateway, Some(denied)).await;
        for way in ["upload", "download"] {
            let path = format!("/_client/v1/transfer/{way}");
            let (status, answer) = call(&access, Method::POST, &path, Some(body.clone())).await;
            assert_eq!(status == 403, way == blocked, "{denied:?} {way}");
            if way == blocked {
                assert_eq!(answer["permission"], json!(denied));
            }
        }
    }
}

#[tokio::test]
async fn reading_the_node_does_not_allow_a_change() {
    let client = Client::new();
    let gateway = OfflineGateway::start(client.data.path()).await.unwrap();
    let (access, ..) = drive(&client, &gateway, Some(Permission::NodeWrite)).await;
    let path = "/_client/v1/node/api/drive/x";
    assert_eq!(call(&access, Method::GET, path, None).await.0, 200);
    for method in [Method::POST, Method::PUT, Method::PATCH, Method::DELETE] {
        assert_eq!(call(&access, method, path, None).await.0, 403);
    }
}

#[test]
fn a_permission_comes_with_a_reason() {
    let client = Client::new();
    let mut module = manifest("proba", &["storage"]);
    for bad in [json!({"storage": " "}), json!(["storage"])] {
        module["permissions"] = bad;
        assert!(client.offer(module.clone()).is_err());
    }
    client.install(manifest("proba", &["storage"]));
    let asked = &client.list()[0].1.permissions[0];
    assert_eq!(asked.reason, "нужно для пробы");
}

#[test]
fn what_is_not_supported_yet_can_be_asked_for_and_not_switched_on() {
    // Everything works on the desktop and Android.
    let Some(later) = permissions::STANDARD.iter().find(|about| !about.supported) else {
        return;
    };
    let name = serde_json::to_value(later.id).unwrap();
    let client = Client::new();
    client.install(manifest("proba", &[name.as_str().unwrap()]));
    assert!(switch(client.data.path(), &client.grants, "proba", later.id, true).is_err());
    let print = package::fingerprint(&program(client.data.path(), "proba").unwrap()).unwrap();
    client.grants.set("proba", &print, later.id, true).unwrap();
    assert!(granted(&client).is_empty());
}

#[tokio::test]
async fn the_last_use_is_known_and_a_refusal_is_not_a_use() {
    let client = Client::new();
    let gateway = OfflineGateway::start(client.data.path()).await.unwrap();
    client.install(manifest("proba", &["storage"]));
    let access = client.open(&gateway, "proba").await;
    let path = "/_client/v1/records/c";
    assert_eq!(call(&access, Method::GET, path, None).await.0, 403);
    assert!(client.list()[0].1.permissions[0].last_used.is_none());
    client.allow("proba", true);
    assert_eq!(call(&access, Method::GET, path, None).await.0, 200);
    let used = client.list()[0].1.permissions[0].last_used;
    assert!(used.is_some());
    let again = Grants::load(client.data.path());
    assert_eq!(again.last_used("proba", Permission::Storage), used);
}

#[test]
fn access_to_the_node_names_its_paths() {
    let client = Client::new();
    assert!(client.offer(manifest("proba", &["node.read"])).is_err());
    let mut module = manifest("proba", &["node.read"]);
    module["node"] = json!(["/"]);
    assert!(client.offer(module.clone()).is_err());
    module["node"] = json!(["/api/drive/"]);
    assert!(client.offer(module.clone()).is_ok());
    // Paths without the permission would be shown to nobody.
    module["permissions"] = json!({});
    assert!(client.offer(module).is_err());
}

#[tokio::test]
async fn each_permission_alone_gives_its_own_part_and_nothing_else() {
    let client = Client::new();
    let gateway = OfflineGateway::start(client.data.path()).await.unwrap();
    let names: Vec<_> = permissions::STANDARD
        .iter()
        .map(|about| serde_json::to_value(about.id).unwrap())
        .collect();
    let names: Vec<_> = names.iter().map(|name| name.as_str().unwrap()).collect();
    let mut module = manifest("proba", &names);
    module["node"] = json!(["/api/drive/"]);
    module["sync"] = json!(["c"]);
    module["internet"] = json!(["https://api.example.com"]);
    client.install(module);
    let access = client.open(&gateway, "proba").await;
    let requests = [
        (Permission::NodeRead, Method::GET, "node"),
        (Permission::NodeWrite, Method::POST, "node/api/drive/x"),
        (Permission::PackagesRead, Method::GET, "packages"),
        (Permission::PackagesAdd, Method::POST, "packages"),
        (Permission::PackagesDelete, Method::DELETE, "packages/x"),
        (Permission::FilesRead, Method::GET, "folders"),
        (Permission::FilesWrite, Method::PUT, "folders/x/file"),
        (Permission::Web, Method::GET, "web"),
        (Permission::Storage, Method::GET, "records/c"),
        (Permission::ClipboardRead, Method::GET, "clipboard"),
        (Permission::ClipboardWrite, Method::PUT, "clipboard"),
        (Permission::Notifications, Method::POST, "notifications"),
        (Permission::Internet, Method::POST, "internet"),
        (Permission::Lan, Method::GET, "lan"),
    ];
    for only in permissions::STANDARD.iter().filter(|about| about.supported) {
        let only = only.id;
        client.permit("proba", only);
        for (permission, method, path) in &requests {
            let path = format!("/_client/v1/{path}");
            let (status, _) = call(&access, method.clone(), &path, None).await;
            assert_eq!(status != 403, *permission == only, "{only:?} and {path}");
        }
        let page = reqwest::Client::new()
            .get(&access.url)
            .header("Cookie", format!("{SESSION_COOKIE}={}", access.token))
            .send()
            .await
            .unwrap();
        let policy = page.headers()["permissions-policy"].to_str().unwrap();
        assert!(policy.contains("clipboard-read=()"));
        for (device, name) in [
            (Permission::Microphone, "microphone"),
            (Permission::Camera, "camera"),
            (Permission::Location, "geolocation"),
        ] {
            assert_eq!(policy.contains(&format!("{name}=(self)")), only == device);
            assert_eq!(policy.contains(&format!("{name}=()")), only != device);
        }
        switch(client.data.path(), &client.grants, "proba", only, false).unwrap();
    }
}

async fn raw(
    access: &OfflineAccess,
    method: Method,
    path: &str,
    body: Vec<u8>,
) -> (StatusCode, Vec<u8>) {
    let response = reqwest::Client::new()
        .request(method, format!("{}{path}", access.origin))
        .header("Cookie", format!("{SESSION_COOKIE}={}", access.token))
        .body(body)
        .send()
        .await
        .unwrap();
    (response.status(), response.bytes().await.unwrap().to_vec())
}

#[tokio::test]
async fn a_module_reads_adds_and_deletes_packages() {
    let client = Client::new();
    let gateway = OfflineGateway::start(client.data.path()).await.unwrap();
    client.install(manifest(
        "proba",
        &["packages.read", "packages.add", "packages.delete"],
    ));
    for one in [
        Permission::PackagesRead,
        Permission::PackagesAdd,
        Permission::PackagesDelete,
    ] {
        client.permit("proba", one);
    }
    let access = client.open(&gateway, "proba").await;
    let source = client.data.path().join("notes.nsp");
    build(
        &source,
        json!({"package_id": "p1", "module_id": "vault", "package_title": "Заметки",
            "root_url": "/index.html"}),
        "/index.html",
    );
    let bytes = std::fs::read(&source).unwrap();
    let all = "/_client/v1/packages";

    let (status, added) = raw(
        &access,
        Method::POST,
        &format!("{all}?name=../../x"),
        bytes.clone(),
    )
    .await;
    assert_eq!(status, 200, "{}", String::from_utf8_lossy(&added));
    let added: Value = serde_json::from_slice(&added).unwrap();
    assert_eq!(added["added"], json!(true));
    let (_, again) = raw(&access, Method::POST, all, bytes.clone()).await;
    let again: Value = serde_json::from_slice(&again).unwrap();
    assert_eq!(again, json!({"id": added["id"], "added": false}));

    let (_, list) = call(&access, Method::GET, all, None).await;
    assert_eq!(list.as_array().unwrap().len(), 1);
    assert_eq!(list[0]["title"], json!("Заметки"));
    assert!(
        !list
            .to_string()
            .contains(client.data.path().to_str().unwrap())
    );

    let one = format!("{all}/{}", added["id"].as_str().unwrap());
    assert_eq!(raw(&access, Method::GET, &one, vec![]).await.1, bytes);
    // Not a package, and a module, which has to go through the installer.
    assert_eq!(raw(&access, Method::POST, all, b"no".to_vec()).await.0, 500);
    let module = std::fs::read(program(client.data.path(), "proba").unwrap()).unwrap();
    assert_eq!(raw(&access, Method::POST, all, module).await.0, 500);

    assert_eq!(raw(&access, Method::DELETE, &one, vec![]).await.0, 200);
    assert_eq!(raw(&access, Method::DELETE, &one, vec![]).await.0, 404);
    assert_eq!(raw(&access, Method::GET, &one, vec![]).await.0, 404);
    // Nothing is left of what was received.
    let left = std::fs::read_dir(root(client.data.path())).unwrap().count();
    assert_eq!(left, 1);
}

#[tokio::test]
async fn a_module_reads_and_writes_files_only_inside_a_chosen_folder() {
    let client = Client::new();
    let gateway = OfflineGateway::start(client.data.path()).await.unwrap();
    let (access, folder, root, _outside) = drive(&client, &gateway, None).await;
    let file = |path: &str| format!("/_client/v1/folders/{folder}/file?path={path}");
    let put = raw(&access, Method::PUT, &file("a/b%20c.txt"), b"text".to_vec()).await;
    assert_eq!(put.0, 200);
    assert_eq!(std::fs::read(root.join("a/b c.txt")).unwrap(), b"text");
    let got = raw(&access, Method::GET, &file("a/b%20c.txt"), vec![]).await;
    assert_eq!((got.0.as_u16(), got.1.as_slice()), (200, &b"text"[..]));
    assert_eq!(raw(&access, Method::GET, &file("a"), vec![]).await.0, 404);
    assert_eq!(raw(&access, Method::GET, &file("no"), vec![]).await.0, 404);
    for path in ["../x", "%2e%2e/x", "/etc/hostname", ""] {
        assert_eq!(
            raw(&access, Method::GET, &file(path), vec![]).await.0,
            500,
            "{path}"
        );
        assert_eq!(
            raw(&access, Method::PUT, &file(path), b"x".to_vec())
                .await
                .0,
            500,
            "{path}"
        );
    }
    #[cfg(unix)]
    {
        std::os::unix::fs::symlink("/etc", root.join("link")).unwrap();
        let path = file("link/hostname");
        assert_eq!(raw(&access, Method::GET, &path, vec![]).await.0, 500);
    }
}

#[tokio::test]
async fn adding_does_not_replace_a_package_without_the_right_to_delete() {
    let client = Client::new();
    let gateway = OfflineGateway::start(client.data.path()).await.unwrap();
    client.install(manifest("proba", &["packages.add", "packages.delete"]));
    client.permit("proba", Permission::PackagesAdd);
    let access = client.open(&gateway, "proba").await;
    let revision = |number: i64| {
        let source = client.data.path().join("notes.nsp");
        let info = json!({"package_id": "p1", "module_id": "vault", "package_title": "Заметки",
            "node_origin": "https://node.example", "package_revision": number,
            "root_url": "/index.html"});
        build(&source, info, "/index.html");
        std::fs::read(&source).unwrap()
    };
    let (first, second) = (revision(1), revision(2));
    let all = "/_client/v1/packages";
    let send = |bytes: &Vec<u8>| raw(&access, Method::POST, all, bytes.clone());
    assert_eq!(send(&first).await.0, 200);
    assert_eq!(send(&first).await.0, 200);
    assert_eq!(send(&second).await.0, 500);
    client.permit("proba", Permission::PackagesDelete);
    assert_eq!(send(&second).await.0, 200);
}

#[test]
fn a_module_names_what_it_syncs_and_needs_storage_for_it() {
    let client = Client::new();
    let mut module = manifest("proba", &["storage", "sync"]);
    assert!(client.offer(module.clone()).is_err());
    module["sync"] = json!(["a/b"]);
    assert!(client.offer(module.clone()).is_err());
    module["sync"] = json!(["c"]);
    assert!(client.offer(module).is_ok());
    for permissions in [&["storage"][..], &["sync"]] {
        let mut module = manifest("proba", permissions);
        module["sync"] = json!(["c"]);
        assert!(client.offer(module).is_err(), "{permissions:?}");
    }
}

fn access(node: &url::Url) -> node::NodeAccess {
    let node = node.clone();
    node::NodeAccess::new(Box::new(move || {
        Ok(crate::state::DownloadSession {
            node_url: node.clone(),
            credential: crate::node::SessionCredential::Bearer("secret-token".to_owned().into()),
            data_dir: PathBuf::new(),
            generation: 1,
        })
    }))
    .unwrap()
}

/// A device with a module that syncs `c`.
fn device() -> Client {
    let client = Client::new();
    let mut module = manifest("proba", &["storage", "sync"]);
    module["sync"] = json!(["c"]);
    client.install(module);
    client.permit("proba", Permission::Storage);
    client.permit("proba", Permission::Sync);
    client
}

fn records(client: &Client) -> records::RecordStore {
    let path = client.data.path().join("modules/proba/data.sqlite");
    records::RecordStore::open(&path).unwrap()
}

#[tokio::test]
async fn nothing_is_sent_without_both_permissions() {
    let node = access(&node().await);
    for taken in [Permission::Storage, Permission::Sync] {
        let client = device();
        switch(client.data.path(), &client.grants, "proba", taken, false).unwrap();
        let outcome = sync::once(client.data.path(), &client.grants, &node, "proba").await;
        assert!(matches!(outcome, Err(AppError::ModuleDisabled)));
        assert!(
            !client
                .data
                .path()
                .join("modules/proba/data.sqlite")
                .exists()
        );
    }
}

/// Against the real module of the node: `NETSANCTUM_SYNC_NODE` is its address,
/// with an empty database.
#[tokio::test]
async fn two_devices_agree_through_a_real_node() {
    let Ok(address) = std::env::var("NETSANCTUM_SYNC_NODE") else {
        return;
    };
    let node = access(&address.parse().unwrap());
    let (one, two) = (device(), device());
    let sync = async |client: &Client| {
        sync::once(client.data.path(), &client.grants, &node, "proba")
            .await
            .unwrap();
    };
    let get = |client: &Client, id: &str| {
        records(client)
            .get("c", id)
            .unwrap()
            .map(|record| record.data)
    };

    for n in 0..1203 {
        records(&one)
            .put("c", &format!("r{n}"), json!({"текст": n}))
            .unwrap();
    }
    records(&one).put("private", "x", json!("stays")).unwrap();
    sync(&one).await;
    sync(&two).await;
    assert_eq!(get(&two, "r1202"), Some(json!({"текст": 1202})));
    assert!(
        records(&two)
            .list("private", "")
            .unwrap()
            .records
            .is_empty()
    );

    // Both edit one record, each deletes one the other has edited or left alone.
    records(&one).put("c", "r1", json!("first")).unwrap();
    std::thread::sleep(std::time::Duration::from_millis(5));
    records(&two).put("c", "r1", json!("second")).unwrap();
    records(&one).delete("c", "r2").unwrap();
    records(&two).put("c", "r2", json!("edited")).unwrap();
    records(&two).delete("c", "r3").unwrap();
    for client in [&one, &two, &one, &two] {
        sync(client).await;
    }
    for client in [&one, &two] {
        assert_eq!(get(client, "r1"), Some(json!("second")));
        assert_eq!(get(client, "r2"), Some(json!("edited")));
        assert_eq!(get(client, "r3"), None);
        assert!(
            records(client)
                .outgoing(&["c".to_owned()])
                .unwrap()
                .is_empty()
        );
    }
    let lost = records(&two).lost().unwrap();
    assert_eq!(
        lost.iter().map(|one| &one.data).collect::<Vec<_>>(),
        [&json!("first")]
    );
}

#[test]
fn internet_and_its_addresses_come_together() {
    let client = Client::new();
    assert!(client.offer(manifest("proba", &["internet"])).is_err());
    let mut module = manifest("proba", &[]);
    module["internet"] = json!(["https://api.example.com"]);
    assert!(client.offer(module).is_err());
    for origins in [
        json!(["http://api.example.com"]),
        json!(["https://127.0.0.1"]),
    ] {
        let mut module = manifest("proba", &["internet"]);
        module["internet"] = origins;
        assert!(client.offer(module).is_err());
    }
    let mut module = manifest("proba", &["internet"]);
    module["internet"] = json!(["https://api.example.com"]);
    client.offer(module).unwrap();
}

#[tokio::test]
async fn the_internet_reaches_only_named_public_sites() {
    let client = Client::new();
    let gateway = OfflineGateway::start(client.data.path()).await.unwrap();
    let mut module = manifest("proba", &["internet"]);
    module["internet"] = json!(["https://api.example.com"]);
    client.install(module);
    client.permit("proba", Permission::Internet);
    let access = client.open(&gateway, "proba").await;
    for address in [
        "https://evil.example/x",
        "http://api.example.com/x",
        "https://api.example.com.evil.example/x",
        "http://127.0.0.1:1/x",
    ] {
        let path = format!("/_client/v1/internet?url={}", urlencode(address));
        let (status, body) = call(&access, Method::GET, &path, None).await;
        assert_eq!(status, StatusCode::BAD_REQUEST, "{address}: {body}");
    }
}

fn urlencode(text: &str) -> String {
    url::form_urlencoded::byte_serialize(text.as_bytes()).collect()
}

#[tokio::test]
async fn a_hidden_copy_gets_nothing_that_only_the_screen_may_have() {
    let client = Client::new();
    let gateway = OfflineGateway::start(client.data.path()).await.unwrap();
    client.install(manifest(
        "proba",
        &["background", "microphone", "clipboard.read", "storage"],
    ));
    for permission in [
        Permission::Microphone,
        Permission::ClipboardRead,
        Permission::Storage,
    ] {
        client.permit("proba", permission);
    }
    let (path, mut api) = load(client.data.path(), &client.grants, "proba").unwrap();
    api.background = true;
    assert!(!api.allows(Permission::Microphone));
    assert!(api.allows(Permission::Storage));
    assert!(api.permissions_policy().contains("microphone=()"));
    let access = gateway.activate_module(path, api).await.unwrap();
    let (status, _) = call(&access, Method::GET, "/_client/v1/clipboard", None).await;
    assert_eq!(status, StatusCode::FORBIDDEN);
    let (status, _) = call(&access, Method::GET, "/_client/v1/records/c", None).await;
    assert_eq!(status, StatusCode::OK);
    // The page on the screen runs at the same time, at its own address.
    let shown = client.open(&gateway, "proba").await;
    let (status, _) = call(&access, Method::GET, "/_client/v1/records/c", None).await;
    assert_eq!(status, StatusCode::OK);
    let (status, _) = call(&shown, Method::GET, "/_client/v1/records/c", None).await;
    assert_eq!(status, StatusCode::OK);
}
