//! Linux: BlueZ (system bus), PipeWire/PulseAudio (pactl), media players
//! (MPRIS), notifications and the tray (StatusNotifierItem) on the session bus.
//! Only freedesktop standards, so it runs on any distribution and desktop.

mod banner;
pub(crate) use banner::available as banner_available;

use std::collections::HashMap;
use std::path::PathBuf;
use std::process::Command;

use zbus::blocking::Connection;
use zbus::zvariant::{OwnedObjectPath, OwnedValue, Value};

use super::{Action, Device, Entry, OnAction, Res, TrayModel, TrayUpdate};
use crate::state::{AudioMode, Caps};

pub const CAPS: Caps = Caps {
    connect: true,
    aap: true,
    audio_mode: true,
};

const BLUEZ: &str = "org.bluez";
const ADAPTER: &str = "org.bluez.Adapter1";
const DEVICE: &str = "org.bluez.Device1";
const BATTERY: &str = "org.bluez.Battery1";

/// Turn a BlueZ error into something a person can act on.
pub fn explain(err: impl std::fmt::Display) -> String {
    let msg = err.to_string();
    let hint = if msg.contains("br-connection-profile-unavailable") {
        "Le profil audio Bluetooth n'est pas disponible : vérifie que pipewire-pulse et wireplumber tournent."
    } else if msg.contains("le-connection")
        || msg.contains("page-timeout")
        || msg.contains("Page Timeout")
        || msg.contains("Host is down")
    {
        "Les AirPods ne répondent pas : ouvre le boîtier près du PC. Vérifie qu’ils ne sont pas déjà connectés à un autre appareil."
    } else if msg.contains("AuthenticationFailed")
        || msg.contains("AuthenticationRejected")
        || msg.contains("AuthenticationCanceled")
    {
        "Remets les AirPods en mode appairage. Quand le voyant clignote en blanc, réessaie."
    } else if msg.contains("AlreadyConnected") {
        return "Déjà connectés.".into();
    } else {
        return msg;
    };
    format!("{msg}\n{hint}")
}

// ------------------------------------------------------------------ BlueZ

type Props = HashMap<String, OwnedValue>;

fn get_bool(p: &Props, k: &str) -> bool {
    p.get(k).and_then(|v| v.downcast_ref::<bool>().ok()).unwrap_or(false)
}
fn get_str(p: &Props, k: &str) -> Option<String> {
    p.get(k).and_then(|v| v.downcast_ref::<&str>().ok()).map(String::from)
}

pub struct Bt {
    conn: Connection,
    discovery: std::cell::RefCell<Option<String>>,
}

impl Bt {
    pub fn new() -> Res<Self> {
        Ok(Self {
            conn: Connection::system().map_err(explain)?,
            discovery: Default::default(),
        })
    }

    /// React immediately to BlueZ transitions. The regular snapshot remains
    /// authoritative and also covers an unavailable or restarted system bus.
    pub fn watch_connections(&self, wake: impl Fn() + Send + 'static) -> zbus::Result<()> {
        let rule = zbus::MatchRule::builder()
            .msg_type(zbus::message::Type::Signal)
            .sender(BLUEZ)?
            .interface("org.freedesktop.DBus.Properties")?
            .member("PropertiesChanged")?
            .add_arg(DEVICE)?
            .build();
        let events = zbus::blocking::MessageIterator::for_match_rule(rule, &self.conn, Some(32))?;
        std::thread::spawn(move || {
            for event in events {
                let Ok(msg) = event else { break };
                if let Ok((_, changed, invalidated)) = msg.body().deserialize::<(String, Props, Vec<String>)>()
                    && (changed.contains_key("Connected") || invalidated.iter().any(|k| k == "Connected"))
                {
                    wake();
                }
            }
        });
        Ok(())
    }

    fn objects(&self) -> Res<HashMap<OwnedObjectPath, HashMap<String, Props>>> {
        let om = zbus::blocking::fdo::ObjectManagerProxy::builder(&self.conn)
            .destination(BLUEZ)
            .and_then(|b| b.path("/"))
            .and_then(|b| b.build())
            .map_err(explain)?;
        let objs = om.get_managed_objects().map_err(explain)?;
        Ok(objs
            .into_iter()
            .map(|(path, ifaces)| (path, ifaces.into_iter().map(|(k, v)| (k.to_string(), v)).collect()))
            .collect())
    }

    fn call<B>(&self, path: &str, iface: &str, method: &str, body: &B) -> Res<()>
    where
        B: serde::Serialize + zbus::zvariant::DynamicType,
    {
        self.conn
            .call_method(Some(BLUEZ), path, Some(iface), method, body)
            .map(|_| ())
            .map_err(explain)
    }

    fn set_prop(&self, path: &str, iface: &str, name: &str, value: Value<'_>) -> Res<()> {
        self.call(path, "org.freedesktop.DBus.Properties", "Set", &(iface, name, value))
    }

