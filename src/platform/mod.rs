//! Everything that differs between operating systems. Each backend exposes
//! the same items: `CAPS`, `Bt`, `Desktop`, audio, autostart, install, tray.

use serde::{Deserialize, Serialize};

#[cfg(target_os = "linux")]
mod linux;
#[cfg(target_os = "linux")]
pub use linux::*;

#[cfg(windows)]
mod windows;
#[cfg(windows)]
pub use self::windows::*;

#[cfg(not(any(target_os = "linux", windows)))]
compile_error!("PodLink runs on Linux and Windows.");

pub type Res<T> = Result<T, String>;

/// A Bluetooth device as the system sees it.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Default)]
pub struct Device {
    pub mac: String,
    pub name: String,
    pub connected: bool,
    pub paired: bool,
    pub apple: bool,
    pub audio: bool,
    /// The system's own battery figure (HFP), when it has one.
    pub battery: Option<u8>,
    pub rssi: Option<i16>,
    #[serde(skip)]
    pub path: String,
}

/// Apple devices: by Bluetooth vendor id when known, else by name.
pub fn looks_apple(name: &str) -> bool {
    let n = name.to_lowercase();
    n.contains("airpods") || n.contains("beats")
}

// ------------------------------------------------------------------ tray model

/// What the tray shows, built once for every platform by the daemon.
#[derive(Clone, Default, PartialEq)]
pub struct TrayModel {
    /// Shown prominently (connected) or tucked away.
    pub active: bool,
    pub title: String,
    pub tooltip: String,
    pub entries: Vec<Entry>,
}

#[derive(Clone, PartialEq)]
pub enum Entry {
    Label(String),
    Separator,
    Item {
        label: String,
        /// Freedesktop icon name (Linux only).
        icon: &'static str,
        checked: Option<bool>,
        action: Action,
    },
}

#[derive(Clone, Debug, PartialEq)]
pub enum Action {
    /// Send this command to the daemon.
    Cmd(&'static str, String),
    /// Open or close the window.
    Window,
}

pub type OnAction = std::sync::Arc<dyn Fn(Action) + Send + Sync>;
pub type TrayUpdate = Box<dyn Fn(TrayModel) + Send + Sync>;

pub use crate::art::app_icon;
