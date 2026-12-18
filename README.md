# MedioLoader Lite

**A free, open-source desktop download browser. Three video sites download free — up to 720p.**

MedioLoader Lite is a browser you can download from. Open a video on YouTube, TikTok or X (Twitter), press
**Media resources**, pick a quality up to 720p, and the file lands on your disk. It is written in Rust with
[Native Shell](https://nsh.dev), has no backend, and sends no data anywhere.

It does not download playlists, channels, albums or whole profiles, does not record live streams, and never
transcodes. Other sites (Instagram, Twitch, Vimeo, Reddit and 2,000+ more), higher resolutions and batch
downloads are
[**MedioLoader Pro**](https://www.medioloader-pro.com/?utm_source=oss-lite&utm_medium=readme&utm_campaign=oss-lite).

**Read this in:** [English](README.md) · [简体中文](README_zh.md) · [Français](README_fr.md) ·
[Português](README_pt.md) · [Español](README_es.md) · [日本語](README_ja.md) · [한국어](README_ko.md) ·
[العربية](README_ar.md) · [हिन्दी](README_hi.md) · [Tiếng Việt](README_vn.md) · [Bahasa Indonesia](README_id.md)

![The new tab page: YouTube, TikTok and X tiles, locked Pro tiles, and the three-step guide](docs/images/main-en.png)

![A video playing while its free 720p download runs in the Downloads list](docs/images/download-en.png)

## Download

Grab the file for your platform and architecture from the
[latest release](https://github.com/nextwhale/medioloader-lite/releases/latest):

| Platform | Architecture | File |
| --- | --- | --- |
| macOS 14+ | Apple silicon (arm64) | `MedioLoaderLite-<version>-macos-aarch64.dmg` |
| macOS 14+ | Intel (x86_64) | `MedioLoaderLite-<version>-macos-x86_64.dmg` |
| Windows 10/11 | x86_64 | `MedioLoaderLite-<version>-windows-x86_64.zip` |
| Linux | x86_64 | `MedioLoaderLite-<version>-linux-x86_64.tar.gz` |

The two macOS builds are separate on purpose: pick the one that matches your machine (Apple menu → About This
Mac). On macOS, install from the `.dmg` — it carries the first-launch guide.

## First launch

The builds are not notarized by Apple and carry no paid Windows certificate, so the first launch shows a warning.
It is not a virus: the source of this app and of every program it ships is listed on the release page.

- **macOS:** open the `.dmg`, drag **MedioLoader Lite** into **Applications**, then **right-click → Open** and
  press **Open** again. If the message says the app is "damaged", allow it under
  **System Settings → Privacy & Security → Open Anyway**.
- **Windows:** unzip the archive and run `MedioLoaderLite.exe`; on the SmartScreen prompt press
  **More info → Run anyway**.
- **Linux:** extract the archive and run `MedioLoader Lite/MedioLoaderLite`.

## Supported sites

Free downloads cover exactly these three sites, up to 720p; higher resolutions and every other site are
MedioLoader Pro's.

| Site | One video is |
| --- | --- |
| YouTube | a watch page, `youtu.be` link, Short, embed, `/live/` page or YouTube Music watch page |
| TikTok | one `/@user/video/<id>` post |
| X (Twitter) | one `/status/<id>` post with a video |

## System requirements

| Platform | Minimum |
| --- | --- |
| macOS | 14 (Sonoma) or later, Apple silicon or Intel (matching build) |
| Windows | Windows 10 1809+ or Windows 11, x86_64, with [WebView2 Runtime](https://developer.microsoft.com/microsoft-edge/webview2/) |
| Linux | x86_64, glibc 2.39+, GTK 4.14+, WebKitGTK 6.0 and GStreamer 1.14+ (best-effort build) |

## Privacy

- No server, no account, no telemetry. The app uploads nothing about you.
- Settings, the queue, imported cookies and logs live in the platform's application-data directory:
  `~/Library/Application Support/Medioloader-lite` (macOS), `%APPDATA%\Medioloader-lite` (Windows),
  `$XDG_DATA_HOME/Medioloader-lite` or `~/.local/share/Medioloader-lite` (Linux). A `com.medioloader.lite`
  folder from an older version is moved there on the next start; the professional edition's `MedioLoader` folder
  is never read or written.
- Finished downloads go to one fixed folder: `~/Downloads/MedioLoader Lite/` (Windows:
  `%USERPROFILE%\Downloads\MedioLoader Lite\`). **Settings → Downloads → Open folder** takes you there.
- The built-in browser browses logged out. When a page needs a sign-in, the media panel offers to import cookies
  from your browser (or a `cookies.txt` file), used for the download only, and can remove that sign-in again.
- The only requests go to the sites you visit, to GitHub for app and component updates, and to the Pro site when
  you click a promotion link. External links carry UTM parameters; nothing is reported from the app.
- The built-in browser keeps site data (cookies, local storage) while you browse, as any browser does.

## License

MedioLoader Lite is licensed under the **GNU General Public License v3.0**; see `LICENSE` and `NOTICE`.

It ships three standalone programs as child processes — a media resolver (yt-dlp), a script engine (quickjs-ng)
and a media merger (FFmpeg). They are aggregate works: this app neither links against nor embeds them, and each
keeps its own license. `THIRD_PARTY_LICENSES.md` lists each one's upstream repository, release tag, asset,
SHA-256 and license text. FFmpeg is a GPL-licensed static build and the resolver bundles GPL components;
`NOTICE` records the written offer for their corresponding source under GPLv3 §6(b), and every release archive
carries the resolver's own source in `vendor/yt-dlp-<tag>.tar.gz` beside `vendor/gpl-3.0.txt`.

## Build from source

You need **Rust 1.97+** and **nsh 0.9.x** (`nsh.json` pins `>=0.9, <0.10`):

```sh
curl -fsSL https://nsh.dev/install.sh | sh          # macOS and Linux
irm https://nsh.dev/install.ps1 | iex               # Windows (PowerShell)

git clone https://github.com/nextwhale/medioloader-lite.git
cd medioloader-lite
bash scripts/fetch-components.sh --os macos --arch arm64   # macos|windows|linux, arm64|x86_64
nsh run
```

On Linux install the GTK 4 / WebKitGTK 6.0 development packages first
(`sudo apt-get install libgtk-4-dev libwebkitgtk-6.0-dev pkg-config clang` on Ubuntu 24.04). Tests:
`cargo test` and `nsh test`. Package the way CI does:
`bash scripts/fetch-components.sh --os macos --arch arm64 && nsh package --target macos --arch arm64 -o dist`.

## Contributing

Bug reports and pull requests are welcome at
[github.com/nextwhale/medioloader-lite](https://github.com/nextwhale/medioloader-lite); read `CONTRIBUTING.md`
first.
