//! One conversation with one device: agree on the code, then move packages
//! and files.

use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use snow::TransportState;
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::TcpStream;
use tokio::net::tcp::{OwnedReadHalf, OwnedWriteHalf};
use tokio::sync::mpsc;
use tokio::time::{Instant, timeout};

use super::channel::{self, Frame, MAX_CHUNK};
use super::discovery::clean_name;
use super::files::{self, Entry, Outgoing, Target};
use crate::error::{AppError, AppResult};
use crate::{downloads, nsp_store};

const SETUP_TIMEOUT: Duration = Duration::from_secs(20);
const WRITE_TIMEOUT: Duration = Duration::from_secs(30);
/// How long a session may sit without a single message or click.
const IDLE_TIMEOUT: Duration = Duration::from_secs(300);
const MAX_PACKAGE_BYTES: u64 = 64 * 1024 * 1024 * 1024;

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
enum Control {
    Hello {
        name: String,
        /// Takes plain files as well as packages. Older versions leave it out.
        #[serde(default)]
        files: bool,
    },
    Commit {
        hash: [u8; 32],
    },
    Nonce {
        value: [u8; 32],
    },
    Reveal {
        value: [u8; 32],
    },
    Confirmed,
    Offer {
        title: String,
        size: u64,
        sealed: bool,
    },
    Accept,
    Decline,
    Done {
        sha256: String,
    },
    Result {
        ok: bool,
        message: String,
    },
    /// Plain files; their contents follow one after another, in this order.
    OfferFiles {
        title: String,
        files: Vec<Entry>,
    },
    /// The SHA-256 of each file, in the order of the offer.
    FilesDone {
        sha256: Vec<String>,
    },
}

pub enum Command {
    /// The person saw the same code on both screens.
    Confirm,
    Send {
        container_id: String,
    },
    SendFiles {
        files: Vec<Outgoing>,
    },
    /// Answer to an incoming offer; files need somewhere to go.
    Answer {
        accept: bool,
        target: Option<Target>,
    },
    Close,
}

#[derive(Debug, Clone, Serialize)]
pub struct Offer {
    pub title: String,
    pub size: u64,
    pub sealed: bool,
    /// How many plain files; 0 for a package.
    pub files: usize,
    /// The first few of their paths.
    pub sample: Vec<String>,
}

#[derive(Debug, Clone, Serialize, Default)]
pub struct Transfer {
    pub title: String,
    pub incoming: bool,
    pub done: u64,
    pub total: u64,
    /// For files: the one moving now, its number from 1, and how many there are.
    pub file: Option<String>,
    pub index: usize,
    pub count: usize,
}

/// What the screen shows about the current session.
#[derive(Debug, Clone, Serialize, Default)]
pub struct View {
    pub peer_name: String,
    pub code: String,
    /// This side pressed "the codes match".
    pub confirmed: bool,
    /// Both sides did; packages may move.
    pub paired: bool,
    /// The other device takes plain files.
    pub peer_files: bool,
    pub incoming_offer: Option<Offer>,
    /// Our offer, waiting for their answer.
    pub waiting_title: Option<String>,
    pub transfer: Option<Transfer>,
    pub notice: Option<String>,
}

pub type SharedView = Arc<Mutex<Option<View>>>;

fn failure(message: &str) -> AppError {
    AppError::Internal(message.into())
}

fn random() -> AppResult<[u8; 32]> {
    let mut bytes = [0_u8; 32];
    getrandom::fill(&mut bytes).map_err(|_| failure("Нет источника случайных чисел"))?;
    Ok(bytes)
}

struct Link {
    writer: OwnedWriteHalf,
    transport: TransportState,
    /// Raw frames, read by their own task: reading is not safe to cancel.
    frames: mpsc::Receiver<Vec<u8>>,
    reader: tokio::task::JoinHandle<()>,
}

