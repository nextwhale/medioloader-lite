# MedioLoader Lite

**Peramban unduhan desktop yang gratis dan sumber terbuka. Tiga situs video bisa diunduh gratis — hingga 720p.**

MedioLoader Lite adalah peramban yang juga bisa Anda pakai untuk mengunduh. Buka video di YouTube, TikTok, atau
X (Twitter), tekan **Sumber media**, pilih kualitas hingga 720p, dan file-nya mendarat di disk Anda. Aplikasi ini
ditulis dalam Rust dengan [Native Shell](https://nsh.dev), tidak punya backend, dan tidak mengirim data ke mana
pun.

Aplikasi ini tidak mengunduh playlist, saluran, album, atau profil secara utuh, tidak merekam siaran langsung,
dan tidak pernah melakukan transkode. Situs lainnya (Instagram, Twitch, Vimeo, Reddit, dan 2.000+ lainnya),
resolusi yang lebih tinggi, serta unduhan massal adalah bagian dari
[**MedioLoader Pro**](https://www.medioloader-pro.com/?utm_source=oss-lite&utm_medium=readme&utm_campaign=oss-lite).

**Baca dalam:** [English](README.md) · [简体中文](README_zh.md) · [Français](README_fr.md) ·
[Português](README_pt.md) · [Español](README_es.md) · [日本語](README_ja.md) · [한국어](README_ko.md) ·
[العربية](README_ar.md) · [हिन्दी](README_hi.md) · [Tiếng Việt](README_vn.md) · [Bahasa Indonesia](README_id.md)

![Halaman tab baru: ubin YouTube, TikTok, dan X, ubin Pro yang terkunci, dan panduan tiga langkah](docs/images/main-en.png)

![Sebuah video sedang diputar sementara unduhan gratis 720p berjalan di daftar Unduhan](docs/images/download-en.png)

## Unduh

Ambil file untuk platform dan arsitektur Anda dari
[rilis terbaru](https://github.com/nextwhale/medioloader-lite/releases/latest):

| Platform | Arsitektur | File |
| --- | --- | --- |
| macOS 14+ | Apple silicon (arm64) | `MedioLoaderLite-<version>-macos-aarch64.dmg` |
| macOS 14+ | Intel (x86_64) | `MedioLoaderLite-<version>-macos-x86_64.dmg` |
| Windows 10/11 | x86_64 | `MedioLoaderLite-<version>-windows-x86_64.zip` |
| Linux | x86_64 | `MedioLoaderLite-<version>-linux-x86_64.tar.gz` |

Dua build macOS memang sengaja dipisahkan: pilih yang sesuai dengan mesin Anda (menu Apple → Tentang Mac Ini).
Di macOS, pasang dari `.dmg` — di dalamnya ada panduan peluncuran pertama.

## Peluncuran pertama

Build-nya tidak dinotariskan oleh Apple dan tidak memakai sertifikat Windows berbayar, jadi peluncuran pertama
menampilkan peringatan. Ini bukan virus: sumber aplikasi ini dan setiap program yang dibawanya tercantum di
halaman rilis.

- **macOS:** buka `.dmg`, seret **MedioLoader Lite** ke **Applications**, lalu **klik kanan → Buka** dan tekan
  **Buka** sekali lagi. Jika pesannya mengatakan aplikasi ini "rusak", izinkan lewat
  **System Settings → Privasi & Keamanan → Buka Tetap**.
- **Windows:** ekstrak arsipnya dan jalankan `MedioLoaderLite.exe`; pada peringatan SmartScreen tekan
  **Info lainnya → Jalankan tetap**.
- **Linux:** ekstrak arsipnya dan jalankan `MedioLoader Lite/MedioLoaderLite`.

## Situs yang didukung

Unduhan gratis mencakup tepat tiga situs ini, hingga 720p; resolusi yang lebih tinggi dan semua situs lainnya
adalah milik MedioLoader Pro.

| Situs | Satu video adalah |
| --- | --- |
| YouTube | halaman tonton, tautan `youtu.be`, Short, embed, halaman `/live/`, atau halaman tonton YouTube Music |
| TikTok | satu pos `/@user/video/<id>` |
| X (Twitter) | satu pos `/status/<id>` yang punya video |

## Kebutuhan sistem

| Platform | Minimum |
| --- | --- |
| macOS | 14 (Sonoma) atau lebih baru, Apple silicon atau Intel (build yang sesuai) |
| Windows | Windows 10 1809+ atau Windows 11, x86_64, dengan [WebView2 Runtime](https://developer.microsoft.com/microsoft-edge/webview2/) |
| Linux | x86_64, glibc 2.39+, GTK 4.14+, WebKitGTK 6.0, dan GStreamer 1.14+ (build terbaik yang mungkin) |

## Privasi

- Tidak ada server, tidak ada akun, tidak ada telemetri. Aplikasi ini tidak mengunggah apa pun tentang Anda.
- Pengaturan, antrean, cookie yang diimpor, dan log berada di direktori data aplikasi platform tersebut:
  `~/Library/Application Support/Medioloader-lite` (macOS), `%APPDATA%\Medioloader-lite` (Windows),
  `$XDG_DATA_HOME/Medioloader-lite` atau `~/.local/share/Medioloader-lite` (Linux). Folder `com.medioloader.lite`
  dari versi lama dipindahkan ke sana pada start berikutnya; folder `MedioLoader` milik edisi profesional tidak
  pernah dibaca atau ditulis.
- Unduhan yang selesai masuk ke satu folder tetap: `~/Downloads/MedioLoader Lite/` (Windows:
  `%USERPROFILE%\Downloads\MedioLoader Lite\`). **Pengaturan → Unduhan → Buka folder** membawa Anda ke sana.
- Peramban bawaan menjelajah dalam kondisi logout. Ketika sebuah halaman butuh login, panel media menawarkan
  impor cookie dari peramban Anda (atau dari file `cookies.txt`), yang hanya dipakai untuk unduhan tersebut, dan
  bisa menghapus login itu lagi.
- Satu-satunya permintaan dikirim ke situs yang Anda kunjungi, ke GitHub untuk pembaruan aplikasi dan komponen,
  serta ke situs Pro ketika Anda mengklik tautan promosi. Tautan eksternal membawa parameter UTM; tidak ada yang
  dilaporkan dari aplikasi ini.
- Peramban bawaan menyimpan data situs (cookie, penyimpanan lokal) selama Anda menjelajah, seperti peramban mana
  pun.

## Lisensi

MedioLoader Lite berlisensi **GNU General Public License v3.0**; lihat `LICENSE` dan `NOTICE`.

Aplikasi ini membawa tiga program mandiri sebagai proses anak — pengurai media (yt-dlp), mesin skrip
(quickjs-ng), dan penggabung media (FFmpeg). Ketiganya adalah karya agregat: aplikasi ini tidak melakukan linking
maupun embed terhadap mereka, dan masing-masing tetap memakai lisensinya sendiri. `THIRD_PARTY_LICENSES.md`
mencantumkan repositori hulu, tag rilis, aset, SHA-256, dan teks lisensi masing-masing. FFmpeg adalah build
statis berlisensi GPL dan pengurai media menyertakan komponen GPL; `NOTICE` memuat tawaran tertulis untuk
sumber terkait sesuai GPLv3 §6(b), dan setiap arsip rilis membawa sumber pengurai media itu sendiri di
`vendor/yt-dlp-<tag>.tar.gz` di samping `vendor/gpl-3.0.txt`.

## Bangun dari sumber

Anda butuh **Rust 1.97+** dan **nsh 0.9.x** (`nsh.json` menetapkan `>=0.9, <0.10`):

```sh
curl -fsSL https://nsh.dev/install.sh | sh          # macOS dan Linux
irm https://nsh.dev/install.ps1 | iex               # Windows (PowerShell)

git clone https://github.com/nextwhale/medioloader-lite.git
cd medioloader-lite
bash scripts/fetch-components.sh --os macos --arch arm64   # macos|windows|linux, arm64|x86_64
nsh run
```

Di Linux, pasang dulu paket pengembangan GTK 4 / WebKitGTK 6.0
(`sudo apt-get install libgtk-4-dev libwebkitgtk-6.0-dev pkg-config clang` di Ubuntu 24.04). Uji:
`cargo test` dan `nsh test`. Kemas seperti yang dilakukan CI:
`bash scripts/fetch-components.sh --os macos --arch arm64 && nsh package --target macos --arch arm64 -o dist`.

## Kontribusi

Laporan bug dan pull request disambut di
[github.com/nextwhale/medioloader-lite](https://github.com/nextwhale/medioloader-lite); baca `CONTRIBUTING.md`
terlebih dahulu.
