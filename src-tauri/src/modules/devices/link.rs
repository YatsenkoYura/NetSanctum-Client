//! One link between two devices: who the other is, trust on the first meeting,
//! then questions and answers until either side ends it.
//!
//! Each device has a lasting key, and the handshake proves it. Two that trust
//! each other go straight to work. Otherwise both must be adding a device right
//! now, and both people confirm the code the two screens show; the code covers
//! the keys, so from then on the keys are enough. A stranger is hung up on
//! before it is told anything.

use std::collections::HashMap;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use snow::TransportState;
use tokio::net::TcpStream;
use tokio::sync::{Semaphore, mpsc, oneshot};
use tokio::time::Instant;

use super::Inner;
use super::control::{MediaCommand, Sense, Senses, TabCommand, Voice, mirror};
use super::store::{Right, id_of};
use crate::error::{AppError, AppResult};
use crate::modules::lan::channel::{self, Frame};
use crate::modules::lan::discovery::clean_name;

const PROLOGUE: &[u8] = b"netsanctum-devices-v1";
const HANDSHAKE: Duration = Duration::from_secs(10);
/// For two people to compare the code.
const PAIRING: Duration = Duration::from_secs(120);
/// Also what wakes a sleeping phone's Wi-Fi, so it answers.
const PING_EVERY: Duration = Duration::from_secs(15);
const SILENCE: Duration = Duration::from_secs(50);
const ANSWER: Duration = Duration::from_secs(8);
/// A page with its pictures over a slow Wi-Fi.
const PAGE: Duration = Duration::from_secs(25);
/// Of one answer, put together from its parts.
const MAX_ANSWER: usize = 16 * 1024 * 1024;
/// In front of a part: the question's number, and 1 on the last one.
const PART_HEAD: usize = 9;
/// Questions of one device answered at a time.
const AT_ONCE: usize = 4;

#[derive(Debug, Deserialize, Serialize)]
#[serde(tag = "t", rename_all = "snake_case")]
enum Wire {
    /// `known`: this side trusts the other already.
    Hello {
        name: String,
        known: bool,
    },
    /// This side's person confirmed the code.
    Confirmed,
    Ping,
    Pong,
    Ask {
        n: u64,
        /// Read apart, so one this version does not know gets an answer.
        action: Value,
    },
    Answer {
        n: u64,
        #[serde(default)]
        result: Value,
        #[serde(default)]
        error: Option<String>,
    },
}

#[derive(Clone, Debug, Deserialize, Serialize)]
#[serde(tag = "do", rename_all = "snake_case")]
pub enum Action {
    /// What the asking device is allowed, and what it may see by that.
    State,
    Media {
        command: MediaCommand,
    },
    Tab {
        tab: u32,
        command: TabCommand,
    },
    /// What is in the page of a tab, and what to press there, see `mirror.js`.
    Mirror {
        tab: u32,
        question: Value,
    },
    /// What is heard or seen around the device.
    Sense {
        question: Sense,
    },
    /// Ring or speak there.
    Voice {
        voice: Voice,
    },
}

/// What goes out: a message, or a part of an answer too long for one.
enum Out {
    Message(Vec<u8>),
    Part(Vec<u8>),
}

type Waiting = Arc<Mutex<HashMap<u64, oneshot::Sender<Result<Value, String>>>>>;

/// A working link, for whoever wants to ask.
#[derive(Clone)]
pub struct Link {
    pub serial: u64,
    /// Dialled by the device with the smaller id, see `Inner::list_link`.
    pub preferred: bool,
    pub since: Instant,
    outgoing: mpsc::Sender<Out>,
    waiting: Waiting,
    next: Arc<AtomicU64>,
    /// Dropping the last copy of the link's list entry does not end it; this does.
    end: Arc<tokio::sync::Notify>,
}

impl Link {
    pub fn close(&self) {
        self.end.notify_one();
    }