impl Drop for Link {
    fn drop(&mut self) {
        self.reader.abort();
    }
}

impl Link {
    async fn write(&mut self, sealed: Vec<u8>) -> AppResult<()> {
        timeout(WRITE_TIMEOUT, channel::write_raw(&mut self.writer, &sealed))
            .await
            .map_err(|_| failure("Устройство перестало принимать данные"))?
    }

    async fn send(&mut self, message: &Control) -> AppResult<()> {
        let body = serde_json::to_vec(message).map_err(|_| failure("Ошибка сообщения"))?;
        let sealed = channel::seal_control(&mut self.transport, &body)?;
        self.write(sealed).await
    }

    async fn send_data(&mut self, chunk: &[u8]) -> AppResult<()> {
        let sealed = channel::seal_data(&mut self.transport, chunk)?;
        self.write(sealed).await
    }

    fn open(&mut self, sealed: &[u8]) -> AppResult<Frame> {
        channel::open(&mut self.transport, sealed)
    }

    /// The next control message, for the fixed steps before pairing.
    async fn expect(&mut self) -> AppResult<Control> {
        let sealed = timeout(SETUP_TIMEOUT, self.frames.recv())
            .await
            .map_err(|_| failure("Устройство не отвечает"))?
            .ok_or_else(|| failure("Устройство закрыло соединение"))?;
        match self.open(&sealed)? {
            Frame::Control(body) => parse(&body),
            Frame::Data(_) => Err(failure("Неожиданные данные")),
        }
    }
}

fn parse(body: &[u8]) -> AppResult<Control> {
    serde_json::from_slice(body).map_err(|_| failure("Непонятное сообщение устройства"))
}

fn forward(
    mut reader: OwnedReadHalf,
    frames: mpsc::Sender<Vec<u8>>,
) -> tokio::task::JoinHandle<()> {
    tokio::spawn(async move {
        while let Ok(frame) = channel::read_raw(&mut reader).await {
            if frames.send(frame).await.is_err() {
                break;
            }
        }
    })
}

/// Handshake, names and the code.
async fn set_up(mut stream: TcpStream, initiator: bool, own_name: &str) -> AppResult<(Link, View)> {
    let (transport, transcript) =
        timeout(SETUP_TIMEOUT, channel::handshake(&mut stream, initiator))
            .await
            .map_err(|_| failure("Устройство не отвечает"))??;
    let (read, writer) = stream.into_split();
    let (sender, frames) = mpsc::channel(4);
    let mut link = Link {
        writer,
        transport,
        frames,
        reader: forward(read, sender),
    };
    link.send(&Control::Hello {
        name: own_name.into(),
        files: true,
    })
    .await?;
    let Control::Hello { name, files } = link.expect().await? else {
        return Err(failure("Устройство не представилось"));
    };
    let own = random()?;
    let code = if initiator {
        link.send(&Control::Commit {
            hash: channel::commitment(&own),
        })
        .await?;
        let Control::Nonce { value } = link.expect().await? else {
            return Err(failure("Нарушен порядок проверки"));
        };
        link.send(&Control::Reveal { value: own }).await?;
        channel::pairing_code(&transcript, &own, &value)
    } else {
        let Control::Commit { hash } = link.expect().await? else {
            return Err(failure("Нарушен порядок проверки"));
        };
        link.send(&Control::Nonce { value: own }).await?;
        let Control::Reveal { value } = link.expect().await? else {
            return Err(failure("Нарушен порядок проверки"));
        };
        if channel::commitment(&value) != hash {
            return Err(failure(
                "Устройство подменило своё число: соединение небезопасно",
            ));
        }
        channel::pairing_code(&transcript, &value, &own)
    };
    let view = View {
        peer_name: clean_name(&name),
        code,
        peer_files: files,
        ..View::default()
    };
    Ok((link, view))
}

struct Sending {
    file: tokio::fs::File,
    hash: Sha256,
    done: u64,
    total: u64,
}

