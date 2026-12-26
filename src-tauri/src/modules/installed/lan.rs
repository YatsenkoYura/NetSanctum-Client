//! `lan`: copies of one module on devices of one network find each other and
//! exchange messages, over the same encrypted link as the client's own exchange
//! (`modules::lan::channel`).
//!
//! Nothing listens until the page asks, and everything stops when it is closed,
//! when it asks, or when the person takes the permission away. A device sees
//! only copies of the same module, by a name and an id, never their addresses.
//! A link carries messages only after both pages confirmed the code the two
//! screens show, which a device in the middle cannot make the same.

use std::collections::{BTreeMap, VecDeque};
use std::net::Ipv4Addr;
use std::sync::atomic::{AtomicU32, AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use tokio::net::{TcpListener, TcpStream};
use tokio::sync::mpsc;
use tokio::task::JoinHandle;

use crate::error::{AppError, AppResult};
use crate::modules::lan::channel::{self, Frame};
use crate::modules::lan::discovery;

/// Of one message, as JSON.
pub const MAX_MESSAGE: usize = 60 * 1024;
const MAX_LINKS: usize = 8;
/// Ended links stay listed, with their error, until there are this many.
const MAX_LISTED: usize = 16;
const MAX_INBOX: usize = 200;
const HANDSHAKE: Duration = Duration::from_secs(10);
const CONNECT: Duration = Duration::from_secs(5);
/// How soon a permission taken away stops what runs.
const WATCH: Duration = Duration::from_secs(2);

/// Whether the person still allows it, asked again and again.
pub type Allowed = Box<dyn Fn() -> bool + Send + Sync>;

#[derive(Debug, Deserialize)]
#[serde(tag = "do", rename_all = "snake_case")]
pub enum Command {
    Start,
    Stop,
    Connect { peer: String },
    Confirm { link: u32 },
    Close { link: u32 },
    Send { link: u32, data: Value },
}

/// What goes over a link, inside the encryption.
#[derive(Debug, Deserialize, Serialize)]
#[serde(tag = "t", rename_all = "snake_case")]
enum Wire {
    Hello {
        name: String,
    },
    /// This side's person confirmed the code.
    Ok,
    Message {
        data: Value,
    },
}

#[derive(Clone, Debug, Serialize)]
struct LinkView {
    id: u32,
    /// Of the other device; empty until the handshake is done.
    name: String,
    /// To compare with the other screen; none until the handshake is done.
    code: Option<String>,
    /// This side confirmed the code.
    confirmed: bool,
    /// Both sides did: messages go both ways.
    trusted: bool,
    open: bool,
    error: Option<String>,
}

struct Link {
    view: LinkView,
    theirs: bool,
    outgoing: mpsc::Sender<Vec<u8>>,
    task: JoinHandle<()>,
}

impl Drop for Link {
    fn drop(&mut self) {
        self.task.abort();
    }
}

#[derive(Clone, Debug, Serialize)]
struct Message {
    n: u64,
    link: u32,
    data: Value,
}

struct Running {
    peers: Arc<discovery::Peers>,
    tasks: Vec<JoinHandle<()>>,
}

impl Drop for Running {
    fn drop(&mut self) {
        for task in &self.tasks {
            task.abort();
        }
    }
}

struct Inner {
    module: String,
    /// Of the multicast lock on Android: the page and its hidden copy apart.
    #[cfg_attr(not(target_os = "android"), allow(dead_code))]
    holder: String,
    name: String,
    allowed: Allowed,
    running: Mutex<Option<Running>>,
    links: Mutex<BTreeMap<u32, Link>>,
    next_link: AtomicU32,
    inbox: Mutex<VecDeque<Message>>,
    last_message: AtomicU64,
    app: Option<tauri::AppHandle>,
}

/// One per opening of a module, in its `ModuleApi`.
pub struct Lan(Arc<Inner>);

impl Drop for Lan {
    fn drop(&mut self) {
        self.0.stop();
    }
}

fn failed(reason: impl std::fmt::Display) -> AppError {
    AppError::Internal(reason.to_string())
}

impl Lan {
    pub fn new(
        module: &str,
        holder: &str,
        allowed: Allowed,
        app: Option<tauri::AppHandle>,
    ) -> Self {
        Self(Arc::new(Inner {
            module: module.to_owned(),
            holder: format!("module:{holder}"),
            name: crate::modules::lan::device_name(),
            allowed,
            running: Mutex::new(None),
            links: Mutex::new(BTreeMap::new()),
            next_link: AtomicU32::new(1),
            inbox: Mutex::new(VecDeque::new()),
            last_message: AtomicU64::new(0),
            app,
        }))
    }

    pub fn status(&self) -> Value {
        self.0.status()
    }

    /// What arrived after `after`, the `n` of a message seen already.
    pub fn messages(&self, after: u64) -> Value {
        let inbox = self.0.inbox.lock().expect("lan inbox lock");
        let messages: Vec<&Message> = inbox.iter().filter(|message| message.n > after).collect();
        json!({ "messages": messages, "last": self.0.last_message.load(Ordering::SeqCst) })
    }

    pub async fn run(&self, command: Command) -> AppResult<Value> {
        let inner = &self.0;
        match command {
            Command::Start => inner.start().await?,
            Command::Stop => inner.stop(),
            Command::Connect { peer } => inner.connect(&peer).await?,
            Command::Confirm { link } => inner.confirm(link)?,
            Command::Close { link } => {
                inner.links.lock().expect("lan links lock").remove(&link);
            }
            Command::Send { link, data } => inner.send(link, data)?,
        }
        Ok(inner.status())
    }
}

impl Inner {
    fn status(&self) -> Value {
        let peers = self
            .running
            .lock()
            .expect("lan lock")
            .as_ref()
            .map(|running| {
                running
                    .peers
                    .list()
                    .into_iter()
                    .map(|peer| json!({ "id": peer.id, "name": peer.name }))
                    .collect::<Vec<_>>()
            });
        let links: Vec<LinkView> = self
            .links
            .lock()
            .expect("lan links lock")
            .values()
            .map(|link| link.view.clone())
            .collect();
        json!({
            "on": peers.is_some(),
            "name": self.name,
            "peers": peers.unwrap_or_default(),
            "links": links,
            "last": self.last_message.load(Ordering::SeqCst),
        })
    }

    async fn start(self: &Arc<Self>) -> AppResult<()> {
        if self.running.lock().expect("lan lock").is_some() {
            return Ok(());
        }
        let listener = TcpListener::bind((Ipv4Addr::UNSPECIFIED, 0))
            .await
            .map_err(|error| failed(format!("Не удалось открыть порт: {error}")))?;
        let port = listener.local_addr().map_err(failed)?.port();
        let mut id = [0_u8; 12];
        getrandom::fill(&mut id).map_err(|_| failed("Нет источника случайных чисел"))?;
        let id: String = id.iter().map(|byte| format!("{byte:02x}")).collect();
        let peers = Arc::new(discovery::Peers::default());
        let app = format!("netsanctum-module:{}", self.module);
        let mut tasks = vec![discovery::start_for(
            app,
            id,
            self.name.clone(),
            port,
            peers.clone(),
        )?];
        let weak = Arc::downgrade(self);
        tasks.push(tokio::spawn(async move {
            loop {
                let Ok((stream, from)) = listener.accept().await else {
                    // Out of descriptors, say: not again at once.
                    tokio::time::sleep(Duration::from_millis(200)).await;
                    continue;
                };
                let Some(inner) = weak.upgrade() else { break };
                if discovery::is_local(from.ip()) && (inner.allowed)() && inner.has_room() {
                    inner.add(stream, false);
                }
            }
        }));
        let weak = Arc::downgrade(self);
        tasks.push(tokio::spawn(async move {
            loop {
                tokio::time::sleep(WATCH).await;
                let Some(inner) = weak.upgrade() else { break };
                if !(inner.allowed)() {
                    // Ends this task too, with the others.
                    inner.stop();
                    break;
                }
            }
        }));
        let started = Running { peers, tasks };
        let mut running = self.running.lock().expect("lan lock");
        if running.is_none() {
            *running = Some(started);
            drop(running);
            self.hear(true);
        }
        // Otherwise another start came first: dropping this one ends its tasks.
        Ok(())
    }

    fn stop(&self) {
        let running = self.running.lock().expect("lan lock").take();
        let links = std::mem::take(&mut *self.links.lock().expect("lan links lock"));
        self.inbox.lock().expect("lan inbox lock").clear();
        if running.is_some() {
            self.hear(false);
        }
        drop(links);
        drop(running);
    }

    /// Android drops broadcasts without the multicast lock.
    fn hear(&self, on: bool) {
        #[cfg(target_os = "android")]
        if let Some(app) = &self.app {
            crate::mobile_node::set_multicast_lock(app, &self.holder, on);
        }
        #[cfg(not(target_os = "android"))]
        let _ = (on, &self.app);
    }

    fn has_room(&self) -> bool {
        let links = self.links.lock().expect("lan links lock");
        links.values().filter(|link| link.view.open).count() < MAX_LINKS
    }

    async fn connect(self: &Arc<Self>, peer: &str) -> AppResult<()> {
        let found = {
            let running = self.running.lock().expect("lan lock");
            let running = running.as_ref().ok_or_else(|| failed("Сначала start"))?;
            running.peers.list().into_iter().find(|one| one.id == peer)
        };
        let peer = found.ok_or_else(|| failed("Устройство больше не видно"))?;
        let ip = peer.address.parse().map_err(failed)?;
        if !discovery::is_local(ip) {
            return Err(failed("Устройство не в локальной сети"));
        }
        if !self.has_room() {
            return Err(failed("Слишком много связей"));
        }
        let stream = tokio::time::timeout(CONNECT, TcpStream::connect((ip, peer.port)))
            .await
            .map_err(|_| failed("Устройство не отвечает"))?
            .map_err(failed)?;
        self.add(stream, true);
        Ok(())
    }

    fn add(self: &Arc<Self>, stream: TcpStream, initiator: bool) {
        let mut links = self.links.lock().expect("lan links lock");
        while links.len() >= MAX_LISTED {
            let Some(ended) = links
                .iter()
                .find(|(_, link)| !link.view.open)
                .map(|(id, _)| *id)
            else {
                break;
            };
            links.remove(&ended);
        }
        let id = self.next_link.fetch_add(1, Ordering::SeqCst);
        let (outgoing, receiver) = mpsc::channel(64);
        // It waits for the lock to update its line, so it finds it inserted.
        let task = tokio::spawn(link(self.clone(), id, stream, initiator, receiver));
        let view = LinkView {
            id,
            name: String::new(),
            code: None,
            confirmed: false,
            trusted: false,
            open: true,
            error: None,
        };
        links.insert(
            id,
            Link {
                view,
                theirs: false,
                outgoing,
                task,
            },
        );
    }

    fn confirm(&self, id: u32) -> AppResult<()> {
        let mut links = self.links.lock().expect("lan links lock");
        let link = links
            .get_mut(&id)
            .ok_or_else(|| failed("Нет такой связи"))?;
        if link.view.code.is_none() || !link.view.open {
            return Err(failed("Код ещё не готов"));
        }
        link.view.confirmed = true;
        link.view.trusted = link.theirs;
        let ok = serde_json::to_vec(&Wire::Ok).map_err(failed)?;
        link.outgoing
            .try_send(ok)
            .map_err(|_| failed("Связь занята"))
    }

    fn send(&self, id: u32, data: Value) -> AppResult<()> {
        let wire = serde_json::to_vec(&Wire::Message { data }).map_err(failed)?;
        if wire.len() > MAX_MESSAGE.min(channel::MAX_CHUNK) {
            return Err(failed("Сообщение больше 60 КиБ"));
        }
        let links = self.links.lock().expect("lan links lock");
        let link = links.get(&id).ok_or_else(|| failed("Нет такой связи"))?;
        if !link.view.trusted || !link.view.open {
            return Err(failed("Код ещё не подтвердили оба"));
        }
        link.outgoing
            .try_send(wire)
            .map_err(|_| failed("Связь не успевает: подождите"))
    }

    fn update(&self, id: u32, change: impl FnOnce(&mut Link)) {
        if let Some(link) = self.links.lock().expect("lan links lock").get_mut(&id) {
            change(link);
        }
    }

    /// A message of the other side, already decrypted.
    fn heard(&self, id: u32, bytes: &[u8]) {
        let Ok(wire) = serde_json::from_slice::<Wire>(bytes) else {
            return;
        };
        match wire {
            Wire::Ok => self.update(id, |link| {
                link.theirs = true;
                link.view.trusted = link.view.confirmed;
            }),
            Wire::Message { data } => {
                let trusted = {
                    let links = self.links.lock().expect("lan links lock");
                    links.get(&id).is_some_and(|link| link.view.trusted)
                };
                if !trusted || !(self.allowed)() {
                    return;
                }
                let n = self.last_message.fetch_add(1, Ordering::SeqCst) + 1;
                let mut inbox = self.inbox.lock().expect("lan inbox lock");
                if inbox.len() >= MAX_INBOX {
                    inbox.pop_front();
                }
                inbox.push_back(Message { n, link: id, data });
            }
            // Only once, at the start.
            Wire::Hello { .. } => {}
        }
    }
}

async fn write(
    stream: &mut TcpStream,
    transport: &mut snow::TransportState,
    plain: &[u8],
) -> AppResult<()> {
    let sealed = channel::seal_control(transport, plain)?;
    channel::write_raw(stream, &sealed).await
}

async fn read(stream: &mut TcpStream, transport: &mut snow::TransportState) -> AppResult<Vec<u8>> {
    let sealed = channel::read_raw(stream).await?;
    match channel::open(transport, &sealed)? {
        Frame::Control(plain) => Ok(plain),
        Frame::Data(_) => Err(failed("неожиданное сообщение")),
    }
}

/// The handshake, then the code: each side's random half is fixed before the
/// other's is known. Returns the keys, the code and the other device's name.
async fn pair(
    stream: &mut TcpStream,
    initiator: bool,
    name: &str,
) -> AppResult<(snow::TransportState, String, String)> {
    let (mut transport, transcript) = channel::handshake(stream, initiator).await?;
    let mut nonce = [0_u8; 32];
    getrandom::fill(&mut nonce).map_err(|_| failed("Нет источника случайных чисел"))?;
    let code = if initiator {
        write(stream, &mut transport, &channel::commitment(&nonce)).await?;
        let theirs = read(stream, &mut transport).await?;
        write(stream, &mut transport, &nonce).await?;
        channel::pairing_code(&transcript, &nonce, &theirs)
    } else {
        let commitment = read(stream, &mut transport).await?;
        write(stream, &mut transport, &nonce).await?;
        let theirs = read(stream, &mut transport).await?;
        if channel::commitment(&theirs)[..] != commitment[..] {
            return Err(failed("Код не сходится: связь могли перехватить"));
        }
        channel::pairing_code(&transcript, &theirs, &nonce)
    };
    let hello = serde_json::to_vec(&Wire::Hello { name: name.into() }).map_err(failed)?;
    write(stream, &mut transport, &hello).await?;
    let Wire::Hello { name } = serde_json::from_slice::<Wire>(&read(stream, &mut transport).await?)
        .map_err(|_| failed("неожиданное сообщение"))?
    else {
        return Err(failed("неожиданное сообщение"));
    };
    Ok((transport, code, discovery::clean_name(&name)))
}

async fn link(
    inner: Arc<Inner>,
    id: u32,
    stream: TcpStream,
    initiator: bool,
    outgoing: mpsc::Receiver<Vec<u8>>,
) {
    let outcome = carry(&inner, id, stream, initiator, outgoing).await;
    inner.update(id, |link| {
        link.view.open = false;
        link.view.trusted = false;
        link.view.error = outcome.err().map(|error| error.to_string());
    });
}

/// Pair, then carry messages both ways until either side ends it.
async fn carry(
    inner: &Arc<Inner>,
    id: u32,
    mut stream: TcpStream,
    initiator: bool,
    mut outgoing: mpsc::Receiver<Vec<u8>>,
) -> AppResult<()> {
    let (mut transport, code, name) =
        tokio::time::timeout(HANDSHAKE, pair(&mut stream, initiator, &inner.name))
            .await
            .map_err(|_| failed("Устройство не ответило вовремя"))??;
    inner.update(id, |link| {
        link.view.code = Some(code);
        link.view.name = name;
    });
    let (mut reading, mut writing) = stream.into_split();
    let (frames, mut incoming) = mpsc::channel::<Vec<u8>>(16);
    // Reading a frame is not cut short by a message to send.
    let reader = tokio::spawn(async move {
        while let Ok(frame) = channel::read_raw(&mut reading).await {
            if frames.send(frame).await.is_err() {
                break;
            }
        }
    });
    let ended = loop {
        tokio::select! {
            plain = outgoing.recv() => {
                let Some(plain) = plain else { break Ok(()) };
                let sent = match channel::seal_control(&mut transport, &plain) {
                    Ok(sealed) => channel::write_raw(&mut writing, &sealed).await,
                    Err(error) => Err(error),
                };
                if let Err(error) = sent {
                    break Err(error);
                }
            }
            frame = incoming.recv() => {
                let Some(frame) = frame else {
                    break Err(failed("Устройство закрыло связь"));
                };
                match channel::open(&mut transport, &frame) {
                    Ok(Frame::Control(plain)) => inner.heard(id, &plain),
                    Ok(Frame::Data(_)) => {}
                    Err(error) => break Err(error),
                }
            }
        }
    };
    reader.abort();
    ended
}

#[cfg(test)]
mod tests {
    use super::*;

    fn allowed() -> Allowed {
        Box::new(|| true)
    }

    async fn wait(until: impl Fn() -> bool) {
        for _ in 0..100 {
            if until() {
                return;
            }
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
        panic!("timed out");
    }

    fn view(lan: &Lan) -> Vec<LinkView> {
        let links = lan.0.links.lock().unwrap();
        links.values().map(|link| link.view.clone()).collect()
    }

    /// Two copies over loopback, past discovery.
    async fn linked() -> (Lan, Lan) {
        let a = Lan::new("proba", "a", allowed(), None);
        let b = Lan::new("proba", "b", allowed(), None);
        let listener = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).await.unwrap();
        let address = listener.local_addr().unwrap();
        let outgoing = TcpStream::connect(address).await.unwrap();
        let (incoming, _) = listener.accept().await.unwrap();
        a.0.add(outgoing, true);
        b.0.add(incoming, false);
        wait(|| {
            [&a, &b]
                .iter()
                .all(|lan| view(lan).first().is_some_and(|link| link.code.is_some()))
        })
        .await;
        (a, b)
    }

    #[tokio::test]
    async fn both_screens_show_one_code_and_nothing_passes_before_both_confirm() {
        let (a, b) = linked().await;
        let (one, other) = (view(&a)[0].clone(), view(&b)[0].clone());
        assert_eq!(one.code, other.code);
        assert!(a.0.send(one.id, json!("рано")).is_err());

        a.0.confirm(one.id).unwrap();
        wait(|| b.0.links.lock().unwrap()[&other.id].theirs).await;
        assert!(!view(&b)[0].trusted);
        assert!(a.0.send(one.id, json!("рано")).is_err());

        b.0.confirm(other.id).unwrap();
        wait(|| view(&a)[0].trusted).await;
        a.0.send(one.id, json!({ "hi": 1 })).unwrap();
        wait(|| b.0.last_message.load(Ordering::SeqCst) == 1).await;
        let got = b.messages(0);
        assert_eq!(got["messages"][0]["data"], json!({ "hi": 1 }));
        assert_eq!(got["messages"][0]["link"], other.id);
        assert!(b.messages(1)["messages"].as_array().unwrap().is_empty());
    }

    #[tokio::test]
    async fn closing_one_side_ends_the_link_on_the_other() {
        let (a, b) = linked().await;
        let id = view(&a)[0].id;
        a.run(Command::Close { link: id }).await.unwrap();
        wait(|| !view(&b)[0].open).await;
        assert!(view(&b)[0].error.is_some());
    }

    #[test]
    fn a_large_message_is_refused() {
        let lan = Lan::new("proba", "proba", allowed(), None);
        let big = json!("x".repeat(MAX_MESSAGE));
        assert!(lan.0.send(1, big).is_err());
    }
}