    pub async fn ask(&self, action: Action) -> AppResult<Value> {
        let n = self.next.fetch_add(1, Ordering::Relaxed);
        let limit = match action {
            Action::Mirror { .. } => PAGE,
            _ => ANSWER,
        };
        let action = serde_json::to_value(action).map_err(failed)?;
        let (sender, receiver) = oneshot::channel();
        self.waiting.lock().expect("waiting lock").insert(n, sender);
        let answered = async {
            send(&self.outgoing, &Wire::Ask { n, action })?;
            match tokio::time::timeout(limit, receiver).await {
                Ok(Ok(Ok(value))) => Ok(value),
                Ok(Ok(Err(error))) => Err(failed(error)),
                Ok(Err(_)) => Err(failed("Устройство закрыло связь")),
                Err(_) => Err(failed("Устройство не ответило вовремя")),
            }
        }
        .await;
        self.waiting.lock().expect("waiting lock").remove(&n);
        answered
    }
}

fn failed(reason: impl std::fmt::Display) -> AppError {
    AppError::Internal(reason.to_string())
}

fn send(outgoing: &mpsc::Sender<Out>, wire: &Wire) -> AppResult<()> {
    let bytes = serde_json::to_vec(wire).map_err(failed)?;
    if bytes.len() > channel::MAX_CHUNK {
        return Err(failed("Слишком большое сообщение"));
    }
    outgoing
        .try_send(Out::Message(bytes))
        .map_err(|_| failed("Устройство не успевает отвечать"))
}

/// An answer of any length: in one message, or in parts that wait their turn.
async fn send_answer(outgoing: &mpsc::Sender<Out>, n: u64, result: AppResult<Value>) {
    let long = result
        .as_ref()
        .ok()
        .and_then(|value| serde_json::to_vec(value).ok())
        .filter(|bytes| bytes.len() > channel::MAX_CHUNK / 2);
    let Some(bytes) = long else {
        let _ = send(outgoing, &answer_of(n, result));
        return;
    };
    if bytes.len() > MAX_ANSWER {
        let _ = send(
            outgoing,
            &answer_of(n, Err(failed("Слишком большое сообщение"))),
        );
        return;
    }
    let mut parts = bytes.chunks(channel::MAX_CHUNK - PART_HEAD).peekable();
    while let Some(part) = parts.next() {
        let mut framed = Vec::with_capacity(PART_HEAD + part.len());
        framed.extend_from_slice(&n.to_be_bytes());
        framed.push(u8::from(parts.peek().is_none()));
        framed.extend_from_slice(part);
        if outgoing.send(Out::Part(framed)).await.is_err() {
            return;
        }
    }
}

/// Puts the parts of long answers together, of awaited questions only.
#[derive(Default)]
struct Parts(HashMap<u64, Vec<u8>>);

impl Parts {
    fn take(&mut self, part: &[u8], waiting: &Waiting) -> AppResult<()> {
        let Some((head, body)) = part.split_first_chunk::<PART_HEAD>() else {
            return Err(failed("неожиданное сообщение"));
        };
        let (number, last) = head.split_at(8);
        let n = u64::from_be_bytes(number.try_into().map_err(failed)?);
        let mut waiting = waiting.lock().expect("waiting lock");
        self.0.retain(|n, _| waiting.contains_key(n));
        if !waiting.contains_key(&n) {
            return Ok(());
        }
        let whole = self.0.entry(n).or_default();
        if whole.len() + body.len() > MAX_ANSWER {
            return Err(failed("Слишком большое сообщение"));
        }
        whole.extend_from_slice(body);
        if last == [1] {
            let whole = self.0.remove(&n).unwrap_or_default();
            if let Some(asked) = waiting.remove(&n) {
                let _ = asked.send(serde_json::from_slice(&whole).map_err(|e| e.to_string()));
            }
        }
        Ok(())
    }
}

async fn write(
    stream: &mut TcpStream,
    transport: &mut TransportState,
    plain: &[u8],
) -> AppResult<()> {
    let sealed = channel::seal_control(transport, plain)?;
    channel::write_raw(stream, &sealed).await
}

async fn read(stream: &mut TcpStream, transport: &mut TransportState) -> AppResult<Vec<u8>> {
    let sealed = channel::read_raw(stream).await?;
    match channel::open(transport, &sealed)? {
        Frame::Control(plain) => Ok(plain),
        Frame::Data(_) => Err(failed("неожиданное сообщение")),
    }
}

