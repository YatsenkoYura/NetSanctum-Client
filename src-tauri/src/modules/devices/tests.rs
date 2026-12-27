use std::sync::{Arc, Mutex};
use std::time::Duration;

use super::control::{Control, Info, Media, MediaCommand};
use super::link::Action;
use super::store::{Right, Store};
use super::*;

#[derive(Default)]
struct Fake(Mutex<Vec<MediaCommand>>, Mutex<Vec<String>>);

impl Control for Fake {
    fn info(&self) -> AppResult<Info> {
        Ok(Info {
            battery: Some(42),
            ..Info::default()
        })
    }

    fn media(&self) -> AppResult<Option<Media>> {
        Ok(Some(Media {
            title: Some("Песня".into()),
            playing: true,
            ..Media::default()
        }))
    }

    fn command(&self, command: MediaCommand) -> AppResult<()> {
        self.0.lock().unwrap().push(command);
        Ok(())
    }

    /// A page without the script at first, then with a megabyte in it.
    fn tab_run(&self, _: u32, script: &str, viewer: &str) -> AppResult<Value> {
        let mut scripts = self.1.lock().unwrap();
        scripts.push(viewer.into());
        if scripts.len() == 1 {
            return Ok(Value::Null);
        }
        assert!(script.contains("new MutationObserver") || scripts.len() > 2);
        Ok(serde_json::json!({ "page": "я".repeat(500_000) })
            .to_string()
            .into())
    }
}

struct Side {
    inner: Arc<Inner>,
    fake: Arc<Fake>,
    id: String,
    _data: tempfile::TempDir,
}

async fn side(name: &str) -> Side {
    let data = tempfile::tempdir().unwrap();
    let store = Store::load(data.path());
    store.set_name(name.into()).unwrap();
    let id = store.identity().unwrap().1;
    let fake = Arc::new(Fake::default());
    let inner = Arc::new(Inner::new(store, fake.clone(), None));
    inner.start_on(Ipv4Addr::LOCALHOST, false).await.unwrap();
    Side {
        inner,
        fake,
        id,
        _data: data,
    }
}

impl Side {
    fn port(&self) -> u16 {
        self.inner.running.lock().unwrap().as_ref().unwrap().port
    }

    fn add(&self) {
        *self.inner.adding.lock().unwrap() = Some(Instant::now() + ADDING);
    }

    fn confirm(&self) {
        let pairing = self.inner.pairing.lock().unwrap();
        pairing.as_ref().unwrap().confirm.try_send(()).unwrap();
    }

    fn code(&self) -> Option<String> {
        let pairing = self.inner.pairing.lock().unwrap();
        pairing.as_ref().map(|one| one.code.clone())
    }

    fn linked(&self, other: &Side) -> bool {
        self.inner.links.lock().unwrap().contains_key(&other.id)
    }

    async fn dial(&self, other: &Side) {
        let port = other.port();
        self.inner.dial(&other.id, "127.0.0.1", port).await.unwrap();
    }
}

