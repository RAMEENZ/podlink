//! Background service: watches the AirPods, speaks AAP to them (Linux), reacts
//! to ear detection and speech, and serves its state to the window, the CLI
//! and the tray icon.

use std::collections::HashMap;
use std::process::Child;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{self, RecvTimeoutError, Sender};
use std::sync::{Arc, Mutex};
use std::thread;
use std::time::{Duration, Instant};

use crate::aap::{self, Component, Event, ctl};
use crate::platform::{self, Action, Bt, Desktop, Entry, TrayModel, TrayUpdate};
use crate::state::{AudioMode, Battery, Config, Level, MODES, Status, mode_label, podlink_command};

pub struct Cmd {
    pub cmd: String,
    pub arg: String,
}

impl Cmd {
    fn new(cmd: &str, arg: impl Into<String>) -> Self {
        Self {
            cmd: cmd.into(),
            arg: arg.into(),
        }
    }
}

/// With some reconnects AirPods send battery and ear data but skip the
/// initial burst of settings. Allow one fresh channel per Bluetooth connection.
#[derive(Default)]
enum SettingsProbe {
    #[default]
    Idle,
    Waiting(Instant),
    Done,
}

impl SettingsProbe {
    fn opened(&mut self, now: Instant) {
        if matches!(self, Self::Idle) {
            *self = Self::Waiting(now);
        }
    }

    fn should_reopen(&mut self, now: Instant) -> bool {
        if matches!(self, Self::Waiting(t) if now.duration_since(*t) >= Duration::from_secs(3)) {
            *self = Self::Done;
            true
        } else {
            false
        }
    }
}

#[derive(Default)]
struct Host {
    /// Players we paused because a pod left the ear, and how many pods were in then.
    paused: Vec<String>,
    paused_with: usize,
    /// Volume lowered for speech: sink, volume to restore, when.
    ducked: Option<(String, u32, Instant, String)>,
    notif_id: u32,
    low_warned: bool,
    last_aap_try: Option<Instant>,
    settings_probe: SettingsProbe,
    /// Discovery start, to stop it if the window forgets to.
    scan_since: Option<Instant>,
    audio_retry: Option<Instant>,
    /// Full 4-byte values of the AirPods controls, to change only the first byte.
    raw_controls: HashMap<u8, [u8; 4]>,
}

struct Shared {
    st: Mutex<Status>,
    sock: Mutex<Option<Arc<aap::Socket>>>,
    aap_running: AtomicBool,
    session: Mutex<u64>,
    audio: Mutex<()>,
    host: Mutex<Host>,
    desktop: Desktop,
    tray: Mutex<Option<TrayUpdate>>,
    window: Mutex<Option<Child>>,
    tx: Sender<Cmd>,
}

impl Shared {
    fn publish(&self) {
        let model = tray_model(&self.st.lock().unwrap());
        if let Some(update) = self.tray.lock().unwrap().as_ref() {
            update(model);
        }
    }

    fn update(&self, f: impl FnOnce(&mut Status)) {
        f(&mut self.st.lock().unwrap());
        self.publish();
    }

    fn config(&self) -> Config {
        self.st.lock().unwrap().config.clone()
    }

    fn notify(&self, summary: &str, body: &str, icon: &str) {
        let mut host = self.host.lock().unwrap();
        host.notif_id = self.desktop.notify(host.notif_id, summary, body, icon);
    }

    fn send(&self, packet: &[u8]) -> bool {
        if debug() {
            eprintln!("podlink: -> {}", hex(packet));
        }
        let sock = self.sock.lock().unwrap().clone();
        sock.is_some_and(|s| s.send(packet).is_ok())
    }

    /// Change one AirPods control, keeping the other bytes it reported.
    fn set_control(&self, id: u8, value: u8) -> bool {
        let mut data = self
            .host
            .lock()
            .unwrap()
            .raw_controls
            .get(&id)
            .copied()
            .unwrap_or_default();
        data[0] = value;
        if !self.send(&aap::control(id, data)) {
            return false;
        }
        self.host.lock().unwrap().raw_controls.insert(id, data);
        self.update(|s| {
            s.controls.insert(id, value);
        });
        true
    }

    fn fail(&self, title: &str, err: String) {
        eprintln!("podlink: {title}: {err}");
        self.notify(title, &err, "dialog-warning");
        self.update(|s| s.error = Some(format!("{title} : {err}")));
    }

    /// Opens the window, or closes it if it is already open.
    fn toggle_window(&self) {
        let mut window = self.window.lock().unwrap();
        if let Some(child) = window.as_mut()
            && matches!(child.try_wait(), Ok(None))
        {
            let _ = child.kill();
            let _ = child.wait();
            *window = None;
            return;
        }
        *window = podlink_command(&["ui"]).spawn().ok();
    }

    /// Reap a window closed by hand so it leaves no zombie.
    fn reap_window(&self) {
        let mut window = self.window.lock().unwrap();
        if window.as_mut().is_some_and(|c| !matches!(c.try_wait(), Ok(None))) {
            *window = None;
        }
    }
}

