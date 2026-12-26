//! Exchanging saved offline packages, and plain files, with another device on
//! the same network.
//!
//! Nothing listens until the person opens the exchange window, and everything
//! stops when it is closed. A session needs both people to confirm the same
//! code, and every package needs the receiver's consent.

pub(crate) mod channel;
pub(crate) mod discovery;
pub mod files;
mod session;

use std::net::{IpAddr, Ipv4Addr, SocketAddr, UdpSocket};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use serde::Serialize;
use tauri::ipc::Invoke;
use tauri::{AppHandle, Manager, State, Wry};
use tokio::net::{TcpListener, TcpStream};
use tokio::sync::mpsc;

use super::ClientModule;
use crate::error::{AppError, AppResult};
use crate::state::AppState;
pub use discovery::Peer;
pub use session::View;
use session::{Command, SharedView};

/// Where incoming files wait until they are checked; emptied at start.
const STAGING_DIR: &str = "lan-staging";

pub struct LanModule;

impl ClientModule for LanModule {
    fn id(&self) -> &'static str {
        "lan"
    }

    fn prepare(&self, data_dir: &Path) {
        let _ = std::fs::remove_dir_all(data_dir.join(STAGING_DIR));
    }

    fn setup(&self, app: &AppHandle) {
        app.manage(LanService::default());
    }

    fn handle(&self, invoke: Invoke<Wry>) -> bool {
        let handler: fn(Invoke<Wry>) -> bool = tauri::generate_handler![
            lan_start,
            lan_stop,
            lan_status,
            lan_connect,
            lan_confirm,
            lan_send,
            lan_send_files,
            lan_send_device_files,
            lan_answer,
            lan_disconnect,
        ];
        handler(invoke)
    }

    fn stop(&self, app: &AppHandle) {
        stop_exchange(app, &app.state::<LanService>());
    }
}

#[derive(Debug, Clone, Serialize)]
pub struct Status {
    pub enabled: bool,
    pub device_name: String,
    /// What to type on the other device if it does not show up by itself.
    pub address: Option<String>,
    pub discovery: bool,
    pub peers: Vec<Peer>,
    pub session: Option<View>,
    /// Why the last session ended.
    pub notice: Option<String>,
}

#[derive(Default)]
struct Shared {
    view: SharedView,
    /// Present while a session runs; its sender is how the screen talks to it.
    commands: Mutex<Option<mpsc::Sender<Command>>>,
    notice: Mutex<Option<String>>,
}

struct Running {
    name: String,
    port: u16,
    peers: Arc<discovery::Peers>,
    discovery: Option<tokio::task::JoinHandle<()>>,
    listener: tokio::task::JoinHandle<()>,
    shared: Arc<Shared>,
}

impl Drop for Running {
    fn drop(&mut self) {
        self.listener.abort();
        if let Some(task) = &self.discovery {
            task.abort();
        }
        // Dropping the sender is what ends a running session.
        self.shared.commands.lock().expect("command lock").take();
    }
}

#[derive(Default)]
pub struct LanService {
    running: Mutex<Option<Running>>,
}

pub(crate) fn device_name() -> String {
    let name = std::env::var("COMPUTERNAME")
        .ok()
        .or_else(|| std::fs::read_to_string("/etc/hostname").ok())
        .or_else(|| std::env::var("HOSTNAME").ok());
    let fallback = if cfg!(target_os = "android") {
        "Android"
    } else {
        crate::i18n::tr("Компьютер", "Computer")
    };
    match name.as_deref().map(str::trim) {
        Some(name) if !name.is_empty() && name != "localhost" => discovery::clean_name(name),
        _ => fallback.into(),
    }
}

/// The address this machine uses on its network. Nothing is sent.
fn own_address() -> Option<IpAddr> {
    let socket = UdpSocket::bind((Ipv4Addr::UNSPECIFIED, 0)).ok()?;
    socket
        .connect((Ipv4Addr::new(192, 168, 255, 254), 9))
        .ok()?;
    let ip = socket.local_addr().ok()?.ip();
    (discovery::is_local(ip) && !ip.is_unspecified()).then_some(ip)
}

fn spawn_session(
    stream: TcpStream,
    initiator: bool,
    name: String,
    data_dir: PathBuf,
    shared: Arc<Shared>,
) -> bool {
    let (sender, receiver) = mpsc::channel(8);
    {
        let mut commands = shared.commands.lock().expect("command lock");
        // One conversation at a time: a second caller is simply hung up on.
        if commands.is_some() {
            return false;
        }
        *commands = Some(sender);
    }
    shared.notice.lock().expect("notice lock").take();
    *shared.view.lock().expect("view lock") = Some(View::default());
    tokio::spawn(async move {
        let outcome = session::run(
            stream,
            initiator,
            name,
            data_dir,
            shared.view.clone(),
            receiver,
        )
        .await;
        // Keep what the last transfer said when the session ends with it.
        let last = shared.view.lock().expect("view lock").take();
        *shared.notice.lock().expect("notice lock") = match outcome {
            Err(error) => Some(error.to_string()),
            Ok(()) => last.and_then(|view| view.notice),
        };
        shared.commands.lock().expect("command lock").take();
    });
    true
}