    pub fn devices(&self) -> Res<Vec<Device>> {
        let mut out = Vec::new();
        for (path, ifaces) in self.objects()? {
            let Some(d) = ifaces.get(DEVICE) else { continue };
            // Without "Name", Alias is only the address: treat it as unnamed.
            let name = if d.contains_key("Name") {
                get_str(d, "Alias").or_else(|| get_str(d, "Name")).unwrap_or_default()
            } else {
                String::new()
            };
            let class = d.get("Class").and_then(|v| v.downcast_ref::<u32>().ok()).unwrap_or(0);
            let icon = get_str(d, "Icon").unwrap_or_default();
            let audio = (class >> 8) & 0x1f == 0x04 || icon.starts_with("audio");
            out.push(Device {
                mac: get_str(d, "Address").unwrap_or_default(),
                apple: super::looks_apple(&name)
                    || audio && get_str(d, "Modalias").is_some_and(|m| m.to_lowercase().starts_with("bluetooth:v004c")),
                audio,
                connected: get_bool(d, "Connected"),
                paired: get_bool(d, "Paired"),
                battery: ifaces
                    .get(BATTERY)
                    .and_then(|b| b.get("Percentage"))
                    .and_then(|v| v.downcast_ref::<u8>().ok()),
                rssi: d.get("RSSI").and_then(|v| v.downcast_ref::<i16>().ok()),
                name,
                path: path.to_string(),
            });
        }
        Ok(out)
    }

    pub fn device(&self, mac: &str) -> Res<Option<Device>> {
        Ok(self
            .devices()?
            .into_iter()
            .filter(|d| d.mac.eq_ignore_ascii_case(mac))
            .min_by_key(|d| (!d.connected, !d.paired, d.path.clone())))
    }

    fn powered_adapter(&self) -> Res<String> {
        self.objects()?
            .into_iter()
            .filter(|(_, i)| i.get(ADAPTER).is_some_and(|p| get_bool(p, "Powered")))
            .map(|(path, _)| path.to_string())
            .min()
            .ok_or_else(|| "Active le Bluetooth dans les paramètres du système, puis relance la recherche.".into())
    }

    fn known(&self, mac: &str) -> Res<Device> {
        self.device(mac)?
            .ok_or_else(|| "Appareil inconnu de BlueZ : appaire-le d'abord.".to_string())
    }

    pub fn connect(&self, mac: &str) -> Res<()> {
        let d = self.known(mac)?;
        self.call(&d.path, DEVICE, "Connect", &())
    }

    pub fn disconnect(&self, mac: &str) -> Res<()> {
        let d = self.known(mac)?;
        self.call(&d.path, DEVICE, "Disconnect", &())
    }

    pub fn pair_and_connect(&self, mac: &str) -> Res<Device> {
        let d = self.known(mac)?;
        if !d.paired {
            self.call(&d.path, DEVICE, "Pair", &())?;
        }
        self.set_prop(&d.path, DEVICE, "Trusted", Value::from(true))?;
        if !self.known(mac)?.connected {
            self.call(&d.path, DEVICE, "Connect", &())?;
        }
        Ok(d)
    }

    pub fn remove(&self, mac: &str) -> Res<()> {
        let d = self.known(mac)?;
        let (adapter, _) = d.path.rsplit_once('/').ok_or("Chemin Bluetooth invalide")?;
        let path = zbus::zvariant::ObjectPath::try_from(d.path.as_str()).map_err(explain)?;
        self.call(adapter, ADAPTER, "RemoveDevice", &(path,))
    }

    pub fn start_discovery(&self) -> Res<()> {
        if self.discovery.borrow().is_some() {
            return Ok(());
        }
        let adapter = self.powered_adapter()?;
        let mut filter: HashMap<&str, Value> = HashMap::new();
        filter.insert("Transport", Value::from("auto"));
        self.call(&adapter, ADAPTER, "SetDiscoveryFilter", &(filter,))?;
        self.call(&adapter, ADAPTER, "StartDiscovery", &())?;
        self.discovery.replace(Some(adapter));
        Ok(())
    }

    pub fn stop_discovery(&self) -> Res<()> {
        let Some(adapter) = self.discovery.take() else {
            return Ok(());
        };
        match self.call(&adapter, ADAPTER, "StopDiscovery", &()) {
            Err(e) if e.contains("No discovery started") => Ok(()),
            r => r,
        }
    }
}

// ------------------------------------------------------------------ PipeWire / PulseAudio

/// What `pactl` offers here: JSON output (recent versions), plain text only
/// (PulseAudio before 16, older PipeWire), or no pactl at all.
#[derive(Clone, Copy, PartialEq, Debug)]
enum Pactl {
    Json,
    Text,
    Missing,
}

