# MedioLoader Lite

**무료 오픈 소스 데스크톱 다운로드 브라우저. 세 개의 동영상 사이트에서 최대 720p까지 무료로 내려받습니다.**

MedioLoader Lite는 다운로드할 수 있는 브라우저입니다. YouTube, TikTok, X (Twitter)에서 동영상을 열고
**미디어 리소스**를 눌러 최대 720p의 화질을 선택하면 파일이 디스크에 저장됩니다. Rust와
[Native Shell](https://nsh.dev)로 작성되었으며 백엔드가 없고 어떤 데이터도 어디로도 전송하지 않습니다.

재생목록, 채널, 앨범, 프로필 전체는 내려받지 않으며, 라이브 스트림을 녹화하지 않고, 트랜스코딩도 하지 않습니다.
다른 사이트(Instagram, Twitch, Vimeo, Reddit 등 2,000곳 이상)와 더 높은 해상도, 일괄 다운로드는
[**MedioLoader Pro**](https://www.medioloader-pro.com/?utm_source=oss-lite&utm_medium=readme&utm_campaign=oss-lite)에서 제공합니다.

**다른 언어로 보기:** [English](README.md) · [简体中文](README_zh.md) · [Français](README_fr.md) ·
[Português](README_pt.md) · [Español](README_es.md) · [日本語](README_ja.md) · [한국어](README_ko.md) ·
[العربية](README_ar.md) · [हिन्दी](README_hi.md) · [Tiếng Việt](README_vn.md) · [Bahasa Indonesia](README_id.md)

![새 탭 페이지: YouTube, TikTok, X 타일, 잠긴 Pro 타일, 그리고 3단계 안내](docs/images/main-en.png)

![동영상이 재생되는 동안 다운로드 목록에서 무료 720p 다운로드가 진행 중인 모습](docs/images/download-en.png)

## 다운로드

[최신 릴리스](https://github.com/nextwhale/medioloader-lite/releases/latest)에서 플랫폼과 아키텍처에 맞는 파일을 받으세요:

| 플랫폼 | 아키텍처 | 파일 |
| --- | --- | --- |
| macOS 14+ | Apple silicon (arm64) | `MedioLoaderLite-<version>-macos-aarch64.dmg` |
| macOS 14+ | Intel (x86_64) | `MedioLoaderLite-<version>-macos-x86_64.dmg` |
| Windows 10/11 | x86_64 | `MedioLoaderLite-<version>-windows-x86_64.zip` |
| Linux | x86_64 | `MedioLoaderLite-<version>-linux-x86_64.tar.gz` |

두 macOS 빌드는 일부러 따로 제공됩니다. 사용하는 기기에 맞는 것을 고르세요(Apple 메뉴 → 이 Mac에 관하여).
macOS에서는 `.dmg`로 설치하세요. 첫 실행 안내가 들어 있습니다.

## 첫 실행

이 빌드는 Apple의 공증을 받지 않았고 유료 Windows 인증서도 없어서, 첫 실행 시 경고가 표시됩니다.
바이러스가 아닙니다. 이 앱과 함께 제공되는 모든 프로그램의 소스는 릴리스 페이지에 나와 있습니다.

- **macOS:** `.dmg`를 열고 **MedioLoader Lite**를 **응용 프로그램** 폴더로 끌어다 놓은 다음, **마우스 오른쪽 버튼 → 열기**를
  누르고 **열기**를 다시 누르세요. 메시지에 앱이 "손상되었다"고 나오면
  **시스템 설정 → 개인 정보 보호 및 보안 → 확인 없이 열기**에서 허용하세요.
- **Windows:** 압축 파일을 풀고 `MedioLoaderLite.exe`를 실행하세요. SmartScreen 프롬프트가 나오면
  **추가 정보 → 실행**을 누르세요.
- **Linux:** 압축 파일을 풀고 `MedioLoader Lite/MedioLoaderLite`를 실행하세요.

## 지원 사이트

무료 다운로드는 정확히 이 세 사이트를 최대 720p까지 지원합니다. 더 높은 해상도와 그 밖의 모든 사이트는
MedioLoader Pro의 영역입니다.

| 사이트 | 동영상 하나는 |
| --- | --- |
| YouTube | 시청 페이지, `youtu.be` 링크, Short, 임베드, `/live/` 페이지 또는 YouTube Music 시청 페이지 |
| TikTok | `/@user/video/<id>` 게시물 하나 |
| X (Twitter) | 동영상이 포함된 `/status/<id>` 게시물 하나 |

## 시스템 요구 사항

| 플랫폼 | 최소 사양 |
| --- | --- |
| macOS | 14(Sonoma) 이상, Apple silicon 또는 Intel(빌드 일치) |
| Windows | Windows 10 1809+ 또는 Windows 11, x86_64, [WebView2 런타임](https://developer.microsoft.com/microsoft-edge/webview2/) 필요 |
| Linux | x86_64, glibc 2.39+, GTK 4.14+, WebKitGTK 6.0 및 GStreamer 1.14+(최선 지원 빌드) |

## 개인 정보 보호

- 서버도, 계정도, 텔레메트리도 없습니다. 앱은 사용자에 관한 어떤 것도 업로드하지 않습니다.
- 설정, 대기열, 가져온 쿠키, 로그는 플랫폼의 애플리케이션 데이터 디렉터리에 저장됩니다:
  `~/Library/Application Support/Medioloader-lite`(macOS), `%APPDATA%\Medioloader-lite`(Windows),
  `$XDG_DATA_HOME/Medioloader-lite` 또는 `~/.local/share/Medioloader-lite`(Linux). 이전 버전의 `com.medioloader.lite`
  폴더는 다음 시작 시 이곳으로 옮겨집니다. 프로페셔널 에디션의 `MedioLoader` 폴더는
  절대 읽거나 쓰지 않습니다.
- 완료된 다운로드는 하나의 고정 폴더에 저장됩니다: `~/Downloads/MedioLoader Lite/`(Windows:
  `%USERPROFILE%\Downloads\MedioLoader Lite\`). **설정 → 다운로드 → 폴더 열기**로 이동할 수 있습니다.
- 내장 브라우저는 로그아웃 상태로 탐색합니다. 페이지에 로그인이 필요하면 미디어 패널에서 브라우저의 쿠키(또는
  `cookies.txt` 파일)를 가져오도록 제안하며, 이는 다운로드에만 사용되고 그 로그인을 다시 제거할 수 있습니다.
- 유일한 요청은 방문하는 사이트, 앱 및 구성 요소 업데이트를 위한 GitHub, 그리고 프로모션 링크를 클릭할 때의
  Pro 사이트로만 갑니다. 외부 링크에는 UTM 매개변수가 붙지만, 앱에서 보고되는 것은 없습니다.
- 내장 브라우저는 브라우저라면 으레 그렇듯이 탐색하는 동안 사이트 데이터(쿠키, 로컬 저장소)를 보관합니다.

## 라이선스

MedioLoader Lite는 **GNU General Public License v3.0**에 따라 라이선스됩니다. `LICENSE`와 `NOTICE`를 참고하세요.

이 앱은 세 개의 독립 프로그램을 자식 프로세스로 실행합니다. 미디어 리졸버(yt-dlp), 스크립트 엔진(quickjs-ng),
그리고 미디어 병합기(FFmpeg)입니다. 이들은 집합 저작물입니다. 이 앱은 이들을 링크하거나 내장하지 않으며, 각자
자신의 라이선스를 유지합니다. `THIRD_PARTY_LICENSES.md`에는 각 프로그램의 업스트림 저장소, 릴리스 태그, 애셋,
SHA-256 및 라이선스 본문이 나열되어 있습니다. FFmpeg는 GPL 라이선스 정적 빌드이며 리졸버에는 GPL 구성 요소가 포함되어
있습니다. `NOTICE`에는 GPLv3 §6(b)에 따른 해당 소스 코드 제공에 관한 서면 약정이 기록되어 있고, 모든 릴리스 압축 파일에는
리졸버 자체 소스가 `vendor/gpl-3.0.txt`와 함께 `vendor/yt-dlp-<tag>.tar.gz`로 들어 있습니다.

## 소스에서 빌드

**Rust 1.97+**와 **nsh 0.9.x**가 필요합니다(`nsh.json`은 `>=0.9, <0.10`을 고정합니다):

```sh
curl -fsSL https://nsh.dev/install.sh | sh          # macOS and Linux
irm https://nsh.dev/install.ps1 | iex               # Windows (PowerShell)

git clone https://github.com/nextwhale/medioloader-lite.git
cd medioloader-lite
bash scripts/fetch-components.sh --os macos --arch arm64   # macos|windows|linux, arm64|x86_64
nsh run
```

Linux에서는 먼저 GTK 4 / WebKitGTK 6.0 개발 패키지를 설치하세요
(Ubuntu 24.04에서는 `sudo apt-get install libgtk-4-dev libwebkitgtk-6.0-dev pkg-config clang`). 테스트:
`cargo test` 및 `nsh test`. CI가 하는 방식으로 패키징하세요:
`bash scripts/fetch-components.sh --os macos --arch arm64 && nsh package --target macos --arch arm64 -o dist`.

## 기여

버그 보고와 풀 리퀘스트는
[github.com/nextwhale/medioloader-lite](https://github.com/nextwhale/medioloader-lite)에서 환영합니다. 먼저 `CONTRIBUTING.md`를 읽어 보세요.