impl LanService {
    pub async fn start(&self, data_dir: &Path) -> AppResult<Status> {
        self.start_on(data_dir, Ipv4Addr::UNSPECIFIED, true).await
    }

    async fn start_on(
        &self,
        data_dir: &Path,
        interface: Ipv4Addr,
        announce: bool,
    ) -> AppResult<Status> {
        if self.running.lock().expect("lan lock").is_some() {
            return Ok(self.status());
        }
        let _ = std::fs::remove_dir_all(data_dir.join(STAGING_DIR));
        let listener = TcpListener::bind((interface, 0))
            .await
            .map_err(|error| AppError::Internal(format!("Не удалось открыть порт: {error}")))?;
        let port = listener
            .local_addr()
            .map_err(|error| AppError::Internal(error.to_string()))?
            .port();
        let name = device_name();
        let shared = Arc::new(Shared::default());
        let peers = Arc::new(discovery::Peers::default());
        let mut id = [0_u8; 12];
        getrandom::fill(&mut id)
            .map_err(|_| AppError::Internal("Нет источника случайных чисел".into()))?;
        let id: String = id.iter().map(|byte| format!("{byte:02x}")).collect();
        // Without discovery the address can still be typed in by hand.
        let discovery = announce
            .then(|| discovery::start(id, name.clone(), port, peers.clone()).ok())
            .flatten();
        let accept = {
            let (name, shared, data_dir) = (name.clone(), shared.clone(), data_dir.to_owned());
            tokio::spawn(async move {
                loop {
                    match listener.accept().await {
                        Ok((stream, from)) if discovery::is_local(from.ip()) => {
                            spawn_session(
                                stream,
                                false,
                                name.clone(),
                                data_dir.clone(),
                                shared.clone(),
                            );
                        }
                        Ok(_) => {}
                        Err(_) => tokio::time::sleep(Duration::from_millis(200)).await,
                    }
                }
            })
        };
        *self.running.lock().expect("lan lock") = Some(Running {
            name,
            port,
            peers,
            discovery,
            listener: accept,
            shared,
        });
        Ok(self.status())
    }

    pub fn stop(&self) {
        self.running.lock().expect("lan lock").take();
    }

    pub fn status(&self) -> Status {
        let running = self.running.lock().expect("lan lock");
        match running.as_ref() {
            None => Status {
                enabled: false,
                device_name: device_name(),
                address: None,
                discovery: false,
                peers: Vec::new(),
                session: None,
                notice: None,
            },
            Some(running) => Status {
                enabled: true,
                device_name: running.name.clone(),
                address: own_address().map(|ip| SocketAddr::new(ip, running.port).to_string()),
                discovery: running.discovery.is_some(),
                peers: running.peers.list(),
                session: running.shared.view.lock().expect("view lock").clone(),
                notice: running.shared.notice.lock().expect("notice lock").clone(),
            },
        }
    }

    pub async fn connect(&self, data_dir: &Path, address: &str) -> AppResult<()> {
        let address: SocketAddr = address
            .trim()
            .parse()
            .map_err(|_| AppError::Internal("Адрес нужен в виде 192.168.1.10:12345".into()))?;
        if !discovery::is_local(address.ip()) {
            return Err(AppError::Internal(
                "Обмен возможен только внутри локальной сети".into(),
            ));
        }
        let (name, shared) = {
            let running = self.running.lock().expect("lan lock");
            let running = running
                .as_ref()
                .ok_or_else(|| AppError::Internal("Обмен выключен".into()))?;
            (running.name.clone(), running.shared.clone())
        };
        let stream = tokio::time::timeout(Duration::from_secs(8), TcpStream::connect(address))
            .await
            .map_err(|_| AppError::Internal("Устройство не отвечает".into()))?
            .map_err(|error| AppError::Internal(format!("Не удалось подключиться: {error}")))?;
        if !spawn_session(stream, true, name, data_dir.to_owned(), shared) {
            return Err(AppError::Internal("Сеанс уже идёт".into()));
        }
        Ok(())
    }

    fn command(&self, command: Command) {
        let running = self.running.lock().expect("lan lock");
        let Some(running) = running.as_ref() else {
            return;
        };
        if let Some(sender) = running
            .shared
            .commands
            .lock()
            .expect("command lock")
            .as_ref()
        {
            // A full queue only happens when a button is hammered.
            let _ = sender.try_send(command);
        }
    }