struct Receiving {
    file: tokio::fs::File,
    // Removed with its content when the transfer is dropped, finished or not.
    staging: tempfile::TempPath,
    hash: Sha256,
    done: u64,
    total: u64,
}

struct SendingFiles {
    files: Vec<Outgoing>,
    index: usize,
    current: Option<tokio::fs::File>,
    hash: Sha256,
    /// Bytes of the current file so far.
    sent: u64,
    hashes: Vec<String>,
    done: u64,
}

struct ReceivingFiles {
    // Removed with whatever is left in it when the transfer ends.
    staging: tempfile::TempDir,
    entries: Vec<Entry>,
    index: usize,
    current: Option<(tokio::fs::File, Sha256, u64)>,
    hashes: Vec<String>,
    done: u64,
    total: u64,
    target: Target,
    title: String,
}

fn disk_full() -> AppError {
    failure("Нет места на диске")
}

impl ReceivingFiles {
    /// Open the file the stream is now in, creating every empty file on the way.
    async fn advance(&mut self) -> AppResult<()> {
        while self.current.is_none() && self.index < self.entries.len() {
            let entry = &self.entries[self.index];
            let path = self.staging.path().join(&entry.path);
            if let Some(parent) = path.parent() {
                tokio::fs::create_dir_all(parent)
                    .await
                    .map_err(|_| disk_full())?;
            }
            let file = tokio::fs::File::create(&path)
                .await
                .map_err(|_| disk_full())?;
            if entry.size == 0 {
                self.hashes.push(format!("{:x}", Sha256::new().finalize()));
                self.index += 1;
            } else {
                self.current = Some((file, Sha256::new(), 0));
            }
        }
        Ok(())
    }

    /// Split a piece of the stream across the files it belongs to.
    async fn write(&mut self, mut chunk: &[u8]) -> AppResult<()> {
        while !chunk.is_empty() {
            self.advance().await?;
            let Some((file, hash, written)) = &mut self.current else {
                return Err(failure("Передано больше, чем объявлено"));
            };
            let size = self.entries[self.index].size;
            let take = (size - *written).min(chunk.len() as u64) as usize;
            file.write_all(&chunk[..take])
                .await
                .map_err(|_| disk_full())?;
            hash.update(&chunk[..take]);
            *written += take as u64;
            chunk = &chunk[take..];
            if *written == size {
                let (mut file, hash, _) = self.current.take().expect("current file");
                file.flush().await.map_err(|_| disk_full())?;
                self.hashes.push(format!("{:x}", hash.finalize()));
                self.index += 1;
            }
        }
        Ok(())
    }
}

enum Activity {
    Idle,
    /// We offered a package and wait for the answer.
    Offered {
        path: PathBuf,
        size: u64,
        title: String,
    },
    Sending(Sending),
    OfferedFiles {
        files: Vec<Outgoing>,
        title: String,
        total: u64,
    },
    SendingFiles(SendingFiles),
    /// We sent everything and wait to hear whether it was stored.
    Awaiting {
        files: bool,
    },
    /// They offered; the person has not answered yet.
    Asked(Offer),
    AskedFiles {
        offer: Offer,
        entries: Vec<Entry>,
    },
    Receiving(Receiving),
    ReceivingFiles(ReceivingFiles),
}

struct Session {
    link: Link,
    view: View,
    shared: SharedView,
    data_dir: PathBuf,
    theirs_confirmed: bool,
    activity: Activity,
}

fn title_of(record: &nsp_store::PackageRecord) -> String {
    // A sealed package keeps its name to itself.
    if record.is_sealed {
        return "Запечатанный пакет".into();
    }
    record
        .package_title
        .clone()
        .or_else(|| record.module_title.clone())
        .unwrap_or_else(|| "Пакет".into())
}