/// Each side's random half of the code is fixed before the other's is known.
async fn agree_code(
    stream: &mut TcpStream,
    transport: &mut TransportState,
    transcript: &[u8],
    initiator: bool,
) -> AppResult<String> {
    let mut nonce = [0_u8; 32];
    getrandom::fill(&mut nonce).map_err(|_| failed("Нет источника случайных чисел"))?;
    if initiator {
        write(stream, transport, &channel::commitment(&nonce)).await?;
        let theirs = read(stream, transport).await?;
        write(stream, transport, &nonce).await?;
        Ok(channel::pairing_code(transcript, &nonce, &theirs))
    } else {
        let commitment = read(stream, transport).await?;
        write(stream, transport, &nonce).await?;
        let theirs = read(stream, transport).await?;
        if channel::commitment(&theirs)[..] != commitment[..] {
            return Err(failed("Код не сходится: связь могли перехватить"));
        }
        Ok(channel::pairing_code(transcript, &theirs, &nonce))
    }
}

struct Met {
    transport: TransportState,
    id: String,
    name: String,
    /// To compare, when the two do not trust each other yet.
    code: Option<String>,
}

async fn meet(
    inner: &Inner,
    stream: &mut TcpStream,
    initiator: bool,
    expected: Option<&str>,
) -> AppResult<Met> {
    let (private, own) = inner.store.identity()?;
    let (mut transport, transcript, key) =
        channel::handshake_as(stream, initiator, &private, PROLOGUE).await?;
    let id = id_of(&key);
    if id == own || expected.is_some_and(|expected| expected != id) {
        return Err(failed("По этому адресу другое устройство"));
    }
    let known = inner.store.find(&id).is_some();
    if !known && !inner.is_adding() {
        return Err(failed("Незнакомое устройство"));
    }
    let hello = Wire::Hello {
        name: inner.name(),
        known,
    };
    let hello = serde_json::to_vec(&hello).map_err(failed)?;
    write(stream, &mut transport, &hello).await?;
    let Ok(Wire::Hello {
        name,
        known: knows_us,
    }) = serde_json::from_slice(&read(stream, &mut transport).await.map_err(|error| {
        // A stranger is hung up on without a word, so this is how it looks.
        if known {
            failed("Устройство закрыло связь. Если там нет этого устройства в списке, добавьте его заново")
        } else {
            error
        }
    })?)
    else {
        return Err(failed("неожиданное сообщение"));
    };
    let code = if known && knows_us {
        None
    } else {
        // One of the two forgot the other: only a new comparison brings it back.
        if !inner.is_adding() {
            return Err(failed(
                "Устройство больше не доверяет этому: добавьте его заново",
            ));
        }
        Some(agree_code(stream, &mut transport, &transcript, initiator).await?)
    };
    Ok(Met {
        transport,
        id,
        name: clean_name(&name),
        code,
    })
}

