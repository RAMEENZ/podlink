# Revue Linux de PodLink

## Périmètre et vérifications

La revue porte sur le parcours Linux de la version 0.3.0, depuis les lanceurs jusqu’au canal Bluetooth, aux contrôles audio et à la fenêtre. Les changements du service, du protocole et de la configuration touchent aussi le code partagé avec Windows. La compilation Windows et le pilote restent hors de cette validation.

Sous KDE avec PipeWire 1.6.12, le nouveau client a interrogé BlueZ, pactl et le service déjà installé. Les AirPods Pro 3 utilisaient le profil A2DP AAC. Les deux batteries, le mode Transparence et le port des écouteurs étaient disponibles via AAP. BlueZ ne fournissait aucun pourcentage. Le boîtier ne figurait pas dans la réponse. Le profil d’appel LC3 à 24 kHz était disponible. Le test a laissé la sortie, le volume et les modes inchangés.

Le service en cours n’a pas été remplacé. Ce relevé confirme la lecture de l’état existant. Les transitions du nouveau service restent à tester sur le matériel.

## Corrections et risques résiduels

| Zone | Correction | Point de vigilance |
|---|---|---|
| BlueZ | La recherche mémorise son adaptateur. Son arrêt ne rallume plus la radio. La suppression cible l’adaptateur propriétaire. | En présence de plusieurs radios actives, la recherche en choisit une seule. |
| Choix de la paire | Le service privilégie la paire connectée et écarte les appareils identifiés uniquement par le constructeur sans indice audio. | Un appareil renommé peut demander une sélection manuelle. |
| AAP et batterie | Une session périmée cesse de publier ses événements. Les trames de batterie tronquées sont ignorées. Les niveaux de secours ne déclenchent plus d’alerte hors connexion. | La connexion L2CAP reste bloquante dans son fil. Un délai du noyau peut retarder la paire suivante. |
| Audio | Le profil actif compatible est conservé. Les profils indisponibles sont écartés. Le mode Appel attend le micro. Les changements sont sérialisés. | Une opération pactl déjà engagée peut se terminer après une déconnexion. Les appels externes restent synchrones. |
| Conversation | Le volume ne monte plus quand il est très bas. La restauration vérifie la sortie et le pourcentage courant. | Un pourcentage arrondi ne distingue pas deux réglages voisins. Le traitement ne préserve pas une balance stéréo personnalisée. |
| Bureau | Démarrage silencieux, action de connexion du lanceur, notifications associées à PodLink, relance du service depuis la fenêtre. | Le rendu sous GNOME, les lecteurs d’écran, les écrans à échelles différentes et la navigation clavier restent à vérifier. |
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

## Avant diffusion

1. Tester le nouveau service seul. Ouvrir puis fermer le boîtier et contrôler les niveaux, la disparition des données obsolètes et le nombre de notifications.
2. Alterner musique et appel pendant un enregistrement. Vérifier la source réelle et le retour au profil stéréo. Répéter après une sortie de veille.
3. Retirer un écouteur pendant la lecture, puis le remettre. Vérifier aussi un lecteur déjà en pause et deux lecteurs ouverts. Le code MPRIS mémorise les lecteurs actifs sans confirmer la réussite de chaque pause.
4. Parler pendant la lecture, modifier manuellement le volume, puis vérifier sa conservation. Refaire le test à volume nul et en quittant pendant la conversation.
5. Tester une deuxième paire pendant une tentative de reconnexion. Vérifier que le nom, les contrôles et les alertes suivent uniquement la paire sélectionnée.
6. Contrôler sous KDE et GNOME les actions du lanceur, la fermeture depuis la barre système, la session sans Bluetooth et la relance de PipeWire.