/// `PODLINK_DEBUG=1 podlink daemon` logs every AAP packet.
fn debug() -> bool {
    static ON: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *ON.get_or_init(|| std::env::var_os("PODLINK_DEBUG").is_some_and(|v| v != "0"))
}

fn hex(b: &[u8]) -> String {
    b.iter().map(|x| format!("{x:02x}")).collect::<Vec<_>>().join(" ")
}

// ------------------------------------------------------------------ tray

fn tray_model(s: &Status) -> TrayModel {
    let state = if s.connected { "connectés" } else { "déconnectés" };
    let mut entries = Vec::new();
    let mut tooltip = vec![if s.connected { "Connectés" } else { "Déconnectés" }.to_string()];
    if let Some(m) = s.listening_mode() {
        tooltip.push(mode_label(m).into());
    }
    let battery = s.battery.summary();
    if !battery.is_empty() {
        tooltip.push(battery.clone());
    }
    if s.config.mac.is_some() {
        entries.push(Entry::Label(format!("{} : {state}", s.display_name())));
        if !battery.is_empty() {
            entries.push(Entry::Label(battery));
        }
        entries.push(Entry::Separator);
        if s.aap {
            let current = s.listening_mode();
            for (value, key, label) in MODES {
                entries.push(Entry::Item {
                    label: label.into(),
                    icon: "",
                    checked: Some(current == Some(value)),
                    action: Action::Cmd("noise", key.into()),
                });
            }
            entries.push(Entry::Separator);
        }
        entries.push(if !s.caps.connect {
            Entry::Item {
                label: "Paramètres Bluetooth…".into(),
                icon: "preferences-system-bluetooth",
                checked: None,
                action: Action::Cmd("bt_settings", String::new()),
            }
        } else if s.connected {
            Entry::Item {
                label: "Déconnecter".into(),
                icon: "network-disconnect",
                checked: None,
                action: Action::Cmd("disconnect", String::new()),
            }
        } else {
            Entry::Item {
                label: "Connecter".into(),
                icon: "network-connect",
                checked: None,
                action: Action::Cmd("connect", String::new()),
            }
        });
    }
    entries.push(Entry::Item {
        label: "Ouvrir PodLink…".into(),
        icon: "configure",
        checked: None,
        action: Action::Window,
    });
    entries.push(Entry::Separator);
    entries.push(Entry::Item {
        label: "Quitter".into(),
        icon: "application-exit",
        checked: None,
        action: Action::Cmd("quit", String::new()),
    });
    TrayModel {
        active: s.connected,
        title: if s.config.mac.is_some() {
            s.display_name()
        } else {
            "PodLink : aucun appareil".into()
        },
        tooltip: tooltip.join("\n"),
        entries,
    }
}

// ------------------------------------------------------------------ AAP session

fn aap_session(sh: Arc<Shared>, mac: String, generation: u64) {
    // Let the audio profiles settle first: AirPods refuse AAP during setup.
    thread::sleep(Duration::from_millis(1500));
    let mut sock = None;
    for attempt in 0..3 {
        if *sh.session.lock().unwrap() != generation {
            break;
        }
        match aap::Socket::connect(&mac) {
            Ok(s) => {
                sock = Some(Arc::new(s));
                break;
            }
            // Windows without the PodLink driver: tell the window, retrying is pointless.
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
                eprintln!("podlink: canal AAP : {e}");
                sh.update(|s| s.caps.aap = false);
                break;
            }
            Err(e) => {
                eprintln!("podlink: canal AAP, essai {}: {e}", attempt + 1);
                thread::sleep(Duration::from_secs(2));
            }
        }
    }
    let Some(sock) = sock else {
        sh.aap_running.store(false, Ordering::SeqCst);
        return;
    };
    let ok = *sh.session.lock().unwrap() == generation
        && sock.send(&aap::HANDSHAKE).is_ok()
        && {
            thread::sleep(Duration::from_millis(200));
            sock.send(&aap::SET_FEATURES).is_ok()
        }
        && {
            thread::sleep(Duration::from_millis(100));
            sock.send(&aap::REQ_NOTIFICATIONS).is_ok()
        };
    let session = sh.session.lock().unwrap();
    if ok && *session == generation {
        *sh.sock.lock().unwrap() = Some(sock.clone());
        sh.host.lock().unwrap().settings_probe.opened(Instant::now());
        sh.update(|s| {
            s.aap = true;
            s.caps.aap = true;
        });
        drop(session);
        eprintln!("podlink: canal AAP ouvert");
        let mut buf = [0u8; 2048];
        while let Ok(n) = sock.recv(&mut buf) {
            if n == 0 {
                break;
            }
            if debug() {
                eprintln!("podlink: <- {}", hex(&buf[..n]));
            }
            if let Some(ev) = aap::parse(&buf[..n]) {
                let session = sh.session.lock().unwrap();
                if *session != generation {
                    break;
                }
                on_event(&sh, &mac, ev);
            }
        }
        eprintln!("podlink: canal AAP fermé");
    } else {
        drop(session);
    }
    *sh.sock.lock().unwrap() = None;
    {
        let mut host = sh.host.lock().unwrap();
        host.raw_controls.clear();
        host.paused.clear();
    }
    sh.update(|s| {
        s.aap = false;
        s.controls.clear();
        s.ear = None;
        s.speaking = false;
        s.battery.left = None;
        s.battery.right = None;
        s.battery.case = None;
    });
    restore_volume(&sh);
    sh.aap_running.store(false, Ordering::SeqCst);
    let _ = sh.tx.send(Cmd::new("poll", ""));
}

