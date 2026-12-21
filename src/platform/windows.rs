//! Windows: devices through WinRT, connection and volume through the audio
//! endpoints, media keys through the system media controls (SMTC), toast
//! notifications and a notification-area icon.
//!
//! Windows gives applications no L2CAP sockets: the AirPods channel (noise
//! control, ear detection, settings) needs the PodLink driver (driver/), which
//! loads only once signed by Microsoft. The battery of each bud comes from the
//! AirPods' Bluetooth LE broadcasts instead.

use std::collections::HashMap;
use std::os::windows::process::CommandExt;
use std::path::PathBuf;
use std::process::Command;
use std::sync::{Mutex, OnceLock, mpsc};
use std::thread;
use std::time::{Duration, Instant};

use windows::Devices::Bluetooth::Advertisement::{
    BluetoothLEAdvertisementReceivedEventArgs, BluetoothLEAdvertisementWatcher,
};
use windows::Devices::Bluetooth::BluetoothDevice;
use windows::Devices::Enumeration::Pnp::{PnpObject, PnpObjectType};
use windows::Devices::Enumeration::{
    DeviceInformation, DeviceInformationCustomPairing, DevicePairingKinds, DevicePairingRequestedEventArgs,
    DevicePairingResultStatus, DeviceUnpairingResultStatus, DeviceWatcher,
};
use windows::Foundation::Collections::{IIterable, IMapView};
use windows::Foundation::{IReference, TypedEventHandler};
use windows::Media::Control::{
    GlobalSystemMediaTransportControlsSessionManager as MediaManager,
    GlobalSystemMediaTransportControlsSessionPlaybackStatus as PlaybackStatus,
};
use windows::Storage::Streams::DataReader;
use windows::core::{GUID, HSTRING, IInspectable, Interface};

use super::{Action, Device, Entry, OnAction, Res, TrayModel, TrayUpdate};
use crate::aap::{AdvBattery, proximity_battery};
use crate::state::{AudioMode, Caps};

