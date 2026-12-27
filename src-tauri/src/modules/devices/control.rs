//! What a trusted device can see and do here, on each platform. Android does it
//! in `DeviceControl.kt`; Linux asks the players over MPRIS. Elsewhere there is
//! only the free part of `Info` so far.

use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::error::{AppError, AppResult};

#[derive(Clone, Debug, Default, Deserialize, Serialize)]
#[serde(default)]
pub struct Info {
    pub model: Option<String>,
    /// Percent.
    pub battery: Option<u8>,
    pub charging: bool,
    pub storage_free: Option<u64>,
    pub storage_total: Option<u64>,
}

/// The player that a command would reach: the one that plays, or the last one.
#[derive(Clone, Debug, Default, Deserialize, Serialize)]
#[serde(default)]
pub struct Media {
    /// The program. None when something plays and the system does not say what.
    pub app: Option<String>,
    pub title: Option<String>,
    pub artist: Option<String>,
    pub playing: bool,
    /// Seconds.
    pub position: Option<f64>,
    pub duration: Option<f64>,
    /// Percent.
    pub volume: Option<u8>,
}

#[derive(Clone, Copy, Debug, Deserialize, PartialEq, Serialize)]
#[serde(tag = "act", content = "value", rename_all = "snake_case")]
pub enum MediaCommand {
    Play,
    Pause,
    Next,
    Previous,
    /// To a second from the start.
    Seek(f64),
    /// In percent.
    Volume(u8),
}

/// A tab of the client: a section of the node, an offline package or a module.
#[derive(Clone, Debug, Default, Deserialize, Serialize)]
#[serde(default)]
pub struct Tab {
    pub id: u32,
    pub title: String,
    pub kind: String,
    /// On the screen of the device.
    pub shown: bool,
    /// Has no page now: it loads when shown.
    pub asleep: bool,
}

#[derive(Clone, Copy, Debug, Deserialize, PartialEq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum TabCommand {
    Show,
    Close,
}

/// What a device can do right now for whoever looks for it.
#[derive(Clone, Copy, Debug, Default, Deserialize, Serialize)]
#[serde(default)]
pub struct Senses {
    pub microphone: bool,
    pub camera: bool,
    pub speaker: bool,
}

/// Out loud on the device, whatever its volume.
#[derive(Clone, Debug, Deserialize, Serialize)]
#[serde(tag = "voice", rename_all = "snake_case")]
pub enum Voice {
    /// For half a minute.
    Ring,
    /// The next piece of what a person says: 16-bit mono at 16 kHz, base64.
    Say {
        sound: String,
    },
    Stop,
}

/// A question about what is around the device. Capturing starts with the first
/// one and ends by `stop`, or by itself when they no longer come. `after` is
/// `next` of the last answer.
#[derive(Clone, Copy, Debug, Deserialize, Serialize)]
#[serde(tag = "sense", rename_all = "snake_case")]
pub enum Sense {
    /// The sound since `after`: `rate`, `next` and `sound`, 16-bit mono.
    Listen {
        #[serde(default)]
        after: Option<u64>,
        #[serde(default)]
        stop: bool,
    },
    /// The last picture, if newer: `next`, `picture` (JPEG) and `turn`, the
    /// degrees to turn it clockwise.
    Look {
        #[serde(default)]
        after: u64,
        /// The camera on the side of the screen.
        #[serde(default)]
        front: bool,
        #[serde(default)]
        stop: bool,
    },
}

/// Blocking: called away from the async threads.
pub trait Control: Send + Sync {
    fn info(&self) -> AppResult<Info>;
    /// None when there is nothing to control.
    fn media(&self) -> AppResult<Option<Media>>;
    fn command(&self, command: MediaCommand) -> AppResult<()>;
    /// None where the client has no tabs to share.
    fn tabs(&self) -> AppResult<Option<Vec<Tab>>> {
        Ok(None)
    }
    fn tab_command(&self, _tab: u32, _command: TabCommand) -> AppResult<()> {
        Err(failed("На том устройстве вкладками пока нельзя управлять"))
    }
    /// Run a script in the page of a tab and return its value. `viewer` is who
    /// looks, for the device to tell its person.
    fn tab_run(&self, _tab: u32, _script: &str, _viewer: &str) -> AppResult<Value> {
        Err(failed("На том устройстве вкладками пока нельзя управлять"))
    }
    /// None where the client cannot share them.
    fn senses(&self) -> AppResult<Option<Senses>> {
        Ok(None)
    }
    /// `viewer` is told to the person of the device for as long as it goes on.
    fn sense(&self, _question: Sense, _viewer: &str) -> AppResult<Value> {
        Err(failed("То устройство пока не делится микрофоном и камерой"))
    }
    fn voice(&self, _voice: Voice, _viewer: &str) -> AppResult<()> {
        Err(failed("На том устройстве пока нельзя позвонить"))
    }
}