fn store_received(data_dir: &Path, path: &Path) -> AppResult<String> {
    // Taking a copy from another device must never replace one already here.
    if let Some(existing) = downloads::package_it_would_replace(data_dir, path)? {
        return Err(AppError::Internal(format!(
            "У вас уже есть другая копия «{existing}». Удалите её, чтобы принять эту"
        )));
    }
    match downloads::import_nsp_file(data_dir, path) {
        Ok(record) => Ok(format!("Добавлено: «{}»", title_of(&record))),
        Err(AppError::AlreadyExists(_)) => Ok("Этот пакет уже есть в библиотеке".into()),
        Err(error) => Err(error),
    }
}

impl Session {
    fn publish(&self) {
        *self.shared.lock().expect("session view lock") = Some(self.view.clone());
    }

    fn progress(&mut self, title: &str, incoming: bool, done: u64, total: u64) {
        self.view.transfer = Some(Transfer {
            title: title.into(),
            incoming,
            done,
            total,
            ..Transfer::default()
        });
    }

    /// Which file of a batch is moving now.
    fn at_file(&mut self, file: Option<&Entry>, index: usize, count: usize) {
        if let Some(transfer) = &mut self.view.transfer {
            transfer.file = file.map(|entry| entry.path.clone());
            transfer.index = (index + 1).min(count);
            transfer.count = count;
        }
    }

    fn finish(&mut self, notice: impl Into<String>) {
        self.activity = Activity::Idle;
        self.view.transfer = None;
        self.view.waiting_title = None;
        self.view.incoming_offer = None;
        self.view.notice = Some(notice.into());
    }

    async fn command(&mut self, command: Command) -> AppResult<bool> {
        match command {
            Command::Close => return Ok(false),
            Command::Confirm => {
                if !self.view.confirmed {
                    self.view.confirmed = true;
                    self.view.paired = self.theirs_confirmed;
                    self.link.send(&Control::Confirmed).await?;
                }
            }
            Command::Send { container_id } => {
                if !self.view.paired || !matches!(self.activity, Activity::Idle) {
                    return Ok(true);
                }
                let record = nsp_store::get_package(&self.data_dir, &container_id)?;
                let path = PathBuf::from(&record.file_path);
                let size = tokio::fs::metadata(&path)
                    .await
                    .map_err(|_| failure("Файл пакета не найден"))?
                    .len();
                let title = title_of(&record);
                self.link
                    .send(&Control::Offer {
                        title: title.clone(),
                        size,
                        sealed: record.is_sealed,
                    })
                    .await?;
                self.view.notice = None;
                self.view.waiting_title = Some(title.clone());
                self.activity = Activity::Offered { path, size, title };
            }
            Command::SendFiles { files } => {
                if !self.view.paired
                    || !self.view.peer_files
                    || !matches!(self.activity, Activity::Idle)
                {
                    return Ok(true);
                }
                let entries: Vec<Entry> = files.iter().map(|file| file.entry.clone()).collect();
                let total: u64 = entries.iter().map(|entry| entry.size).sum();
                if entries.len() > files::MAX_FILES || total > MAX_PACKAGE_BYTES {
                    self.view.notice = Some("Слишком много для одной передачи".into());
                    return Ok(true);
                }
                let title = files::title(&entries);
                self.link
                    .send(&Control::OfferFiles {
                        title: title.clone(),
                        files: entries,
                    })
                    .await?;
                self.view.notice = None;
                self.view.waiting_title = Some(title.clone());
                self.activity = Activity::OfferedFiles {
                    files,
                    title,
                    total,
                };
            }
            Command::Answer { accept, target } => {
                if let Activity::AskedFiles { .. } = &self.activity {
                    let Activity::AskedFiles { offer, entries } =
                        std::mem::replace(&mut self.activity, Activity::Idle)
                    else {
                        unreachable!()
                    };
                    let Some(target) = target.filter(|_| accept) else {
                        self.link.send(&Control::Decline).await?;
                        self.finish("Вы отклонили файлы");
                        return Ok(true);
                    };
                    let staging_dir = self.data_dir.join(super::STAGING_DIR);
                    tokio::fs::create_dir_all(&staging_dir)
                        .await
                        .map_err(|_| failure("Нет места для приёма файлов"))?;
                    let staging = tempfile::Builder::new()
                        .prefix("files-")
                        .tempdir_in(&staging_dir)
                        .map_err(|_| failure("Нет места для приёма файлов"))?;
                    self.view.incoming_offer = None;
                    self.progress(&offer.title, true, 0, offer.size);
                    self.at_file(entries.first(), 0, entries.len());
                    self.activity = Activity::ReceivingFiles(ReceivingFiles {
                        staging,
                        entries,
                        index: 0,
                        current: None,
                        hashes: Vec::new(),
                        done: 0,
                        total: offer.size,
                        target,
                        title: offer.title,
                    });
                    self.link.send(&Control::Accept).await?;
                    return Ok(true);
                }
                let Activity::Asked(offer) = &self.activity else {
                    return Ok(true);
                };
                let offer = offer.clone();
                if !accept {
                    self.link.send(&Control::Decline).await?;
                    self.finish("Вы отклонили пакет");
                } else {
                    let staging_dir = self.data_dir.join(super::STAGING_DIR);
                    tokio::fs::create_dir_all(&staging_dir)
                        .await
                        .map_err(|_| failure("Нет места для приёма файла"))?;
                    let staging = tempfile::Builder::new()
                        .suffix(".nsp")
                        .tempfile_in(&staging_dir)
                        .map_err(|_| failure("Нет места для приёма файла"))?;
                    let (file, staging) = staging.into_parts();
                    self.view.incoming_offer = None;
                    self.progress(&offer.title, true, 0, offer.size);
                    self.activity = Activity::Receiving(Receiving {
                        file: tokio::fs::File::from_std(file),
                        staging,
                        hash: Sha256::new(),
                        done: 0,
                        total: offer.size,
                    });
                    self.link.send(&Control::Accept).await?;
                }
            }
        }
        Ok(true)
    }