fn pactl_mode() -> Pactl {
    static MODE: std::sync::OnceLock<Pactl> = std::sync::OnceLock::new();
    if let Some(mode) = MODE.get() {
        return *mode;
    }
    let json = Command::new("pactl").args(["-f", "json", "info"]).output();
    let mode = match json {
        Err(_) => Pactl::Missing,
        Ok(o) if o.status.success() && serde_json::from_slice::<serde_json::Value>(&o.stdout).is_ok() => Pactl::Json,
        Ok(_)
            if Command::new("pactl")
                .arg("info")
                .output()
                .is_ok_and(|o| o.status.success()) =>
        {
            Pactl::Text
        }
        Ok(_) => Pactl::Missing,
    };
    // PipeWire may still be starting when the desktop opens the session.
    if mode != Pactl::Missing {
        let _ = MODE.set(mode);
    }
    mode
}

/// Choosing the output and lowering the volume need pactl.
pub fn audio_available() -> bool {
    pactl_mode() != Pactl::Missing
}

fn pactl_json(args: &[&str]) -> Vec<serde_json::Value> {
    Command::new("pactl")
        .args(["-f", "json"])
        .args(args)
        .output()
        .ok()
        .and_then(|o| serde_json::from_slice(&o.stdout).ok())
        .unwrap_or_default()
}

fn pactl_text(args: &[&str]) -> String {
    Command::new("pactl")
        .env("LC_ALL", "C")
        .args(args)
        .output()
        .map(|o| String::from_utf8_lossy(&o.stdout).into_owned())
        .unwrap_or_default()
}

fn pactl(args: &[&str]) -> bool {
    Command::new("pactl")
        .args(args)
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::null())
        .status()
        .is_ok_and(|s| s.success())
}

fn mac_of(obj: &serde_json::Value) -> String {
    let p = &obj["properties"];
    p["api.bluez5.address"]
        .as_str()
        .or(p["device.string"].as_str())
        .unwrap_or("")
        .to_uppercase()
}

fn find(kind: &str, mac: &str) -> Option<serde_json::Value> {
    let mac = mac.to_uppercase();
    pactl_json(&["list", kind])
        .into_iter()
        .find(|o| mac_of(o) == mac && !o["name"].as_str().unwrap_or("").ends_with(".monitor"))
}

/// Name of the card / sink / source of these AirPods in `pactl list short` output.
/// Bluetooth names embed the address with underscores (bluez_card.AA_BB_…).
fn short_name(list: &str, mac: &str) -> Option<String> {
    let mac = mac.to_uppercase().replace(':', "_");
    list.lines()
        .filter_map(|l| l.split('\t').nth(1))
        .find(|n| n.to_uppercase().contains(&mac) && !n.ends_with(".monitor"))
        .map(String::from)
}

/// Highest channel volume (%) of `sink` in `pactl list sinks` output.
fn text_volume(list: &str, sink: &str) -> Option<u32> {
    let mut lines = list.lines().skip_while(|l| l.trim() != format!("Name: {sink}"));
    lines.next()?;
    let line = lines
        .take_while(|l| !l.starts_with("Sink #"))
        .find(|l| l.trim_start().starts_with("Volume:"))?;
    line.split_whitespace()
        .filter_map(|w| w.strip_suffix('%')?.parse::<u32>().ok())
        .max()
}

fn name_of(kind: &str, mac: &str) -> Option<String> {
    match pactl_mode() {
        Pactl::Json => find(kind, mac).and_then(|o| o["name"].as_str().map(String::from)),
        Pactl::Text => short_name(&pactl_text(&["list", "short", kind]), mac),
        Pactl::Missing => None,
    }
}

fn profile_names(mode: AudioMode) -> &'static [&'static str] {
    match mode {
        AudioMode::Music => &["a2dp-sink", "a2dp_sink"],
        AudioMode::Call => &[
            "headset-head-unit",
            "headset_head_unit",
            "handsfree_head_unit",
            "handsfree-head-unit",
        ],
    }
}

fn profile_for(card: &serde_json::Value, mode: AudioMode) -> Option<&str> {
    let names = profile_names(mode);
    card["profiles"]
        .as_object()?
        .iter()
        .filter(|(name, p)| {
            names.iter().any(|prefix| name.starts_with(prefix))
                && p["available"].as_bool() != Some(false)
                && p["available"] != "no"
        })
        .max_by_key(|(name, p)| {
            (
                card["active_profile"].as_str() == Some(name.as_str()),
                names.contains(&name.as_str()),
                p["priority"].as_u64().unwrap_or_default(),
            )
        })
        .map(|(name, _)| name.as_str())
}

