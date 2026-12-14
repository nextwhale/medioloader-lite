# MedioLoader Lite

**A free, open-source desktop download browser. Three video sites download free — up to 720p.**

MedioLoader Lite is a browser you can download from. Open a video on YouTube, TikTok or X (Twitter), click
**Media resources**, and choose a quality up to 720p; the file lands on your disk. It is written in Rust with
[Native Shell](https://nsh.dev), has no backend, and sends no data anywhere.

It does **not** download playlists, channels, hashtags, albums or whole profiles, does **not** record live
streams, and never **transcodes**. Instagram, Twitch, Vimeo, Reddit pages and every other video site show one
card instead — for
[**MedioLoader Pro**](https://www.medioloader-pro.com/?utm_source=oss-lite&utm_medium=readme&utm_campaign=oss-lite),
the commercial edition that handles 2,000+ sites, higher resolutions, batch downloads and transcoding.

[Download](#download) · [First launch](#first-launch) · [What it downloads](#what-it-downloads) ·
[System requirements](#system-requirements) · [Privacy](#privacy) · [Build from source](#build-from-source) ·
[简体中文](README.zh-CN.md)

The new tab page: the three free sites, the Pro-only sites under a lock, and the three steps.

![MedioLoader Lite's new tab page: the YouTube, TikTok and X tiles, the locked Instagram, Twitch, Vimeo and
2,000+ tiles, and the three-step guide](docs/images/main-en.png)

A video playing in the built-in browser while its free 720p download runs in the Downloads list.

![An X video page playing with the Downloads list open: 25% done, 34.6 MB of about 141 MB, with speed and part
count](docs/images/download-en.png)

## Download

Grab the file for your platform and architecture from the
[latest release](https://github.com/nextwhale/medioloader-opensource/releases/latest):

| Platform | Architecture | File |
| --- | --- | --- |
| [macOS 14+](https://github.com/nextwhale/medioloader-opensource/releases/latest) | Apple silicon (arm64) | `MedioLoaderLite-<version>-macos-aarch64.dmg` |
| [macOS 14+](https://github.com/nextwhale/medioloader-opensource/releases/latest) | Intel (x86_64) | `MedioLoaderLite-<version>-macos-x86_64.dmg` |
| [Windows 10/11](https://github.com/nextwhale/medioloader-opensource/releases/latest) | x86_64 | `MedioLoaderLite-<version>-windows-x86_64.zip` |
| [Linux](https://github.com/nextwhale/medioloader-opensource/releases/latest) | x86_64 | `MedioLoaderLite-<version>-linux-x86_64.tar.gz` |

The two macOS builds are separate on purpose: the Apple silicon build does not run on Intel Macs and the Intel
build does not run on Apple silicon. Pick the one that matches your machine (Apple menu → About This Mac).

**On macOS, install from the `.dmg`**: it is the manual install, and it carries the first-launch guide described
below. The `.tar.gz` and `.zip` archives are what the built-in updater downloads on its own.

## First launch

These releases are not notarized by Apple and carry no paid Windows certificate, so the first launch shows a
warning. It is not a virus: the source of this app and the origin of every program it ships are listed on the
release page.

**macOS**

1. Open the downloaded `.dmg` (the same steps are inside it as `如何打开.txt`), drag **MedioLoader Lite** into
   **Applications**, and open it from there.
2. **Right-click** (or hold Control and click) **MedioLoader Lite** and choose **Open**.
3. In the dialog, press **Open** again. After this the app opens with a normal double-click.

If macOS still refuses: open **System Settings → Privacy & Security**, scroll down to the **Security** section,
press **Open Anyway**, and open the app again.

If the message says the app **"is damaged"** (已损坏) rather than "cannot be opened", this Mac's Gatekeeper policy
is stricter and right-click → Open does not get past that screen. Send your macOS version and a screenshot of the
message to the [issue tracker](https://github.com/nextwhale/medioloader-opensource/issues); we are evaluating paid
notarization.

**Windows**

Unzip the archive, open the folder, and start `MedioLoaderLite.exe`. When SmartScreen says "Windows protected your
PC", press **More info** and then **Run anyway**.

**Linux**

Extract the archive and run `MedioLoader Lite/MedioLoaderLite` inside it.

## What it downloads

The free whitelist is exactly three sites, and free downloads stop at 720p — higher-resolution rows stay in
the grid greyed out with a 🔒, and MedioLoader Pro downloads them:

| Site | Free download | What counts as one video |
| --- | --- | --- |
| YouTube | ✅ up to 720p | A watch page, `youtu.be` link, Short, embed, `/live/` page, or YouTube Music watch page |
| TikTok | ✅ up to 720p | One `/@user/video/<id>` post |
| X (Twitter) | ✅ up to 720p | One `/status/<id>` post with a video |

Instagram, Twitch, Vimeo and Reddit pages are recognized but Pro-only (🔒 on the new tab page's tiles), as is
every other site — a page outside the three answers with one card offering MedioLoader Pro (2,000+ sites).

Everything else is out of scope: playlists, channels, profiles, hashtags, albums, show cases, series,
live streams, paid or DRM-protected content, and anything that is not a single media item. Those are the parts
MedioLoader Pro covers.

## What it does not do

- **No batch downloads.** No playlists, channels, user pages, hashtags, albums, collections or "download all".
- **No live recording.** A Twitch channel, a YouTube live stream and similar pages are not download targets.
- **No transcoding.** There is no "MP4 compatibility" step, no remuxing and no re-encoding. If a downloaded `.webm`
  or `.mkv` does not open in your system player, play it in VLC; converting it is a MedioLoader Pro feature.
- **No other sites, and no 1080p.** The three sites above are the complete free list, at 720p and below;
  Instagram, Twitch, Vimeo, Reddit, higher resolutions and 2,000+ further sites are MedioLoader Pro's.
- **No account in the built-in browser.** It browses logged out. When a page needs a login, the media panel offers to import
  cookies from Chrome, Edge, Brave, Chromium or Safari — or from a `cookies.txt` file you pick — and lets you remove that
  sign-in again. The login is used for the download, not for browsing.
- **No telemetry.** See [Privacy](#privacy).

## System requirements

| Platform | Minimum |
| --- | --- |
| macOS | **macOS 14 (Sonoma)** or later, Apple silicon or Intel (matching build) |
| Windows | **Windows 10 version 1809** or later, or Windows 11, x86_64; **[WebView2 Runtime](https://developer.microsoft.com/microsoft-edge/webview2/)** (installed by default on Windows 11 and by current Edge on Windows 10) |
| Linux | x86_64, **glibc 2.39** or later (Ubuntu 24.04 or later), **GTK 4.14+**, **WebKitGTK 6.0** and **GStreamer 1.14+** with the usual video/audio plug-ins |

On Windows without WebView2 the app opens a page that links to the Microsoft installer instead of the browser. On
Linux older than GTK 4.14 / WebKitGTK 6.0 the window has no page; the Linux build is best-effort (see
`docs/superpowers/notes/spike-results.md`).

## Privacy

- There is no server, no account, no telemetry and no analytics. The app uploads nothing about you.
- Settings, the download queue, cookies you import and logs stay in the platform's application-data directory:
  `~/Library/Application Support/com.medioloader.lite` (macOS), `%APPDATA%\com.medioloader.lite` (Windows),
  `$XDG_DATA_HOME/com.medioloader.lite` or `~/.local/share/com.medioloader.lite` (Linux).
- Finished downloads go to one fixed folder: `<system Downloads>/MedioLoader Lite` (created on first use). This build has
  no folder setting, so no page, file or import can change where files land; **Settings → Downloads → Open folder** takes
  you there, and moving files on afterwards is up to your file manager.
- The only network requests the app makes are to the sites you visit, to GitHub for app and component updates, and
  to the MedioLoader Pro site when you click a promotion link. External links carry UTM parameters; the Pro site's
  own analytics are the only place a promotion is counted, and nothing is reported from the app.
- The built-in browser keeps site data (cookies, local storage) while you browse, as any browser does. The app
  cannot clear it, and Settings → **Free up space** deliberately leaves it alone: it removes this app's cache,
  old logs and leftover partial downloads only.

## License and third-party components

MedioLoader Lite's own code is **Apache-2.0**; see `LICENSE` and `NOTICE`.

The app ships three standalone programs that it runs as child processes: a media resolver, a script engine and a
media merger. They are aggregate works — this app does not link against, modify or embed them. Each keeps its own
license, and `THIRD_PARTY_LICENSES.md` (generated by `scripts/fetch-components.sh`) lists for each one its upstream
repository, release tag, asset name, SHA-256, license text and where to obtain the corresponding source:

- the media resolver's official single-file executable is a PyInstaller build that contains GPLv3+ code (the
  resolver's own source is Unlicense);
- the script engine is MIT;
- the media merger is a GPL-licensed static build; its corresponding source is offered in `NOTICE` under GPLv3
  §6(b), and the version and build configuration the binary reports are recorded in `THIRD_PARTY_LICENSES.md`.

That offer is: for at least three years after a release, anyone who received it can ask at
<https://github.com/nextwhale/medioloader-opensource/issues> for the source of the FFmpeg binary and of any GPL
component inside the resolver that the shipped archive does not contain, at no charge beyond the cost of sending it.

Every release archive contains the resolver's own source, `vendor/yt-dlp-<tag>.tar.gz`, beside `vendor/gpl-3.0.txt`
and these license files. `scripts/check-artifacts.sh` refuses to publish a package that lacks
them, or whose copy of the source archive does not match the SHA-256 recorded in its own notice, and it re-checks
that the packaged `ffmpeg` reports the version recorded when it was fetched. No `ffprobe` is bundled.

## MedioLoader Pro

MedioLoader Pro is the commercial desktop edition: m3u8 / mp4 sniffing and batch downloads across 1000+ sites, plus
transcoding for formats your system player cannot open. The card shown on other sites, the new-tab page and the
About page link to it. Its site list is part of the Pro product and is not part of this repository.

## Build from source

You need **Rust 1.97 or newer** and **nsh 0.9.x** (the app pins `nsh >=0.9, <0.10` in `nsh.json`). Install nsh:

```sh
# macOS and Linux
curl -fsSL https://nsh.dev/install.sh | sh

# Windows (PowerShell)
irm https://nsh.dev/install.ps1 | iex
```

On Linux, install the development packages of GTK 4 and WebKitGTK 6.0 before building (Ubuntu 24.04 example):

```sh
sudo apt-get install libgtk-4-dev libwebkitgtk-6.0-dev pkg-config clang
```

Then fetch the bundled components and run the app:

```sh
git clone https://github.com/nextwhale/medioloader-opensource.git
cd medioloader-opensource
bash scripts/fetch-components.sh --os macos --arch arm64   # macos|windows|linux, arm64|x86_64
nsh run
```

`scripts/fetch-components.sh` downloads the media resolver, script engine and merger for the given target into
`build/bin/`, verifies their SHA-256 values and regenerates `THIRD_PARTY_LICENSES.md` and
`src/components_gen.rs`. Run it again with the other `--arch` to build the other macOS package.

Tests:

```sh
cargo test        # Rust unit and integration tests
nsh test          # headless app tests (App.test.tsx, if present)
```

Package a build the way CI does:

```sh
bash scripts/fetch-components.sh --os macos --arch arm64
nsh package --target macos --arch arm64 -o dist
```

The release workflow (`.github/workflows/release.yml`) first runs `cargo fmt --check`, `cargo clippy
--all-targets -- -D warnings`, `cargo test` and `nsh check`, and asserts that the nsh it installed is
`NSH_VERSION` and inside the range in `nsh.json`. It then adds the components, the resolver's corresponding
source and the license files to the package, re-signs the macOS app, creates the archives and the update
manifest, and checks every asset with `scripts/check-artifacts.sh`.

## Project layout

```
src/            Rust app: browser shell, media panel, download queue, settings
locales/        en.yml and zh-CN.yml, loaded with t!
assets/         icons and the public promotion deny list
scripts/        component fetcher and release artifact checker
.github/        release workflow
docs/           design spec, implementation plan, spike results
```

## Contributing

Bug reports are welcome at
[github.com/nextwhale/medioloader-opensource/issues](https://github.com/nextwhale/medioloader-opensource/issues).
Read `CONTRIBUTING.md` before sending a change; it covers the development setup, the project's UI rules and the
release signing key.
