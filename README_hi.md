# MedioLoader Lite

**एक निःशुल्क, ओपन-सोर्स डेस्कटॉप डाउनलोड ब्राउज़र। तीन वीडियो साइटें निःशुल्क डाउनलोड — 720p तक।**

MedioLoader Lite एक ऐसा ब्राउज़र है जिससे आप डाउनलोड कर सकते हैं। YouTube, TikTok या X (Twitter) पर कोई वीडियो खोलें,
**मीडिया संसाधन** दबाएँ, 720p तक की गुणवत्ता चुनें, और फ़ाइल आपके डिस्क पर आ जाएगी। यह Rust में
[Native Shell](https://nsh.dev) के साथ लिखा गया है, इसका कोई बैकएंड नहीं है और यह कहीं भी डेटा नहीं भेजता।

यह प्लेलिस्ट, चैनल, एल्बम या पूरा प्रोफ़ाइल डाउनलोड नहीं करता, लाइव स्ट्रीम रिकॉर्ड नहीं करता और कभी रूपांतरित नहीं
करता। अन्य साइटें (Instagram, Twitch, Vimeo, Reddit और 2,000+ और), उच्च रिज़ॉल्यूशन और बैच डाउनलोड
[**MedioLoader Pro**](https://www.medioloader-pro.com/?utm_source=oss-lite&utm_medium=readme&utm_campaign=oss-lite) हैं।

**इन भाषाओं में पढ़ें:** [English](README.md) · [简体中文](README_zh.md) · [Français](README_fr.md) ·
[Português](README_pt.md) · [Español](README_es.md) · [日本語](README_ja.md) · [한국어](README_ko.md) ·
[العربية](README_ar.md) · [हिन्दी](README_hi.md) · [Tiếng Việt](README_vn.md) · [Bahasa Indonesia](README_id.md)

![नया टैब पेज: YouTube, TikTok और X की टाइलें, लॉक की गई Pro टाइलें, और तीन-चरण मार्गदर्शिका](docs/images/main-en.png)

![वीडियो चल रहा है और Downloads सूची में उसका निःशुल्क 720p डाउनलोड चल रहा है](docs/images/download-en.png)

## डाउनलोड

अपने प्लेटफ़ॉर्म और आर्किटेक्चर के अनुसार फ़ाइल
[नवीनतम रिलीज़](https://github.com/nextwhale/medioloader-lite/releases/latest) से लें:

| प्लेटफ़ॉर्म | आर्किटेक्चर | फ़ाइल |
| --- | --- | --- |
| macOS 14+ | Apple silicon (arm64) | `MedioLoaderLite-<version>-macos-aarch64.dmg` |
| macOS 14+ | Intel (x86_64) | `MedioLoaderLite-<version>-macos-x86_64.dmg` |
| Windows 10/11 | x86_64 | `MedioLoaderLite-<version>-windows-x86_64.zip` |
| Linux | x86_64 | `MedioLoaderLite-<version>-linux-x86_64.tar.gz` |

दो macOS बिल्ड जानबूझकर अलग हैं: अपनी मशीन से मेल खाने वाला चुनें (Apple मेन्यू → About This Mac)। macOS पर `.dmg` से
संस्थापित करें — इसमें पहले-लॉन्च मार्गदर्शिका होती है।

## पहला लॉन्च

बिल्ड Apple द्वारा notarized नहीं हैं और इनके पास भुगतान वाला Windows सर्टिफ़िकेट नहीं है, इसलिए पहले लॉन्च पर एक चेतावनी
दिखती है। यह वायरस नहीं है: इस ऐप और इसके साथ आने वाले हर प्रोग्राम का स्रोत रिलीज़ पेज पर सूचीबद्ध है।

- **macOS:** `.dmg` खोलें, **MedioLoader Lite** को **Applications** में खींचें, फिर **राइट-क्लिक → Open** करें और
  दोबारा **Open** दबाएँ। अगर संदेश में ऐप को "damaged" बताया गया है, तो
  **System Settings → Privacy & Security → Open Anyway** में इसे अनुमति दें।
- **Windows:** आर्काइव अनज़िप करें और `MedioLoaderLite.exe` चलाएँ; SmartScreen संकेत पर
  **More info → Run anyway** दबाएँ।
- **Linux:** आर्काइव निकालें और `MedioLoader Lite/MedioLoaderLite` चलाएँ।

## समर्थित साइटें

निःशुल्क डाउनलोड बिलकुल इन्हीं तीन साइटों को 720p तक कवर करते हैं; उच्च रिज़ॉल्यूशन और बाकी सभी साइटें MedioLoader Pro
की हैं।

| साइट | एक वीडियो क्या है |
| --- | --- |
| YouTube | देखने वाला पेज, `youtu.be` लिंक, Short, embed, `/live/` पेज या YouTube Music का देखने वाला पेज |
| TikTok | एक `/@user/video/<id>` पोस्ट |
| X (Twitter) | वीडियो वाली एक `/status/<id>` पोस्ट |

## सिस्टम आवश्यकताएँ

| प्लेटफ़ॉर्म | न्यूनतम |
| --- | --- |
| macOS | 14 (Sonoma) या बाद का, Apple silicon या Intel (मेल खाता बिल्ड) |
| Windows | Windows 10 1809+ या Windows 11, x86_64, [WebView2 Runtime](https://developer.microsoft.com/microsoft-edge/webview2/) के साथ |
| Linux | x86_64, glibc 2.39+, GTK 4.14+, WebKitGTK 6.0 और GStreamer 1.14+ (बेहतरीन प्रयास बिल्ड) |

## गोपनीयता

- कोई सर्वर नहीं, कोई खाता नहीं, कोई टेलीमेट्री नहीं। ऐप आपके बारे में कुछ भी अपलोड नहीं करता।
- सेटिंग्स, कतार, आयात की गई cookies और लॉग प्लेटफ़ॉर्म की application-data डाइरेक्ट्री में रहते हैं:
  `~/Library/Application Support/Medioloader-lite` (macOS), `%APPDATA%\Medioloader-lite` (Windows),
  `$XDG_DATA_HOME/Medioloader-lite` या `~/.local/share/Medioloader-lite` (Linux)। पुराने संस्करण का
  `com.medioloader.lite` फ़ोल्डर अगली शुरुआत पर वहाँ भेज दिया जाता है; व्यावसायिक संस्करण के `MedioLoader`
  फ़ोल्डर को कभी नहीं पढ़ा या लिखा जाता।
- पूरे हुए डाउनलोड एक तय फ़ोल्डर में जाते हैं: `~/Downloads/MedioLoader Lite/` (Windows:
  `%USERPROFILE%\Downloads\MedioLoader Lite\`)। **Settings → Downloads → Open folder** आपको वहाँ ले जाता है।
- अंतर्निहित ब्राउज़र लॉगआउट अवस्था में ब्राउज़ करता है। जब किसी पेज के लिए लॉगिन चाहिए, मीडिया पैनल ब्राउज़र से
  cookies (या `cookies.txt` फ़ाइल) आयात करने का विकल्प देता है, जो सिर्फ़ डाउनलोड में इस्तेमाल होती हैं, और वह लॉगिन
  दोबारा हटाया भी जा सकता है।
- अनुरोध सिर्फ़ आपकी देखी गई साइटों, ऐप और घटक अपडेट के लिए GitHub, और प्रमोशन लिंक दबाने पर Pro साइट को जाते हैं।
  बाहरी लिंक में UTM पैरामीटर होते हैं; ऐप से कुछ रिपोर्ट नहीं किया जाता।
- अंतर्निहित ब्राउज़र ब्राउज़ करते समय साइट डेटा (cookies, local storage) बनाए रखता है, जैसा कोई भी ब्राउज़र करता है।

## लाइसेंस

MedioLoader Lite **GNU General Public License v3.0** के अंतर्गत लाइसेंस्ड है; `LICENSE` और `NOTICE` देखें।

यह तीन स्वतंत्र प्रोग्राम चाइल्ड प्रोसेस के रूप में भेजता है — एक मीडिया रिज़ॉल्वर (yt-dlp), एक स्क्रिप्ट इंजन (quickjs-ng)
और एक मीडिया मर्जर (FFmpeg)। ये समुच्चय कार्य (aggregate works) हैं: यह ऐप न तो इनसे लिंक करता है और न ही इन्हें एम्बेड
करता है, और हर एक अपना लाइसेंस बनाए रखता है। `THIRD_PARTY_LICENSES.md` में हर एक का अपस्ट्रीम रिपॉज़िटरी, रिलीज़ टैग,
एसेट, SHA-256 और लाइसेंस टेक्स्ट सूचीबद्ध है। FFmpeg एक GPL-लाइसेंस्ड स्टैटिक बिल्ड है और रिज़ॉल्वर में GPL घटक शामिल
हैं; `NOTICE` में GPLv3 §6(b) के तहत उनके संगत स्रोत के लिखित प्रस्ताव का रिकॉर्ड है, और हर रिलीज़ आर्काइव में रिज़ॉल्वर का
अपना स्रोत `vendor/yt-dlp-<tag>.tar.gz` के रूप में `vendor/gpl-3.0.txt` के साथ मौजूद है।

## स्रोत से बिल्ड करें

आपको **Rust 1.97+** और **nsh 0.9.x** चाहिए (`nsh.json` में `>=0.9, <0.10` तय है):

```sh
curl -fsSL https://nsh.dev/install.sh | sh          # macOS and Linux
irm https://nsh.dev/install.ps1 | iex               # Windows (PowerShell)

git clone https://github.com/nextwhale/medioloader-lite.git
cd medioloader-lite
bash scripts/fetch-components.sh --os macos --arch arm64   # macos|windows|linux, arm64|x86_64
nsh run
```

Linux पर पहले GTK 4 / WebKitGTK 6.0 डेवलपमेंट पैकेज संस्थापित करें
(Ubuntu 24.04 पर `sudo apt-get install libgtk-4-dev libwebkitgtk-6.0-dev pkg-config clang`)। टेस्ट:
`cargo test` और `nsh test`। CI की तरह पैकेज करें:
`bash scripts/fetch-components.sh --os macos --arch arm64 && nsh package --target macos --arch arm64 -o dist`।

## योगदान

बग रिपोर्ट और पुल रिक्वेस्ट
[github.com/nextwhale/medioloader-lite](https://github.com/nextwhale/medioloader-lite) पर स्वागत हैं; पहले
`CONTRIBUTING.md` पढ़ें।
