# MedioLoader Lite

**Trình duyệt tải xuống trên máy tính để bàn miễn phí, mã nguồn mở. Ba trang video tải xuống miễn phí — lên đến 720p.**

MedioLoader Lite là một trình duyệt mà bạn có thể tải xuống từ đó. Mở một video trên YouTube, TikTok hoặc X
(Twitter), nhấn **Tài nguyên media**, chọn chất lượng lên đến 720p, và tệp sẽ được lưu xuống ổ đĩa của bạn. Nó
được viết bằng Rust với [Native Shell](https://nsh.dev), không có máy chủ backend, và không gửi dữ liệu đi đâu cả.

Nó không tải danh sách phát, kênh, album hay toàn bộ hồ sơ, không ghi lại các buổi phát trực tiếp và không bao giờ
chuyển mã. Các trang khác (Instagram, Twitch, Vimeo, Reddit và hơn 2.000 trang nữa), độ phân giải cao hơn và tải
hàng loạt là
[**MedioLoader Pro**](https://www.medioloader-pro.com/?utm_source=oss-lite&utm_medium=readme&utm_campaign=oss-lite).

**Đọc bằng ngôn ngữ:** [English](README.md) · [简体中文](README_zh.md) · [Français](README_fr.md) ·
[Português](README_pt.md) · [Español](README_es.md) · [日本語](README_ja.md) · [한국어](README_ko.md) ·
[العربية](README_ar.md) · [हिन्दी](README_hi.md) · [Tiếng Việt](README_vn.md) · [Bahasa Indonesia](README_id.md)

![Trang tab mới: các ô YouTube, TikTok và X, các ô Pro bị khóa, và hướng dẫn ba bước](docs/images/main-en.png)

![Một video đang phát trong khi bản tải xuống 720p miễn phí của nó chạy trong danh sách Tải xuống](docs/images/download-en.png)

## Tải xuống

Tải tệp phù hợp với nền tảng và kiến trúc của bạn từ
[bản phát hành mới nhất](https://github.com/nextwhale/medioloader-lite/releases/latest):

| Nền tảng | Kiến trúc | Tệp |
| --- | --- | --- |
| macOS 14+ | Apple silicon (arm64) | `MedioLoaderLite-<version>-macos-aarch64.dmg` |
| macOS 14+ | Intel (x86_64) | `MedioLoaderLite-<version>-macos-x86_64.dmg` |
| Windows 10/11 | x86_64 | `MedioLoaderLite-<version>-windows-x86_64.zip` |
| Linux | x86_64 | `MedioLoaderLite-<version>-linux-x86_64.tar.gz` |

Hai bản dựng macOS được tách riêng có chủ đích: chọn bản phù hợp với máy của bạn (menu Apple → Giới thiệu về
máy Mac này). Trên macOS, hãy cài đặt từ `.dmg` — nó chứa hướng dẫn lần khởi động đầu tiên.

## Khởi động lần đầu

Các bản dựng không được Apple công chứng và không có chứng chỉ Windows trả phí, nên lần khởi động đầu tiên sẽ hiển
thị cảnh báo. Đây không phải vi-rút: mã nguồn của ứng dụng này và của mọi chương trình mà nó đi kèm đều được liệt kê
trên trang phát hành.

- **macOS:** mở `.dmg`, kéo **MedioLoader Lite** vào **Applications**, sau đó **nhấp chuột phải → Mở** và nhấn
  **Mở** lần nữa. Nếu thông báo nói ứng dụng đã bị "hỏng", hãy cho phép nó trong
  **Cài đặt hệ thống → Quyền riêng tư & Bảo mật → Mở dù sao**.
- **Windows:** giải nén tệp lưu trữ và chạy `MedioLoaderLite.exe`; ở lời nhắc SmartScreen, nhấn
  **Thông tin thêm → Vẫn chạy**.
- **Linux:** giải nén tệp lưu trữ và chạy `MedioLoader Lite/MedioLoaderLite`.

## Các trang được hỗ trợ

Tải xuống miễn phí chỉ bao gồm đúng ba trang này, tối đa 720p; độ phân giải cao hơn và mọi trang khác thuộc về
MedioLoader Pro.

| Trang | Một video là |
| --- | --- |
| YouTube | một trang xem, liên kết `youtu.be`, Short, nhúng, trang `/live/` hoặc trang xem YouTube Music |
| TikTok | một bài đăng `/@user/video/<id>` |
| X (Twitter) | một bài đăng `/status/<id>` có video |

## Yêu cầu hệ thống

| Nền tảng | Tối thiểu |
| --- | --- |
| macOS | 14 (Sonoma) trở lên, Apple silicon hoặc Intel (bản dựng tương ứng) |
| Windows | Windows 10 1809+ hoặc Windows 11, x86_64, có [WebView2 Runtime](https://developer.microsoft.com/microsoft-edge/webview2/) |
| Linux | x86_64, glibc 2.39+, GTK 4.14+, WebKitGTK 6.0 và GStreamer 1.14+ (bản dựng nỗ lực tối đa) |

## Quyền riêng tư

- Không máy chủ, không tài khoản, không telemetry. Ứng dụng không tải lên bất kỳ điều gì về bạn.
- Cài đặt, hàng đợi, cookie đã nhập và nhật ký nằm trong thư mục dữ liệu ứng dụng của nền tảng:
  `~/Library/Application Support/Medioloader-lite` (macOS), `%APPDATA%\Medioloader-lite` (Windows),
  `$XDG_DATA_HOME/Medioloader-lite` hoặc `~/.local/share/Medioloader-lite` (Linux). Thư mục `com.medioloader.lite`
  từ phiên bản cũ hơn sẽ được chuyển đến đó trong lần khởi động kế tiếp; thư mục `MedioLoader` của phiên bản
  chuyên nghiệp không bao giờ bị đọc hay ghi.
- Các mục tải xuống đã hoàn tất được lưu vào một thư mục cố định: `~/Downloads/MedioLoader Lite/` (Windows:
  `%USERPROFILE%\Downloads\MedioLoader Lite\`). **Cài đặt → Tải xuống → Mở thư mục** sẽ đưa bạn đến đó.
- Trình duyệt tích hợp duyệt ở trạng thái chưa đăng nhập. Khi một trang cần đăng nhập, bảng media đề nghị nhập cookie
  từ trình duyệt của bạn (hoặc tệp `cookies.txt`), chỉ dùng cho việc tải xuống, và có thể xóa thông tin đăng nhập đó
  trở lại.
- Các yêu cầu duy nhất là đến những trang bạn truy cập, đến GitHub cho cập nhật ứng dụng và thành phần, và đến trang
  Pro khi bạn nhấp vào liên kết quảng bá. Các liên kết bên ngoài mang tham số UTM; không có gì được báo cáo từ ứng dụng.
- Trình duyệt tích hợp lưu dữ liệu trang (cookie, lưu trữ cục bộ) trong khi bạn duyệt, như mọi trình duyệt khác.

## Giấy phép

MedioLoader Lite được cấp phép theo **GNU General Public License v3.0**; xem `LICENSE` và `NOTICE`.

Nó đi kèm ba chương trình độc lập dưới dạng tiến trình con — một bộ phân giải media (yt-dlp), một bộ máy script
(quickjs-ng) và một công cụ ghép media (FFmpeg). Chúng là các tác phẩm tổng hợp: ứng dụng này không liên kết tĩnh
với cũng không nhúng chúng, và mỗi chương trình giữ giấy phép riêng. `THIRD_PARTY_LICENSES.md` liệt kê kho lưu trữ
gốc, thẻ phát hành, tệp, SHA-256 và văn bản giấy phép của từng chương trình. FFmpeg là bản dựng tĩnh có giấy phép
GPL và bộ phân giải đi kèm các thành phần GPL; `NOTICE` ghi lại lời đề nghị bằng văn bản cho mã nguồn tương ứng của
chúng theo GPLv3 §6(b), và mọi tệp lưu trữ phát hành đều chứa mã nguồn của chính bộ phân giải trong
`vendor/yt-dlp-<tag>.tar.gz` bên cạnh `vendor/gpl-3.0.txt`.

## Biên dịch từ mã nguồn

Bạn cần **Rust 1.97+** và **nsh 0.9.x** (`nsh.json` ghim `>=0.9, <0.10`):

```sh
curl -fsSL https://nsh.dev/install.sh | sh          # macOS and Linux
irm https://nsh.dev/install.ps1 | iex               # Windows (PowerShell)

git clone https://github.com/nextwhale/medioloader-lite.git
cd medioloader-lite
bash scripts/fetch-components.sh --os macos --arch arm64   # macos|windows|linux, arm64|x86_64
nsh run
```

Trên Linux, hãy cài các gói phát triển GTK 4 / WebKitGTK 6.0 trước
(`sudo apt-get install libgtk-4-dev libwebkitgtk-6.0-dev pkg-config clang` trên Ubuntu 24.04). Kiểm thử:
`cargo test` và `nsh test`. Đóng gói theo cách CI làm:
`bash scripts/fetch-components.sh --os macos --arch arm64 && nsh package --target macos --arch arm64 -o dist`.

## Đóng góp

Báo cáo lỗi và yêu cầu kéo được hoan nghênh tại
[github.com/nextwhale/medioloader-lite](https://github.com/nextwhale/medioloader-lite); hãy đọc `CONTRIBUTING.md`
trước.
