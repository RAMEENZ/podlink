# PodLink

**Tes AirPods sous Linux et Windows**, avec ce qu'un iPhone sait faire : batterie de chaque écouteur et du boîtier, réduction de bruit, transparence, mode adaptatif, détection des oreilles, réglages des AirPods. Un seul binaire Rust, sans dépendance à installer.

<p align="center"><img src="docs/fenetre.png" width="360" alt="La fenêtre de PodLink"></p>

## Fonctions

| | Linux | Windows |
|---|:---:|:---:|
| Icône discrète dans la barre des tâches, notifications | ✓ | ✓ |
| Connexion, déconnexion, appairage depuis PodLink | ✓ | paramètres Bluetooth de Windows |
| Batterie gauche, droite et boîtier, au pourcent près, charge | ✓ | batterie globale |
| Alerte de batterie faible | ✓ | ✓ |
| Réduction de bruit, transparence, adaptatif (avec intensité) | ✓ | — |
| Détection des oreilles : pause en retirant un écouteur, reprise en le remettant | ✓ | — |
| Détection de conversation : le son baisse quand tu parles | ✓ | — |
| Réglages des AirPods : volume personnalisé, glissement sur la tige, pause si tu t'endors, volume des sons… | ✓ | — |
| Audio : musique (A2DP, AAC) ou appel (micro), sortie par défaut | ✓ | géré par Windows |
| Démarrage avec la session | ✓ | ✓ |

**Pourquoi moins de fonctions sous Windows ?** Les réglages des AirPods passent par un canal Bluetooth L2CAP propre à Apple (AAP). Linux permet à une application de l'ouvrir ; Windows non, il faudrait un pilote noyau. Les AirPods associés à un compte iCloud chiffrent aussi leurs annonces Bluetooth LE : on ne peut pas y lire la batterie de chaque écouteur.

Testé sous Linux avec des AirPods Pro 3. La version Windows est compilée et vérifiée automatiquement, mais pas encore essayée sur une vraie machine : tes retours sont les bienvenus. Les autres AirPods (2, 3, 4, Pro, Pro 2, Max) parlent le même protocole : seuls les réglages qu'ils annoncent sont affichés.

<p align="center"><img src="docs/illustrations.png" width="640" alt="Illustrations des écouteurs et du boîtier"></p>

## Installation

Télécharge le binaire de ta plateforme dans les [versions](../../releases), puis :

**Linux** (toutes distributions x86_64 ou ARM64, glibc 2.28 ou plus) :

    tar xf podlink-linux-x86_64.tar.gz
    ./podlink install

Il faut BlueZ (présent partout) et, pour le choix de la sortie audio et la baisse du son, `pactl` (PipeWire avec `pipewire-pulse`, ou PulseAudio). L'icône utilise le standard StatusNotifierItem : KDE, Xfce, Cinnamon, Budgie, LXQt… Sous GNOME, il faut l'extension « AppIndicator ».

**Windows 10 ou 11** : lance `podlink.exe install` depuis un terminal, ou double-clique sur `podlink.exe` pour simplement l'essayer.

`install` copie le programme dans ton dossier utilisateur (`~/.local/bin` ou `%LOCALAPPDATA%\Programs\PodLink`), ajoute PodLink au menu et au démarrage de la session. `podlink uninstall` retire tout cela.

### Compiler

    cargo build --release

Rust 1.89 ou plus récent. Sous Linux, aucune bibliothèque de développement n'est nécessaire.

## Utilisation

    podlink ui                      # fenêtre (aussi : menu « PodLink », clic sur l'icône)
    podlink status                  # état, batterie, mode
    podlink connect | disconnect | toggle
    podlink mode off|anc|transparency|adaptive    # pour des raccourcis clavier
    podlink ui --demo               # la fenêtre avec des AirPods fictifs

Icône : clic gauche pour ouvrir ou fermer la fenêtre, clic droit pour le menu (modes de bruit). Sous Linux, le clic milieu connecte ou déconnecte.

## Si quelque chose coince (Linux)

- **La connexion échoue** (`page-timeout`, `le-connection-abort`) : mets `ControllerMode = bredr` dans `/etc/bluetooth/main.conf`, puis lance `sudo systemctl restart bluetooth`.
- **Des fonctions avancées manquent** : ajoute `DeviceID = bluetooth:004C:0000:0000` dans la section `[General]` du même fichier (le PC se présente comme un appareil Apple), puis redémarre bluetooth.
- **Journaux** : `podlink daemon` dans un terminal ; `PODLINK_DEBUG=1 podlink daemon` affiche aussi chaque paquet échangé avec les AirPods.

Hors de portée hors iOS : mesure du rythme cardiaque, traduction en direct, test auditif, partage audio.

## Fonctionnement

- `src/aap.rs` : le protocole des AirPods (paquets, batterie, oreilles, réglages), d'après le travail de rétro-ingénierie du projet [LibrePods](https://github.com/kavishdevar/librepods).
- `src/daemon.rs` : le service en arrière-plan, commun aux deux systèmes.
- `src/platform/` : ce qui dépend du système. Linux : BlueZ, PipeWire, MPRIS et notifications sur D-Bus. Windows : WinRT, contrôles multimédias du système et notifications.
- `src/ui.rs` et `src/art.rs` : la fenêtre (egui) et les illustrations, calculées pixel par pixel au démarrage.
- La fenêtre et la ligne de commande parlent au service par un socket local (socket Unix ou tube nommé).

PodLink n'est ni affilié à Apple ni approuvé par Apple. AirPods est une marque d'Apple Inc.

---

### English

PodLink brings AirPods features to Linux and Windows in a single Rust binary: per-bud and case battery, noise control (ANC, transparency, adaptive), ear detection with auto pause/resume, conversation awareness, and AirPods settings. Advanced features use Apple's L2CAP accessory protocol, which only Linux lets applications open. On Windows you get the tray icon, notifications, the overall battery level and autostart. Run `podlink install` to set it up, and `podlink ui --demo` to see the window without AirPods. The interface is in French.