async fn wait(until: impl Fn() -> bool) {
    for _ in 0..200 {
        if until() {
            return;
        }
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    panic!("timed out");
}

async fn paired() -> (Side, Side) {
    let (a, b) = (side("Комп").await, side("Планшет").await);
    a.add();
    b.add();
    a.dial(&b).await;
    wait(|| a.code().is_some() && b.code().is_some()).await;
    assert_eq!(a.code(), b.code());
    a.confirm();
    tokio::time::sleep(Duration::from_millis(100)).await;
    // One person is not enough.
    assert!(b.inner.store.trusted().is_empty() && a.inner.store.trusted().is_empty());
    b.confirm();
    wait(|| a.linked(&b) && b.linked(&a)).await;
    (a, b)
}

#[tokio::test]
async fn a_trusted_device_gets_what_it_was_allowed_and_no_more() {
    let (a, b) = paired().await;
    assert_eq!(a.inner.store.find(&b.id).unwrap().name, "Планшет");
    assert!(!a.inner.is_adding() && a.code().is_none());

    let state = a.inner.ask(&b.id, Action::State).await.unwrap();
    assert!(state["info"].is_null() && state["media"].is_null());
    let next = Action::Media {
        command: MediaCommand::Next,
    };
    assert!(a.inner.ask(&b.id, next.clone()).await.is_err());
    assert!(b.fake.0.lock().unwrap().is_empty());

    b.inner.store.allow(&a.id, Right::Media, true).unwrap();
    let state = a.inner.ask(&b.id, Action::State).await.unwrap();
    assert!(state["info"].is_null());
    assert_eq!(state["media"]["title"], "Песня");
    a.inner.ask(&b.id, next.clone()).await.unwrap();
    assert_eq!(*b.fake.0.lock().unwrap(), [MediaCommand::Next]);
    // It is one way: the other device was allowed nothing.
    assert!(b.inner.ask(&a.id, next.clone()).await.is_err());

    b.inner.store.allow(&a.id, Right::Media, false).unwrap();
    assert!(a.inner.ask(&b.id, next.clone()).await.is_err());
}

#[tokio::test]
async fn trusted_devices_meet_again_without_a_code() {
    let (a, b) = paired().await;
    b.inner.stop();
    wait(|| !a.linked(&b)).await;
    b.inner.start_on(Ipv4Addr::LOCALHOST, false).await.unwrap();
    b.dial(&a).await;
    wait(|| a.linked(&b) && b.linked(&a)).await;
    assert!(a.code().is_none());
    // A second connection takes the place of the first.
    a.dial(&b).await;
    tokio::time::sleep(Duration::from_millis(300)).await;
    assert!(a.linked(&b) && b.linked(&a));
    a.inner.ask(&b.id, Action::State).await.unwrap();
}

#[tokio::test]
async fn a_forgotten_device_is_a_stranger() {
    let (a, b) = paired().await;
    b.inner.forget(&a.id).unwrap();
    wait(|| !a.linked(&b) && !b.linked(&a)).await;
    a.dial(&b).await;
    tokio::time::sleep(Duration::from_millis(300)).await;
    assert!(!a.linked(&b) && !b.linked(&a));
    assert!(b.code().is_none());
}

#[tokio::test]
async fn a_stranger_gets_nothing_unless_both_are_adding() {
    let (a, b) = (side("a").await, side("b").await);
    a.add();
    a.dial(&b).await;
    wait(|| a.inner.notice.lock().unwrap().is_some()).await;
    assert!(a.code().is_none() && b.code().is_none());
    assert!(b.inner.store.trusted().is_empty());
}

#[tokio::test]
async fn refusing_the_code_trusts_nobody() {
    let (a, b) = (side("a").await, side("b").await);
    a.add();
    b.add();
    a.dial(&b).await;
    wait(|| a.code().is_some() && b.code().is_some()).await;
    a.confirm();
    b.inner.pairing.lock().unwrap().take();
    wait(|| a.code().is_none()).await;
    assert!(a.inner.store.trusted().is_empty() && b.inner.store.trusted().is_empty());
}

#[tokio::test]
async fn another_device_at_the_address_is_not_taken_for_the_expected_one() {
    let (a, b) = paired().await;
    let c = side("c").await;
    a.add();
    let port = c.port();
    a.inner.links.lock().unwrap().clear();
    a.inner.dial(&b.id, "127.0.0.1", port).await.unwrap();
    wait(|| a.inner.notice.lock().unwrap().is_some()).await;
    assert!(a.code().is_none() && !a.linked(&c));
}

#[tokio::test]
async fn a_page_longer_than_a_message_arrives_whole_if_allowed() {
    let (a, b) = paired().await;
    b.inner.store.allow(&a.id, Right::Media, true).unwrap();
    let look = Action::Mirror {
        tab: 1,
        question: serde_json::json!({ "viewer": "x" }),
    };
    assert!(a.inner.ask(&b.id, look.clone()).await.is_err());
    assert!(b.fake.1.lock().unwrap().is_empty());

    b.inner.store.allow(&a.id, Right::Tabs, true).unwrap();
    for _ in 0..2 {
        let page = a.inner.ask(&b.id, look.clone()).await.unwrap();
        assert_eq!(page["page"].as_str().unwrap().chars().count(), 500_000);
    }
    // The device can say who looks.
    assert_eq!(*b.fake.1.lock().unwrap(), ["Комп"; 3]);
    // The link is as good as before.
    a.inner.ask(&b.id, Action::State).await.unwrap();
}