fn on_event(sh: &Arc<Shared>, mac: &str, ev: Event) {
    match ev {
        Event::Battery(entries) => {
            let mut low = None;
            sh.update(|s| {
                if entries
                    .iter()
                    .any(|e| matches!(e.component, Component::Left | Component::Right))
                {
                    s.battery.single = None; // the system's rough figure, now superseded
                }
                for e in entries {
                    let level = (!e.disconnected).then_some(Level {
                        percent: e.level,
                        charging: e.charging,
                    });
                    match e.component {
                        Component::Left => s.battery.left = level,
                        Component::Right => s.battery.right = level,
                        Component::Case => s.battery.case = level,
                        Component::Single => s.battery.single = level,
                    }
                }
                low = s
                    .battery
                    .lowest_pod()
                    .map(|p| (p, s.config.low_battery, s.battery.summary()));
            });
            if let Some(low) = low {
                warn_low_battery(sh, low);
            }
        }
        Event::Control { id, data } => {
            {
                let mut host = sh.host.lock().unwrap();
                host.settings_probe = SettingsProbe::Done;
                host.raw_controls.insert(id, data);
            }
            sh.update(|s| {
                s.controls.insert(id, data[0]);
            });
        }
        Event::Metadata { name, model } => sh.update(|s| {
            if !name.is_empty() {
                // The AirPods' own name is cleaner than the system's alias ("… - Find My"): keep it.
                if s.config.name.as_ref() != Some(&name) {
                    s.config.name = Some(name.clone());
                    s.config.save();
                }
                s.name = Some(name);
            }
            s.model = aap::model_name(&model)
                .map(String::from)
                .or(Some(model).filter(|m| !m.is_empty()));
        }),
        Event::Ear { primary, secondary } => on_ear(sh, primary, secondary),
        Event::Conversation(level) => {
            if !sh.config().duck_on_speech {
                return;
            }
            if level <= 2 {
                duck_volume(sh, mac);
            } else if level >= 6 {
                restore_volume(sh);
            }
        }
    }
}

fn warn_low_battery(sh: &Arc<Shared>, (pct, threshold, summary): (u8, u8, String)) {
    let mut host = sh.host.lock().unwrap();
    if pct <= threshold && !host.low_warned {
        host.low_warned = true;
        drop(host);
        sh.notify("Batterie faible", &summary, "battery-caution");
    } else if pct > threshold.saturating_add(10) {
        host.low_warned = false;
    }
}

#[derive(Debug, PartialEq)]
enum EarAction {
    Pause,
    Resume,
    Nothing,
}

/// What an iPhone would do when the number of pods in ears goes from `before`
/// to `now`. `paused_with` is how many were in when we paused, if we did.
fn ear_action(before: usize, now: usize, paused_with: Option<usize>) -> EarAction {
    match paused_with {
        _ if now < before => EarAction::Pause,
        Some(n) if now > before && now >= n => EarAction::Resume,
        _ => EarAction::Nothing,
    }
}

/// Pause when a pod leaves the ear, resume when it is back (like on an iPhone).
fn on_ear(sh: &Arc<Shared>, primary: u8, secondary: u8) {
    let in_ear = |(a, b): (u8, u8)| (a == aap::IN_EAR) as usize + (b == aap::IN_EAR) as usize;
    let mut prev = None;
    sh.update(|s| {
        prev = s.ear;
        s.ear = Some((primary, secondary));
    });
    let Some(prev) = prev else { return }; // first report: nothing changed yet
    let (before, now) = (in_ear(prev), in_ear((primary, secondary)));
    let cfg = sh.config();
    let mut host = sh.host.lock().unwrap();
    let paused_with = (!host.paused.is_empty()).then_some(host.paused_with);
    match ear_action(before, now, paused_with) {
        EarAction::Pause if cfg.auto_pause => {
            let playing = sh.desktop.playing_players();
            for p in &playing {
                sh.desktop.player_command(p, "Pause");
            }
            // Keep the first list if a second pod comes out after the pause.
            if !playing.is_empty() {
                host.paused = playing;
                host.paused_with = before;
            }
        }
        EarAction::Resume => {
            let paused = std::mem::take(&mut host.paused);
            if cfg.auto_resume {
                for p in &paused {
                    sh.desktop.player_command(p, "Play");
                }
            }
        }
        _ => {}
    }
}

fn speech_volume(volume: u32) -> u32 {
    (volume.saturating_mul(35) / 100).max(5).min(volume)
}

