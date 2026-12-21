# Revue Linux de PodLink

## Périmètre et vérifications

La revue porte sur le parcours Linux de la version 0.3.0, depuis les lanceurs jusqu’au canal Bluetooth, aux contrôles audio et à la fenêtre. Les changements du service, du protocole et de la configuration touchent aussi le code partagé avec Windows. Clippy a vérifié la cible Windows MSVC en plus de Linux. Les essais sur le matériel concernent Linux.

Sous KDE avec PipeWire 1.6.12, le nouveau client a interrogé BlueZ, pactl et le service déjà installé. Les AirPods Pro 3 utilisaient le profil A2DP AAC. Les deux batteries, le mode Transparence et le port des écouteurs étaient disponibles via AAP. BlueZ ne fournissait aucun pourcentage. Le boîtier ne figurait pas dans la réponse. Le profil d’appel LC3 à 24 kHz était disponible. Le test a laissé la sortie, le volume et les modes inchangés.

## Essais du nouveau service

Après installation du binaire optimisé, le canal AAP a rouvert sans changement de sortie ni de volume. Sur un cycle de déconnexion et de reconnexion des AirPods Pro 3, les anciens niveaux ont disparu à la déconnexion. Après la commande de reconnexion, BlueZ a signalé la connexion à 1,25 s. La sortie PipeWire initiale et les deux pourcentages étaient disponibles à 3,96 s. Ces temps décrivent un essai unique. Aucun signal sonore de test n’a été joué.

Lors de cet essai, la batterie et le port des écouteurs ont été signalés sans les réglages. La réouverture du canal de contrôle a permis de retrouver 21 réglages et le mode Transparence. Le service tente désormais une seule réouverture si aucun réglage n’arrive, en dehors des conversations et des pauses automatiques. Cette récupération automatique a été vérifiée sur un canal simulé avec deux ouvertures successives. Le premier canal fournissait uniquement la batterie et le port, le second renvoyait également le mode de bruit. La sortie Bluetooth est restée connectée, avec un seul bandeau. Les niveaux de secours peuvent être visibles brièvement pendant la récupération. Le déclenchement automatique reste à confirmer lors d’une nouvelle occurrence sur les écouteurs réels.

Sur KDE Wayland, un aperçu manuel a été lancé avec les niveaux réels. Les contrôles automatiques ont été menés séparément sur un bureau KWin virtuel avec BlueZ et le serveur de notifications simulés. Ils ont vérifié l’absence de bandeau au lancement, l’apparition d’une seule surface à la connexion, sa fermeture anticipée, l’inhibition et le retour à une notification système avec batterie quand le bandeau est désactivé.

## Corrections et risques résiduels

| Zone | Correction | Point de vigilance |
|---|---|---|
| BlueZ | Le service écoute les changements de connexion BlueZ. La recherche mémorise son adaptateur. Son arrêt ne rallume plus la radio. La suppression cible l’adaptateur propriétaire. | En présence de plusieurs radios actives, la recherche en choisit une seule. |
| Choix de la paire | Le service privilégie la paire connectée et écarte les appareils identifiés uniquement par le constructeur sans indice audio. | Un appareil renommé peut demander une sélection manuelle. |
| AAP et batterie | Une session périmée cesse de publier ses événements. Les trames de batterie tronquées sont ignorées. Les niveaux de secours ne déclenchent plus d’alerte hors connexion. | La connexion L2CAP reste bloquante dans son fil. Un délai du noyau peut retarder la paire suivante. |
| Audio | Le profil actif compatible est conservé. Les profils indisponibles sont écartés. Le mode Appel attend le micro. Les changements sont sérialisés. | Une opération pactl déjà engagée peut se terminer après une déconnexion. Les appels externes restent synchrones. |
| Conversation | Le volume ne monte plus quand il est très bas. La restauration vérifie la sortie et le pourcentage courant. | Un pourcentage arrondi ne distingue pas deux réglages voisins. Le traitement ne préserve pas une balance stéréo personnalisée. |
| Bureau | Démarrage silencieux, action du lanceur, bandeau Wayland sans capture du clavier ni de la souris, notifications système de secours. | Le rendu sous GNOME, les lecteurs d’écran, les écrans à échelles différentes et la navigation clavier restent à vérifier. |
| Stockage et IPC | Les réglages sont écrits dans un fichier temporaire avant remplacement. Les requêtes locales sont limitées à 4 Kio et les lectures Unix ont un délai. | Le serveur crée encore un fil par connexion. Les échecs de sauvegarde sont journalisés sans alerte dans la fenêtre. |

## Reproduire les contrôles

Depuis le dépôt, exécuter les contrôles courants puis le diagnostic.

```sh
cargo fmt --check
cargo clippy --locked --all-targets -- -D warnings
cargo test --locked
cargo run --locked -- diagnostic
```

Avec une paire connectée, pactl disponible et le service actif, lancer le test matériel en lecture seule.

```sh
cargo test --locked live_airpods -- --ignored
```

L’installation a été vérifiée dans un profil temporaire avec une espace dans le chemin et des bus D-Bus isolés. Les fichiers du menu, du bureau et du démarrage passent desktop-file-validate. La mise à jour conserve le démarrage désactivé après retrait du fichier d’autostart. La désinstallation retire le binaire et les raccourcis.

Pour vérifier le rendu sans AirPods, utiliser `cargo run --locked -- popup --demo` sous Wayland et `cargo run --locked -- ui --demo` pour la fenêtre. La commande suivante exporte les trois variantes du bandeau en PNG dans un répertoire temporaire.

```sh
export PODLINK_ART="$(mktemp -d)"
cargo test --locked card_with_and_without_case
ls "$PODLINK_ART"
```

## Avant diffusion

1. Tester le nouveau service seul. Ouvrir puis fermer le boîtier et contrôler les niveaux, la disparition des données obsolètes et le nombre de notifications.
2. Alterner musique et appel pendant un enregistrement. Vérifier la source réelle et le retour au profil stéréo. Répéter après une sortie de veille.
3. Retirer un écouteur pendant la lecture, puis le remettre. Vérifier aussi un lecteur déjà en pause et deux lecteurs ouverts. Le code MPRIS mémorise les lecteurs actifs sans confirmer la réussite de chaque pause.
4. Parler pendant la lecture, modifier manuellement le volume, puis vérifier sa conservation. Refaire le test à volume nul et en quittant pendant la conversation.
5. Tester une deuxième paire pendant une tentative de reconnexion. Vérifier que le nom, les contrôles et les alertes suivent uniquement la paire sélectionnée.
6. Contrôler sous KDE et GNOME les actions du lanceur, la fermeture depuis la barre système, la session sans Bluetooth et la relance de PipeWire.
