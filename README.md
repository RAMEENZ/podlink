# PodLink

**Tes AirPods sur Linux et Windows, comme sur un iPhone.** Batterie de chaque écouteur et du boîtier, réduction de bruit, transparence, mode adaptatif, pause quand tu retires un écouteur. Un seul fichier, gratuit, sans compte ni publicité, installé en un double-clic.

<p align="center"><img src="docs/fenetre.png" width="360" alt="La fenêtre de PodLink"></p>

Les captures présentent la version de développement. Les nouveautés du bandeau Wayland et du diagnostic Linux sont disponibles en compilant la branche `main`.

## Installer en une minute

1. Télécharge le fichier de ton système :
   - **Windows 10 ou 11** : [podlink-windows-x86_64.zip](../../releases/latest/download/podlink-windows-x86_64.zip)
   - **Linux PC** : [podlink-linux-x86_64.tar.gz](../../releases/latest/download/podlink-linux-x86_64.tar.gz)
   - **Linux ARM** (Raspberry Pi 4/5, ordinateurs ARM) : [podlink-linux-arm64.tar.gz](../../releases/latest/download/podlink-linux-arm64.tar.gz)
2. Décompresse-le.
3. **Double-clique sur `podlink`** (`podlink.exe` sous Windows).

C'est tout. PodLink s'installe dans ton dossier personnel, sans droits administrateur. Il ajoute son icône au menu et au bureau, se lance à l'ouverture de session et ouvre sa fenêtre pour trouver tes AirPods. Pour mettre à jour, double-clique de la même façon sur une version plus récente.

> **Windows affiche « Windows a protégé votre ordinateur » ?** C'est normal pour un programme gratuit qui n'a pas acheté de certificat de signature. Clique sur « Informations complémentaires », puis « Exécuter quand même ». Le code est ici, tu peux le lire ou le compiler toi-même.

<details>
<summary>En une commande, depuis un terminal</summary>

Linux :

    cd "$(mktemp -d)" && curl -fsSL https://github.com/RAMEENZ/podlink/releases/latest/download/podlink-linux-$(uname -m | sed 's/aarch64/arm64/').tar.gz | tar xz && ./podlink install

Windows (PowerShell) :

    $d="$env:TEMP\podlink"; iwr https://github.com/RAMEENZ/podlink/releases/latest/download/podlink-windows-x86_64.zip -OutFile "$d.zip"; Expand-Archive "$d.zip" $d -Force; & "$d\podlink.exe"

</details>

**Pour tout retirer :** `podlink uninstall` (menu, icône du bureau, démarrage automatique).

## Ce que PodLink fait

| | Linux | Windows |
|---|:---:|:---:|
| Connexion et déconnexion en un clic, appairage guidé | ✓ | ✓ |
| Batterie gauche, droite et boîtier, avec la charge | ✓ au pourcent près | ✓ par paliers de 10 % |
| Alerte de batterie faible, notifications | ✓ | ✓ |
| Icône discrète près de l'horloge, démarrage avec la session | ✓ | ✓ |
| Réduction de bruit, transparence, adaptatif (avec intensité) | ✓ | — ¹ |
| Pause en retirant un écouteur, reprise en le remettant | ✓ | — ¹ |
| Le son baisse quand tu parles (détection de conversation) | ✓ | — ¹ |
| Réglages des AirPods : volume personnalisé, glissement sur la tige, pause si tu t'endors… | ✓ | — ¹ |
| Choix musique (meilleur son) ou appel (micro) | ✓ | géré par Windows |

¹ Windows réserve le canal Bluetooth de ces fonctions aux pilotes signés par Microsoft. PodLink a choisi de ne pas te demander de désactiver Secure Boot ni de passer Windows en « mode Test » : ça fragilise la sécurité du PC et bloque les anti-triche de nombreux jeux en ligne. Ces fonctions arriveront sous Windows le jour où le pilote de PodLink (`driver/`, déjà écrit) sera signé.

Compatible avec tous les AirPods : AirPods 2, 3 et 4, AirPods Pro, Pro 2 et Pro 3, AirPods Max. PodLink n'affiche que les réglages que tes AirPods annoncent. Testé avec des AirPods Pro 3 sous Linux, et sous Windows 11 pour la connexion et le volume.

