//! The person's own devices, linked for good: each can see how another is and
//! control what plays there, as far as that other one allows.
//!
//! Trust is given once, by comparing a code (`link`). What a trusted device may
//! do is decided on the device it is done to, for each one apart, and starts
//! with nothing (`store`). It runs only after the person switched it on; then it
//! also starts with the client, and on Android a service keeps it while the
//! screen is off. Works on the local network.

mod control;
mod link;
mod store;
#[cfg(test)]
mod tests;

use std::collections::HashMap;
use std::net::Ipv4Addr;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use serde::Serialize;
use serde_json::Value;
use tauri::ipc::Invoke;
use tauri::{AppHandle, Manager, State, Wry};
use tokio::net::{TcpListener, TcpStream};
use tokio::sync::{Semaphore, mpsc};
use tokio::task::JoinHandle;

use super::ClientModule;
use crate::error::{AppError, AppResult};
use crate::modules::lan::discovery;
use crate::state::AppState;
use control::Control;
#[cfg(target_os = "android")]
pub use control::{Info, Media, MediaCommand, Sense, Senses, Tab, TabCommand, Voice};
use link::{Action, Link};
use store::{Right, Store};

const ID: &str = "devices";
/// Apart from the exchange and from installed modules, on the same port.
const SERVICE: &str = "netsanctum-devices";
/// How long this device takes strangers after the person asked for it.
const ADDING: Duration = Duration::from_secs(180);
const LOOK_EVERY: Duration = Duration::from_secs(3);
const RETRY: Duration = Duration::from_secs(12);
const CONNECT: Duration = Duration::from_secs(5);
/// Connections that have not shown yet who they are, or are leaving.
const MAX_INCOMING: usize = 24;

pub struct DevicesModule;

impl ClientModule for DevicesModule {
    fn id(&self) -> &'static str {
        ID
    }

    fn setup(&self, app: &AppHandle) {
        let data_dir = app.state::<AppState>().data_dir().to_owned();
        let store = Store::load(&data_dir);
        let control = Arc::new(control::ThisDevice {
            app: app.clone(),
            data_dir,
        });
        app.manage(Devices(Arc::new(Inner::new(
            store,
            control,
            Some(app.clone()),
        ))));
    }

    fn resume(&self, app: &AppHandle) {
        let inner = app.state::<Devices>().0.clone();
        if !inner.store.is_on() {
            return;
        }
        let app = app.clone();
        tauri::async_runtime::spawn(async move {
            // After the client's own window has come up: Android starts a service
            // only for an app that is on the screen.
            tokio::time::sleep(Duration::from_secs(2)).await;
            if let Err(error) = inner.start().await {
                eprintln!("devices: {error}");
            }
            // Switched off while it was starting.
            if !super::is_enabled(&app, ID) {
                inner.stop();
            }
        });
    }

    fn handle(&self, invoke: Invoke<Wry>) -> bool {
        let handler: fn(Invoke<Wry>) -> bool = tauri::generate_handler![
            devices_status,
            devices_start,
            devices_stop,
            devices_add,
            devices_connect,
            devices_confirm,
            devices_refuse,
            devices_allow,
            devices_forget,
            devices_rename,
            devices_ask,
            devices_settings,
        ];
        handler(invoke)
    }

    fn stop(&self, app: &AppHandle) {
        app.state::<Devices>().0.stop();
    }
}

pub struct Devices(Arc<Inner>);

struct Pairing {
    serial: u64,
    name: String,
    code: String,
    confirmed: bool,
    confirm: mpsc::Sender<()>,
}

struct Running {
    peers: Arc<discovery::Peers>,
    #[cfg(test)]
    port: u16,
    tasks: Vec<JoinHandle<()>>,
}

impl Drop for Running {
    fn drop(&mut self) {
        for task in &self.tasks {
            task.abort();
        }
    }
}

