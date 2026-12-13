# WildStar Launcher (Bezgelor)

[![Build](https://github.com/Tealwen/wildstar-launcher/actions/workflows/build.yml/badge.svg)](https://github.com/Tealwen/wildstar-launcher/actions/workflows/build.yml)

Launcher en Rust ([Tauri 2](https://tauri.app)) pour jouer à WildStar sur le serveur d'émulation
[Bezgelor](https://bezgelor.com). Projet de fan, non officiel, sans lien avec NCSOFT ni Carbine Studios.

1. **Télécharge** le client WildStar build 16042 (`WildStar-16042.zip`, 17,0 Go), en plusieurs connexions
   simultanées (8 par défaut, réglable de 1 à 16), depuis le miroir du serveur Phynaria, ou depuis Internet Archive
   (`https://archive.org/download/wildstar_client/WildStar-16042.zip`) si le miroir ne répond pas. Le zip est découpé en morceaux de 32 Mio ; l'avancement de chaque morceau
   est enregistré, donc un téléchargement interrompu reprend où il s'est arrêté. Le SHA-1 publié par Internet
   Archive est contrôlé à la fin.
2. **Extrait** le zip dans le dossier choisi (CRC de chaque fichier contrôlé), puis supprime le zip si l'option est cochée.
3. **Remet les dates** des fichiers de `Patch` à celles que liste `Patch\Patch.index` (sinon le jeu ouvre l'ancien
   patcher NCSOFT). Seuls les fichiers dont la taille et le SHA-1 correspondent sont touchés.
4. **Lance** `Client64\WildStar64.exe` avec `CreateProcess` et la ligne de commande
   `/auth <serveur> /authNc <serveur> /lang <fr|en|de> /patcher <serveur> /SettingsKey WildStar /realmDataCenterId <n>`.

**Bezgelor Field Kit** (option, activée par défaut) : l'add-on de Bezgelor pour signaler un problème depuis le jeu
([présentation](https://bezgelor.com/help/field-kit)). Juste avant chaque lancement, le launcher télécharge
`https://bezgelor.com/downloads/field-kit.zip` (~120 Ko) et, si la version a changé (SHA-256), le remet dans
`%APPDATA%\NCSOFT\WildStar\Addons\BezgelorFieldKit`. Sans réseau, la version installée est gardée et le jeu démarre
quand même. Désactivé, l'add-on est sorti du dossier `Addons` (rangé dans `AddonsDisabled`, comme les autres add-ons désactivés), sans être
supprimé. Le changement s'applique dès l'enregistrement des réglages.

**Add-ons** (bouton « Add-ons » de la barre de titre), pour les add-ons du jeu dans `%APPDATA%\NCSOFT\WildStar\Addons` :

- onglet **Installés** : chaque add-on (nom, auteur et description lus dans son `toc.xml`), avec un interrupteur pour
  l'activer ou le désactiver (un add-on désactivé est rangé dans `AddonsDisabled`, ses réglages sont gardés), un bouton
  pour le supprimer, « Installer un zip… » (un zip peut contenir plusieurs add-ons) et « Rechercher les mises à jour »
  pour les add-ons venus de CurseForge ;
- onglet **CurseForge** : recherche dans les add-ons WildStar de CurseForge et installation en un clic. Le catalogue
  passe par un petit relais PHP sur le serveur Phynaria, qui garde la clé de l'API CurseForge
  (voir [`server/README.md`](server/README.md)). Le zip est téléchargé sur le CDN de CurseForge, et sa taille et son
  SHA-1 sont contrôlés. Si l'auteur n'autorise pas le téléchargement par des applications tierces, le bouton « Page »
  ouvre sa fiche.

**Vérifier et réparer** (Réglages > Dépannage), quand le jeu ne démarre pas, ouvre l'ancien patcher ou plante :

- remet les dates des fichiers de `Patch`, `Client64` et `Client` d'après les listes du client (`Patch.index`,
  `Client64.index`, `Client.index`), seulement pour les fichiers dont la taille et le SHA-1 correspondent ;
- retire la marque « téléchargé depuis Internet » des `.exe` et `.dll` de `Client64` ;
- vérifie et signale, sans rien changer : client complet (`ClientData.archive`, `version.txt` = 16042), ports du
  serveur (6600, 23115, 24000), place libre, rapports du dossier `Errors`, plantages de WildStar dans le journal de
  Windows, blocages de Windows Defender, accès contrôlé aux dossiers (protection contre les ransomwares) ;
- « Copier le rapport » met le résultat en texte dans le presse-papiers, à coller sur Discord.

Idée et liste des vérifications reprises du script `WildStar-Fix.ps1` d'un joueur de Bezgelor, réécrites en Rust.

Un client déjà installé (par exemple `C:\Program Files (x86)\NCSOFT\WildStar`) est détecté et utilisé tel quel.

**Sources** (`CLIENT_SOURCES` dans `src/config.rs`, essayées dans l'ordre) :

| Source | Débit mesuré |
|---|---|
| Miroir Phynaria (`launcher.phynaria.fr:8443`) | ~117 Mo/s avec 8 connexions (17 Go en ~2 min 30) |
| Internet Archive (secours) | 15 à 30 Mo/s pendant ~100 Mo, puis quelques Mo/s : l'adresse IP est bridée |

Après 3 échecs d'affilée sur une connexion, le launcher passe à la source suivante. Le contrôle du SHA-1 à la fin
garantit le fichier quelle que soit la source.

## Mise à jour du launcher

Au démarrage, le launcher consulte la dernière Release de ce dépôt. Si elle est plus récente, un bandeau propose
la mise à jour (aussi : Réglages → Rechercher une mise à jour). Chaque fichier téléchargé est vérifié avec
l'empreinte SHA-256 que GitHub publie.

| Installation | Mise à jour |
|---|---|
| Windows, exécutable portable | remplacé sur place puis relancé |
| Windows, installeur NSIS ou MSI | l'installeur de la nouvelle version est lancé |
| Linux, AppImage | remplacé sur place puis relancé |
| Linux deb/rpm, macOS | la page de la Release s'ouvre |

## Télécharger

Les versions compilées sont dans les [Releases](https://github.com/Tealwen/wildstar-launcher/releases), et pour
chaque commit dans les artefacts de l'onglet [Actions](https://github.com/Tealwen/wildstar-launcher/actions) :

| Plateforme | Fichiers |
|---|---|
| Windows x64 | installeur NSIS (`.exe`), MSI, exécutable portable |
| Linux x64 | `.deb`, `.rpm`, `.AppImage` |
| macOS (Apple Silicon et Intel) | `.dmg` |

WildStar est un jeu Windows. Sous Linux et macOS, le launcher télécharge et prépare le client normalement, puis lance
le jeu avec Wine (`wine` dans le PATH, ou le chemin donné par la variable d'environnement `WINE`). **Ce mode est
expérimental et n'a pas été essayé.** Les builds macOS ne sont pas signés : clic droit → Ouvrir au premier lancement.

## Compiler

Prérequis : Rust 1.85+ (édition 2024). Windows : WebView2 (fourni avec Windows 10/11). Linux : `libwebkit2gtk-4.1-dev`,
`libgtk-3-dev`, `libssl-dev` (voir le workflow). Pas de Node.js pour compiler : l'interface est en HTML/CSS/JS dans `ui/`.

```powershell
cargo build --release          # target\release\wildstar-launcher.exe (portable)
cargo test                     # tests hors réseau
cargo test -- --ignored        # + tests réels : téléchargement/reprise, Patch.index du client NCSOFT installé
npx @tauri-apps/cli@2 build    # installeurs de la plateforme courante (demande Node.js)
```

Pour essayer le launcher sans toucher à ses vrais réglages, donnez-lui un autre fichier :
`$env:WILDSTAR_LAUNCHER_CONFIG = "C:\essai\config.json"` (la variable `APPDATA` ne suffit pas, Tauri l'ignore).
Les tests réels lisent le client indiqué par `WILDSTAR_DIR`.

Pousser un tag `vX.Y.Z` lance le workflow et publie une Release avec les paquets des trois plateformes.

## Organisation

| Fichier | Rôle |
|---|---|
| `src/main.rs` | Commandes Tauri (état, réglages, installation, annulation, lancement) |
| `src/install.rs` | Téléchargement parallèle avec reprise et SHA-1, extraction du zip |
| `src/patch_index.rs` | Lecture des listes du client (`Patch.index`, `Client64.index`, `Client.index` : KCAP/AIDX) et remise des dates |
| `src/diagnose.rs` | « Vérifier et réparer » : dates, client complet, serveur, journaux et protections de Windows |
| `src/updater.rs` | Mise à jour du launcher depuis les Releases GitHub |
| `src/addons.rs` | Onglet Add-ons : liste, activation, suppression, installation (zip ou CurseForge via le relais) |
| `src/fieldkit.rs` | Bezgelor Field Kit : installation et mise à jour avant chaque lancement |
| `src/win.rs` | Lancement du jeu (`CreateProcessW`, ou Wine hors Windows), espace disque libre, presse-papiers |
| `src/config.rs` | Réglages (`config.json` dans le dossier de configuration de l'application) et constantes du client |
| `ui/` | Interface (`addons.js` : onglet Add-ons ; `diag.js` : Vérifier et réparer) |
| `server/curseforge.php` | Relais CurseForge à déposer sur le serveur Phynaria (garde la clé de l'API) |
| `.github/workflows/build.yml` | Build et paquets Windows, Linux, macOS ; Release sur tag |

## Place disque

Il faut environ 34 Go libres pendant l'installation (zip + client extrait), 17 Go ensuite si le zip est supprimé.
Sous Windows, installez de préférence hors de `Program Files` : y remettre les dates des fichiers demande les droits
administrateur.