/// From a fresh connection to its end. `expected` is the device dialled.
pub async fn run(
    inner: Arc<Inner>,
    mut stream: TcpStream,
    initiator: bool,
    expected: Option<String>,
) -> AppResult<()> {
    let _ = stream.set_nodelay(true);
    let address = stream.peer_addr().ok();
    let met = tokio::time::timeout(
        HANDSHAKE,
        meet(&inner, &mut stream, initiator, expected.as_deref()),
    )
    .await
    .map_err(|_| failed("Устройство не ответило вовремя"))??;
    let Met {
        mut transport,
        id,
        name,
        code,
    } = met;

    let (mut reading, mut writing) = stream.into_split();
    let (frames, mut incoming) = mpsc::channel::<Vec<u8>>(16);
    // Reading a frame must not be cut short by a message to send.
    let _reader = AbortOnDrop(tokio::spawn(async move {
        while let Ok(frame) = channel::read_raw(&mut reading).await {
            if frames.send(frame).await.is_err() {
                break;
            }
        }
    }));

    if let Some(code) = code {
        let (confirm, mut confirmed) = mpsc::channel(1);
        let pairing = inner.begin_pairing(&name, code, confirm)?;
        let (mut ours, mut theirs) = (false, false);
        let deadline = Instant::now() + PAIRING;
        while !(ours && theirs) {
            tokio::select! {
                () = tokio::time::sleep_until(deadline) => {
                    return Err(failed("Код не подтвердили вовремя"));
                }
                answer = confirmed.recv() => {
                    // The sender goes away when the person refuses.
                    if answer.is_none() {
                        return Ok(());
                    }
                    ours = true;
                    let plain = serde_json::to_vec(&Wire::Confirmed).map_err(failed)?;
                    let sealed = channel::seal_control(&mut transport, &plain)?;
                    channel::write_raw(&mut writing, &sealed).await?;
                }
                frame = incoming.recv() => {
                    let frame = frame.ok_or_else(|| failed("Второе устройство отказалось"))?;
                    if let Frame::Control(plain) = channel::open(&mut transport, &frame)?
                        && matches!(serde_json::from_slice(&plain), Ok(Wire::Confirmed))
                    {
                        theirs = true;
                    }
                }
            }
        }
        inner.store.trust(&id, &name)?;
        inner.end_adding();
        drop(pairing);
    } else if inner
        .store
        .find(&id)
        .is_some_and(|known| known.name != name)
    {
        inner.store.trust(&id, &name)?;
    }

    let (outgoing, mut to_send) = mpsc::channel::<Out>(64);
    let waiting = Waiting::default();
    let end = Arc::new(tokio::sync::Notify::new());
    let own = inner.store.identity()?.1;
    let Some(_listed) = inner.list_link(
        &id,
        Link {
            serial: inner.next_serial(),
            preferred: initiator == (own < id),
            since: Instant::now(),
            outgoing: outgoing.clone(),
            waiting: waiting.clone(),
            next: Arc::new(AtomicU64::new(1)),
            end: end.clone(),
        },
    ) else {
        return Ok(());
    };
    // Of an incoming one the port is not where it listens.
    if initiator && let Some(address) = address {
        let ip = address.ip().to_string();
        inner.store.set_place(&id, &ip, address.port())?;
    }
    let _unanswered = ForgetOnDrop(waiting.clone());
    let slots = Arc::new(Semaphore::new(AT_ONCE));
    let mut ping = tokio::time::interval(PING_EVERY);
    let mut heard = Instant::now();
    let mut parts = Parts::default();
    loop {
        tokio::select! {
            () = end.notified() => return Ok(()),
            _ = ping.tick() => {
                if heard.elapsed() > SILENCE {
                    return Err(failed("Устройство не отвечает"));
                }
                let _ = send(&outgoing, &Wire::Ping);
            }
            plain = to_send.recv() => {
                let Some(plain) = plain else { return Ok(()) };
                let sealed = match plain {
                    Out::Message(plain) => channel::seal_control(&mut transport, &plain)?,
                    Out::Part(plain) => channel::seal_data(&mut transport, &plain)?,
                };
                // A full socket of a device that is gone must not hold the loop.
                tokio::time::timeout(HANDSHAKE, channel::write_raw(&mut writing, &sealed))
                    .await
                    .map_err(|_| failed("Устройство не отвечает"))??;
            }
            frame = incoming.recv() => {
                let frame = frame.ok_or_else(|| failed("Устройство закрыло связь"))?;
                heard = Instant::now();
                let plain = match channel::open(&mut transport, &frame)? {
                    Frame::Control(plain) => plain,
                    Frame::Data(part) => {
                        parts.take(&part, &waiting)?;
                        continue;
                    }
                };
                match serde_json::from_slice::<Wire>(&plain) {
                    Ok(Wire::Ping) => { let _ = send(&outgoing, &Wire::Pong); }
                    Ok(Wire::Ask { n, action }) => {
                        let Ok(slot) = slots.clone().try_acquire_owned() else {
                            let _ = send(&outgoing, &answer_of(n, Err(failed("Слишком много запросов сразу"))));
                            continue;
                        };
                        let (inner, id, outgoing) = (inner.clone(), id.clone(), outgoing.clone());
                        tokio::spawn(async move {
                            let result = answer(&inner, &id, action).await;
                            send_answer(&outgoing, n, result).await;
                            drop(slot);
                        });
                    }
                    Ok(Wire::Answer { n, result, error }) => {
                        let asked = waiting.lock().expect("waiting lock").remove(&n);
                        if let Some(asked) = asked {
                            let _ = asked.send(error.map_or(Ok(result), Err));
                        }
                    }
                    // Something newer than this version.
                    _ => {}
                }
            }
        }
    }
}

