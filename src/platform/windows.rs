//! Windows: devices through WinRT, media keys through the system media
//! controls (SMTC), toast notifications and a notification-area icon.
//!
//! Windows gives applications no access to the L2CAP channel AirPods use for
//! their settings (that needs a kernel driver), so noise control, ear
//! detection and AirPods settings stay Linux-only. Pairing and connecting go
//! through the system's Bluetooth settings; the battery comes from the
//! hands-free profile, like in Windows' own settings.

use std::os::windows::process::CommandExt;
use std::path::PathBuf;
use std::process::Command;
use std::sync::mpsc;
use std::thread;
use std::time::Duration;

use windows::Devices::Bluetooth::BluetoothDevice;
use windows::Devices::Enumeration::DeviceInformation;
use windows::Devices::Enumeration::Pnp::{PnpObject, PnpObjectType};
use windows::Foundation::Collections::{IIterable, IMapView};
use windows::Foundation::IReference;
use windows::Media::Control::{
    GlobalSystemMediaTransportControlsSessionManager as MediaManager,
    GlobalSystemMediaTransportControlsSessionPlaybackStatus as PlaybackStatus,
};
use windows::core::{GUID, HSTRING, IInspectable, Interface};

use super::{Action, Device, Entry, OnAction, Res, TrayModel, TrayUpdate};
use crate::state::{AudioMode, Caps};

pub const CAPS: Caps = Caps {
    connect: false,
    aap: false,
    audio_mode: false,
};

const CREATE_NO_WINDOW: u32 = 0x0800_0000;
const DETACHED_PROCESS: u32 = 0x0000_0008;
const CREATE_NEW_PROCESS_GROUP: u32 = 0x0000_0200;

fn err(e: windows::core::Error) -> String {
    e.message().to_string()
}

// ------------------------------------------------------------------ devices

const P_ADDRESS: &str = "System.Devices.Aep.DeviceAddress";
const P_CONNECTED: &str = "System.Devices.Aep.IsConnected";
const P_CONTAINER: &str = "System.Devices.Aep.ContainerId";
/// DEVPKEY_Bluetooth_Battery, set by the hands-free driver.
const P_BATTERY: &str = "{104EA319-6EE2-4701-BD47-8DDBF425BBE5} 2";

fn prop<T: windows::core::RuntimeType + 'static>(props: &IMapView<HSTRING, IInspectable>, key: &str) -> Option<T>
where
    IReference<T>: Interface,
{
    let v = props.Lookup(&HSTRING::from(key)).ok()?;
    v.cast::<IReference<T>>().ok()?.Value().ok()
}

fn prop_str(props: &IMapView<HSTRING, IInspectable>, key: &str) -> Option<String> {
    prop::<HSTRING>(props, key).map(|s| s.to_string_lossy())
}

fn guid_aqs(g: &GUID) -> String {
    format!(
        "{{{:08X}-{:04X}-{:04X}-{:02X}{:02X}-{:02X}{:02X}{:02X}{:02X}{:02X}{:02X}}}",
        g.data1,
        g.data2,
        g.data3,
        g.data4[0],
        g.data4[1],
        g.data4[2],
        g.data4[3],
        g.data4[4],
        g.data4[5],
        g.data4[6],
        g.data4[7]
    )
}

pub struct Bt;

impl Bt {
    pub fn new() -> Res<Self> {
        Ok(Self)
    }

    /// Paired Bluetooth devices, with the container id to find their battery.
    fn paired(&self) -> Res<Vec<(Device, Option<GUID>)>> {
        let selector = BluetoothDevice::GetDeviceSelectorFromPairingState(true).map_err(err)?;
        let props: IIterable<HSTRING> = vec![
            HSTRING::from(P_ADDRESS),
            HSTRING::from(P_CONNECTED),
            HSTRING::from(P_CONTAINER),
        ]
        .into();
        let infos = DeviceInformation::FindAllAsyncAqsFilterAndAdditionalProperties(&selector, &props)
            .map_err(err)?
            .join()
            .map_err(err)?;
        let mut out = Vec::new();
        for info in infos {
            let Ok(p) = info.Properties() else { continue };
            let name = info.Name().map(|n| n.to_string_lossy()).unwrap_or_default();
            let audio = BluetoothDevice::FromIdAsync(&info.Id().unwrap_or_default())
                .and_then(|op| op.join())
                .and_then(|d| d.ClassOfDevice())
                .and_then(|c| c.MajorClass())
                .is_ok_and(|m| m == windows::Devices::Bluetooth::BluetoothMajorClass::AudioVideo);
            out.push((
                Device {
                    mac: prop_str(&p, P_ADDRESS).unwrap_or_default().to_uppercase(),
                    apple: super::looks_apple(&name),
                    audio,
                    connected: prop::<bool>(&p, P_CONNECTED).unwrap_or(false),
                    paired: true,
                    battery: None,
                    rssi: None,
                    path: info.Id().map(|i| i.to_string_lossy()).unwrap_or_default(),
                    name,
                },
                prop::<GUID>(&p, P_CONTAINER),
            ));
        }
        Ok(out)
    }