<p align="center"><img src="docs/illustrations.png" width="640" alt="Illustrations des écouteurs et du boîtier"></p>

## Pourquoi PodLink plutôt qu'un autre

D'autres projets existent, et certains ont ouvert la voie : PodLink s'appuie sur le travail de rétro-ingénierie de LibrePods. Voici ce qui le distingue (comparaison faite en décembre 2026, d'après la documentation de chaque projet) :

| | PodLink | [LibrePods](https://github.com/librepods-org/librepods) | [MagicPods](https://www.windowscentral.com/software-apps/magicpods-app-airpods-windows-pcs) | [AirPodsDesktop](https://github.com/SpriteOvO/AirPodsDesktop) |
|---|---|---|---|---|
| Systèmes | Linux et Windows, même application | Linux et Android | Windows (et Linux sur Steam) | Windows |
| Prix | gratuit, code ouvert | gratuit, code ouvert | payant | gratuit, code ouvert |
| Réduction de bruit sous Windows | non, tant que le pilote n'est pas signé | — | oui, avec un pilote à installer à part | non |
| Touche à la sécurité de Windows | jamais | — | mode Test, sauf avec un pilote signé par la communauté | non |

Ce que PodLink apporte en plus :

- **Un seul fichier, rien d'autre à installer.** Il est écrit en Rust, sans bibliothèque à ajouter sur Linux, et tourne sur toutes les distributions (glibc 2.28 ou plus, x86_64 et ARM64).
- **Il s'efface.** Une icône près de l'horloge, une notification à la connexion, et c'est tout. Il démarre avec ta session et ne s'affiche que quand tu en as besoin.
- **Il respecte ton PC.** Pas de compte, pas de publicité, pas de télémétrie, rien d'envoyé sur Internet. Sous Windows, il ne demande ni droits administrateur, ni mode Test, ni Secure Boot désactivé.
- **Une vraie interface,** dans l'esprit de celle d'un iPhone, avec des illustrations de tes écouteurs. Elle est en français.
- **Pilotable depuis un terminal** (`podlink mode anc`), donc depuis un raccourci clavier.

## Utilisation

La fenêtre suffit : menu « PodLink » ou clic sur l'icône. Clic gauche sur l'icône pour ouvrir ou fermer la fenêtre, clic droit pour le menu. Sous Linux, le clic milieu connecte ou déconnecte. Le lanceur propose aussi cette action dans son menu contextuel sur les bureaux compatibles. À l’ouverture de session, PodLink reste discret même si aucune paire n’est configurée. Ouvre la fenêtre pour démarrer la recherche. Active d’abord le Bluetooth dans les paramètres système.

### Bandeau de connexion sous Linux

<p align="center"><img src="docs/bandeau.png" width="364" alt="Bandeau de connexion avec la batterie de chaque écouteur et celle du boîtier en charge"></p>

Sur KDE Plasma et les autres bureaux Wayland qui proposent le protocole `wlr-layer-shell`, un bandeau apparaît en haut de l’écran pendant cinq secondes. Il laisse passer les clics et le clavier. Les niveaux de batterie apparaissent dès que les AirPods les communiquent. Le boîtier figure dans le bandeau uniquement si son niveau est connu.

Pour conserver les notifications du bureau, désactive **Sur cet ordinateur → Bandeau à la connexion**. Sous X11 et sur les bureaux sans ce protocole, PodLink utilise automatiquement la notification système. Quand le bureau signale « Ne pas déranger », le bandeau automatique reste masqué. Une paire déjà connectée au démarrage du service conserve sa sortie audio et ne déclenche aucun bandeau.

### Commandes du terminal

    podlink diagnostic              # Linux, sans démarrer le service ni modifier le son
    podlink status                  # état, batterie, mode
    podlink popup                   # aperçu Wayland avec les niveaux actuels
    podlink popup --demo            # aperçu Wayland avec une paire fictive
    podlink connect | disconnect | toggle
    podlink mode off|anc|transparency|adaptive    # pour des raccourcis clavier (Linux)
    podlink ui --demo               # la fenêtre avec des AirPods fictifs

## Si quelque chose coince

**Linux**

- **Il faut** BlueZ (présent partout) et, pour le choix de la sortie audio et la baisse du son, `pactl` (`pipewire-pulse` ou `pulseaudio-utils`).
- **Pas d'icône sous GNOME :** installe l'extension « AppIndicator ». KDE, Xfce, Cinnamon, Budgie et LXQt l'affichent sans rien ajouter.
- **Le double-clic ouvre le fichier au lieu de le lancer :** clic droit, puis « Exécuter ».
- **La connexion échoue**. Ouvre le boîtier près du PC et vérifie si un autre appareil utilise déjà les AirPods. Lance `podlink diagnostic` pour contrôler BlueZ, le profil audio et la sortie.
- **La batterie BlueZ est inconnue**. Si le canal AAP est ouvert, regarde les niveaux gauche et droit affichés par PodLink. Le boîtier peut rester absent tant qu’il ne transmet pas son niveau.
- **Journaux :** `podlink daemon` dans un terminal ; `PODLINK_DEBUG=1 podlink daemon` affiche aussi chaque échange avec les AirPods.

**Windows**

- **Les AirPods n'apparaissent pas :** appaire-les d'abord dans Paramètres › Bluetooth (bouton du boîtier maintenu, voyant blanc), puis choisis-les dans PodLink.
- **La batterie ne s'affiche pas tout de suite :** ouvre le boîtier près du PC, les AirPods l'annoncent en quelques secondes.

Hors de portée en dehors d'un appareil Apple : rythme cardiaque, traduction en direct, test auditif, partage audio.

## Pour les développeurs

La [revue Linux](docs/revue-linux.md) décrit les contrôles réalisés et les essais matériels à reproduire.

    cargo build --release --locked

Rust 1.95 ou plus récent. Sous Linux, aucune bibliothèque de développement n'est nécessaire.

- `src/aap.rs` : le protocole des AirPods (paquets, batterie, oreilles, réglages) et leurs annonces Bluetooth, d'après la rétro-ingénierie du projet [LibrePods](https://github.com/librepods-org/librepods).
- `src/daemon.rs` : le service en arrière-plan, commun aux deux systèmes.
- `src/platform/` : ce qui dépend du système. Linux : BlueZ, PipeWire, MPRIS et notifications sur D-Bus. Windows : WinRT (appareils et annonces Bluetooth), Core Audio (connexion, volume), contrôles multimédias et notifications.
- `src/ui.rs` et `src/art.rs` : la fenêtre (egui) et les illustrations, calculées pixel par pixel au démarrage.
- `driver/` : le pilote Windows (KMDF, en Rust avec windows-drivers-rs) qui ouvrira le canal des AirPods une fois signé par Microsoft. Il se compile à part, avec le [WDK](https://learn.microsoft.com/windows-hardware/drivers/download-the-wdk) 10.0.26100, LLVM et [cargo-wdk](https://github.com/microsoft/windows-drivers-rs) : `cd driver && cargo wdk build --profile release --target-platform desktop`.
- La fenêtre et la ligne de commande parlent au service par un socket local (socket Unix ou tube nommé).

PodLink n'est ni affilié à Apple ni approuvé par Apple. AirPods est une marque d'Apple Inc.

---

### English

**Your AirPods on Linux and Windows, like on an iPhone.** One free, single-file Rust app, with no account, ads or telemetry. Download the file for your system from the [latest release](../../releases/latest), unzip it, and double-click `podlink`: it installs itself for your user (no admin rights), adds a menu entry and starts with your session.

- **Linux:** per-bud and case battery, noise control (ANC, transparency, adaptive), ear detection with auto pause/resume, conversation awareness and AirPods settings, through Apple's accessory protocol.
- **Windows:** connection, per-bud and case battery (10 % steps, read from the AirPods' Bluetooth broadcasts), low-battery alerts and notifications. Noise control needs a Microsoft-signed driver: PodLink never asks you to turn off Secure Boot or enable test mode.

The interface is in French. Try it without AirPods with `podlink ui --demo`.