fn duck_volume(sh: &Arc<Shared>, mac: &str) {
    let mut host = sh.host.lock().unwrap();
    if let Some(d) = host.ducked.as_mut() {
        d.2 = Instant::now();
        return;
    }
    if let Some((sink, vol)) = platform::sink_volume(mac)
        && speech_volume(vol) < vol
    {
        platform::set_sink_volume(&sink, speech_volume(vol));
        host.ducked = Some((sink, vol, Instant::now(), mac.into()));
        drop(host);
        sh.update(|s| s.speaking = true);
    }
}

fn restore_volume(sh: &Arc<Shared>) {
    let mut host = sh.host.lock().unwrap();
    if let Some((sink, vol, _, mac)) = host.ducked.take() {
        // Respect manual volume changes made during a conversation.
        if platform::sink_volume(&mac).is_some_and(|(current, level)| current == sink && level == speech_volume(vol)) {
            platform::set_sink_volume(&sink, vol);
        }
        drop(host);
        sh.update(|s| s.speaking = false);
    }
}

/// Close the AAP channel (its thread then clears the AirPods state) and allow
/// a new one to open right away.
fn close_aap(sh: &Arc<Shared>, reset: impl FnOnce(&mut Status)) {
    let mut session = sh.session.lock().unwrap();
    *session += 1;
    restore_volume(sh);
    if let Some(s) = sh.sock.lock().unwrap().take() {
        s.shutdown();
    }
    {
        let mut host = sh.host.lock().unwrap();
        host.last_aap_try = None;
        host.settings_probe = SettingsProbe::Idle;
        host.paused.clear();
    }
    sh.update(|s| {
        s.aap = false;
        s.controls.clear();
        s.ear = None;
        reset(s);
    });
}

// ------------------------------------------------------------------ control loop

/// Run a slow Bluetooth call off the control loop, showing it as busy meanwhile.
fn background(
    sh: &Arc<Shared>,
    label: &str,
    title: &'static str,
    f: impl FnOnce(&Bt) -> platform::Res<()> + Send + 'static,
) {
    if sh.st.lock().unwrap().busy.is_some() {
        return;
    }
    sh.update(|s| {
        s.busy = Some(label.into());
        s.error = None;
    });
    let sh = sh.clone();
    thread::spawn(move || {
        let r = Bt::new().and_then(|bt| f(&bt));
        sh.update(|s| s.busy = None);
        if let Err(e) = r {
            sh.fail(title, e);
        }
        let _ = sh.tx.send(Cmd::new("poll", ""));
    });
}

fn quit(sh: &Arc<Shared>, bt: &Bt) -> ! {
    close_aap(sh, |_| {});
    let _ = bt.stop_discovery();
    if let Some(mut w) = sh.window.lock().unwrap().take() {
        let _ = w.kill();
    }
    crate::ipc::cleanup();
    std::process::exit(0);
}

/// Keep animation and notification-server calls off the Bluetooth loop. The
/// generation distinguishes two successive connections even to the same pair.
#[cfg(target_os = "linux")]
fn announce_connection(sh: &Arc<Shared>, generation: u64, banner: bool) {
    let sh = sh.clone();
    thread::spawn(move || {
        if sh.desktop.inhibited() {
            return;
        }
        let current = || {
            let session = sh.session.lock().unwrap();
            let st = sh.st.lock().unwrap();
            (*session == generation && st.connected).then(|| (st.display_name(), st.battery.clone()))
        };
        if banner && sh.st.lock().unwrap().banner_available {
            match platform::connection_banner(current) {
                Ok(()) => return,
                Err(e) if debug() => eprintln!("podlink: bandeau indisponible : {e}"),
                Err(_) => {}
            }
        }
        // X11, compositors without layer-shell or preference for desktop notifications.
        // Wait briefly for AAP so one notification carries both the name and levels.
        for attempt in 0..=15 {
            let Some((name, battery)) = current() else { return };
            let levels = battery.summary();
            if !levels.is_empty() || attempt == 15 {
                let body = if levels.is_empty() {
                    name
                } else {
                    format!("{name}\n{levels}")
                };
                sh.notify("AirPods connectés", &body, "audio-headphones");
                break;
            }
            thread::sleep(Duration::from_millis(200));
        }
    });
}

fn select_audio(sh: &Arc<Shared>, mac: String, mode: AudioMode) {
    let sh = sh.clone();
    thread::spawn(move || {
        let _guard = sh.audio.lock().unwrap();
        let current = || {
            let s = sh.st.lock().unwrap();
            s.connected && s.config.mac.as_ref() == Some(&mac) && s.config.audio_mode == mode
        };
        if current() && !platform::apply_audio(&mac, mode) && current() {
            sh.fail(
                "Audio",
                "Impossible d’activer le profil demandé. Vérifie la sortie et le micro dans les paramètres audio."
                    .into(),
            );
        }
    });
}