struct AbortOnDrop(tokio::task::JoinHandle<()>);

impl Drop for AbortOnDrop {
    fn drop(&mut self) {
        self.0.abort();
    }
}

/// Whoever still waits for an answer learns at once that there will be none.
struct ForgetOnDrop(Waiting);

impl Drop for ForgetOnDrop {
    fn drop(&mut self) {
        self.0.lock().expect("waiting lock").clear();
    }
}

fn answer_of(n: u64, result: AppResult<Value>) -> Wire {
    match result {
        Ok(result) => Wire::Answer {
            n,
            result,
            error: None,
        },
        Err(error) => Wire::Answer {
            n,
            result: Value::Null,
            error: Some(error.to_string()),
        },
    }
}

/// The one place that decides what a trusted device gets. The rights are read
/// at every question, so taking one away works at once.
async fn answer(inner: &Arc<Inner>, id: &str, action: Value) -> AppResult<Value> {
    let Ok(action) = serde_json::from_value::<Action>(action) else {
        return Err(failed(
            "Это устройство так ещё не умеет: обновите на нём клиент",
        ));
    };
    let super::store::Trusted { allows, name, .. } = inner
        .store
        .find(id)
        .ok_or_else(|| failed("Незнакомое устройство"))?;
    let control = inner.control.clone();
    let work = move || -> AppResult<Value> {
        match action {
            Action::State => {
                let info = allows
                    .contains(&Right::Info)
                    .then(|| control.info())
                    .transpose()?;
                let media = if allows.contains(&Right::Media) {
                    control.media()?
                } else {
                    None
                };
                let tabs = if allows.contains(&Right::Tabs) {
                    control.tabs()?
                } else {
                    None
                };
                let (hears, sees, speaks) = (
                    allows.contains(&Right::Microphone),
                    allows.contains(&Right::Camera),
                    allows.contains(&Right::Speaker),
                );
                let senses = if hears || sees || speaks {
                    control.senses()?.map(|ready| Senses {
                        microphone: hears && ready.microphone,
                        camera: sees && ready.camera,
                        speaker: speaks && ready.speaker,
                    })
                } else {
                    None
                };
                Ok(json!({
                    "platform": std::env::consts::OS,
                    "version": env!("CARGO_PKG_VERSION"),
                    "allows": allows,
                    "info": info,
                    "media": media,
                    "tabs": tabs,
                    "senses": senses,
                }))
            }
            Action::Media { command } => {
                if !allows.contains(&Right::Media) {
                    return Err(failed("На том устройстве это не разрешено"));
                }
                control.command(command)?;
                Ok(Value::Null)
            }
            Action::Tab { .. } | Action::Mirror { .. } if !allows.contains(&Right::Tabs) => {
                Err(failed("На том устройстве это не разрешено"))
            }
            Action::Tab { tab, command } => {
                control.tab_command(tab, command)?;
                Ok(Value::Null)
            }
            Action::Mirror { tab, question } => mirror(&*control, tab, &question, &name),
            Action::Sense { question } => {
                let right = match question {
                    Sense::Listen { .. } => Right::Microphone,
                    Sense::Look { .. } => Right::Camera,
                };
                if !allows.contains(&right) {
                    return Err(failed("На том устройстве это не разрешено"));
                }
                control.sense(question, &name)
            }
            Action::Voice { voice } => {
                if !allows.contains(&Right::Speaker) {
                    return Err(failed("На том устройстве это не разрешено"));
                }
                control.voice(voice, &name)?;
                Ok(Value::Null)
            }
        }
    };
    tokio::task::spawn_blocking(work).await.map_err(failed)?
}
