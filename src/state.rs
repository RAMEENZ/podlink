//! State shared between the daemon, the tray, the window and the CLI
//! (sent as JSON over the local socket), plus the saved configuration.

use std::collections::BTreeMap;
use std::path::PathBuf;
use std::process::{Command, Stdio};

use serde::{Deserialize, Serialize};

use crate::platform::Device;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "lowercase")]
pub enum AudioMode {
    /// A2DP: best quality, no microphone.
    #[default]
    Music,
    /// HFP: microphone on, lower quality.
    Call,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default)]
pub struct Config {
    pub mac: Option<String>,
    pub name: Option<String>,
    pub audio_mode: AudioMode,
    /// Pause media when a pod leaves the ear.
    pub auto_pause: bool,
    /// Show a non-interactive battery card on compatible Wayland desktops.
    pub connection_banner: bool,
    /// Resume it when the pod is back.
    pub auto_resume: bool,
    /// Lower the volume while you speak (conversational awareness).
    pub duck_on_speech: bool,
    pub low_battery: u8,
    /// AirPods the user chose to forget: never adopted again on their own.
    pub forgotten: Vec<String>,
}

impl Default for Config {
    fn default() -> Self {
        Self {
            mac: None,
            name: None,
            audio_mode: AudioMode::Music,
            auto_pause: true,
            connection_banner: true,
            auto_resume: true,
            duck_on_speech: true,
            low_battery: 20,
            forgotten: Vec::new(),
        }
    }
}

pub fn config_path() -> PathBuf {
    crate::platform::config_dir().join("config.json")
}

impl Config {
    pub fn load() -> Self {
        Self::load_from(&config_path())
    }

    /// A damaged file is kept as `config.json.bak` rather than silently overwritten.
    fn load_from(path: &std::path::Path) -> Self {
        let Ok(bytes) = std::fs::read(path) else {
            return Self::default();
        };
        match serde_json::from_slice(&bytes) {
            Ok(c) => c,
            Err(e) => {
                let backup = path.with_extension("json.bak");
                eprintln!(
                    "podlink: configuration illisible ({e}), copie gardée dans {}",
                    backup.display()
                );
                let _ = std::fs::rename(path, backup);
                Self::default()
            }
        }
    }

    pub fn save(&self) {
        let path = config_path();
        if let Err(e) = self.save_to(&path) {
            eprintln!("podlink: enregistrement de {} impossible : {e}", path.display());
        }
    }

    fn save_to(&self, path: &std::path::Path) -> std::io::Result<()> {
        if let Some(dir) = path.parent() {
            std::fs::create_dir_all(dir)?;
        }
        let tmp = path.with_extension("json.tmp");
        let mut options = std::fs::OpenOptions::new();
        #[cfg(unix)]
        {
            use std::os::unix::fs::OpenOptionsExt;
            options.mode(0o600).custom_flags(libc::O_NOFOLLOW);
        }
        let file = options.write(true).create(true).truncate(true).open(&tmp)?;
        serde_json::to_writer_pretty(&file, self)?;
        file.sync_all()?;
        drop(file);
        std::fs::rename(tmp, path)
    }
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize, Default, PartialEq)]
pub struct Level {
    pub percent: u8,
    pub charging: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize, Default, PartialEq)]
pub struct Battery {
    pub left: Option<Level>,
    pub right: Option<Level>,
    pub case: Option<Level>,
    /// Single-battery devices (AirPods Max), or the system's own figure.
    pub single: Option<Level>,
}

impl Battery {
    /// The system's combined estimate is only useful until a pod reports its own level.
    pub fn readings(&self) -> Vec<(crate::aap::Component, Level)> {
        use crate::aap::Component::*;
        let combined = self.single.filter(|_| self.left.is_none() && self.right.is_none());
        [
            (Left, self.left),
            (Right, self.right),
            (Single, combined),
            (Case, self.case),
        ]
        .into_iter()
        .filter_map(|(part, level)| level.map(|l| (part, l)))
        .collect()
    }

    pub fn summary(&self) -> String {
        use crate::aap::Component::*;
        self.readings()
            .into_iter()
            .map(|(part, l)| {
                let label = match part {
                    Left => "G",
                    Right => "D",
                    Single => "Batterie",
                    Case => "Boîtier",
                };
                format!("{label} {}%{}", l.percent, if l.charging { " ⚡" } else { "" })
            })
            .collect::<Vec<_>>()
            .join(" · ")
    }

    pub fn lowest_pod(&self) -> Option<u8> {
        self.readings()
            .into_iter()
            .filter(|(part, l)| *part != crate::aap::Component::Case && !l.charging)
            .map(|(_, l)| l.percent)
            .min()
    }
}