pub(crate) struct Inner {
    store: Store,
    control: Arc<dyn Control>,
    app: Option<AppHandle>,
    running: Mutex<Option<Running>>,
    /// Every connection, whatever it has come to: all end with `stop`.
    connections: Mutex<Vec<JoinHandle<()>>>,
    links: Mutex<HashMap<String, Link>>,
    adding: Mutex<Option<Instant>>,
    pairing: Mutex<Option<Pairing>>,
    /// Where a device was last, for one that sleeps and does not announce itself.
    seen: Mutex<HashMap<String, (String, u16)>>,
    /// When to dial a device again.
    retry: Mutex<HashMap<String, Instant>>,
    serial: AtomicU64,
    notice: Mutex<Option<String>>,
}

#[derive(Serialize)]
struct Nearby {
    id: String,
    name: String,
}

#[derive(Serialize)]
struct Device {
    #[serde(flatten)]
    trusted: store::Trusted,
    online: bool,
}

#[derive(Serialize)]
struct PairingView {
    name: String,
    code: String,
    confirmed: bool,
}

/// What this device still needs from its person, on Android.
#[derive(Debug, Default, serde::Deserialize, Serialize)]
#[serde(default, rename_all = "camelCase")]
pub struct Needs {
    /// Access to notifications, without which other players have no titles.
    pub titles: bool,
    /// No battery optimisation, or the system ends the client.
    pub battery: bool,
    /// Another device is allowed the microphone or the camera, but they are not
    /// ready: no permission of the system, or stopped from the notification.
    pub senses: bool,
}

#[derive(Serialize)]
pub struct Status {
    on: bool,
    name: String,
    /// Looking for a new device now.
    adding: bool,
    nearby: Vec<Nearby>,
    pairing: Option<PairingView>,
    devices: Vec<Device>,
    /// How the last attempt to add a device ended.
    notice: Option<String>,
}

fn failed(reason: impl std::fmt::Display) -> AppError {
    AppError::Internal(reason.to_string())
}

/// Takes the pairing off the screen when its link is over or trusted.
struct PairingShown(Arc<Inner>, u64);

impl Drop for PairingShown {
    fn drop(&mut self) {
        let mut pairing = self.0.pairing.lock().expect("pairing lock");
        if pairing.as_ref().is_some_and(|one| one.serial == self.1) {
            *pairing = None;
        }
    }
}

/// Takes the link off the list when it ends, unless a newer one took its place.
struct Listed(Arc<Inner>, String, u64);

impl Drop for Listed {
    fn drop(&mut self) {
        let mut links = self.0.links.lock().expect("links lock");
        if links.get(&self.1).is_some_and(|one| one.serial == self.2) {
            links.remove(&self.1);
        }
    }
}

impl Inner {
    fn new(store: Store, control: Arc<dyn Control>, app: Option<AppHandle>) -> Self {
        Self {
            store,
            control,
            app,
            running: Mutex::default(),
            connections: Mutex::default(),
            links: Mutex::default(),
            adding: Mutex::default(),
            pairing: Mutex::default(),
            seen: Mutex::default(),
            retry: Mutex::default(),
            serial: AtomicU64::new(1),
            notice: Mutex::default(),
        }
    }

    fn name(&self) -> String {
        self.store.name().unwrap_or_else(|| {
            // An Android has no host name to go by.
            #[cfg(target_os = "android")]
            if let Some(app) = &self.app
                && let Ok(Info {
                    model: Some(model), ..
                }) = crate::mobile_node::device_info(app)
            {
                return discovery::clean_name(&model);
            }
            crate::modules::lan::device_name()
        })
    }

    fn next_serial(&self) -> u64 {
        self.serial.fetch_add(1, Ordering::Relaxed)
    }

    fn is_on(&self) -> bool {
        self.running.lock().expect("devices lock").is_some()
    }

    fn is_adding(&self) -> bool {
        let adding = self.adding.lock().expect("adding lock");
        adding.is_some_and(|until| Instant::now() < until)
    }

    fn end_adding(&self) {
        *self.adding.lock().expect("adding lock") = None;
    }

    fn begin_pairing(
        self: &Arc<Self>,
        name: &str,
        code: String,
        confirm: mpsc::Sender<()>,
    ) -> AppResult<PairingShown> {
        let mut pairing = self.pairing.lock().expect("pairing lock");
        if pairing.is_some() {
            return Err(failed("Сначала закончите с другим устройством"));
        }
        let serial = self.next_serial();
        *pairing = Some(Pairing {
            serial,
            name: name.into(),
            code,
            confirmed: false,
            confirm,
        });
        Ok(PairingShown(self.clone(), serial))
    }