    pub fn confirm(&self) {
        self.command(Command::Confirm);
    }

    pub fn send(&self, container_id: String) {
        self.command(Command::Send { container_id });
    }

    pub fn send_files(&self, files: Vec<files::Outgoing>) {
        self.command(Command::SendFiles { files });
    }

    pub fn answer(&self, accept: bool, target: Option<files::Target>) {
        self.command(Command::Answer { accept, target });
    }

    pub fn disconnect(&self) {
        self.command(Command::Close);
    }
}

/// Let this device hear the announcements of others. Only Android needs it,
/// and only while the exchange is on: it costs battery.
fn hear_announcements(app: &AppHandle, on: bool) {
    #[cfg(target_os = "android")]
    crate::mobile_node::set_multicast_lock(app, "lan", on);
    #[cfg(not(target_os = "android"))]
    let _ = (app, on);
}

fn stop_exchange(app: &AppHandle, lan: &LanService) {
    lan.stop();
    hear_announcements(app, false);
}

#[tauri::command]
pub async fn lan_start(
    app: AppHandle,
    state: State<'_, AppState>,
    lan: State<'_, LanService>,
) -> AppResult<Status> {
    let status = lan.start(state.data_dir()).await?;
    hear_announcements(&app, true);
    // Switched off while it was starting: the stop sent then came too early.
    if !super::is_enabled(&app, LanModule.id()) {
        stop_exchange(&app, &lan);
        return Err(AppError::ModuleDisabled);
    }
    Ok(status)
}

#[tauri::command]
pub fn lan_stop(app: AppHandle, lan: State<'_, LanService>) {
    stop_exchange(&app, &lan);
}

#[tauri::command]
pub fn lan_status(lan: State<'_, LanService>) -> Status {
    lan.status()
}

#[tauri::command]
pub async fn lan_connect(
    state: State<'_, AppState>,
    lan: State<'_, LanService>,
    address: String,
) -> AppResult<()> {
    lan.connect(state.data_dir(), &address).await
}

#[tauri::command]
pub fn lan_confirm(lan: State<'_, LanService>) {
    lan.confirm();
}

#[tauri::command]
pub fn lan_send(lan: State<'_, LanService>, container_id: String) {
    lan.send(container_id);
}

/// Send files and folders chosen on this device (desktop: paths from the
/// system dialog).
#[tauri::command]
pub async fn lan_send_files(lan: State<'_, LanService>, paths: Vec<String>) -> AppResult<()> {
    let paths: Vec<PathBuf> = paths.into_iter().map(PathBuf::from).collect();
    let files = tokio::task::spawn_blocking(move || files::collect(&paths))
        .await
        .map_err(|error| AppError::Internal(error.to_string()))??;
    lan.send_files(files);
    Ok(())
}

/// Pick files with the Android system picker and send them. `false` means the
/// picker was dismissed.
#[tauri::command]
pub async fn lan_send_device_files(app: AppHandle, lan: State<'_, LanService>) -> AppResult<bool> {
    #[cfg(target_os = "android")]
    {
        let files = crate::mobile_node::pick_files(&app).await?;
        if files.is_empty() {
            return Ok(false);
        }
        lan.send_files(files);
        Ok(true)
    }
    #[cfg(not(target_os = "android"))]
    {
        let _ = (app, lan);
        Err(AppError::Internal("device picker is Android-only".into()))
    }
}

/// Answer the offer on screen. Accepted files go to `folder`, or by default to
/// Downloads/NetSanctum (on Android through the shared Downloads collection).
#[tauri::command]
pub fn lan_answer(
    app: AppHandle,
    lan: State<'_, LanService>,
    accept: bool,
    folder: Option<String>,
) -> AppResult<()> {
    let target = if accept {
        Some(files_target(&app, folder)?)
    } else {
        None
    };
    lan.answer(accept, target);
    Ok(())
}

#[cfg(target_os = "android")]
fn files_target(app: &AppHandle, _folder: Option<String>) -> AppResult<files::Target> {
    let app = app.clone();
    Ok(files::Target::Publish(Arc::new(move |path, relative| {
        crate::mobile_node::publish_received_file(&app, path, relative)
    })))
}

#[cfg(not(target_os = "android"))]
fn files_target(app: &AppHandle, folder: Option<String>) -> AppResult<files::Target> {
    let folder = match folder.filter(|folder| !folder.trim().is_empty()) {
        Some(folder) => PathBuf::from(folder),
        None => app
            .path()
            .download_dir()
            .map_err(|error| AppError::Internal(format!("Нет папки «Загрузки»: {error}")))?
            .join("NetSanctum"),
    };
    Ok(files::Target::Folder(folder))
}

#[tauri::command]
pub fn lan_disconnect(lan: State<'_, LanService>) {
    lan.disconnect();
}

#[cfg(test)]
mod tests;