const MIRROR: &str = include_str!("mirror.js");

/// Ask the page of a tab what is in it, see `mirror.js`, which is put there at
/// the first question and again after the page has gone somewhere else.
pub fn mirror(control: &dyn Control, tab: u32, question: &Value, viewer: &str) -> AppResult<Value> {
    // JSON is an expression of JavaScript, these two characters included since 2019;
    // an older engine takes them for the end of a line.
    let question = question
        .to_string()
        .replace('\u{2028}', "\\u2028")
        .replace('\u{2029}', "\\u2029");
    let ask = format!("window.__NETSANCTUM_MIRROR__?.({question}) ?? null");
    let mut answer = control.tab_run(tab, &ask, viewer)?;
    if answer.is_null() {
        answer = control.tab_run(tab, &format!("{MIRROR}\n{ask}"), viewer)?;
    }
    let text = answer
        .as_str()
        .ok_or_else(|| failed("Страница ещё не готова"))?;
    let answer: Value = serde_json::from_str(text).map_err(failed)?;
    if answer.get("error").is_some() {
        return Err(failed("Эту вкладку уже смотрят с других устройств"));
    }
    Ok(answer)
}

/// Titles come from pages and other programs, and go into one message.
pub fn clip(text: &str) -> Option<String> {
    let text: String = text.chars().filter(|c| !c.is_control()).take(200).collect();
    let text = text.trim();
    (!text.is_empty()).then(|| text.to_owned())
}

fn failed(reason: impl std::fmt::Display) -> AppError {
    AppError::Internal(reason.to_string())
}

pub struct ThisDevice {
    #[cfg_attr(not(target_os = "android"), allow(dead_code))]
    pub app: tauri::AppHandle,
    #[cfg_attr(not(target_os = "linux"), allow(dead_code))]
    pub data_dir: std::path::PathBuf,
}

#[cfg(target_os = "android")]
impl Control for ThisDevice {
    fn info(&self) -> AppResult<Info> {
        crate::mobile_node::device_info(&self.app)
    }

    fn media(&self) -> AppResult<Option<Media>> {
        let mut media = crate::mobile_node::device_media(&self.app)?;
        if let Some(media) = &mut media {
            for text in [&mut media.app, &mut media.title, &mut media.artist] {
                *text = text.as_deref().and_then(clip);
            }
        }
        Ok(media)
    }

    fn command(&self, command: MediaCommand) -> AppResult<()> {
        crate::mobile_node::device_media_command(&self.app, command)
    }

    fn tabs(&self) -> AppResult<Option<Vec<Tab>>> {
        crate::mobile_node::device_tabs(&self.app).map(Some)
    }

    fn tab_command(&self, tab: u32, command: TabCommand) -> AppResult<()> {
        crate::mobile_node::device_tab_command(&self.app, tab, command)
    }

    fn tab_run(&self, tab: u32, script: &str, viewer: &str) -> AppResult<Value> {
        crate::mobile_node::device_tab_run(&self.app, tab, script, viewer)
    }

    fn senses(&self) -> AppResult<Option<Senses>> {
        crate::mobile_node::device_senses(&self.app).map(Some)
    }

    fn sense(&self, question: Sense, viewer: &str) -> AppResult<Value> {
        crate::mobile_node::device_sense(&self.app, question, viewer)
    }

    fn voice(&self, voice: Voice, viewer: &str) -> AppResult<()> {
        crate::mobile_node::device_voice(&self.app, voice, viewer)
    }
}

#[cfg(target_os = "linux")]
impl Control for ThisDevice {
    fn info(&self) -> AppResult<Info> {
        let (battery, charging) = linux::battery();
        let (storage_free, storage_total) = linux::storage(&self.data_dir);
        Ok(Info {
            model: None,
            battery,
            charging,
            storage_free,
            storage_total,
        })
    }

    fn media(&self) -> AppResult<Option<Media>> {
        Ok(linux::current(&linux::session_bus()?)?.map(|player| player.media))
    }

    fn command(&self, command: MediaCommand) -> AppResult<()> {
        linux::command(command)
    }
}