/// Put the AirPods card in the wanted profile and make it the default output (and input for calls).
pub fn apply_audio(mac: &str, mode: AudioMode) -> bool {
    if pactl_mode() == Pactl::Missing {
        return false;
    }
    let wait = || std::thread::sleep(std::time::Duration::from_millis(500));
    let mut card = None;
    for _ in 0..16 {
        card = name_of("cards", mac);
        if card.is_some() {
            break;
        }
        wait();
    }
    let Some(card) = card else { return false };
    if pactl_mode() == Pactl::Json {
        let info = find("cards", mac).unwrap_or_default();
        let Some(profile) = profile_for(&info, mode) else {
            return false;
        };
        if info["active_profile"].as_str() != Some(profile) && !pactl(&["set-card-profile", &card, profile]) {
            return false;
        }
    } else if !profile_names(mode)
        .iter()
        .any(|p| pactl(&["set-card-profile", &card, p]))
    {
        return false;
    }
    for _ in 0..10 {
        if let Some(sink) = name_of("sinks", mac) {
            let source = (mode == AudioMode::Call).then(|| name_of("sources", mac)).flatten();
            if (mode == AudioMode::Music || source.is_some())
                && pactl(&["set-default-sink", &sink])
                && source.is_none_or(|src| pactl(&["set-default-source", &src]))
            {
                return true;
            }
        }
        wait();
    }
    false
}

/// Current volume (%) of the AirPods output, with the sink name.
pub fn sink_volume(mac: &str) -> Option<(String, u32)> {
    match pactl_mode() {
        Pactl::Json => {
            let sink = find("sinks", mac)?;
            let percent = sink["volume"]
                .as_object()?
                .values()
                .filter_map(|c| c["value_percent"].as_str()?.trim_end_matches('%').parse::<u32>().ok())
                .max()?;
            Some((sink["name"].as_str()?.to_string(), percent))
        }
        Pactl::Text => {
            let sink = name_of("sinks", mac)?;
            let percent = text_volume(&pactl_text(&["list", "sinks"]), &sink)?;
            Some((sink, percent))
        }
        Pactl::Missing => None,
    }
}

pub fn set_sink_volume(sink: &str, percent: u32) {
    pactl(&["set-sink-volume", sink, &format!("{percent}%")]);
}

// ------------------------------------------------------------------ session bus

/// Media players, notifications: the user's session.
pub struct Desktop {
    conn: Connection,
}

impl Desktop {
    pub fn new() -> Res<Self> {
        Ok(Self {
            conn: Connection::session().map_err(explain)?,
        })
    }

    /// Media players (MPRIS) that are playing right now.
    pub fn playing_players(&self) -> Vec<String> {
        let conn = &self.conn;
        let Some(names) = zbus::blocking::fdo::DBusProxy::new(conn)
            .ok()
            .and_then(|p| p.list_names().ok())
        else {
            return Vec::new();
        };
        names
            .into_iter()
            .map(|n| n.to_string())
            .filter(|n| n.starts_with("org.mpris.MediaPlayer2."))
            .filter(|n| {
                conn.call_method(
                    Some(n.as_str()),
                    "/org/mpris/MediaPlayer2",
                    Some("org.freedesktop.DBus.Properties"),
                    "Get",
                    &("org.mpris.MediaPlayer2.Player", "PlaybackStatus"),
                )
                .ok()
                .and_then(|m| m.body().deserialize::<OwnedValue>().ok())
                .and_then(|v| v.downcast_ref::<&str>().ok().map(|s| s == "Playing"))
                .unwrap_or(false)
            })
            .collect()
    }

    /// `method` is "Pause" or "Play".
    pub fn player_command(&self, player: &str, method: &str) {
        let _ = self.conn.call_method(
            Some(player),
            "/org/mpris/MediaPlayer2",
            Some("org.mpris.MediaPlayer2.Player"),
            method,
            &(),
        );
    }

    /// Plasma advertises its Do Not Disturb state through the notification server.
    pub fn inhibited(&self) -> bool {
        self.conn
            .call_method(
                Some("org.freedesktop.Notifications"),
                "/org/freedesktop/Notifications",
                Some("org.freedesktop.DBus.Properties"),
                "Get",
                &("org.freedesktop.Notifications", "Inhibited"),
            )
            .ok()
            .and_then(|m| m.body().deserialize::<OwnedValue>().ok())
            .and_then(|v| bool::try_from(v).ok())
            .unwrap_or(false)
    }

    pub fn notify(&self, replaces: u32, summary: &str, body: &str, icon: &str) -> u32 {
        let hints = HashMap::from([("desktop-entry", Value::from("podlink"))]);
        let body = body.replace('&', "&amp;").replace('<', "&lt;").replace('>', "&gt;");
        self.conn
            .call_method(
                Some("org.freedesktop.Notifications"),
                "/org/freedesktop/Notifications",
                Some("org.freedesktop.Notifications"),
                "Notify",
                &(
                    "PodLink",
                    replaces,
                    icon,
                    summary,
                    body,
                    Vec::<&str>::new(),
                    hints,
                    5000i32,
                ),
            )
            .ok()
            .and_then(|m| m.body().deserialize::<u32>().ok())
            .unwrap_or(0)
    }
}

// ------------------------------------------------------------------ files and processes

fn home() -> PathBuf {
    PathBuf::from(std::env::var_os("HOME").unwrap_or_default())
}

