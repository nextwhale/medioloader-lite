# MedioLoader Lite

**Un navigateur de bureau gratuit et open source pour télécharger. Trois sites de vidéo en téléchargement gratuit — jusqu'à la 720p.**

MedioLoader Lite est un navigateur depuis lequel on peut télécharger. Ouvrez une vidéo sur YouTube, TikTok ou
X (Twitter), appuyez sur **Ressources multimédias**, choisissez une qualité jusqu'à la 720p, et le fichier se
retrouve sur votre disque. Il est écrit en Rust avec
[Native Shell](https://nsh.dev), n'a aucun backend et n'envoie de données nulle part.

Il ne télécharge pas les playlists, les chaînes, les albums ni les profils entiers, n'enregistre pas les flux en
direct et ne transcode jamais. Les autres sites (Instagram, Twitch, Vimeo, Reddit et plus de 2 000 autres),
les résolutions supérieures et les téléchargements par lots relèvent de
[**MedioLoader Pro**](https://www.medioloader-pro.com/?utm_source=oss-lite&utm_medium=readme&utm_campaign=oss-lite).

**Lire ceci en :** [English](README.md) · [简体中文](README_zh.md) · [Français](README_fr.md) ·
[Português](README_pt.md) · [Español](README_es.md) · [日本語](README_ja.md) · [한국어](README_ko.md) ·
[العربية](README_ar.md) · [हिन्दी](README_hi.md) · [Tiếng Việt](README_vn.md) · [Bahasa Indonesia](README_id.md)

![La page du nouvel onglet : les tuiles YouTube, TikTok et X, des tuiles Pro verrouillées, et le guide en trois étapes](docs/images/main-en.png)

![Une vidéo en cours de lecture pendant que son téléchargement gratuit en 720p progresse dans la liste des téléchargements](docs/images/download-en.png)

## Télécharger

Récupérez le fichier pour votre plateforme et votre architecture depuis la
[dernière publication](https://github.com/nextwhale/medioloader-lite/releases/latest) :

| Plateforme | Architecture | Fichier |
| --- | --- | --- |
| macOS 14+ | Apple silicon (arm64) | `MedioLoaderLite-<version>-macos-aarch64.dmg` |
| macOS 14+ | Intel (x86_64) | `MedioLoaderLite-<version>-macos-x86_64.dmg` |
| Windows 10/11 | x86_64 | `MedioLoaderLite-<version>-windows-x86_64.zip` |
| Linux | x86_64 | `MedioLoaderLite-<version>-linux-x86_64.tar.gz` |

Les deux versions pour macOS sont volontairement distinctes : choisissez celle qui correspond à votre machine
(menu Apple → À propos de ce Mac). Sur macOS, installez depuis le `.dmg` — il contient le guide de premier
lancement.

## Premier lancement

Les versions publiées ne sont pas notarisées par Apple et ne portent pas de certificat Windows payant, le premier
lancement affiche donc un avertissement. Ce n'est pas un virus : le code source de cette application et de chaque
programme qu'elle embarque est listé sur la page des publications.

- **macOS :** ouvrez le `.dmg`, glissez **MedioLoader Lite** dans **Applications**, puis faites
  **clic droit → Ouvrir** et appuyez encore sur **Ouvrir**. Si le message indique que l'application est
  « endommagée », autorisez-la dans **Réglages système → Confidentialité et sécurité → Ouvrir quand même**.
- **Windows :** décompressez l'archive et lancez `MedioLoaderLite.exe` ; sur l'écran SmartScreen, appuyez sur
  **Plus d'informations → Exécuter quand même**.
- **Linux :** extrayez l'archive et lancez `MedioLoader Lite/MedioLoaderLite`.

## Sites pris en charge

Les téléchargements gratuits couvrent exactement ces trois sites, jusqu'à la 720p ; les résolutions supérieures et
tous les autres sites relèvent de MedioLoader Pro.

| Site | Une vidéo, c'est |
| --- | --- |
| YouTube | une page de visionnage, un lien `youtu.be`, un Short, un lecteur intégré, une page `/live/` ou une page de visionnage YouTube Music |
| TikTok | une publication `/@user/video/<id>` |
| X (Twitter) | une publication `/status/<id>` avec une vidéo |

## Configuration requise

| Plateforme | Minimum |
| --- | --- |
| macOS | 14 (Sonoma) ou version ultérieure, Apple silicon ou Intel (version correspondante) |
| Windows | Windows 10 1809+ ou Windows 11, x86_64, avec [WebView2 Runtime](https://developer.microsoft.com/microsoft-edge/webview2/) |
| Linux | x86_64, glibc 2.39+, GTK 4.14+, WebKitGTK 6.0 et GStreamer 1.14+ (version best effort) |

## Confidentialité

- Aucun serveur, aucun compte, aucune télémétrie. L'application ne téléverse rien vous concernant.
- Les paramètres, la file d'attente, les cookies importés et les journaux se trouvent dans le répertoire de
  données d'application de la plateforme : `~/Library/Application Support/Medioloader-lite` (macOS),
  `%APPDATA%\Medioloader-lite` (Windows), `$XDG_DATA_HOME/Medioloader-lite` ou `~/.local/share/Medioloader-lite`
  (Linux). Un dossier `com.medioloader.lite` issu d'une version plus ancienne y est déplacé au démarrage suivant ;
  le dossier `MedioLoader` de l'édition professionnelle n'est jamais lu ni écrit.
- Les téléchargements terminés vont dans un seul dossier fixe : `~/Downloads/MedioLoader Lite/` (Windows :
  `%USERPROFILE%\Downloads\MedioLoader Lite\`). **Paramètres → Téléchargements → Ouvrir le dossier** y mène.
- Le navigateur intégré navigue déconnecté. Quand une page exige une connexion, le panneau médias propose
  d'importer les cookies depuis votre navigateur (ou un fichier `cookies.txt`), utilisés uniquement pour le
  téléchargement, et peut de nouveau supprimer cette session.
- Les seules requêtes partent vers les sites que vous visitez, vers GitHub pour les mises à jour de l'application
  et des composants, et vers le site Pro quand vous cliquez sur un lien promotionnel. Les liens externes portent
  des paramètres UTM ; rien n'est signalé depuis l'application.
- Le navigateur intégré conserve les données des sites (cookies, stockage local) pendant la navigation, comme
  n'importe quel navigateur.

## Licence

MedioLoader Lite est distribué sous **GNU General Public License v3.0** ; voir `LICENSE` et `NOTICE`.

Il embarque trois programmes autonomes exécutés comme processus fils — un résolveur de médias (yt-dlp), un moteur
de scripts (quickjs-ng) et un fusionneur de médias (FFmpeg). Ce sont des œuvres agrégées : cette application ne
les lie ni ne les intègre, et chacun conserve sa propre licence. `THIRD_PARTY_LICENSES.md` liste pour chacun le
dépôt amont, l'étiquette de publication, l'asset, le SHA-256 et le texte de licence. FFmpeg est une compilation
statique sous licence GPL et le résolveur embarque des composants GPL ; `NOTICE` consigne l'offre écrite pour
leur source correspondante au titre de GPLv3 §6(b), et chaque archive de publication contient la source propre du
résolveur dans `vendor/yt-dlp-<tag>.tar.gz` à côté de `vendor/gpl-3.0.txt`.

## Compiler depuis le code source

Vous avez besoin de **Rust 1.97+** et de **nsh 0.9.x** (`nsh.json` fixe `>=0.9, <0.10`) :

```sh
curl -fsSL https://nsh.dev/install.sh | sh          # macOS and Linux
irm https://nsh.dev/install.ps1 | iex               # Windows (PowerShell)

git clone https://github.com/nextwhale/medioloader-lite.git
cd medioloader-lite
bash scripts/fetch-components.sh --os macos --arch arm64   # macos|windows|linux, arm64|x86_64
nsh run
```

Sur Linux, installez d'abord les paquets de développement GTK 4 / WebKitGTK 6.0
(`sudo apt-get install libgtk-4-dev libwebkitgtk-6.0-dev pkg-config clang` sur Ubuntu 24.04). Tests :
`cargo test` et `nsh test`. Conditionnez le paquet comme le fait la CI :
`bash scripts/fetch-components.sh --os macos --arch arm64 && nsh package --target macos --arch arm64 -o dist`.

## Contribuer

Les rapports de bogues et les demandes de fusion sont les bienvenus sur
[github.com/nextwhale/medioloader-lite](https://github.com/nextwhale/medioloader-lite) ; lisez d'abord
`CONTRIBUTING.md`.
