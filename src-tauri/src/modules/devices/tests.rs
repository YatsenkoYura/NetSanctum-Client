use std::sync::{Arc, Mutex};
use std::time::Duration;

use super::control::{Control, Info, Media, MediaCommand, Sense, Senses, Voice};
use super::link::Action;
use super::store::{Right, Store};
use super::*;

#[derive(Default)]
struct Fake(
    Mutex<Vec<MediaCommand>>,
    Mutex<Vec<String>>,
    Mutex<Vec<String>>,
);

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

    fn senses(&self) -> AppResult<Option<Senses>> {
        Ok(Some(Senses {
            microphone: true,
            camera: true,
            speaker: true,
        }))
    }

    fn voice(&self, voice: Voice, viewer: &str) -> AppResult<()> {
        self.2.lock().unwrap().push(format!("{viewer}: {voice:?}"));
        Ok(())
    }

    fn sense(&self, _: Sense, viewer: &str) -> AppResult<Value> {
        self.2.lock().unwrap().push(viewer.into());
        Ok(serde_json::json!({ "next": 1 }))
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

    /// Connections that have not ended.
    fn open(&self) -> usize {
        let connections = self.inner.connections.lock().unwrap();
        connections.iter().filter(|one| !one.is_finished()).count()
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

#[tokio::test]
async fn the_microphone_and_the_camera_are_allowed_apart() {
    let (a, b) = paired().await;
    let listen = Action::Sense {
        question: Sense::Listen {
            after: None,
            stop: false,
        },
    };
    let look = Action::Sense {
        question: Sense::Look {
            after: 0,
            front: false,
            stop: false,
        },
    };
    // Everything else allowed gives neither.
    for right in [Right::Info, Right::Media, Right::Tabs] {
        b.inner.store.allow(&a.id, right, true).unwrap();
    }
    assert!(a.inner.ask(&b.id, listen.clone()).await.is_err());
    assert!(a.inner.ask(&b.id, look.clone()).await.is_err());
    let state = a.inner.ask(&b.id, Action::State).await.unwrap();
    assert!(state["senses"].is_null());
    assert!(!b.inner.store.gives(Right::Microphone));

    b.inner.store.allow(&a.id, Right::Microphone, true).unwrap();
    assert!(b.inner.store.gives(Right::Microphone) && !b.inner.store.gives(Right::Camera));
    a.inner.ask(&b.id, listen.clone()).await.unwrap();
    assert!(a.inner.ask(&b.id, look.clone()).await.is_err());
    let state = a.inner.ask(&b.id, Action::State).await.unwrap();
    assert_eq!(state["senses"]["microphone"], true);
    assert_eq!(state["senses"]["camera"], false);

    b.inner.store.allow(&a.id, Right::Camera, true).unwrap();
    a.inner.ask(&b.id, look.clone()).await.unwrap();
    // The device can say who it is.
    assert_eq!(*b.fake.2.lock().unwrap(), ["Комп"; 2]);

    b.inner
        .store
        .allow(&a.id, Right::Microphone, false)
        .unwrap();
    assert!(a.inner.ask(&b.id, listen).await.is_err());
}

#[tokio::test]
async fn a_voice_is_heard_only_where_it_was_allowed() {
    let (a, b) = paired().await;
    // Half a second, the longest piece the interface sends.
    let say = Action::Voice {
        voice: Voice::Say {
            sound: "A".repeat(21_336),
        },
    };
    b.inner.store.allow(&a.id, Right::Microphone, true).unwrap();
    assert!(a.inner.ask(&b.id, say.clone()).await.is_err());
    assert!(b.fake.2.lock().unwrap().is_empty());

    b.inner.store.allow(&a.id, Right::Speaker, true).unwrap();
    a.inner.ask(&b.id, say).await.unwrap();
    let ring = Action::Voice { voice: Voice::Ring };
    a.inner.ask(&b.id, ring).await.unwrap();
    let heard = b.fake.2.lock().unwrap();
    assert!(heard[0].starts_with("Комп: Say") && heard[1] == "Комп: Ring");
}

#[tokio::test]
async fn a_device_that_was_restarted_is_found_without_an_announcement() {
    let (a, b) = paired().await;
    let port = b.port();
    b.inner.stop();
    wait(|| !a.linked(&b) && !b.linked(&a)).await;
    b.inner.start_on(Ipv4Addr::LOCALHOST, false).await.unwrap();
    assert_eq!(b.port(), port);
    // Nobody dials by hand here.
    let started = Instant::now();
    while !(a.linked(&b) && b.linked(&a)) {
        assert!(started.elapsed() < RETRY + CONNECT, "not found again");
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    a.inner.ask(&b.id, Action::State).await.unwrap();
    assert!(a.inner.status().devices[0].trouble.is_none());
}

#[tokio::test]
async fn two_that_dial_at_once_keep_the_same_link() {
    let (a, b) = paired().await;
    for _ in 0..5 {
        tokio::join!(a.dial(&b), b.dial(&a));
        // Until every attempt has ended but the one that stays, if any does.
        wait(|| a.open() <= 1 && b.open() <= 1).await;
        assert!(a.linked(&b) && b.linked(&a));
        a.inner.ask(&b.id, Action::State).await.unwrap();
        b.inner.ask(&a.id, Action::State).await.unwrap();
    }
}

#[tokio::test]
async fn it_is_said_why_there_is_no_link() {
    let (a, b) = paired().await;
    b.inner.forget(&a.id).unwrap();
    wait(|| !a.linked(&b)).await;
    a.dial(&b).await;
    wait(|| a.inner.status().devices[0].trouble.is_some()).await;
    let trouble = a.inner.status().devices[0].trouble.clone().unwrap();
    assert!(trouble.contains("добавьте его заново"), "{trouble}");
}