fn handle(sh: &Arc<Shared>, bt: &Bt, c: Cmd) {
    let cfg = sh.config();
    let mac = cfg.mac.clone().unwrap_or_default();
    let (connected, caps) = {
        let st = sh.st.lock().unwrap();
        (st.connected, st.caps)
    };
    match c.cmd.as_str() {
        "connect" | "disconnect" | "toggle" if !caps.connect => platform::open_bluetooth_settings(),
        "connect" | "disconnect" | "toggle" if mac.is_empty() => {}
        "connect" if connected => {}
        "disconnect" if !connected => {}
        "connect" => background(sh, "Connexion…", "Connexion impossible", move |bt| bt.connect(&mac)),
        "disconnect" => background(sh, "Déconnexion…", "Déconnexion impossible", move |bt| {
            bt.disconnect(&mac)
        }),
        "toggle" => handle(
            sh,
            bt,
            Cmd::new(if connected { "disconnect" } else { "connect" }, c.arg),
        ),
        "bt_settings" => platform::open_bluetooth_settings(),
        "window" => {
            sh.toggle_window();
            if sh.window.lock().unwrap().is_none() {
                handle(sh, bt, Cmd::new("scan", "off"));
            }
        }
        "noise" => {
            let value = MODES
                .iter()
                .find(|m| m.1 == c.arg)
                .map(|m| m.0)
                .or_else(|| c.arg.parse().ok());
            if let Some(v) = value {
                sh.set_control(ctl::LISTENING_MODE, v);
            }
        }
        "control" => {
            // "id:value", both decimal
            let parsed = c
                .arg
                .split_once(':')
                .and_then(|(a, b)| Some((a.parse::<u8>().ok()?, b.parse::<u8>().ok()?)));
            if let Some((id, v)) = parsed {
                sh.set_control(id, v);
            }
        }
        "audio_mode" => {
            let mode = if c.arg == "call" {
                AudioMode::Call
            } else {
                AudioMode::Music
            };
            sh.update(|s| {
                s.config.audio_mode = mode;
                s.config.save();
            });
            if connected {
                select_audio(sh, mac, mode);
            }
        }
        "set" => {
            // "key=value" for options handled on the PC side
            let (k, v) = c.arg.split_once('=').unwrap_or((&c.arg, ""));
            let on = v == "true" || v == "1";
            sh.update(|s| {
                match k {
                    "connection_banner" => s.config.connection_banner = on,
                    "auto_pause" => s.config.auto_pause = on,
                    "auto_resume" => s.config.auto_resume = on,
                    "duck_on_speech" => s.config.duck_on_speech = on,
                    "low_battery" => s.config.low_battery = v.parse().unwrap_or(s.config.low_battery),
                    _ => return,
                }
                s.config.save();
            });
            if k == "duck_on_speech" && !on {
                restore_volume(sh);
            }
        }
        "autostart" => {
            if let Err(e) = platform::set_autostart(c.arg == "on") {
                sh.fail("Démarrage automatique", e);
            }
            sh.update(|s| s.autostart = platform::autostart_enabled());
        }
        "scan" => {
            let on = c.arg != "off";
            let scanning = sh.st.lock().unwrap().scanning;
            let r = match (on, scanning) {
                (true, _) => bt.start_discovery(),
                (false, true) => bt.stop_discovery(),
                (false, false) => Ok(()), // nothing to stop
            };
            match r {
                Ok(()) => {
                    // Only a real discovery needs a time limit (none runs on Windows).
                    sh.host.lock().unwrap().scan_since = (on && caps.connect).then(Instant::now);
                    sh.update(|s| {
                        s.scanning = on;
                        if !on {
                            s.found.clear();
                        }
                    });
                }
                Err(e) => {
                    sh.host.lock().unwrap().scan_since = None;
                    sh.update(|s| s.scanning = false);
                    sh.fail("Recherche impossible", e);
                }
            }
        }
        "pair" => {
            let target = c.arg.clone();
            let sh2 = sh.clone();
            // Pairing while discovery runs often fails.
            let _ = bt.stop_discovery();
            sh.host.lock().unwrap().scan_since = None;
            sh.update(|s| s.scanning = false);
            background(
                sh,
                "Appairage… (jusqu'à une minute)",
                "Appairage impossible",
                move |bt| {
                    let dev = bt.pair_and_connect(&target)?;
                    // The previous AirPods may still be connected: stop talking to them.
                    close_aap(&sh2, |s| {
                        s.config.forgotten.retain(|m| !m.eq_ignore_ascii_case(&dev.mac));
                        s.config.mac = Some(dev.mac.clone());
                        s.config.name = Some(dev.name.clone());
                        s.config.save();
                        s.battery = Default::default();
                        s.found.clear();
                        s.name = None;
                        s.model = None;
                        s.connected = false;
                    });
                    sh2.notify(
                        "AirPods appairés",
                        &format!("{} est prêt.", dev.name),
                        "audio-headphones",
                    );
                    Ok(())
                },
            );
        }
        "forget" if sh.st.lock().unwrap().busy.is_none() => {
            if !mac.is_empty() {
                close_aap(sh, |_| {});
                if let Err(e) = bt.remove(&mac) {
                    sh.fail("Suppression impossible", e);
                }
                sh.update(|s| {
                    // Never adopt them again on their own (Windows keeps them paired).
                    if !s.config.forgotten.iter().any(|m| m.eq_ignore_ascii_case(&mac)) {
                        s.config.forgotten.push(mac.clone());
                    }
                    s.config.mac = None;
                    s.config.name = None;
                    s.config.save();
                    s.connected = false;
                    s.name = None;
                    s.model = None;
                    s.battery = Default::default();
                });
            }
        }
        "dismiss" => sh.update(|s| s.error = None),
        "quit" => quit(sh, bt),
        _ => {}
    }
}