    async fn control(&mut self, message: Control) -> AppResult<()> {
        match message {
            Control::Confirmed => {
                self.theirs_confirmed = true;
                self.view.paired = self.view.confirmed;
            }
            Control::Offer {
                title,
                size,
                sealed,
            } => {
                if !self.view.paired {
                    return Err(failure("Файл предложен до сверки кода"));
                }
                // Both pressed "send" at once, or one is already running.
                if !matches!(self.activity, Activity::Idle) {
                    self.link.send(&Control::Decline).await?;
                    return Ok(());
                }
                if size == 0 || size > MAX_PACKAGE_BYTES {
                    self.link.send(&Control::Decline).await?;
                    return Ok(());
                }
                let offer = Offer {
                    title: clean_name(&title),
                    size,
                    sealed,
                    files: 0,
                    sample: Vec::new(),
                };
                self.view.notice = None;
                self.view.incoming_offer = Some(offer.clone());
                self.activity = Activity::Asked(offer);
            }
            Control::OfferFiles { title, files } => {
                if !self.view.paired {
                    return Err(failure("Файлы предложены до сверки кода"));
                }
                let total = files::validate(&files, MAX_PACKAGE_BYTES);
                let (Activity::Idle, Some(total)) = (&self.activity, total) else {
                    self.link.send(&Control::Decline).await?;
                    return Ok(());
                };
                let offer = Offer {
                    title: clean_name(&title),
                    size: total,
                    sealed: false,
                    files: files.len(),
                    sample: files
                        .iter()
                        .take(5)
                        .map(|entry| entry.path.clone())
                        .collect(),
                };
                self.view.notice = None;
                self.view.incoming_offer = Some(offer.clone());
                self.activity = Activity::AskedFiles {
                    offer,
                    entries: files,
                };
            }
            Control::Accept if matches!(self.activity, Activity::OfferedFiles { .. }) => {
                let Activity::OfferedFiles {
                    files,
                    title,
                    total,
                } = std::mem::replace(&mut self.activity, Activity::Idle)
                else {
                    unreachable!()
                };
                self.view.waiting_title = None;
                self.progress(&title, false, 0, total);
                self.at_file(files.first().map(|file| &file.entry), 0, files.len());
                self.activity = Activity::SendingFiles(SendingFiles {
                    files,
                    index: 0,
                    current: None,
                    hash: Sha256::new(),
                    sent: 0,
                    hashes: Vec::new(),
                    done: 0,
                });
            }
            Control::Accept => {
                let Activity::Offered { path, size, title } = &self.activity else {
                    return Err(failure("Согласие на файл, который не предлагали"));
                };
                let (path, size, title) = (path.clone(), *size, title.clone());
                let file = tokio::fs::File::open(&path)
                    .await
                    .map_err(|_| failure("Файл пакета не найден"))?;
                self.view.waiting_title = None;
                self.progress(&title, false, 0, size);
                self.activity = Activity::Sending(Sending {
                    file,
                    hash: Sha256::new(),
                    done: 0,
                    total: size,
                });
            }
            Control::Decline => match self.activity {
                Activity::Offered { .. } => self.finish("Устройство отклонило пакет"),
                Activity::OfferedFiles { .. } => self.finish("Устройство отклонило файлы"),
                _ => {}
            },
            Control::FilesDone { sha256 } => {
                let Activity::ReceivingFiles(mut receiving) =
                    std::mem::replace(&mut self.activity, Activity::Idle)
                else {
                    return Err(failure("Конец файлов, которые не передавались"));
                };
                // Empty files at the very end have no bytes to open them.
                receiving.advance().await?;
                let outcome = if receiving.done != receiving.total
                    || receiving.index != receiving.entries.len()
                    || receiving.hashes != sha256
                {
                    Err(failure("Файлы дошли не целиком"))
                } else {
                    let ReceivingFiles {
                        staging,
                        entries,
                        target,
                        title,
                        ..
                    } = receiving;
                    tokio::task::spawn_blocking(move || {
                        files::deliver(staging.path(), &entries, &target).map(|location| {
                            let count = entries.len();
                            format!(
                                "Получено «{title}»: {count} {}, {location}",
                                files::files_word(count)
                            )
                        })
                    })
                    .await
                    .map_err(|error| AppError::Internal(error.to_string()))?
                };
                let (ok, message) = match outcome {
                    Ok(message) => (true, message),
                    Err(error) => (false, error.to_string()),
                };
                self.link
                    .send(&Control::Result {
                        ok,
                        // The other side needs no paths from this device.
                        message: if ok { String::new() } else { message.clone() },
                    })
                    .await?;
                self.finish(message);
            }
            Control::Done { sha256 } => {
                let Activity::Receiving(receiving) =
                    std::mem::replace(&mut self.activity, Activity::Idle)
                else {
                    return Err(failure("Конец файла, который не передавался"));
                };
                let Receiving {
                    mut file,
                    staging,
                    hash,
                    done,
                    total,
                } = receiving;
                file.flush()
                    .await
                    .map_err(|_| failure("Нет места на диске"))?;
                file.sync_all()
                    .await
                    .map_err(|_| failure("Нет места на диске"))?;
                drop(file);
                let outcome = if done != total || format!("{:x}", hash.finalize()) != sha256 {
                    Err(failure("Файл дошёл не целиком"))
                } else {
                    let data_dir = self.data_dir.clone();
                    tokio::task::spawn_blocking(move || store_received(&data_dir, &staging))
                        .await
                        .map_err(|error| AppError::Internal(error.to_string()))?
                };
                let (ok, message) = match outcome {
                    Ok(message) => (true, message),
                    Err(error) => (false, error.to_string()),
                };
                self.link
                    .send(&Control::Result {
                        ok,
                        message: message.clone(),
                    })
                    .await?;
                self.finish(message);
            }
            Control::Result { ok, message } => {
                if let Activity::Awaiting { files } = self.activity {
                    let message: String = message
                        .chars()
                        .filter(|c| !c.is_control())
                        .take(300)
                        .collect();
                    self.finish(match (ok, files) {
                        (true, false) => "Пакет передан".into(),
                        (true, true) => "Файлы переданы".into(),
                        (false, false) => format!("Устройство не сохранило пакет: {message}"),
                        (false, true) => format!("Устройство не сохранило файлы: {message}"),
                    });
                }
            }
            Control::Hello { .. }
            | Control::Commit { .. }
            | Control::Nonce { .. }
            | Control::Reveal { .. } => return Err(failure("Нарушен порядок сообщений")),
        }
        Ok(())
    }