fn xdg_config() -> PathBuf {
    std::env::var_os("XDG_CONFIG_HOME")
        .map(PathBuf::from)
        .unwrap_or_else(|| home().join(".config"))
}

pub fn config_dir() -> PathBuf {
    xdg_config().join("podlink")
}

/// Private per-user directory for the daemon's socket and lock.
pub fn runtime_dir() -> PathBuf {
    if let Some(d) = std::env::var_os("XDG_RUNTIME_DIR").filter(|d| !d.is_empty()) {
        return PathBuf::from(d);
    }
    // No systemd-logind (some minimal distributions). Not /tmp: another user
    // could create the directory first. The config directory is ours.
    let dir = config_dir();
    let _ = std::fs::create_dir_all(&dir);
    use std::os::unix::fs::PermissionsExt;
    let _ = std::fs::set_permissions(&dir, std::fs::Permissions::from_mode(0o700));
    dir
}

/// Start a child in its own session, detached from the caller's terminal.
pub fn detach(c: &mut Command) {
    use std::os::unix::process::CommandExt;
    // SAFETY: setsid is async-signal-safe.
    unsafe {
        c.pre_exec(|| {
            libc::setsid();
            Ok(())
        });
    }
}

const DESKTOP_ENTRY: &str = "[Desktop Entry]
Type=Application
Name=PodLink
GenericName=AirPods
Comment=Connecter et régler ses AirPods
Exec={exec}
Icon={icon}
Categories=AudioVideo;Audio;
StartupWMClass=podlink
Keywords=bluetooth;casque;écouteurs;anc;transparence;
StartupNotify=false
";