fn poll(sh: &Arc<Shared>, bt: &Bt, first: &mut bool) {
    sh.reap_window();
    let cfg = sh.config();
    if platform::CAPS.audio_mode && !sh.st.lock().unwrap().caps.audio_mode {
        let retry = {
            let mut host = sh.host.lock().unwrap();
            let due = host.audio_retry.is_none_or(|t| t.elapsed() >= Duration::from_secs(15));
            if due {
                host.audio_retry = Some(Instant::now());
            }
            due
        };
        if retry && platform::audio_available() {
            sh.update(|s| s.caps.audio_mode = true);
        }
    }
    let scan_expired = sh
        .host
        .lock()
        .unwrap()
        .scan_since
        .is_some_and(|t| t.elapsed() > Duration::from_secs(120));
    if scan_expired {
        handle(sh, bt, Cmd::new("scan", "off"));
    }
    if sh.st.lock().unwrap().scanning
        && let Ok(devs) = bt.devices()
    {
        let mut found: Vec<_> = devs
            .into_iter()
            .filter(|d| !d.name.is_empty() && (d.apple || d.audio))
            .collect();
        found.sort_by_key(|d| (!d.apple, d.paired, -(d.rssi.unwrap_or(-127) as i32)));
        sh.update(|s| s.found = found);
    }
    let Some(mac) = cfg.mac else {
        *first = false;
        return;
    };
    let dev = match bt.device(&mac) {
        Ok(d) => d,
        Err(e) => {
            eprintln!("podlink: Bluetooth: {e}");
            return;
        }
    };
    let now = dev.as_ref().is_some_and(|d| d.connected);
    // Pairing may have completed while BlueZ was enumerating devices.
    let session = sh.session.lock().unwrap();
    if sh.config().mac.as_ref() != Some(&mac) {
        return;
    }
    let mut was = false;
    let mut low = None;
    sh.update(|s| {
        was = s.connected;
        s.connected = now;
        if now && !was {
            // A failed attempt no longer matters once they are connected (e.g. case opened later).
            s.error = None;
        }
        if let Some(d) = &dev {
            if s.config.name.is_none() && !d.name.is_empty() {
                s.config.name = Some(d.name.clone());
            }
            // Until AAP gives the real figures.
            if now && !s.aap {
                s.battery = fallback_battery(d.battery, platform::ble_battery().filter(|_| now));
                low = s
                    .battery
                    .lowest_pod()
                    .map(|p| (p, s.config.low_battery, s.battery.summary()));
            }
        }
        if !now {
            s.battery = Default::default();
        }
    });
    // Avoid interrupting an automatic pause or a conversation. Closing this
    // socket only restarts AAP. Bluetooth, audio routing and the banner stay put.
    if now && sh.st.lock().unwrap().aap {
        let mut host = sh.host.lock().unwrap();
        if host.paused.is_empty() && host.ducked.is_none() && host.settings_probe.should_reopen(Instant::now()) {
            host.last_aap_try = None;
            drop(host);
            if let Some(sock) = sh.sock.lock().unwrap().take() {
                eprintln!("podlink: réglages manquants, réouverture du canal AAP");
                sock.shutdown();
            }
        }
    }
    #[cfg(target_os = "linux")]
    let generation = *session;
    drop(session);
    let name = sh.st.lock().unwrap().display_name();
    if now && !was {
        let caps = sh.st.lock().unwrap().caps;
        if !*first {
            #[cfg(target_os = "linux")]
            announce_connection(sh, generation, cfg.connection_banner);
            #[cfg(windows)]
            sh.notify("AirPods connectés", &name, "audio-headphones");
        }
        // A login or update must leave an ongoing call and the current output alone.
        if caps.audio_mode && (!*first || cfg!(windows)) {
            select_audio(sh, mac.clone(), cfg.audio_mode);
        }
        let mut host = sh.host.lock().unwrap();
        host.low_warned = false;
    } else if was && !now {
        sh.notify("AirPods déconnectés", &name, "audio-headphones");
        close_aap(sh, |_| {});
    }
    if let Some(low) = low {
        warn_low_battery(sh, low);
    }
    // Open (or reopen) the AAP channel while connected.
    if now && platform::CAPS.aap && !sh.aap_running.load(Ordering::SeqCst) {
        let mut host = sh.host.lock().unwrap();
        if host.last_aap_try.is_none_or(|t| t.elapsed() > Duration::from_secs(30)) {
            host.last_aap_try = Some(Instant::now());
            sh.aap_running.store(true, Ordering::SeqCst);
            let (sh2, m) = (sh.clone(), mac.clone());
            drop(host);
            let generation = *sh.session.lock().unwrap();
            let st = sh.st.lock().unwrap();
            if st.connected && st.config.mac.as_ref() == Some(&m) {
                thread::spawn(move || aap_session(sh2, m, generation));
            } else {
                sh.aap_running.store(false, Ordering::SeqCst);
            }
        }
    }
    // Never leave the volume lowered if the "done speaking" packet got lost.
    let stale = sh
        .host
        .lock()
        .unwrap()
        .ducked
        .as_ref()
        .is_some_and(|d| d.2.elapsed() > Duration::from_secs(20));
    if stale {
        restore_volume(sh);
    }
    *first = false;
}