    async fn data(&mut self, chunk: Vec<u8>) -> AppResult<()> {
        if let Activity::ReceivingFiles(receiving) = &mut self.activity {
            receiving.done += chunk.len() as u64;
            if receiving.done > receiving.total {
                return Err(failure("Передано больше, чем объявлено"));
            }
            receiving.write(&chunk).await?;
            let (done, index, count) = (receiving.done, receiving.index, receiving.entries.len());
            let entry = receiving.entries.get(index).cloned();
            if let Some(transfer) = &mut self.view.transfer {
                transfer.done = done;
            }
            self.at_file(entry.as_ref(), index, count);
            return Ok(());
        }
        let Activity::Receiving(receiving) = &mut self.activity else {
            return Err(failure("Данные, которые не запрашивались"));
        };
        receiving.done += chunk.len() as u64;
        if receiving.done > receiving.total {
            return Err(failure("Передано больше, чем объявлено"));
        }
        receiving.hash.update(&chunk);
        receiving
            .file
            .write_all(&chunk)
            .await
            .map_err(|_| failure("Нет места на диске"))?;
        let done = receiving.done;
        if let Some(transfer) = &mut self.view.transfer {
            transfer.done = done;
        }
        Ok(())
    }

    /// Send the next piece of the outgoing file, or say it is complete.
    /// The next piece of an outgoing batch: each file whole, in order.
    async fn pump_files(&mut self, buffer: &mut [u8]) -> AppResult<()> {
        let Activity::SendingFiles(sending) = &mut self.activity else {
            return Ok(());
        };
        if sending.current.is_none() {
            if sending.index == sending.files.len() {
                let sha256 = std::mem::take(&mut sending.hashes);
                self.activity = Activity::Awaiting { files: true };
                self.link.send(&Control::FilesDone { sha256 }).await?;
                return Ok(());
            }
            sending.current = Some(sending.files[sending.index].open().await?);
            sending.hash = Sha256::new();
            sending.sent = 0;
        }
        let expected = sending.files[sending.index].entry.size;
        let changed = || {
            failure(&format!(
                "«{}» изменился во время передачи",
                sending.files[sending.index].entry.path
            ))
        };
        let file = sending.current.as_mut().expect("open file");
        // Never read past the size the offer promised.
        let room = (expected - sending.sent).min(buffer.len() as u64) as usize;
        let read = if room == 0 {
            0
        } else {
            file.read(&mut buffer[..room])
                .await
                .map_err(|_| failure("Не удалось прочитать файл"))?
        };
        if read == 0 {
            if sending.sent != expected {
                return Err(changed());
            }
            sending.hashes.push(format!(
                "{:x}",
                std::mem::take(&mut sending.hash).finalize()
            ));
            sending.current = None;
            sending.index += 1;
            let (index, count) = (sending.index, sending.files.len());
            let entry = sending.files.get(index).map(|file| file.entry.clone());
            self.at_file(entry.as_ref(), index, count);
            return Ok(());
        }
        sending.hash.update(&buffer[..read]);
        sending.sent += read as u64;
        sending.done += read as u64;
        let done = sending.done;
        self.link.send_data(&buffer[..read]).await?;
        if let Some(transfer) = &mut self.view.transfer {
            transfer.done = done;
        }
        Ok(())
    }