#[cfg(not(any(target_os = "android", target_os = "linux")))]
impl Control for ThisDevice {
    fn info(&self) -> AppResult<Info> {
        Ok(Info::default())
    }

    fn media(&self) -> AppResult<Option<Media>> {
        Ok(None)
    }

    fn command(&self, _: MediaCommand) -> AppResult<()> {
        Err(failed("На этом устройстве плеерами пока нельзя управлять"))
    }
}

/// Through GIO, which the client has with GTK already.
#[cfg(target_os = "linux")]
mod linux {
    use std::path::Path;

    use gtk::gio::prelude::*;
    use gtk::gio::{self, Cancellable, DBusCallFlags, DBusConnection};
    use gtk::glib::{Variant, VariantDict};

    use super::{Media, MediaCommand, clip, failed};
    use crate::error::AppResult;

    const PREFIX: &str = "org.mpris.MediaPlayer2.";
    const OBJECT: &str = "/org/mpris/MediaPlayer2";
    const PLAYER: &str = "org.mpris.MediaPlayer2.Player";
    const PROPERTIES: &str = "org.freedesktop.DBus.Properties";
    /// A player that hangs must not hold the answer.
    const TIMEOUT_MS: i32 = 700;

    pub struct Player {
        bus_name: String,
        track: Option<Variant>,
        pub media: Media,
    }

    pub fn session_bus() -> AppResult<DBusConnection> {
        gio::bus_get_sync(gio::BusType::Session, Cancellable::NONE).map_err(failed)
    }

    fn call(
        bus: &DBusConnection,
        name: &str,
        object: &str,
        interface: &str,
        method: &str,
        arguments: Option<&Variant>,
    ) -> AppResult<Variant> {
        bus.call_sync(
            Some(name),
            object,
            interface,
            method,
            arguments,
            None,
            DBusCallFlags::NO_AUTO_START,
            TIMEOUT_MS,
            Cancellable::NONE,
        )
        .map_err(failed)
    }

    fn look(bus: &DBusConnection, bus_name: String) -> Option<Player> {
        let all = call(
            bus,
            &bus_name,
            OBJECT,
            PROPERTIES,
            "GetAll",
            Some(&(PLAYER,).to_variant()),
        )
        .ok()?;
        let all = VariantDict::new(Some(&all.child_value(0)));
        let text = |key: &str| all.lookup_value(key, None)?.get::<String>();
        let status = text("PlaybackStatus")?;
        let metadata = VariantDict::new(all.lookup_value("Metadata", None).as_ref());
        // Players disagree on whether times are signed.
        let seconds = |value: Option<Variant>| {
            let value = value?;
            let micros = value
                .get::<i64>()
                .or_else(|| value.get::<u64>().and_then(|v| i64::try_from(v).ok()))?;
            (micros >= 0).then_some(micros as f64 / 1e6)
        };
        let artist = metadata
            .lookup_value("xesam:artist", None)
            .and_then(|v| v.get::<Vec<String>>())
            .map(|names| names.join(", "));
        let app = call(
            bus,
            &bus_name,
            OBJECT,
            PROPERTIES,
            "Get",
            Some(&("org.mpris.MediaPlayer2", "Identity").to_variant()),
        )
        .ok()
        .and_then(|v| v.child_value(0).as_variant()?.get::<String>());
        Some(Player {
            track: metadata.lookup_value("mpris:trackid", None),
            media: Media {
                app: clip(
                    app.as_deref()
                        .unwrap_or_else(|| bus_name.trim_start_matches(PREFIX)),
                ),
                title: metadata
                    .lookup_value("xesam:title", None)
                    .and_then(|v| clip(v.str()?)),
                artist: artist.as_deref().and_then(clip),
                playing: status == "Playing",
                position: seconds(all.lookup_value("Position", None)),
                duration: seconds(metadata.lookup_value("mpris:length", None)),
                volume: all
                    .lookup_value("Volume", None)
                    .and_then(|v| v.get::<f64>())
                    .map(|v| (v.clamp(0.0, 1.0) * 100.0).round() as u8),
            },
            bus_name,
        })
    }