/// Battery without the AAP channel: each bud and the case from a recent BLE
/// broadcast (Windows), else the system's single figure (HFP). Nothing stale.
fn fallback_battery(system: Option<u8>, ble: Option<aap::AdvBattery>) -> Battery {
    let level = |b: Option<(u8, bool)>| b.map(|(percent, charging)| Level { percent, charging });
    match ble {
        Some([l, r, c]) => Battery {
            left: level(l),
            right: level(r),
            case: level(c),
            single: None,
        },
        None => Battery {
            single: level(system.map(|p| (p, false))),
            ..Default::default()
        },
    }
}

fn single_instance() -> Option<std::fs::File> {
    let dir = platform::runtime_dir();
    let file = std::fs::File::create(dir.join("daemon.lock")).ok()?;
    file.try_lock().ok()?;
    Some(file)
}

/// Paired AirPods to manage on first run, except ones the user forgot.
fn adoptable(devices: Vec<platform::Device>, forgotten: &[String]) -> Option<platform::Device> {
    devices
        .into_iter()
        .filter(|d| {
            d.paired
                && d.apple
                && (d.audio || platform::looks_apple(&d.name))
                && !forgotten.iter().any(|m| m.eq_ignore_ascii_case(&d.mac))
        })
        .min_by_key(|d| (!d.connected, d.mac.clone()))
}

pub fn run(silent: bool) -> Result<(), String> {
    let (tx, rx) = mpsc::channel::<Cmd>();
    let quit_tx = tx.clone();
    // Before any other thread exists (Linux signal mask).
    platform::on_terminate(move || {
        let _ = quit_tx.send(Cmd::new("quit", ""));
    });
    // Held until the process exits: a second daemon started meanwhile (login
    // autostart racing the window) stops here instead of stealing the socket.
    let _lock = single_instance().ok_or("PodLink tourne déjà.")?;
    let bt = Bt::new()?;
    let mut status = Status {
        config: Config::load(),
        autostart: platform::autostart_enabled(),
        ..Default::default()
    };
    #[cfg(target_os = "linux")]
    {
        status.banner_available = platform::banner_available();
    }
    // Without pactl there is no output to choose and no volume to lower.
    status.caps.audio_mode = platform::CAPS.audio_mode && platform::audio_available();

    // First run: adopt AirPods that are already paired.
    if status.config.mac.is_none()
        && let Some(d) = adoptable(bt.devices().unwrap_or_default(), &status.config.forgotten)
    {
        status.config.mac = Some(d.mac);
        status.config.name = Some(d.name);
        status.config.save();
    }
    let first_run = status.config.mac.is_none();

    let sh = Arc::new(Shared {
        st: Mutex::new(status),
        sock: Mutex::new(None),
        aap_running: AtomicBool::new(false),
        session: Mutex::new(0),
        audio: Mutex::new(()),
        host: Mutex::new(Host::default()),
        desktop: Desktop::new()?,
        tray: Mutex::new(None),
        window: Mutex::new(None),
        tx: tx.clone(),
    });

    #[cfg(target_os = "linux")]
    {
        let signal_tx = tx.clone();
        if let Err(e) = bt.watch_connections(move || {
            let _ = signal_tx.send(Cmd::new("poll", ""));
        }) {
            eprintln!("podlink: suivi BlueZ par interrogation périodique : {e}");
        }
    }

    // Serve a truthful status from the first request, including after an update.
    let mut first = true;
    poll(&sh, &bt, &mut first);
    let served = sh.clone();
    crate::ipc::serve(move |req| {
        if req.cmd == "status" {
            serde_json::to_string(&*served.st.lock().unwrap()).unwrap_or_default()
        } else {
            let _ = served.tx.send(Cmd::new(&req.cmd, req.arg));
            "\"ok\"".into()
        }
    })
    .map_err(|e| format!("socket local : {e}"))?;

    let action_tx = Mutex::new(tx.clone());
    let on_action: platform::OnAction = Arc::new(move |a| {
        let cmd = match a {
            Action::Window => Cmd::new("window", ""),
            Action::Cmd(c, arg) => Cmd::new(c, arg),
        };
        let _ = action_tx.lock().unwrap().send(cmd);
    });
    let initial = tray_model(&sh.st.lock().unwrap());
    *sh.tray.lock().unwrap() = platform::spawn_tray(initial, on_action);

    if first_run && !silent {
        // Nothing to manage yet: open the window on the pairing screen.
        sh.toggle_window();
    }

    loop {
        match rx.recv_timeout(Duration::from_secs(2)) {
            Ok(c) => {
                // Let a burst of commands through before polling again.
                let burst: Vec<_> = std::iter::once(c).chain(rx.try_iter()).collect();
                for c in burst {
                    if c.cmd != "poll" {
                        handle(&sh, &bt, c);
                    }
                }
            }
            Err(RecvTimeoutError::Timeout) => {}
            Err(RecvTimeoutError::Disconnected) => return Ok(()),
        }
        poll(&sh, &bt, &mut first);
    }
}