    fn battery(container: &GUID) -> Option<u8> {
        let props: IIterable<HSTRING> = vec![HSTRING::from(P_BATTERY)].into();
        let aqs = HSTRING::from(format!("System.Devices.ContainerId:=\"{}\"", guid_aqs(container)));
        let objs = PnpObject::FindAllAsyncAqsFilter(PnpObjectType::Device, &props, &aqs)
            .ok()?
            .join()
            .ok()?;
        objs.into_iter()
            .filter_map(|o| prop::<u8>(&o.Properties().ok()?, P_BATTERY))
            .next()
    }

    pub fn devices(&self) -> Res<Vec<Device>> {
        Ok(self.paired()?.into_iter().map(|(d, _)| d).collect())
    }

    pub fn device(&self, mac: &str) -> Res<Option<Device>> {
        let Some((mut d, container)) = self
            .paired()?
            .into_iter()
            .find(|(d, _)| d.mac.eq_ignore_ascii_case(mac))
        else {
            return Ok(None);
        };
        if d.connected {
            d.battery = container.as_ref().and_then(Self::battery);
        }
        Ok(Some(d))
    }

    pub fn connect(&self, _mac: &str) -> Res<()> {
        open_bluetooth_settings();
        Ok(())
    }

    pub fn disconnect(&self, mac: &str) -> Res<()> {
        self.connect(mac)
    }

    /// Pairing happens in Windows' settings; this only adopts a paired device.
    pub fn pair_and_connect(&self, mac: &str) -> Res<Device> {
        self.device(mac)?
            .ok_or_else(|| "Appaire d'abord les AirPods dans les paramètres Bluetooth de Windows.".into())
    }

    /// PodLink stops managing them; they stay paired in Windows.
    pub fn remove(&self, _mac: &str) -> Res<()> {
        Ok(())
    }

    pub fn start_discovery(&self) -> Res<()> {
        Ok(())
    }

    pub fn stop_discovery(&self) -> Res<()> {
        Ok(())
    }
}

pub fn open_bluetooth_settings() {
    let _ = Command::new("explorer").arg("ms-settings:bluetooth").spawn();
}

// ------------------------------------------------------------------ audio (handled by Windows)

pub fn apply_audio(_mac: &str, _mode: AudioMode) -> bool {
    false
}

pub fn sink_volume(_mac: &str) -> Option<(String, u32)> {
    None
}

pub fn set_sink_volume(_sink: &str, _percent: u32) {}

// ------------------------------------------------------------------ media and notifications

pub struct Desktop {
    media: Option<MediaManager>,
}

/// Toasts need an app id that Windows knows; PowerShell's is always registered.
const TOAST_APP_ID: &str = "{1AC14E77-02E7-4E5D-B744-2EB1AE5198B7}\\WindowsPowerShell\\v1.0\\powershell.exe";

fn xml_escape(s: &str) -> String {
    s.replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
        .replace('"', "&quot;")
}

impl Desktop {
    pub fn new() -> Res<Self> {
        Ok(Self {
            media: MediaManager::RequestAsync().and_then(|op| op.join()).ok(),
        })
    }

    pub fn playing_players(&self) -> Vec<String> {
        let Some(sessions) = self.media.as_ref().and_then(|m| m.GetSessions().ok()) else {
            return Vec::new();
        };
        sessions
            .into_iter()
            .filter(|s| {
                s.GetPlaybackInfo()
                    .and_then(|i| i.PlaybackStatus())
                    .is_ok_and(|st| st == PlaybackStatus::Playing)
            })
            .filter_map(|s| s.SourceAppUserModelId().ok().map(|id| id.to_string_lossy()))
            .collect()
    }

    /// `method` is "Pause" or "Play".
    pub fn player_command(&self, player: &str, method: &str) {
        let Some(sessions) = self.media.as_ref().and_then(|m| m.GetSessions().ok()) else {
            return;
        };
        for s in sessions {
            if s.SourceAppUserModelId().is_ok_and(|id| id.to_string_lossy() == player) {
                let op = if method == "Pause" {
                    s.TryPauseAsync()
                } else {
                    s.TryPlayAsync()
                };
                let _ = op.and_then(|o| o.join());
            }
        }
    }