    /// The newest link is the live one: the old may be from before the Wi-Fi went.
    fn list_link(self: &Arc<Self>, id: &str, link: Link) -> Listed {
        let serial = link.serial;
        let old = self
            .links
            .lock()
            .expect("links lock")
            .insert(id.into(), link);
        if let Some(old) = old {
            old.close();
        }
        Listed(self.clone(), id.into(), serial)
    }

    fn status(&self) -> Status {
        let adding = self.is_adding();
        let trusted = self.store.trusted();
        let nearby = match &*self.running.lock().expect("devices lock") {
            Some(running) if adding => running
                .peers
                .list()
                .into_iter()
                .filter(|peer| trusted.iter().all(|one| one.id != peer.id))
                .map(|peer| Nearby {
                    id: peer.id,
                    name: peer.name,
                })
                .collect(),
            _ => Vec::new(),
        };
        let links = self.links.lock().expect("links lock");
        let devices = trusted
            .into_iter()
            .map(|trusted| Device {
                online: links.contains_key(&trusted.id),
                trusted,
            })
            .collect();
        drop(links);
        let pairing = self.pairing.lock().expect("pairing lock");
        Status {
            on: self.is_on(),
            name: self.name(),
            adding,
            nearby,
            pairing: pairing.as_ref().map(|one| PairingView {
                name: one.name.clone(),
                code: one.code.clone(),
                confirmed: one.confirmed,
            }),
            devices,
            notice: self.notice.lock().expect("notice lock").clone(),
        }
    }

    async fn start(self: &Arc<Self>) -> AppResult<()> {
        self.start_on(Ipv4Addr::UNSPECIFIED, true).await
    }

    async fn start_on(self: &Arc<Self>, interface: Ipv4Addr, announce: bool) -> AppResult<()> {
        if self.is_on() {
            return Ok(());
        }
        // Chosen once, so it is not asked of the system again.
        if self.store.name().is_none() {
            self.store.set_name(self.name())?;
        }
        let (_, id) = self.store.identity()?;
        let listener = TcpListener::bind((interface, 0))
            .await
            .map_err(|error| failed(format!("Не удалось открыть порт: {error}")))?;
        let port = listener.local_addr().map_err(failed)?.port();
        let peers = Arc::new(discovery::Peers::default());
        let mut tasks = Vec::new();
        if announce {
            tasks.push(discovery::start_for(
                SERVICE.into(),
                id.clone(),
                self.name(),
                port,
                peers.clone(),
            )?);
        }
        tasks.push(tokio::spawn(accept(Arc::downgrade(self), listener)));
        tasks.push(tokio::spawn(look(Arc::downgrade(self), id, peers.clone())));
        let started = Running {
            peers,
            #[cfg(test)]
            port,
            tasks,
        };
        {
            let mut running = self.running.lock().expect("devices lock");
            if running.is_some() {
                // Another start came first: dropping this one ends its tasks.
                return Ok(());
            }
            *running = Some(started);
        }
        self.hold(true);
        Ok(())
    }

    fn stop(&self) {
        let Some(running) = self.running.lock().expect("devices lock").take() else {
            return;
        };
        drop(running);
        let connections = std::mem::take(&mut *self.connections.lock().expect("connections lock"));
        for connection in connections {
            connection.abort();
        }
        self.end_adding();
        self.retry.lock().expect("retry lock").clear();
        self.notice.lock().expect("notice lock").take();
        self.hold(false);
    }

    /// Android: the service that keeps the process, the Wi-Fi awake, and
    /// broadcasts heard.
    fn hold(&self, on: bool) {
        #[cfg(target_os = "android")]
        if let Some(app) = &self.app {
            crate::mobile_node::set_multicast_lock(app, ID, on);
            let stopped = app.clone();
            crate::mobile_node::hold_devices(app, on, move || {
                // The button of the notification: until the next start.
                stopped.state::<Devices>().0.stop();
            });
        }
        #[cfg(not(target_os = "android"))]
        let _ = (on, &self.app);
        self.hold_senses();
    }