#[cfg(test)]
mod tests {
    use super::{EarAction::*, ear_action, tray_model};
    use crate::platform::{Action, Entry, TrayModel};
    use crate::state::Status;

    #[test]
    fn missing_settings_get_only_one_fresh_channel() {
        use super::{Duration, Instant, SettingsProbe};
        let now = Instant::now();
        let later = now + Duration::from_secs(4);
        let mut probe = SettingsProbe::default();
        probe.opened(now);
        assert!(!probe.should_reopen(now));
        assert!(probe.should_reopen(later));
        probe.opened(later);
        assert!(!probe.should_reopen(later + Duration::from_secs(30)));
        let mut received = SettingsProbe::Done;
        assert!(!received.should_reopen(later));
    }

    #[test]
    fn ear_detection_like_an_iphone() {
        assert_eq!(ear_action(2, 1, None), Pause); // one pod out
        assert_eq!(ear_action(1, 0, Some(2)), Pause); // then the other: stays paused
        assert_eq!(ear_action(0, 1, Some(2)), Nothing); // one back: not yet
        assert_eq!(ear_action(1, 2, Some(2)), Resume); // both back
        assert_eq!(ear_action(1, 2, None), Nothing); // we never paused: don't start playback
        assert_eq!(ear_action(0, 1, Some(1)), Resume); // single-pod listening
    }

    #[test]
    fn speech_never_raises_volume() {
        for v in 0..=150 {
            assert!(super::speech_volume(v) <= v);
        }
        assert_eq!(super::speech_volume(60), 21);
    }

    #[test]
    fn ignore_non_audio_apple_devices() {
        let phone = crate::platform::Device {
            paired: true,
            apple: true,
            name: "iPhone".into(),
            ..Default::default()
        };
        assert!(super::adoptable(vec![phone], &[]).is_none());
    }

    #[test]
    fn forgotten_airpods_are_not_adopted_again() {
        let dev = |mac: &str| crate::platform::Device {
            mac: mac.into(),
            name: "AirPods".into(),
            paired: true,
            apple: true,
            ..Default::default()
        };
        let devices = vec![dev("AA:AA:AA:AA:AA:AA"), dev("BB:BB:BB:BB:BB:BB")];
        let mut active = devices.clone();
        active[1].connected = true;
        assert!(super::adoptable(active, &[]).unwrap().connected);
        let forgotten = vec!["aa:aa:aa:aa:aa:aa".to_string()];
        assert_eq!(
            super::adoptable(devices.clone(), &forgotten).map(|d| d.mac),
            Some("BB:BB:BB:BB:BB:BB".into())
        );
        assert_eq!(
            super::adoptable(devices, &[]).map(|d| d.mac),
            Some("AA:AA:AA:AA:AA:AA".into())
        );
    }

    #[test]
    fn battery_without_aap_is_never_stale() {
        use crate::state::Level;
        let lv = |percent, charging| Some(Level { percent, charging });
        // Fresh broadcast: each part, the system figure is dropped.
        let b = super::fallback_battery(Some(60), Some([Some((50, false)), Some((70, false)), Some((80, true))]));
        assert_eq!(
            (b.left, b.right, b.case, b.single),
            (lv(50, false), lv(70, false), lv(80, true), None)
        );
        assert_eq!(b.lowest_pod(), Some(50));
        // Broadcast gone (case closed): only the system figure, no leftover parts.
        let b = super::fallback_battery(Some(60), None);
        assert_eq!((b.left, b.right, b.case, b.single), (None, None, None, lv(60, false)));
        assert_eq!(super::fallback_battery(None, None), Default::default());
    }

    fn has(m: &TrayModel, cmd: &str) -> bool {
        m.entries
            .iter()
            .any(|e| matches!(e, Entry::Item { action: Action::Cmd(c, _), .. } if *c == cmd))
    }

    #[test]
    fn tray_offers_what_the_platform_can_do() {
        let mut s = Status::default();
        s.config.mac = Some("AA:BB:CC:DD:EE:FF".into());
        s.caps.connect = false;
        let m = tray_model(&s);
        assert!(has(&m, "bt_settings") && !has(&m, "connect") && !has(&m, "noise"));
        s.caps.connect = true;
        s.aap = true;
        let m = tray_model(&s);
        assert!(has(&m, "connect") && has(&m, "noise") && !has(&m, "bt_settings"));
    }
}