    pub fn notify(&self, _replaces: u32, summary: &str, body: &str, _icon: &str) -> u32 {
        use windows::Data::Xml::Dom::XmlDocument;
        use windows::UI::Notifications::{ToastNotification, ToastNotificationManager};
        let xml = format!(
            "<toast><visual><binding template=\"ToastGeneric\"><text>{}</text><text>{}</text></binding></visual><audio silent=\"true\"/></toast>",
            xml_escape(summary),
            xml_escape(body)
        );
        let _ = (|| -> windows::core::Result<()> {
            let doc = XmlDocument::new()?;
            doc.LoadXml(&HSTRING::from(xml))?;
            let toast = ToastNotification::CreateToastNotification(&doc)?;
            ToastNotificationManager::CreateToastNotifierWithId(&HSTRING::from(TOAST_APP_ID))?.Show(&toast)
        })();
        0
    }
}

// ------------------------------------------------------------------ files and processes

fn env_dir(var: &str) -> PathBuf {
    PathBuf::from(std::env::var_os(var).unwrap_or_default())
}

pub fn config_dir() -> PathBuf {
    env_dir("APPDATA").join("PodLink")
}

/// Where the daemon keeps its lock file.
pub fn runtime_dir() -> PathBuf {
    let dir = config_dir();
    let _ = std::fs::create_dir_all(&dir);
    dir
}

/// Volume and output are Windows' business.
pub fn audio_available() -> bool {
    false
}

/// Start a child with no console, outliving the caller.
pub fn detach(c: &mut Command) {
    c.creation_flags(DETACHED_PROCESS | CREATE_NEW_PROCESS_GROUP);
}

const RUN_KEY: &str = r"HKCU\Software\Microsoft\Windows\CurrentVersion\Run";

fn reg(args: &[&str]) -> bool {
    Command::new("reg")
        .args(args)
        .creation_flags(CREATE_NO_WINDOW)
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::null())
        .status()
        .is_ok_and(|s| s.success())
}

pub fn autostart_enabled() -> bool {
    reg(&["query", RUN_KEY, "/v", "PodLink"])
}

fn set_autostart_to(exe: &std::path::Path) -> Res<()> {
    let value = format!("\"{}\"", exe.display());
    if reg(&["add", RUN_KEY, "/v", "PodLink", "/t", "REG_SZ", "/d", &value, "/f"]) {
        Ok(())
    } else {
        Err("Impossible d'écrire le démarrage automatique dans le registre.".into())
    }
}

pub fn set_autostart(on: bool) -> Res<()> {
    if on {
        set_autostart_to(&crate::state::self_exe())
    } else if !autostart_enabled() || reg(&["delete", RUN_KEY, "/v", "PodLink", "/f"]) {
        Ok(())
    } else {
        Err("Impossible de retirer le démarrage automatique.".into())
    }
}

fn install_dir() -> PathBuf {
    env_dir("LOCALAPPDATA").join("Programs").join("PodLink")
}

fn start_menu_link() -> PathBuf {
    env_dir("APPDATA").join(r"Microsoft\Windows\Start Menu\Programs\PodLink.lnk")
}

/// Copy to %LOCALAPPDATA%\Programs\PodLink, add a Start menu entry and autostart.
pub fn install() -> Res<PathBuf> {
    let dir = install_dir();
    let bin = dir.join("podlink.exe");
    let exe = std::env::current_exe().map_err(|e| e.to_string())?;
    std::fs::create_dir_all(&dir).map_err(|e| e.to_string())?;
    if exe != bin {
        // A running copy cannot be overwritten, but it can be renamed away.
        let old = dir.join("podlink.old.exe");
        let _ = std::fs::remove_file(&old);
        let _ = std::fs::rename(&bin, &old);
        std::fs::copy(&exe, &bin).map_err(|e| e.to_string())?;
    }
    let script = format!(
        "$s=(New-Object -ComObject WScript.Shell).CreateShortcut('{}');$s.TargetPath='{}';$s.Arguments='ui';$s.Description='Connecter et régler ses AirPods';$s.Save()",
        start_menu_link().display().to_string().replace('\'', "''"),
        bin.display().to_string().replace('\'', "''")
    );
    let _ = Command::new("powershell")
        .args(["-NoProfile", "-NonInteractive", "-Command", &script])
        .creation_flags(CREATE_NO_WINDOW)
        .status();
    set_autostart_to(&bin)?;
    Ok(bin)
}