    /// Android: the microphone and the camera are made ready while the client is
    /// on the screen, for as long as some device is allowed them.
    fn hold_senses(&self) {
        #[cfg(target_os = "android")]
        if let Some(app) = &self.app {
            let on = self.is_on();
            crate::mobile_node::hold_senses(
                app,
                Senses {
                    microphone: on && self.store.gives(Right::Microphone),
                    camera: on && self.store.gives(Right::Camera),
                    speaker: on && self.store.gives(Right::Speaker),
                },
            );
        }
    }

    /// Run one connection to its end; `slot` is its place among the incoming.
    fn take(
        self: &Arc<Self>,
        stream: TcpStream,
        initiator: bool,
        expected: Option<String>,
        slot: Option<tokio::sync::OwnedSemaphorePermit>,
    ) {
        let inner = self.clone();
        let mut connections = self.connections.lock().expect("connections lock");
        connections.retain(|one| !one.is_finished());
        connections.push(tokio::spawn(async move {
            let adding = inner.is_adding();
            let outcome = link::run(inner.clone(), stream, initiator, expected).await;
            if let Err(error) = outcome
                && adding
            {
                *inner.notice.lock().expect("notice lock") = Some(error.to_string());
            }
            drop(slot);
        }));
    }

    async fn dial(self: &Arc<Self>, id: &str, address: &str, port: u16) -> AppResult<()> {
        let ip = address.parse().map_err(failed)?;
        if !discovery::is_local(ip) {
            return Err(failed("Устройство не в локальной сети"));
        }
        let stream = tokio::time::timeout(CONNECT, TcpStream::connect((ip, port)))
            .await
            .map_err(|_| failed("Устройство не отвечает"))?
            .map_err(|_| failed("Устройство не отвечает"))?;
        if self.is_on() {
            self.take(stream, true, Some(id.into()), None);
        }
        Ok(())
    }

    async fn connect(self: &Arc<Self>, id: &str) -> AppResult<()> {
        if !self.is_adding() {
            return Err(failed("Сначала нажмите «Добавить устройство»"));
        }
        let peers = {
            let running = self.running.lock().expect("devices lock");
            running.as_ref().map(|running| running.peers.clone())
        };
        let peer = peers
            .and_then(|peers| peers.list().into_iter().find(|one| one.id == id))
            .ok_or_else(|| failed("Устройство больше не видно"))?;
        self.notice.lock().expect("notice lock").take();
        self.dial(id, &peer.address, peer.port).await
    }

    async fn ask(&self, id: &str, action: Action) -> AppResult<Value> {
        let link = self.links.lock().expect("links lock").get(id).cloned();
        link.ok_or_else(|| failed("Устройство не на связи"))?
            .ask(action)
            .await
    }

    fn forget(&self, id: &str) -> AppResult<()> {
        self.store.forget(id)?;
        self.seen.lock().expect("seen lock").remove(id);
        if let Some(link) = self.links.lock().expect("links lock").get(id) {
            link.close();
        }
        self.hold_senses();
        Ok(())
    }
}

async fn accept(inner: std::sync::Weak<Inner>, listener: TcpListener) {
    let room = Arc::new(Semaphore::new(MAX_INCOMING));
    loop {
        let Ok((stream, from)) = listener.accept().await else {
            // Out of descriptors, say: not again at once.
            tokio::time::sleep(Duration::from_millis(200)).await;
            continue;
        };
        let Some(inner) = inner.upgrade() else { break };
        if discovery::is_local(from.ip())
            && let Ok(slot) = room.clone().try_acquire_owned()
        {
            inner.take(stream, false, None, Some(slot));
        }
    }
}