fn desktop_exec(path: &std::path::Path, command: &str) -> String {
    let mut quoted = String::new();
    for c in path.to_string_lossy().chars() {
        match c {
            '"' | '$' | '\x60' => quoted.push_str(r"\\"),
            '\\' => {
                quoted.push_str(r"\\\\");
                continue;
            }
            '%' => quoted.push('%'),
            _ => {}
        }
        quoted.push(c);
    }
    format!(r#""{quoted}" {command}"#)
}

fn desktop_entry(bin: &std::path::Path, command: &str) -> String {
    let exec = desktop_exec(bin, command);
    let icon = icon_path();
    let icon = if icon.exists() {
        icon.display().to_string()
    } else {
        "audio-headphones".into()
    };
    let mut entry = DESKTOP_ENTRY.replace("{exec}", &exec).replace("{icon}", &icon);
    if command == "ui" {
        let toggle = desktop_exec(bin, "toggle");
        entry.push_str(&format!("Actions=Toggle;\n\n[Desktop Action Toggle]\nName=Connecter ou déconnecter les AirPods\nExec={toggle}\nIcon=audio-headphones\n"));
    }
    entry
}

fn autostart_path() -> PathBuf {
    xdg_config().join("autostart").join("podlink.desktop")
}

fn data_dir() -> PathBuf {
    std::env::var_os("XDG_DATA_HOME")
        .map(PathBuf::from)
        .unwrap_or_else(|| home().join(".local/share"))
}

fn icon_path() -> PathBuf {
    data_dir().join("icons/hicolor/128x128/apps/podlink.png")
}

pub fn autostart_enabled() -> bool {
    autostart_path().exists()
}

pub fn set_autostart(on: bool) -> Res<()> {
    let path = autostart_path();
    if on {
        let exe = crate::state::self_exe();
        std::fs::create_dir_all(path.parent().unwrap()).map_err(|e| e.to_string())?;
        std::fs::write(&path, desktop_entry(&exe, "daemon --silent")).map_err(|e| e.to_string())
    } else {
        match std::fs::remove_file(&path) {
            Err(e) if e.kind() != std::io::ErrorKind::NotFound => Err(e.to_string()),
            _ => Ok(()),
        }
    }
}

/// Where `install` puts the program.
pub fn installed_bin() -> PathBuf {
    home().join(".local/bin/podlink")
}

/// The desktop folder, in the user's language (xdg-user-dir), if there is one.
fn desktop_shortcut() -> Option<PathBuf> {
    let dir = Command::new("xdg-user-dir")
        .arg("DESKTOP")
        .output()
        .ok()
        .map(|o| PathBuf::from(String::from_utf8_lossy(&o.stdout).trim()))
        .filter(|d| d.is_dir() && *d != home())
        .or_else(|| Some(home().join("Desktop")).filter(|d| d.is_dir()))?;
    Some(dir.join("podlink.desktop"))
}

/// Copy the binary to ~/.local/bin, add the menu entry, desktop icon and autostart.
pub fn install() -> Res<PathBuf> {
    let bin = installed_bin();
    let first_install = !bin.exists();
    let enable = first_install || autostart_enabled();
    let exe = std::env::current_exe().map_err(|e| e.to_string())?;
    std::fs::create_dir_all(bin.parent().unwrap()).map_err(|e| e.to_string())?;
    if exe != bin {
        // Replace atomically so a running daemon keeps its old inode.
        let tmp = bin.with_extension("new");
        std::fs::copy(&exe, &tmp).map_err(|e| e.to_string())?;
        std::fs::rename(&tmp, &bin).map_err(|e| e.to_string())?;
    }
    let icon = icon_path();
    std::fs::create_dir_all(icon.parent().unwrap()).map_err(|e| e.to_string())?;
    std::fs::write(&icon, png(128, &super::app_icon(128))).map_err(|e| e.to_string())?;
    let apps = data_dir().join("applications");
    std::fs::create_dir_all(&apps).map_err(|e| e.to_string())?;
    let entry = desktop_entry(&bin, "ui");
    std::fs::write(apps.join("podlink.desktop"), &entry).map_err(|e| e.to_string())?;
    if let Some(link) = desktop_shortcut().filter(|link| first_install || link.exists()) {
        use std::os::unix::fs::PermissionsExt;
        // Desktops only launch shortcuts that are executable (and, on GNOME, trusted).
        if std::fs::write(&link, &entry).is_ok() {
            let _ = std::fs::set_permissions(&link, std::fs::Permissions::from_mode(0o755));
            let _ = Command::new("gio")
                .args(["set", &link.display().to_string(), "metadata::trusted", "true"])
                .stderr(std::process::Stdio::null())
                .status();
        }
    }
    if enable {
        let autostart = autostart_path();
        std::fs::create_dir_all(autostart.parent().unwrap()).map_err(|e| e.to_string())?;
        std::fs::write(&autostart, desktop_entry(&bin, "daemon --silent")).map_err(|e| e.to_string())?;
    }
    Ok(bin)
}

pub fn uninstall() -> Res<()> {
    for p in [
        Some(installed_bin()),
        Some(data_dir().join("applications/podlink.desktop")),
        Some(icon_path()),
        Some(autostart_path()),
        desktop_shortcut(),
    ]
    .into_iter()
    .flatten()
    {
        if let Err(e) = std::fs::remove_file(&p)
            && e.kind() != std::io::ErrorKind::NotFound
        {
            return Err(format!("{} : {e}", p.display()));
        }
    }
    Ok(())
}

fn png(size: u32, rgba: &[u8]) -> Vec<u8> {
    png_rect(size, size, rgba)
}

/// Minimal PNG encoder (stored deflate blocks): enough for an icon file.
pub fn png_rect(width: u32, height: u32, rgba: &[u8]) -> Vec<u8> {
    fn crc(data: &[u8]) -> u32 {
        let mut c = 0xffff_ffffu32;
        for &b in data {
            c ^= b as u32;
            for _ in 0..8 {
                c = if c & 1 != 0 { 0xedb8_8320 ^ (c >> 1) } else { c >> 1 };
            }
        }
        !c
    }
    fn chunk(out: &mut Vec<u8>, kind: &[u8], data: &[u8]) {
        out.extend((data.len() as u32).to_be_bytes());
        let start = out.len();
        out.extend(kind);
        out.extend(data);
        let c = crc(&out[start..]);
        out.extend(c.to_be_bytes());
    }
    let mut raw = Vec::new();
    for row in rgba.chunks(width as usize * 4) {
        raw.push(0); // no filter
        raw.extend(row);
    }
    let mut z = vec![0x78, 0x01];
    for (i, block) in raw.chunks(65535).enumerate() {
        let last = (i + 1) * 65535 >= raw.len();
        z.push(last as u8);
        z.extend((block.len() as u16).to_le_bytes());
        z.extend((!(block.len() as u16)).to_le_bytes());
        z.extend(block);
    }
    let (mut a, mut b) = (1u32, 0u32);
    for &x in &raw {
        a = (a + x as u32) % 65521;
        b = (b + a) % 65521;
    }
    z.extend(((b << 16) | a).to_be_bytes());
    let mut ihdr = Vec::new();
    ihdr.extend(width.to_be_bytes());
    ihdr.extend(height.to_be_bytes());
    ihdr.extend([8, 6, 0, 0, 0]);
    let mut out = vec![0x89, b'P', b'N', b'G', b'\r', b'\n', 0x1a, b'\n'];
    chunk(&mut out, b"IHDR", &ihdr);
    chunk(&mut out, b"IDAT", &z);
    chunk(&mut out, b"IEND", &[]);
    out
}

/// Nothing to open: pairing happens in PodLink itself on Linux.
pub fn open_bluetooth_settings() {}

/// Linux reads the battery of each bud over AAP.
pub fn ble_battery() -> Option<crate::aap::AdvBattery> {
    None
}

// ------------------------------------------------------------------ tray

struct Tray {
    model: TrayModel,
    on_action: OnAction,
}

impl ksni::Tray for Tray {
    fn id(&self) -> String {
        "podlink".into()
    }
    fn title(&self) -> String {
        self.model.title.clone()
    }
    fn category(&self) -> ksni::Category {
        ksni::Category::Hardware
    }
    fn icon_name(&self) -> String {
        "audio-headphones".into()
    }
    fn icon_pixmap(&self) -> Vec<ksni::Icon> {
        // ARGB32, network byte order.
        [22u32, 32, 48]
            .into_iter()
            .map(|size| {
                let data = super::app_icon(size)
                    .chunks(4)
                    .flat_map(|p| [p[3], p[0], p[1], p[2]])
                    .collect();
                ksni::Icon {
                    width: size as i32,
                    height: size as i32,
                    data,
                }
            })
            .collect()
    }
    fn status(&self) -> ksni::Status {
        if self.model.active {
            ksni::Status::Active
        } else {
            ksni::Status::Passive
        }
    }
    fn tool_tip(&self) -> ksni::ToolTip {
        ksni::ToolTip {
            title: self.model.title.clone(),
            description: self.model.tooltip.clone(),
            icon_name: "audio-headphones".into(),
            icon_pixmap: Vec::new(),
        }
    }
    fn activate(&mut self, _x: i32, _y: i32) {
        (self.on_action)(Action::Window);
    }
    fn secondary_activate(&mut self, _x: i32, _y: i32) {
        (self.on_action)(Action::Cmd("toggle", String::new()));
    }
    fn menu(&self) -> Vec<ksni::MenuItem<Self>> {
        use ksni::menu::*;
        self.model
            .entries
            .iter()
            .map(|e| match e.clone() {
                Entry::Label(label) => StandardItem {
                    label,
                    enabled: false,
                    ..Default::default()
                }
                .into(),
                Entry::Separator => MenuItem::Separator,
                Entry::Item {
                    label,
                    icon,
                    checked: Some(checked),
                    action,
                } => CheckmarkItem {
                    label,
                    icon_name: icon.into(),
                    checked,
                    activate: Box::new(move |t: &mut Self| (t.on_action)(action.clone())),
                    ..Default::default()
                }
                .into(),
                Entry::Item {
                    label, icon, action, ..
                } => StandardItem {
                    label,
                    icon_name: icon.into(),
                    activate: Box::new(move |t: &mut Self| (t.on_action)(action.clone())),
                    ..Default::default()
                }
                .into(),
            })
            .collect()
    }
}

pub fn spawn_tray(model: TrayModel, on_action: OnAction) -> Option<TrayUpdate> {
    use ksni::blocking::TrayMethods;
    match (Tray { model, on_action }).spawn() {
        Ok(handle) => Some(Box::new(move |m: TrayModel| {
            handle.update(|t| t.model = m);
        })),
        Err(e) => {
            eprintln!("podlink: pas d'icône dans la barre des tâches ({e})");
            None
        }
    }
}

// ------------------------------------------------------------------ signals

/// Turn SIGTERM/SIGINT/SIGHUP into a call to `quit` (restores a lowered volume).
/// Must run before any thread exists so that they all inherit the mask.
pub fn on_terminate(quit: impl FnOnce() + Send + 'static) {
    // SAFETY: plain signal-mask calls on a local set.
    let set = unsafe {
        let mut set: libc::sigset_t = std::mem::zeroed();
        libc::sigemptyset(&mut set);
        for sig in [libc::SIGTERM, libc::SIGINT, libc::SIGHUP] {
            libc::sigaddset(&mut set, sig);
        }
        libc::pthread_sigmask(libc::SIG_BLOCK, &set, std::ptr::null_mut());
        set
    };
    std::thread::spawn(move || {
        let mut sig = 0;
        // SAFETY: waits on the set blocked above.
        unsafe { libc::sigwait(&set, &mut sig) };
        quit();
    });
}

/// Children inherit the daemon's blocked signals; start from a clean mask.
pub fn reset_signals() {
    // SAFETY: plain signal-mask calls on a local set.
    unsafe {
        let mut set: libc::sigset_t = std::mem::zeroed();
        libc::sigfillset(&mut set);
        libc::pthread_sigmask(libc::SIG_UNBLOCK, &set, std::ptr::null_mut());
    }
}

/// Nothing to do: a terminal-started process already has its console.
pub fn attach_console() {}

pub fn connection_banner(read: impl Fn() -> Option<(String, crate::state::Battery)>) -> Res<()> {
    banner::show(read).map_err(|e| e.to_string())
}

pub fn preview_banner(demo: bool) -> Res<()> {
    let st = if demo {
        crate::ui::demo_status()
    } else {
        crate::ipc::status()
            .filter(|s| s.connected)
            .ok_or("Connecte tes AirPods ou lance « podlink popup --demo ».")?
    };
    connection_banner(|| Some((st.display_name(), st.battery.clone())))
}

/// Inspect the current session without starting the daemon or changing routing.
pub fn diagnose() -> Res<()> {
    let devices = Bt::new()?.devices()?;
    println!(
        "BlueZ accessible · pactl {}",
        match pactl_mode() {
            Pactl::Json => "disponible (JSON)",
            Pactl::Text => "disponible (texte)",
            Pactl::Missing => "indisponible",
        }
    );
    if let Ok(desktop) = Desktop::new()
        && desktop.inhibited()
    {
        println!("Ne pas déranger actif · bandeau automatique suspendu");
    }
    if let Some(st) = crate::ipc::status() {
        println!(
            "Service actif · canal AAP {} · {}",
            if st.aap { "ouvert" } else { "fermé" },
            if st.banner_available && st.config.connection_banner {
                "bandeau Wayland"
            } else {
                "notifications système"
            }
        );
        crate::print_status(&st);
    } else {
        println!("Service PodLink arrêté ou inaccessible.");
    }
    let mut found = false;
    for d in devices.iter().filter(|d| d.apple && d.connected) {
        found = true;
        let card = find("cards", &d.mac);
        let profile = card
            .as_ref()
            .and_then(|c| c["active_profile"].as_str())
            .unwrap_or("inconnu");
        println!(
            "{} · profil {profile} · sortie {} · batterie BlueZ {}",
            d.name,
            if name_of("sinks", &d.mac).is_some() {
                "détectée"
            } else {
                "absente"
            },
            d.battery.map_or("inconnue".into(), |v| format!("{v} %"))
        );
    }
    if !found {
        println!("Aucun appareil Apple connecté.");
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::{short_name, text_volume};

    #[test]
    #[ignore = "Requires connected AirPods, pactl and a running daemon"]
    fn live_airpods() {
        let st = crate::ipc::status().expect("Service PodLink");
        let mac = st.config.mac.as_deref().unwrap();
        assert!(super::Bt::new().unwrap().known(mac).unwrap().connected);
        assert!(super::sink_volume(mac).is_some());
        assert!(st.connected && st.aap && st.battery.lowest_pod().is_some());
    }

    #[test]
    fn desktop_path_with_spaces_and_percent() {
        assert_eq!(
            super::desktop_exec(std::path::Path::new("/home/a b/100%/podlink"), "ui"),
            r#""/home/a b/100%%/podlink" ui"#
        );
    }

    #[test]
    fn profiles_prefer_active_codec_and_skip_unavailable() {
        let profiles = serde_json::json!({"profiles":{
            "a2dp-sink": {"available":true},
            "a2dp-sink-sbc": {"available":true},
            "headset-head-unit":{"available":false},
            "headset-head-unit-msbc":{"available":true}
        }, "active_profile":"a2dp-sink-sbc"});
        assert_eq!(
            super::profile_for(&profiles, super::AudioMode::Music),
            Some("a2dp-sink-sbc")
        );
        assert_eq!(
            super::profile_for(&profiles, super::AudioMode::Call),
            Some("headset-head-unit-msbc")
        );
        let pulse = serde_json::json!({"profiles":{"a2dp_sink":{},"handsfree_head_unit":{}}});
        assert_eq!(
            super::profile_for(&pulse, super::AudioMode::Call),
            Some("handsfree_head_unit")
        );
        assert_eq!(super::profile_for(&pulse, super::AudioMode::Music), Some("a2dp_sink"));
    }

    #[test]
    fn old_pactl_text_output() {
        let short = "1\talsa_output.pci-0000.analog-stereo\tmodule-alsa-card.c\ts16le 2ch 44100Hz\tSUSPENDED\n\
                     7\tbluez_sink.AA_BB_CC_DD_EE_FF.a2dp_sink\tmodule-bluez5-device.c\ts16le 2ch 44100Hz\tRUNNING\n\
                     8\tbluez_sink.AA_BB_CC_DD_EE_FF.a2dp_sink.monitor\tmodule-bluez5-device.c\ts16le 2ch\tIDLE\n";
        assert_eq!(
            short_name(short, "aa:bb:cc:dd:ee:ff").as_deref(),
            Some("bluez_sink.AA_BB_CC_DD_EE_FF.a2dp_sink")
        );
        assert_eq!(short_name(short, "11:22:33:44:55:66"), None);
        let long = "Sink #1\n\tName: alsa_output.pci-0000.analog-stereo\n\tVolume: front-left: 65536 / 100% / 0,00 dB\n\
                    Sink #7\n\tState: RUNNING\n\tName: bluez_sink.AA_BB_CC_DD_EE_FF.a2dp_sink\n\tDescription: AirPods\n\
                    \tVolume: front-left: 26214 /  40% / -23,88 dB,   front-right: 29491 /  45% / -20,81 dB\n";
        assert_eq!(text_volume(long, "bluez_sink.AA_BB_CC_DD_EE_FF.a2dp_sink"), Some(45));
        assert_eq!(text_volume(long, "alsa_output.pci-0000.analog-stereo"), Some(100));
        assert_eq!(text_volume(long, "missing"), None);
        assert_eq!(
            text_volume("Name: first\nSink #2\nName: second\nVolume: 90%", "first"),
            None
        );
    }
}
