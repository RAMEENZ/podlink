//! PodLink: AirPods on Linux and Windows, with the features an iPhone gets.

// A GUI program on Windows: no console window flashes when the service starts.
#![cfg_attr(windows, windows_subsystem = "windows")]

mod aap;
mod art;
mod daemon;
mod ipc;
mod platform;
mod state;
mod ui;

use std::time::Duration;

use state::{MODES, Status};

const USAGE: &str = "PodLink : AirPods sous Linux et Windows

  podlink                 ouvre PodLink (au premier lancement : installe aussi menu,
                          icône sur le bureau et démarrage automatique)
  podlink daemon          service en arrière-plan (icône dans la barre des tâches)
  podlink ui              ouvre la fenêtre de réglages (--demo : sans AirPods)
  podlink popup           affiche le bandeau de connexion Wayland (--demo : aperçu)
  podlink diagnostic      vérifie BlueZ et la sortie audio (Linux)
  podlink status          état, batterie, mode
  podlink connect | disconnect | toggle
  podlink mode off|anc|transparency|adaptive
  podlink install         installe pour l'utilisateur, menu et démarrage automatique
  podlink uninstall       retire le menu et le démarrage automatique";

/// Talk to the running daemon, starting it if needed.
fn daemon_status() -> Result<Status, String> {
    if let Some(st) = ipc::status() {
        return Ok(st);
    }
    state::spawn_daemon();
    for _ in 0..40 {
        std::thread::sleep(Duration::from_millis(250));
        if let Some(st) = ipc::status() {
            return Ok(st);
        }
    }
    Err("Le service PodLink ne répond pas.".into())
}

fn print_status(st: &Status) {
    if st.config.mac.is_none() {
        println!("Aucun AirPods configuré : lance « podlink ui » pour les appairer.");
        return;
    }
    println!(
        "{} : {}",
        st.display_name(),
        if st.connected { "connectés" } else { "déconnectés" }
    );
    if let Some(m) = &st.model {
        println!("Modèle : {m}");
    }
    let b = st.battery.summary();
    if !b.is_empty() {
        println!("Batterie : {b}");
    }
    if let Some(m) = st.listening_mode() {
        println!("Bruit : {}", state::mode_label(m));
    }
    if let Some(n) = st.pods_in_ear() {
        println!("Dans les oreilles : {n}/2");
    }
    if let Some(e) = &st.error {
        println!("Dernière erreur : {e}");
    }
}

fn client(cmd: &str, arg: &str) -> Result<(), String> {
    let st = daemon_status()?;
    if cmd == "status" {
        print_status(&st);
        return Ok(());
    }
    if st.config.mac.is_none() {
        return Err("Aucun AirPods configuré : lance « podlink ui » pour les appairer.".into());
    }
    if cmd == "noise" && !st.caps.aap {
        return Err(
            "Le contrôle du bruit n'est pas disponible sous Windows : il demande un pilote signé par Microsoft.".into(),
        );
    }
    if cmd == "noise" && !st.aap {
        return Err("Les AirPods ne sont pas connectés (ou leur canal de réglages n'est pas encore ouvert).".into());
    }
    ipc::command(cmd, arg).map_err(|e| e.to_string())
}

fn install() -> Result<(), String> {
    let bin = platform::install()?;
    // Swap a running daemon for the new version.
    if ipc::status().is_some() {
        let _ = ipc::command("quit", "");
        for _ in 0..20 {
            std::thread::sleep(Duration::from_millis(100));
            if ipc::status().is_none() {
                break;
            }
        }
        state::spawn_daemon_from(&bin);
        println!("Service redémarré avec la nouvelle version.");
    } else {
        state::spawn_daemon_from(&bin);
    }
    println!(
        "Installé : {}\nMenu : PodLink · Démarrage automatique : {}",
        bin.display(),
        if platform::autostart_enabled() {
            "activé"
        } else {
            "désactivé"
        }
    );
    Ok(())
}

/// Double-click on the program: the first time (downloaded copy), install it
/// with its menu entry, desktop icon and autostart, then open the window.
fn open() -> Result<(), String> {
    let bin = platform::installed_bin();
    if state::self_exe() == bin {
        return ui::run(false);
    }
    install()?;
    let _ = std::process::Command::new(&bin).arg("ui").spawn();
    Ok(())
}

fn main() {
    platform::reset_signals();
    let args: Vec<String> = std::env::args().skip(1).collect();
    let cmd = args.first().map(String::as_str).unwrap_or("open");
    let arg = args.get(1).map(String::as_str).unwrap_or("");
    if !matches!(cmd, "daemon" | "ui" | "open") {
        platform::attach_console();
    }
    let result = match cmd {
        #[cfg(target_os = "linux")]
        "diagnostic" => platform::diagnose(),
        #[cfg(target_os = "linux")]
        "popup" => platform::preview_banner(arg == "--demo"),
        "daemon" => daemon::run(arg == "--silent"),
        "open" => open(),
        "ui" => ui::run(arg == "--demo"),
        "install" => install(),
        "uninstall" => {
            let _ = ipc::command("quit", "");
            platform::uninstall().map(|()| println!("Menu et démarrage automatique retirés."))
        }
        "status" | "connect" | "disconnect" | "toggle" => client(cmd, ""),
        "mode" if MODES.iter().any(|m| m.1 == arg) => client("noise", arg),
        "version" | "--version" | "-V" => {
            println!("podlink {}", env!("CARGO_PKG_VERSION"));
            Ok(())
        }
        _ => {
            println!("{USAGE}");
            std::process::exit(if matches!(cmd, "help" | "-h" | "--help") { 0 } else { 2 });
        }
    };
    if let Err(e) = result {
        eprintln!("podlink: {e}");
        std::process::exit(1);
    }
}
