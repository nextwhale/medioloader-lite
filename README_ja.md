# MedioLoader Lite

**無料のオープンソースのダウンロードブラウザー。3 つの動画サイトを 720p まで無料でダウンロード。**

MedioLoader Lite は、ダウンロードできるブラウザーです。YouTube、TikTok、X（Twitter）で動画を開き、
**メディアリソース** を押し、720p までの画質を選べば、ファイルがディスクに保存されます。Rust と
[Native Shell](https://nsh.dev) で書かれており、バックエンドを持たず、どこにもデータを送信しません。

プレイリスト、チャンネル、アルバム、プロフィール全体のダウンロード、ライブ配信の録画、変換は一切行いません。
その他のサイト（Instagram、Twitch、Vimeo、Reddit を含む 2,000 サイト以上）、より高い解像度、一括ダウンロードは
[**MedioLoader Pro**](https://www.medioloader-pro.com/?utm_source=oss-lite&utm_medium=readme&utm_campaign=oss-lite)
の機能です。

**この文書は次の言語でも読めます：** [English](README.md) · [简体中文](README_zh.md) · [Français](README_fr.md) ·
[Português](README_pt.md) · [Español](README_es.md) · [日本語](README_ja.md) · [한국어](README_ko.md) ·
[العربية](README_ar.md) · [हिन्दी](README_hi.md) · [Tiếng Việt](README_vn.md) · [Bahasa Indonesia](README_id.md)

![新しいタブページ。YouTube、TikTok、X のタイル、ロックされた Pro タイル、3 手順のガイド](docs/images/main-en.png)

![動画の再生中に、無料の 720p ダウンロードがダウンロード一覧で実行されている様子](docs/images/download-en.png)

## ダウンロード

お使いのプラットフォームとアーキテクチャ向けのファイルを
[最新リリース](https://github.com/nextwhale/medioloader-lite/releases/latest)から入手してください。

| プラットフォーム | アーキテクチャ | ファイル |
| --- | --- | --- |
| macOS 14+ | Apple silicon (arm64) | `MedioLoaderLite-<version>-macos-aarch64.dmg` |
| macOS 14+ | Intel (x86_64) | `MedioLoaderLite-<version>-macos-x86_64.dmg` |
| Windows 10/11 | x86_64 | `MedioLoaderLite-<version>-windows-x86_64.zip` |
| Linux | x86_64 | `MedioLoaderLite-<version>-linux-x86_64.tar.gz` |

macOS 用ビルドが 2 つあるのは意図的なものです。お使いのマシンに合う方を選んでください（Apple メニュー → この Mac について）。
macOS では `.dmg` からインストールしてください。初回起動ガイドが含まれています。

## 初回起動

これらのビルドは Apple の公証（ノーション）を受けておらず、有料の Windows 証明書も持っていません。そのため初回起動時に警告が表示されます。
ウイルスではありません。このアプリと、同梱されるすべてのプログラムの出典はリリースページに明記されています。

- **macOS:** `.dmg` を開き、**MedioLoader Lite** を **アプリケーション** にドラッグしてから、**右クリック → 開く** を選び、
  もう一度 **開く** を押してください。「アプリは破損しています」と表示された場合は、
  **システム設定 → プライバシーとセキュリティ → とにかく開く** で許可してください。
- **Windows:** アーカイブを展開して `MedioLoaderLite.exe` を実行します。SmartScreen の画面では
  **詳細情報 → 実行** を押してください。
- **Linux:** アーカイブを展開して `MedioLoader Lite/MedioLoaderLite` を実行します。

## 対応サイト

無料ダウンロードは次の 3 サイトのみ、720p までです。それより高い解像度とその他のサイトは
MedioLoader Pro の対応範囲です。

| サイト | 1 本の動画とは |
| --- | --- |
| YouTube | 視聴ページ、`youtu.be` リンク、Shorts、埋め込み、`/live/` ページ、YouTube Music の視聴ページ |
| TikTok | `/@user/video/<id>` の 1 件の投稿 |
| X（Twitter） | 動画付きの `/status/<id>` の 1 件の投稿 |

## システム要件

| プラットフォーム | 最小要件 |
| --- | --- |
| macOS | 14（Sonoma）以降、Apple silicon または Intel（対応するビルド） |
| Windows | Windows 10 1809+ または Windows 11、x86_64、[WebView2 Runtime](https://developer.microsoft.com/microsoft-edge/webview2/) が必要 |
| Linux | x86_64、glibc 2.39+、GTK 4.14+、WebKitGTK 6.0、GStreamer 1.14+（ベストエフォートのビルド） |

## プライバシー

- サーバーなし、アカウント不要、テレメトリなし。アプリはあなたに関する情報を一切アップロードしません。
- 設定、キュー、インポートした Cookies、ログは、プラットフォームのアプリデータディレクトリに保存されます：
  `~/Library/Application Support/Medioloader-lite`（macOS）、`%APPDATA%\Medioloader-lite`（Windows）、
  `$XDG_DATA_HOME/Medioloader-lite` または `~/.local/share/Medioloader-lite`（Linux）。古いバージョンの
  `com.medioloader.lite` フォルダーは、次回起動時にこの場所へ移動します。Pro 版の `MedioLoader` フォルダーには
  読み書きしません。
- 完了したダウンロードは 1 つの固定フォルダーに保存されます：`~/Downloads/MedioLoader Lite/`
  （Windows では `%USERPROFILE%\Downloads\MedioLoader Lite\`）。**設定 → ダウンロード → フォルダーを開く** から移動できます。
- 内蔵ブラウザーはログアウト状態で閲覧します。ページにログインが必要な場合、メディアパネルからブラウザー（または
  `cookies.txt` ファイル）の Cookies をインポートできます。これはダウンロードにのみ使用され、そのログインを再び削除することもできます。
- 送信されるリクエストは、あなたが訪問するサイト、アプリとコンポーネントの更新用の GitHub、プロモーションリンクをクリックしたときの
  Pro サイトへのものだけです。外部リンクには UTM パラメーターが付きますが、アプリから何の情報も報告されません。
- 内蔵ブラウザーは、あらゆるブラウザーと同じく、閲覧中のサイトデータ（Cookies、ローカルストレージ）を保持します。

## ライセンス

MedioLoader Lite は **GNU General Public License v3.0** のもとで公開されています。`LICENSE` と `NOTICE` を参照してください。

同梱される 3 つの独立したプログラムを子プロセスとして実行します — メディアリゾルバー（yt-dlp）、
スクリプトエンジン（quickjs-ng）、マージツール（FFmpeg）です。これらは集合物として扱われ、このアプリはそれらにリンクも埋め込みもせず、
それぞれが独自のライセンスを保持します。`THIRD_PARTY_LICENSES.md` には、それぞれのアップストリームリポジトリ、リリースタグ、アセット、
SHA-256、ライセンス文を記載しています。FFmpeg は GPL ライセンスの静的ビルドであり、リゾルバーは GPL コンポーネントを含みます。
`NOTICE` には GPLv3 第 6 条 (b) にもとづく対応ソースの書面による提供が記録されており、すべてのリリースアーカイブには
`vendor/gpl-3.0.txt` と並べてリゾルバー自身のソース `vendor/yt-dlp-<tag>.tar.gz` が同梱されています。

## ソースからのビルド

**Rust 1.97+** と **nsh 0.9.x** が必要です（`nsh.json` は `>=0.9, <0.10` に固定されています）：

```sh
curl -fsSL https://nsh.dev/install.sh | sh          # macOS and Linux
irm https://nsh.dev/install.ps1 | iex               # Windows (PowerShell)

git clone https://github.com/nextwhale/medioloader-lite.git
cd medioloader-lite
bash scripts/fetch-components.sh --os macos --arch arm64   # macos|windows|linux, arm64|x86_64
nsh run
```

Linux では、まず GTK 4 / WebKitGTK 6.0 の開発用パッケージをインストールしてください
（Ubuntu 24.04 では `sudo apt-get install libgtk-4-dev libwebkitgtk-6.0-dev pkg-config clang`）。
テストは `cargo test` と `nsh test` です。CI と同じ方法でパッケージ化するには：
`bash scripts/fetch-components.sh --os macos --arch arm64 && nsh package --target macos --arch arm64 -o dist`。

## コントリビューション

バグ報告とプルリクエストは
[github.com/nextwhale/medioloader-lite](https://github.com/nextwhale/medioloader-lite) で歓迎します。はじめに `CONTRIBUTING.md` をお読みください。