    async fn pump(&mut self, buffer: &mut [u8]) -> AppResult<()> {
        if matches!(self.activity, Activity::SendingFiles(_)) {
            return self.pump_files(buffer).await;
        }
        let Activity::Sending(sending) = &mut self.activity else {
            return Ok(());
        };
        let read = sending
            .file
            .read(buffer)
            .await
            .map_err(|_| failure("Не удалось прочитать пакет"))?;
        if read == 0 {
            if sending.done != sending.total {
                return Err(failure("Пакет изменился во время передачи"));
            }
            let sha256 = format!("{:x}", std::mem::take(&mut sending.hash).finalize());
            self.activity = Activity::Awaiting { files: false };
            self.link.send(&Control::Done { sha256 }).await?;
            return Ok(());
        }
        sending.hash.update(&buffer[..read]);
        sending.done += read as u64;
        let done = sending.done;
        self.link.send_data(&buffer[..read]).await?;
        if let Some(transfer) = &mut self.view.transfer {
            transfer.done = done;
        }
        Ok(())
    }

    async fn run(mut self, mut commands: mpsc::Receiver<Command>) -> AppResult<()> {
        let mut buffer = vec![0_u8; MAX_CHUNK];
        let mut deadline = Instant::now() + IDLE_TIMEOUT;
        loop {
            self.publish();
            let sending = matches!(
                self.activity,
                Activity::Sending(_) | Activity::SendingFiles(_)
            );
            tokio::select! {
                biased;
                command = commands.recv() => {
                    let Some(command) = command else { return Ok(()) };
                    if !self.command(command).await? {
                        return Ok(());
                    }
                }
                frame = self.link.frames.recv() => {
                    let Some(frame) = frame else {
                        return Err(failure("Устройство отключилось"));
                    };
                    match self.link.open(&frame)? {
                        Frame::Control(body) => self.control(parse(&body)?).await?,
                        Frame::Data(chunk) => self.data(chunk).await?,
                    }
                }
                () = std::future::ready(()), if sending => self.pump(&mut buffer).await?,
                () = tokio::time::sleep_until(deadline) => {
                    return Err(failure("Сеанс закрыт: долго ничего не происходило"));
                }
            }
            deadline = Instant::now() + IDLE_TIMEOUT;
        }
    }
}

/// Run one session to its end. `Ok` means it was closed from this side.
pub async fn run(
    stream: TcpStream,
    initiator: bool,
    own_name: String,
    data_dir: PathBuf,
    shared: SharedView,
    mut commands: mpsc::Receiver<Command>,
) -> AppResult<()> {
    let set_up = tokio::select! {
        set_up = set_up(stream, initiator, &own_name) => set_up?,
        // Only "close" can arrive before there is anything to confirm.
        _ = commands.recv() => return Ok(()),
    };
    let (link, view) = set_up;
    Session {
        link,
        view,
        shared,
        data_dir,
        theirs_confirmed: false,
        activity: Activity::Idle,
    }
    .run(commands)
    .await
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_older_device_says_hello_without_files_and_is_understood() {
        let Control::Hello { name, files } = parse(br#"{"type":"hello","name":"Old"}"#).unwrap()
        else {
            panic!("not a hello");
        };
        assert_eq!((name.as_str(), files), ("Old", false));
        // And an older device reads ours: the extra field is ignored by serde.
        let ours = serde_json::to_value(Control::Hello {
            name: "New".into(),
            files: true,
        })
        .unwrap();
        assert_eq!(ours["type"], "hello");
    }
}