pub fn uninstall() -> Res<()> {
    let _ = set_autostart(false);
    let _ = std::fs::remove_file(start_menu_link());
    // The running binary cannot delete itself: leave the folder to the user.
    Ok(())
}

/// Ctrl+C in a console: nothing to restore on Windows (no volume ducking).
pub fn on_terminate(_quit: impl FnOnce() + Send + 'static) {}

pub fn reset_signals() {}

/// The binary is a GUI program (no console window); when started from a
/// terminal, write to that terminal.
pub fn attach_console() {
    use windows::Win32::System::Console::{ATTACH_PARENT_PROCESS, AttachConsole};
    // SAFETY: plain Win32 call; failure only means there is no parent console.
    let _ = unsafe { AttachConsole(ATTACH_PARENT_PROCESS) };
}

// ------------------------------------------------------------------ tray

pub fn spawn_tray(model: TrayModel, on_action: OnAction) -> Option<TrayUpdate> {
    use tray_icon::menu::{CheckMenuItem, Menu, MenuEvent, MenuId, MenuItem, PredefinedMenuItem};
    use tray_icon::{Icon, MouseButton, MouseButtonState, TrayIconBuilder, TrayIconEvent};
    use windows::Win32::UI::WindowsAndMessaging::{DispatchMessageW, MSG, PM_REMOVE, PeekMessageW, TranslateMessage};

    fn build(m: &TrayModel, actions: &mut Vec<(MenuId, Action)>) -> Menu {
        actions.clear();
        let menu = Menu::new();
        for e in &m.entries {
            let _ = match e {
                Entry::Label(l) => menu.append(&MenuItem::new(l, false, None)),
                Entry::Separator => menu.append(&PredefinedMenuItem::separator()),
                Entry::Item {
                    label,
                    checked: Some(c),
                    action,
                    ..
                } => {
                    let item = CheckMenuItem::new(label, true, *c, None);
                    actions.push((item.id().clone(), action.clone()));
                    menu.append(&item)
                }
                Entry::Item { label, action, .. } => {
                    let item = MenuItem::new(label, true, None);
                    actions.push((item.id().clone(), action.clone()));
                    menu.append(&item)
                }
            };
        }
        menu
    }

    let (tx, rx) = mpsc::channel::<TrayModel>();
    let (ready_tx, ready_rx) = mpsc::channel::<bool>();
    thread::spawn(move || {
        let mut actions = Vec::new();
        let icon = Icon::from_rgba(super::app_icon(32), 32, 32).ok();
        let mut builder = TrayIconBuilder::new()
            .with_tooltip(format!("{}\n{}", model.title, model.tooltip))
            .with_menu(Box::new(build(&model, &mut actions)))
            .with_menu_on_left_click(false);
        if let Some(icon) = icon {
            builder = builder.with_icon(icon);
        }
        let tray = match builder.build() {
            Ok(t) => t,
            Err(e) => {
                eprintln!("podlink: pas d'icône dans la zone de notification ({e})");
                let _ = ready_tx.send(false);
                return;
            }
        };
        let _ = ready_tx.send(true);
        let mut current = model;
        loop {
            // SAFETY: standard Win32 message pump for the windows this thread owns.
            unsafe {
                let mut msg = MSG::default();
                while PeekMessageW(&mut msg, None, 0, 0, PM_REMOVE).as_bool() {
                    let _ = TranslateMessage(&msg);
                    DispatchMessageW(&msg);
                }
            }
            let mut latest = None;
            loop {
                match rx.try_recv() {
                    Ok(m) => latest = Some(m),
                    Err(mpsc::TryRecvError::Empty) => break,
                    Err(mpsc::TryRecvError::Disconnected) => return,
                }
            }
            if let Some(m) = latest.filter(|m| *m != current) {
                let _ = tray.set_tooltip(Some(format!("{}\n{}", m.title, m.tooltip)));
                tray.set_menu(Some(Box::new(build(&m, &mut actions))));
                current = m;
            }
            while let Ok(ev) = MenuEvent::receiver().try_recv() {
                if let Some((_, a)) = actions.iter().find(|(id, _)| *id == ev.id) {
                    on_action(a.clone());
                }
            }
            while let Ok(ev) = TrayIconEvent::receiver().try_recv() {
                if let TrayIconEvent::Click {
                    button: MouseButton::Left,
                    button_state: MouseButtonState::Up,
                    ..
                } = ev
                {
                    on_action(Action::Window);
                }
            }
            thread::sleep(Duration::from_millis(30));
        }
    });
    ready_rx.recv().ok().filter(|ok| *ok)?;
    Some(Box::new(move |m: TrayModel| {
        let _ = tx.send(m);
    }))
}