    pub fn current(bus: &DBusConnection) -> AppResult<Option<Player>> {
        let names = call(
            bus,
            "org.freedesktop.DBus",
            "/org/freedesktop/DBus",
            "org.freedesktop.DBus",
            "ListNames",
            None,
        )?;
        let names: Vec<String> = names.child_value(0).get().unwrap_or_default();
        let mut idle = None;
        for name in names
            .into_iter()
            // playerctld repeats another player.
            .filter(|name| name.starts_with(PREFIX) && !name.ends_with(".playerctld"))
        {
            match look(bus, name) {
                Some(player) if player.media.playing => return Ok(Some(player)),
                Some(player) if idle.is_none() => idle = Some(player),
                _ => {}
            }
        }
        Ok(idle)
    }

    pub fn command(command: MediaCommand) -> AppResult<()> {
        let bus = session_bus()?;
        let player = current(&bus)?.ok_or_else(|| failed("Ничего не играет"))?;
        let send = |method: &str, arguments: Option<&Variant>| {
            call(&bus, &player.bus_name, OBJECT, PLAYER, method, arguments).map(drop)
        };
        match command {
            MediaCommand::Play => send("Play", None),
            MediaCommand::Pause => send("Pause", None),
            MediaCommand::Next => send("Next", None),
            MediaCommand::Previous => send("Previous", None),
            MediaCommand::Seek(seconds) => {
                let micros = (seconds.max(0.0) * 1e6) as i64;
                // Some players name the track with a string, against the standard.
                let track = player.track.as_ref().and_then(|v| {
                    gtk::glib::variant::ObjectPath::try_from(v.str()?.to_owned()).ok()
                });
                match (track, player.media.position) {
                    (Some(track), _) => send("SetPosition", Some(&(track, micros).to_variant())),
                    (None, Some(now)) => {
                        let by = micros - (now * 1e6) as i64;
                        send("Seek", Some(&(by,).to_variant()))
                    }
                    _ => Err(failed("Этот плеер не умеет перематывать")),
                }
            }
            MediaCommand::Volume(percent) => {
                let volume = f64::from(percent.min(100)) / 100.0;
                call(
                    &bus,
                    &player.bus_name,
                    OBJECT,
                    PROPERTIES,
                    "Set",
                    Some(&(PLAYER, "Volume", volume.to_variant()).to_variant()),
                )
                .map(drop)
            }
        }
    }

    pub fn battery() -> (Option<u8>, bool) {
        let supplies = std::fs::read_dir("/sys/class/power_supply");
        for supply in supplies.into_iter().flatten().flatten() {
            let read = |file: &str| {
                std::fs::read_to_string(supply.path().join(file))
                    .map(|text| text.trim().to_owned())
                    .ok()
            };
            // A mouse or a headset has a battery too, with the scope "Device".
            if read("type").as_deref() != Some("Battery")
                || read("scope").as_deref() == Some("Device")
            {
                continue;
            }
            if let Some(level) = read("capacity").and_then(|text| text.parse::<u8>().ok()) {
                let charging = matches!(read("status").as_deref(), Some("Charging" | "Full"));
                return (Some(level.min(100)), charging);
            }
        }
        (None, false)
    }

    pub fn storage(path: &Path) -> (Option<u64>, Option<u64>) {
        let info = gio::File::for_path(path)
            .query_filesystem_info("filesystem::free,filesystem::size", Cancellable::NONE);
        let read = |key: &str| {
            let info = info.as_ref().ok()?;
            info.has_attribute(key).then(|| info.attribute_uint64(key))
        };
        (read("filesystem::free"), read("filesystem::size"))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn commands_have_one_spelling() {
        let of = |command| serde_json::to_value::<MediaCommand>(command).unwrap();
        assert_eq!(of(MediaCommand::Next), serde_json::json!({"act": "next"}));
        assert_eq!(
            of(MediaCommand::Volume(40)),
            serde_json::json!({"act": "volume", "value": 40})
        );
        assert!(serde_json::from_str::<MediaCommand>(r#"{"act":"format"}"#).is_err());
    }

    #[test]
    fn titles_are_short_and_printable() {
        assert_eq!(clip(" a\nb "), Some("ab".into()));
        assert_eq!(clip("\u{0}"), None);
        assert_eq!(clip(&"я".repeat(500)).unwrap().chars().count(), 200);
    }

    /// The players of whoever runs it: `cargo test -- --ignored --nocapture players`
    #[cfg(target_os = "linux")]
    #[test]
    #[ignore = "asks the real session bus"]
    fn players_of_this_desktop() {
        let player = linux::current(&linux::session_bus().unwrap()).unwrap();
        println!("{:?}", player.map(|player| player.media));
        println!("{:?}", linux::battery());
        println!("{:?}", linux::storage(std::path::Path::new("/")));
    }
}