/// What this platform can do, so the window and tray only offer what works.
#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq)]
#[serde(default)]
pub struct Caps {
    /// Connect / disconnect / pair from PodLink (else: the system's Bluetooth settings).
    pub connect: bool,
    /// Apple's accessory protocol: noise control, ear detection, AirPods settings.
    pub aap: bool,
    /// Switch between music (A2DP) and call (HFP) audio.
    pub audio_mode: bool,
}

impl Default for Caps {
    fn default() -> Self {
        crate::platform::CAPS
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
#[serde(default)]
pub struct Status {
    pub config: Config,
    pub caps: Caps,
    pub name: Option<String>,
    pub model: Option<String>,
    pub connected: bool,
    /// The AAP channel (advanced features) is up.
    pub aap: bool,
    pub busy: Option<String>,
    pub error: Option<String>,
    pub battery: Battery,
    /// Raw AAP control values by id (listening mode, conversational awareness…).
    pub controls: BTreeMap<u8, u8>,
    /// Ear status of both pods: 0 in ear, 1 out, 2 in the case.
    pub ear: Option<(u8, u8)>,
    pub speaking: bool,
    pub autostart: bool,
    pub banner_available: bool,
    pub scanning: bool,
    pub found: Vec<Device>,
}

impl Status {
    pub fn display_name(&self) -> String {
        self.name
            .clone()
            .or_else(|| self.config.name.clone())
            .unwrap_or_else(|| "AirPods".into())
    }

    pub fn listening_mode(&self) -> Option<u8> {
        self.controls.get(&crate::aap::ctl::LISTENING_MODE).copied()
    }

    /// How many pods are in an ear, when the AirPods report it.
    pub fn pods_in_ear(&self) -> Option<usize> {
        self.ear
            .map(|(a, b)| (a == crate::aap::IN_EAR) as usize + (b == crate::aap::IN_EAR) as usize)
    }
}

pub const MODES: [(u8, &str, &str); 4] = [
    (1, "off", "Désactivé"),
    (2, "anc", "Réduction de bruit"),
    (3, "transparency", "Transparence"),
    (4, "adaptive", "Adaptatif"),
];

pub fn mode_label(v: u8) -> &'static str {
    MODES.iter().find(|m| m.0 == v).map(|m| m.2).unwrap_or("?")
}

/// Path of this binary. After an upgrade replaced it, Linux reports the old
/// inode as "… (deleted)": point at the new file instead.
pub fn self_exe() -> PathBuf {
    let p = std::env::current_exe().unwrap_or_else(|_| "podlink".into());
    match p.to_str().and_then(|s| s.strip_suffix(" (deleted)")) {
        Some(s) => PathBuf::from(s),
        None => p,
    }
}

/// `podlink <args>` with no terminal attached, so it survives the caller.
pub fn podlink_command(args: &[&str]) -> Command {
    let mut c = Command::new(self_exe());
    c.args(args)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null());
    crate::platform::detach(&mut c);
    c
}

pub fn spawn_daemon() {
    let _ = podlink_command(&["daemon"]).spawn();
}

/// Start the daemon from another copy of the binary (right after installing it).
pub fn spawn_daemon_from(bin: &std::path::Path) {
    let mut c = Command::new(bin);
    c.arg("daemon")
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null());
    crate::platform::detach(&mut c);
    let _ = c.spawn();
}

#[cfg(test)]
mod tests {
    use super::Config;

    #[test]
    fn individual_batteries_replace_the_system_estimate() {
        let level = |percent, charging| Some(super::Level { percent, charging });
        let mut b = super::Battery {
            single: level(5, false),
            ..Default::default()
        };
        assert_eq!(b.summary(), "Batterie 5%");
        b.left = level(80, false);
        b.right = level(15, true);
        b.case = level(4, false);
        assert_eq!(b.summary(), "G 80% · D 15% ⚡ · Boîtier 4%");
        assert_eq!(b.lowest_pod(), Some(80));
        b.left = None;
        assert_eq!(b.lowest_pod(), None);
    }

    #[test]
    fn damaged_config_is_backed_up() {
        let dir = std::env::temp_dir().join(format!("podlink-test-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("config.json");
        std::fs::write(&path, r#"{"mac": "AA:BB:CC:DD:EE:FF", "low_battery": 300}"#).unwrap();
        let c = Config::load_from(&path);
        assert_eq!(c.mac, None);
        assert!(!path.exists());
        assert!(dir.join("config.json.bak").exists());
        // Missing fields keep their defaults.
        std::fs::write(&path, r#"{"mac": "AA:BB:CC:DD:EE:FF"}"#).unwrap();
        let c = Config::load_from(&path);
        assert_eq!(c.mac.as_deref(), Some("AA:BB:CC:DD:EE:FF"));
        assert_eq!(c.low_battery, 20);
        assert!(c.connection_banner);
        c.save_to(&path).unwrap();
        assert_eq!(Config::load_from(&path).mac, c.mac);
        assert!(!path.with_extension("json.tmp").exists());
        let _ = std::fs::remove_dir_all(dir);
    }
}