pub const CAPS: Caps = Caps {
    connect: true,
    // Needs the PodLink driver, which Windows loads only once signed by Microsoft.
    aap: false,
    // Windows switches between music and call profiles by itself.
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
const P_SIGNAL: &str = "System.Devices.Aep.SignalStrength";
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

fn props_wanted() -> IIterable<HSTRING> {
    [P_ADDRESS, P_CONNECTED, P_CONTAINER, P_SIGNAL]
        .map(HSTRING::from)
        .to_vec()
        .into()
}

/// A device as WinRT lists it, with its container id (battery, audio endpoints).
fn to_device(info: &DeviceInformation, paired: bool) -> Option<(Device, Option<GUID>)> {
    let p = info.Properties().ok()?;
    let name = info.Name().map(|n| n.to_string_lossy()).unwrap_or_default();
    let id = info.Id().ok()?;
    let audio = BluetoothDevice::FromIdAsync(&id)
        .and_then(|op| op.join())
        .and_then(|d| d.ClassOfDevice())
        .and_then(|c| c.MajorClass())
        .is_ok_and(|m| m == windows::Devices::Bluetooth::BluetoothMajorClass::AudioVideo);
    Some((
        Device {
            mac: prop_str(&p, P_ADDRESS)?.to_uppercase(),
            apple: super::looks_apple(&name),
            audio,
            connected: prop::<bool>(&p, P_CONNECTED).unwrap_or(false),
            paired,
            battery: None,
            rssi: prop::<i32>(&p, P_SIGNAL).and_then(|s| i16::try_from(s).ok()),
            path: id.to_string_lossy(),
            name,
        },
        prop::<GUID>(&p, P_CONTAINER),
    ))
}

/// Devices seen by the running discovery, by WinRT id.
static FOUND: Mutex<Option<HashMap<String, Device>>> = Mutex::new(None);
static WATCHER: Mutex<Option<DeviceWatcher>> = Mutex::new(None);

pub struct Bt;

impl Bt {
    pub fn new() -> Res<Self> {
        Ok(Self)
    }

    /// Paired Bluetooth devices, with the container id to find their battery.
    fn paired(&self) -> Res<Vec<(Device, Option<GUID>)>> {
        let selector = BluetoothDevice::GetDeviceSelectorFromPairingState(true).map_err(err)?;
        let infos = DeviceInformation::FindAllAsyncAqsFilterAndAdditionalProperties(&selector, &props_wanted())
            .map_err(err)?
            .join()
            .map_err(err)?;
        Ok(infos.into_iter().filter_map(|i| to_device(&i, true)).collect())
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
        let mut out: Vec<Device> = self.paired()?.into_iter().map(|(d, _)| d).collect();
        if let Some(found) = FOUND.lock().unwrap().as_ref() {
            out.extend(
                found
                    .values()
                    .filter(|f| !out.iter().any(|d| d.mac == f.mac))
                    .cloned()
                    .collect::<Vec<_>>(),
            );
        }
        Ok(out)
    }

    pub fn device(&self, mac: &str) -> Res<Option<Device>> {
        let Some((mut d, container)) = self
            .paired()?
            .into_iter()
            .find(|(d, _)| d.mac.eq_ignore_ascii_case(mac))
        else {
            return Ok(None);
        };
        // After "Disconnect" Windows may keep the Bluetooth link: what counts is the sound.
        d.connected = d.connected && container.as_ref().is_some_and(audio::active);
        if d.connected {
            d.battery = container.as_ref().and_then(Self::battery);
        }
        Ok(Some(d))
    }

    fn container(&self, mac: &str) -> Res<GUID> {
        self.paired()?
            .into_iter()
            .find(|(d, _)| d.mac.eq_ignore_ascii_case(mac))
            .and_then(|(_, c)| c)
            .ok_or_else(|| "AirPods inconnus de Windows : appaire-les d'abord.".into())
    }

    pub fn connect(&self, mac: &str) -> Res<()> {
        audio::bt_oneshot(&self.container(mac)?, true)
    }

    pub fn disconnect(&self, mac: &str) -> Res<()> {
        audio::bt_oneshot(&self.container(mac)?, false)
    }

    pub fn pair_and_connect(&self, mac: &str) -> Res<Device> {
        let _ = self.stop_discovery();
        if let Some(d) = self.device(mac)? {
            return Ok(d);
        }
        let id = self
            .devices()?
            .into_iter()
            .find(|d| d.mac.eq_ignore_ascii_case(mac))
            .map(|d| d.path)
            .ok_or("AirPods introuvables : relance la recherche.")?;
        let info = DeviceInformation::CreateFromIdAsync(&HSTRING::from(id))
            .and_then(|op| op.join())
            .map_err(err)?;
        let custom = info.Pairing().and_then(|p| p.Custom()).map_err(err)?;
        // AirPods use "just works" pairing: accept what Windows asks to confirm.
        let handler =
            TypedEventHandler::<DeviceInformationCustomPairing, DevicePairingRequestedEventArgs>::new(|_, args| {
                if let Some(args) = args.as_ref() {
                    args.Accept()?;
                }
                Ok(())
            });
        let token = custom.PairingRequested(&handler).map_err(err)?;
        let kinds = DevicePairingKinds::ConfirmOnly | DevicePairingKinds::ConfirmPinMatch;
        let status = custom
            .PairAsync(kinds)
            .and_then(|op| op.join())
            .and_then(|r| r.Status())
            .map_err(err);
        let _ = custom.RemovePairingRequested(token);
        match status? {
            DevicePairingResultStatus::Paired | DevicePairingResultStatus::AlreadyPaired => {}
            s => return Err(format!("Windows a refusé l'appairage (état {}).", s.0)),
        }
        // Windows connects new audio devices by itself; give it a moment.
        for _ in 0..20 {
            if let Some(d) = self.device(mac)? {
                let _ = self.connect(mac);
                return Ok(d);
            }
            thread::sleep(Duration::from_millis(500));
        }
        Err("Appairés, mais Windows ne les liste pas encore : réessaie dans un instant.".into())
    }

    pub fn remove(&self, mac: &str) -> Res<()> {
        let Some(d) = self.device(mac)? else { return Ok(()) };
        let status = DeviceInformation::CreateFromIdAsync(&HSTRING::from(d.path))
            .and_then(|op| op.join())
            .and_then(|i| i.Pairing())
            .and_then(|p| p.UnpairAsync())
            .and_then(|op| op.join())
            .and_then(|r| r.Status())
            .map_err(err)?;
        match status {
            DeviceUnpairingResultStatus::Unpaired | DeviceUnpairingResultStatus::AlreadyUnpaired => Ok(()),
            s => Err(format!("Windows n'a pas oublié les AirPods (état {}).", s.0)),
        }
    }

    /// Watches for unpaired devices until `stop_discovery`; `devices` lists them.
    pub fn start_discovery(&self) -> Res<()> {
        let mut watcher = WATCHER.lock().unwrap();
        if watcher.is_some() {
            return Ok(());
        }
        *FOUND.lock().unwrap() = Some(HashMap::new());
        let selector = BluetoothDevice::GetDeviceSelectorFromPairingState(false).map_err(err)?;
        let w = DeviceInformation::CreateWatcherAqsFilterAndAdditionalProperties(&selector, &props_wanted())
            .map_err(err)?;
        let added = TypedEventHandler::<DeviceWatcher, DeviceInformation>::new(|_, info| {
            if let Some((d, _)) = info.as_ref().and_then(|i| to_device(i, false))
                && let Some(found) = FOUND.lock().unwrap().as_mut()
            {
                found.insert(d.path.clone(), d);
            }
            Ok(())
        });
        w.Added(&added).map_err(err)?;
        w.Start().map_err(err)?;
        *watcher = Some(w);
        Ok(())
    }

    pub fn stop_discovery(&self) -> Res<()> {
        if let Some(w) = WATCHER.lock().unwrap().take() {
            let _ = w.Stop();
        }
        *FOUND.lock().unwrap() = None;
        Ok(())
    }
}

// ------------------------------------------------------------------ BLE battery

struct Seen {
    battery: AdvBattery,
    rssi: i16,
    at: Instant,
}

static BLE: Mutex<Option<Seen>> = Mutex::new(None);
static BLE_WATCHER: OnceLock<Option<BluetoothLEAdvertisementWatcher>> = OnceLock::new();

/// Battery of each bud and of the case, from the AirPods' Bluetooth LE
/// broadcasts: no driver needed. Starts listening on the first call.
pub fn ble_battery() -> Option<AdvBattery> {
    BLE_WATCHER.get_or_init(|| {
        start_ble()
            .map_err(|e| eprintln!("podlink: annonces BLE : {}", err(e)))
            .ok()
    });
    BLE.lock()
        .unwrap()
        .as_ref()
        .filter(|s| s.at.elapsed() < Duration::from_secs(60))
        .map(|s| s.battery)
}

fn start_ble() -> windows::core::Result<BluetoothLEAdvertisementWatcher> {
    let w = BluetoothLEAdvertisementWatcher::new()?;
    let received = TypedEventHandler::<BluetoothLEAdvertisementWatcher, BluetoothLEAdvertisementReceivedEventArgs>::new(
        |_, args| {
            let Some(args) = args.as_ref() else { return Ok(()) };
            let rssi = args.RawSignalStrengthInDBm()?;
            for m in args.Advertisement()?.ManufacturerData()? {
                if m.CompanyId()? != 0x004c {
                    continue;
                }
                let buf = m.Data()?;
                let mut bytes = vec![0u8; buf.Length()? as usize];
                DataReader::FromBuffer(&buf)?.ReadBytes(&mut bytes)?;
                // 0x20xx: AirPods and Beats models.
                if let Some((model, battery)) = proximity_battery(&bytes)
                    && model >> 8 == 0x20
                {
                    // shortcut: the broadcast carries no fixed address, so the nearest
                    // AirPods win; match the model id to the paired ones if neighbours' interfere.
                    let mut seen = BLE.lock().unwrap();
                    if seen
                        .as_ref()
                        .is_none_or(|s| rssi >= s.rssi - 5 || s.at.elapsed() > Duration::from_secs(10))
                    {
                        *seen = Some(Seen {
                            battery,
                            rssi,
                            at: Instant::now(),
                        });
                    }
                }
            }
            Ok(())
        },
    );
    w.Received(&received)?;
    w.Start()?;
    Ok(w)
}

pub fn open_bluetooth_settings() {
    let _ = Command::new("explorer").arg("ms-settings:bluetooth").spawn();
}

// ------------------------------------------------------------------ audio endpoints

/// Connection and volume through the AirPods' audio endpoints (Core Audio).
mod audio {
    use windows::Win32::Devices::FunctionDiscovery::PKEY_Device_ContainerId;
    use windows::Win32::Media::Audio::Endpoints::IAudioEndpointVolume;
    use windows::Win32::Media::Audio::{
        DEVICE_STATE, DEVICE_STATE_ACTIVE, DEVICE_STATE_UNPLUGGED, IDeviceTopology, IMMDevice, IMMDeviceEnumerator,
        IPart, MMDeviceEnumerator, eMultimedia, eRender,
    };
    use windows::Win32::Media::KernelStreaming::{
        IKsControl, KSIDENTIFIER, KSIDENTIFIER_0, KSIDENTIFIER_0_0, KSPROPERTY_ONESHOT_DISCONNECT,
        KSPROPERTY_ONESHOT_RECONNECT, KSPROPERTY_TYPE_GET, KSPROPSETID_BtAudio,
    };
    use windows::Win32::System::Com::StructuredStorage::PropVariantToGUID;
    use windows::Win32::System::Com::{
        CLSCTX_ALL, COINIT_MULTITHREADED, CoCreateInstance, CoInitializeEx, CoTaskMemFree, STGM_READ,
    };
    use windows::core::{GUID, HSTRING, Interface, PWSTR, Result};

    fn enumerator() -> Result<IMMDeviceEnumerator> {
        // SAFETY: COM initialization for this thread; "already initialized" is fine.
        unsafe {
            let _ = CoInitializeEx(None, COINIT_MULTITHREADED);
            CoCreateInstance(&MMDeviceEnumerator, None, CLSCTX_ALL)
        }
    }

    /// Takes a COM-allocated string.
    fn take(p: PWSTR) -> String {
        // SAFETY: `p` comes from COM and is freed exactly once, here.
        unsafe {
            let s = p.to_string().unwrap_or_default();
            CoTaskMemFree(Some(p.0 as _));
            s
        }
    }

    fn container(dev: &IMMDevice) -> Option<GUID> {
        // SAFETY: plain COM calls on a live device.
        unsafe {
            let v = dev
                .OpenPropertyStore(STGM_READ)
                .ok()?
                .GetValue(&PKEY_Device_ContainerId)
                .ok()?;
            PropVariantToGUID(&v).ok()
        }
    }

    /// The Bluetooth audio filter behind an endpoint (endpoint → connector → filter).
    fn bt_control(e: &IMMDeviceEnumerator, endpoint: &IMMDevice) -> Result<IKsControl> {
        // SAFETY: plain COM calls; the filter id string is freed by `take`.
        unsafe {
            let topo: IDeviceTopology = endpoint.Activate(CLSCTX_ALL, None)?;
            let part: IPart = topo.GetConnector(0)?.GetConnectedTo()?.cast()?;
            let id = take(part.GetTopologyObject()?.GetDeviceId()?);
            e.GetDevice(&HSTRING::from(id))?.Activate(CLSCTX_ALL, None)
        }
    }

    /// Output endpoints of these AirPods (stereo and hands-free) in the given states.
    fn endpoints(e: &IMMDeviceEnumerator, airpods: &GUID, states: u32) -> Vec<IMMDevice> {
        // SAFETY: plain COM calls.
        unsafe {
            let Ok(all) = e.EnumAudioEndpoints(eRender, DEVICE_STATE(states)) else {
                return Vec::new();
            };
            (0..all.GetCount().unwrap_or(0))
                .filter_map(|i| all.Item(i).ok())
                .filter(|ep| container(ep).as_ref() == Some(airpods))
                .collect()
        }
    }

    /// Whether the AirPods play sound: the Bluetooth link can stay up without it.
    pub fn active(airpods: &GUID) -> bool {
        enumerator().is_ok_and(|e| !endpoints(&e, airpods, DEVICE_STATE_ACTIVE.0).is_empty())
    }

    /// Connects (or disconnects) the AirPods' audio profiles, like the
    /// "Connect" button of Windows' Bluetooth settings.
    pub fn bt_oneshot(airpods: &GUID, connect: bool) -> super::Res<()> {
        let id = if connect {
            KSPROPERTY_ONESHOT_RECONNECT
        } else {
            KSPROPERTY_ONESHOT_DISCONNECT
        };
        let prop = KSIDENTIFIER {
            Anonymous: KSIDENTIFIER_0 {
                Anonymous: KSIDENTIFIER_0_0 {
                    Set: KSPROPSETID_BtAudio,
                    Id: id.0 as u32,
                    Flags: KSPROPERTY_TYPE_GET,
                },
            },
        };
        let e = enumerator().map_err(super::err)?;
        let mut done = false;
        // Each profile (stereo, hands-free) has its own endpoint and filter.
        for ep in endpoints(&e, airpods, DEVICE_STATE_ACTIVE.0 | DEVICE_STATE_UNPLUGGED.0) {
            let mut ret = 0;
            // SAFETY: plain COM call; `prop` outlives it.
            done |= bt_control(&e, &ep)
                .and_then(|ks| unsafe {
                    ks.KsProperty(
                        &prop,
                        size_of::<KSIDENTIFIER>() as u32,
                        std::ptr::null_mut(),
                        0,
                        &mut ret,
                    )
                })
                .is_ok();
        }
        if done {
            Ok(())
        } else {
            Err("Windows ne trouve pas la sortie audio des AirPods : ouvre le boîtier près du PC.".into())
        }
    }

    /// The default output, if it belongs to these AirPods: (endpoint id, volume %).
    pub fn volume(airpods: &GUID) -> Option<(String, u32)> {
        let e = enumerator().ok()?;
        // SAFETY: plain COM calls; the id string is freed by `take`.
        unsafe {
            let dev = e.GetDefaultAudioEndpoint(eRender, eMultimedia).ok()?;
            if container(&dev).as_ref() != Some(airpods) {
                return None;
            }
            let vol: IAudioEndpointVolume = dev.Activate(CLSCTX_ALL, None).ok()?;
            let level = vol.GetMasterVolumeLevelScalar().ok()?;
            Some((take(dev.GetId().ok()?), (level * 100.0).round() as u32))
        }
    }

    pub fn set_volume(endpoint: &str, percent: u32) {
        let Ok(e) = enumerator() else { return };
        // SAFETY: plain COM calls.
        unsafe {
            if let Ok(vol) = e
                .GetDevice(&HSTRING::from(endpoint))
                .and_then(|d| d.Activate::<IAudioEndpointVolume>(CLSCTX_ALL, None))
            {
                let _ = vol.SetMasterVolumeLevelScalar(percent.min(100) as f32 / 100.0, std::ptr::null());
            }
        }
    }
}

/// Windows picks the profile (music or call) by itself.
pub fn apply_audio(_mac: &str, _mode: AudioMode) -> bool {
    false
}

/// For conversation awareness: the AirPods' volume when they are the output.
pub fn sink_volume(mac: &str) -> Option<(String, u32)> {
    audio::volume(&Bt.container(mac).ok()?)
}

pub fn set_sink_volume(sink: &str, percent: u32) {
    audio::set_volume(sink, percent);
}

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

/// Volume (conversation awareness) goes through Core Audio.
pub fn audio_available() -> bool {
    true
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
    let value = format!("\"{}\" daemon", exe.display());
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

/// Where `install` puts the program.
pub fn installed_bin() -> PathBuf {
    install_dir().join("podlink.exe")
}

/// The user's desktop folder (it may live in OneDrive).
fn desktop_dir() -> PathBuf {
    use windows::Win32::UI::Shell::{FOLDERID_Desktop, KF_FLAG_DEFAULT, SHGetKnownFolderPath};
    // SAFETY: the returned string is copied, then freed with CoTaskMemFree.
    unsafe {
        SHGetKnownFolderPath(&FOLDERID_Desktop, KF_FLAG_DEFAULT, None)
            .map(|p| {
                let s = p.to_string().unwrap_or_default();
                windows::Win32::System::Com::CoTaskMemFree(Some(p.0 as _));
                PathBuf::from(s)
            })
            .unwrap_or_else(|_| env_dir("USERPROFILE").join("Desktop"))
    }
}

fn shortcuts() -> [PathBuf; 2] {
    [
        env_dir("APPDATA").join(r"Microsoft\Windows\Start Menu\Programs\PodLink.lnk"),
        desktop_dir().join("PodLink.lnk"),
    ]
}

/// Copy to %LOCALAPPDATA%\Programs\PodLink, add Start menu and desktop
/// shortcuts, and autostart.
pub fn install() -> Res<PathBuf> {
    let dir = install_dir();
    let bin = installed_bin();
    let exe = std::env::current_exe().map_err(|e| e.to_string())?;
    std::fs::create_dir_all(&dir).map_err(|e| e.to_string())?;
    if exe != bin {
        // A running copy cannot be overwritten, but it can be renamed away.
        let old = dir.join("podlink.old.exe");
        let _ = std::fs::remove_file(&old);
        let _ = std::fs::rename(&bin, &old);
        std::fs::copy(&exe, &bin).map_err(|e| e.to_string())?;
    }
    for link in shortcuts() {
        let script = format!(
            "$s=(New-Object -ComObject WScript.Shell).CreateShortcut('{}');$s.TargetPath='{}';$s.Arguments='ui';$s.Description='Connecter et régler ses AirPods';$s.Save()",
            link.display().to_string().replace('\'', "''"),
            bin.display().to_string().replace('\'', "''")
        );
        let _ = Command::new("powershell")
            .args(["-NoProfile", "-NonInteractive", "-Command", &script])
            .creation_flags(CREATE_NO_WINDOW)
            .status();
    }
    set_autostart_to(&bin)?;
    Ok(bin)
}

pub fn uninstall() -> Res<()> {
    let _ = set_autostart(false);
    for link in shortcuts() {
        let _ = std::fs::remove_file(link);
    }
    // The running binary cannot delete itself: leave the folder to the user.
    Ok(())
}

/// Ctrl+C in a console: the daemon runs without one on Windows.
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

#[cfg(test)]
mod hw {
    #[test]
    #[ignore = "needs paired AirPods as the default output"]
    fn reads_and_restores_volume() {
        let mac = super::Bt.devices().unwrap().into_iter().find(|d| d.apple).unwrap().mac;
        let (sink, vol) = super::sink_volume(&mac).expect("AirPods should be the default output");
        eprintln!("{sink} {vol}%");
        super::set_sink_volume(&sink, vol / 2);
        assert_eq!(super::sink_volume(&mac).unwrap().1, vol / 2);
        super::set_sink_volume(&sink, vol);
        assert_eq!(super::sink_volume(&mac).unwrap().1, vol);
    }
}