/// Keep a link to every trusted device in reach. The one with the smaller id
/// dials first, so two do not meet halfway; the other tries when that failed.
async fn look(inner: std::sync::Weak<Inner>, own: String, peers: Arc<discovery::Peers>) {
    loop {
        tokio::time::sleep(LOOK_EVERY).await;
        let Some(inner) = inner.upgrade() else { break };
        let now = Instant::now();
        for peer in peers.list() {
            if inner.store.find(&peer.id).is_some() {
                let mut seen = inner.seen.lock().expect("seen lock");
                seen.insert(peer.id, (peer.address, peer.port));
            }
        }
        for device in inner.store.trusted() {
            if inner
                .links
                .lock()
                .expect("links lock")
                .contains_key(&device.id)
            {
                inner.retry.lock().expect("retry lock").remove(&device.id);
                continue;
            }
            let seen = inner
                .seen
                .lock()
                .expect("seen lock")
                .get(&device.id)
                .cloned();
            let Some((address, port)) = seen else {
                continue;
            };
            {
                let mut retry = inner.retry.lock().expect("retry lock");
                let first = if own < device.id {
                    now
                } else {
                    now + RETRY / 2
                };
                let due = retry.entry(device.id.clone()).or_insert(first);
                if now < *due {
                    continue;
                }
                *due = now + RETRY;
            }
            let inner = inner.clone();
            tokio::spawn(async move {
                let _ = inner.dial(&device.id, &address, port).await;
            });
        }
    }
}

#[tauri::command]
fn devices_status(devices: State<'_, Devices>) -> Status {
    devices.0.status()
}

#[tauri::command]
async fn devices_start(app: AppHandle, devices: State<'_, Devices>) -> AppResult<Status> {
    devices.0.start().await?;
    if !super::is_enabled(&app, ID) {
        devices.0.stop();
        return Err(AppError::ModuleDisabled);
    }
    devices.0.store.set_on(true)?;
    Ok(devices.0.status())
}

#[tauri::command]
fn devices_stop(devices: State<'_, Devices>) -> AppResult<()> {
    devices.0.stop();
    devices.0.store.set_on(false)
}

/// Take new devices for a while, or no more.
#[tauri::command]
fn devices_add(devices: State<'_, Devices>, on: bool) -> AppResult<()> {
    if on && !devices.0.is_on() {
        return Err(failed("Сначала включите связь"));
    }
    devices.0.notice.lock().expect("notice lock").take();
    *devices.0.adding.lock().expect("adding lock") = on.then(|| Instant::now() + ADDING);
    if !on {
        devices.0.pairing.lock().expect("pairing lock").take();
    }
    Ok(())
}

#[tauri::command]
async fn devices_connect(devices: State<'_, Devices>, id: String) -> AppResult<()> {
    devices.0.connect(&id).await
}

#[tauri::command]
fn devices_confirm(devices: State<'_, Devices>) -> AppResult<()> {
    let mut pairing = devices.0.pairing.lock().expect("pairing lock");
    let pairing = pairing
        .as_mut()
        .ok_or_else(|| failed("Устройство закрыло связь"))?;
    pairing.confirmed = true;
    let _ = pairing.confirm.try_send(());
    Ok(())
}

/// The codes differ: dropping the pairing ends its connection.
#[tauri::command]
fn devices_refuse(devices: State<'_, Devices>) {
    devices.0.pairing.lock().expect("pairing lock").take();
}

#[tauri::command]
fn devices_allow(
    devices: State<'_, Devices>,
    id: String,
    right: Right,
    allowed: bool,
) -> AppResult<()> {
    devices.0.store.allow(&id, right, allowed)?;
    devices.0.hold_senses();
    Ok(())
}

#[tauri::command]
fn devices_forget(devices: State<'_, Devices>, id: String) -> AppResult<()> {
    devices.0.forget(&id)
}

/// The new name is announced from now on, and told at the next meeting.
#[tauri::command]
async fn devices_rename(devices: State<'_, Devices>, name: String) -> AppResult<()> {
    devices.0.store.set_name(discovery::clean_name(&name))?;
    if devices.0.is_on() {
        devices.0.stop();
        devices.0.start().await?;
    }
    Ok(())
}

#[tauri::command]
async fn devices_ask(devices: State<'_, Devices>, id: String, action: Action) -> AppResult<Value> {
    devices.0.ask(&id, action).await
}

/// Android: what is still needed; with `open`, the system's page for it.
#[tauri::command]
async fn devices_settings(app: AppHandle, open: Option<String>) -> AppResult<Needs> {
    #[cfg(target_os = "android")]
    return crate::mobile_node::device_settings(&app, open.as_deref());
    #[cfg(not(target_os = "android"))]
    {
        let _ = (app, open);
        Ok(Needs::default())
    }
}
