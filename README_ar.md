# MedioLoader Lite

**متصفح تنزيل مجاني ومفتوح المصدر لسطح المكتب. ثلاثة مواقع فيديو تُنزَّل مجانًا — حتى دقة 720p.**

MedioLoader Lite متصفح يمكنك التنزيل منه. افتح فيديو على YouTube أو TikTok أو X (Twitter)، واضغط
**موارد الوسائط**، واختر جودة حتى 720p، ليصل الملف إلى قرصك. كُتب بلغة Rust باستخدام
[Native Shell](https://nsh.dev)، ولا يحتوي على خادم خلفي، ولا يرسل أي بيانات إلى أي مكان.

لا ينزّل قوائم التشغيل ولا القنوات ولا الألبومات ولا الملفات الشخصية كاملة، ولا يسجّل البث المباشر، ولا يحوّل
الفيديو أبدًا. المواقع الأخرى (Instagram وTwitch وVimeo وReddit وأكثر من 2,000 موقع إضافي)، والدقات الأعلى،
والتنزيل الدفعي متوفرة في
[**MedioLoader Pro**](https://www.medioloader-pro.com/?utm_source=oss-lite&utm_medium=readme&utm_campaign=oss-lite).

**اقرأ هذا الملف بلغة:** [English](README.md) · [简体中文](README_zh.md) · [Français](README_fr.md) ·
[Português](README_pt.md) · [Español](README_es.md) · [日本語](README_ja.md) · [한국어](README_ko.md) ·
[العربية](README_ar.md) · [हिन्दी](README_hi.md) · [Tiếng Việt](README_vn.md) · [Bahasa Indonesia](README_id.md)

![صفحة التبويب الجديد: بطاقات YouTube وTikTok وX، وبطاقات Pro مقفلة، ودليل الخطوات الثلاث](docs/images/main-en.png)

![فيديو قيد التشغيل بينما يستمر تنزيله المجاني بدقة 720p في قائمة التنزيلات](docs/images/download-en.png)

## التنزيل

احصل على ملف منصّتك ومعماريّتها من
[أحدث إصدار](https://github.com/nextwhale/medioloader-lite/releases/latest):

| المنصة | المعمارية | الملف |
| --- | --- | --- |
| macOS 14+ | Apple silicon (arm64) | `MedioLoaderLite-<version>-macos-aarch64.dmg` |
| macOS 14+ | Intel (x86_64) | `MedioLoaderLite-<version>-macos-x86_64.dmg` |
| Windows 10/11 | x86_64 | `MedioLoaderLite-<version>-windows-x86_64.zip` |
| Linux | x86_64 | `MedioLoaderLite-<version>-linux-x86_64.tar.gz` |

نسخا macOS منفصلتان عن قصد: اختر النسخة المطابقة لجهازك (قائمة Apple ← حول هذا الجهاز).
في macOS، ثبّت من ملف `.dmg` — فهو يتضمن دليل التشغيل الأول.

## التشغيل الأول

البناءات غير مُصدَّق عليها من Apple ولا تحمل شهادة Windows مدفوعة، لذلك يظهر تحذير عند أول تشغيل.
وهو ليس فيروسًا: مصدر هذا التطبيق ومصدر كل برنامج يُرفَق معه مذكور في صفحة الإصدارات.

- **macOS:** افتح ملف `.dmg`، واسحب **MedioLoader Lite** إلى مجلد **التطبيقات**، ثم اضغط
  **زرًا أيمن ← فتح** واضغط **فتح** مرة أخرى. إذا قالت الرسالة إن التطبيق "تالف"، فاسمح به من
  **إعدادات النظام ← الخصوصية والأمان ← فتح على أي حال**.
- **Windows:** فك ضغط الأرشيف وشغّل `MedioLoaderLite.exe`؛ وفي رسالة SmartScreen اضغط
  **مزيد من المعلومات ← تشغيل على أي حال**.
- **Linux:** استخرج الأرشيف وشغّل `MedioLoader Lite/MedioLoaderLite`.

## المواقع المدعومة

التنزيلات المجانية تغطي هذه المواقع الثلاثة فقط، حتى دقة 720p؛ والدقات الأعلى وكل موقع آخر هي من
نطاق MedioLoader Pro.

| الموقع | الفيديو الواحد هو |
| --- | --- |
| YouTube | صفحة مشاهدة، أو رابط `youtu.be`، أو Short، أو تضمين، أو صفحة `/live/`، أو صفحة مشاهدة في YouTube Music |
| TikTok | منشور واحد بصيغة `/@user/video/<id>` |
| X (Twitter) | منشور واحد بصيغة `/status/<id>` يتضمن فيديو |

## متطلبات النظام

| المنصة | الحد الأدنى |
| --- | --- |
| macOS | 14 (Sonoma) أو أحدث، Apple silicon أو Intel (البناء المطابق) |
| Windows | Windows 10 الإصدار 1809+ أو Windows 11، بمعمارية x86_64، مع [WebView2 Runtime](https://developer.microsoft.com/microsoft-edge/webview2/) |
| Linux | x86_64، وglibc 2.39+، وGTK 4.14+، وWebKitGTK 6.0، وGStreamer 1.14+ (بناء بأفضل جهد ممكن) |

## الخصوصية

- لا خادم، ولا حساب، ولا قياس عن بُعد. التطبيق لا يرفع أي شيء عنك.
- الإعدادات، وقائمة الانتظار، وملفات cookies المستوردة، والسجلات تعيش في مجلد بيانات التطبيق على كل منصة:
  `~/Library/Application Support/Medioloader-lite` (في macOS)، و`%APPDATA%\Medioloader-lite` (في Windows)،
  و`$XDG_DATA_HOME/Medioloader-lite` أو `~/.local/share/Medioloader-lite` (في Linux). مجلد
  `com.medioloader.lite` من إصدار أقدم يُنقل إلى هناك عند بدء التشغيل التالي؛ أما مجلد
  `MedioLoader` الخاص بالنسخة الاحترافية فلا يُقرأ ولا يُكتب إليه أبدًا.
- التنزيلات المكتملة تذهب إلى مجلد ثابت واحد: `~/Downloads/MedioLoader Lite/` (في Windows:
  `%USERPROFILE%\Downloads\MedioLoader Lite\`). و**الإعدادات ← التنزيلات ← فتح المجلد** يأخذك إليه.
- المتصفح المدمج يتصفّح دون تسجيل دخول. عندما تحتاج صفحة إلى تسجيل دخول، تعرض لوحة الوسائط استيراد
  ملفات cookies من متصفحك (أو من ملف `cookies.txt`)، وتُستخدم للتنزيل فقط، ويمكنها إزالة ذلك التسجيل مرة أخرى.
- الطلبات الوحيدة تذهب إلى المواقع التي تزورها، وإلى GitHub لتحديث التطبيق والمكوّنات، وإلى موقع Pro عند
  الضغط على رابط ترويجي. الروابط الخارجية تحمل معاملات UTM؛ ولا يُبلَّغ عن أي شيء من التطبيق.
- يحتفظ المتصفح المدمج ببيانات المواقع (cookies والتخزين المحلي) أثناء تصفّحك، كما يفعل أي متصفح.

## الترخيص

MedioLoader Lite مرخّص بموجب **GNU General Public License الإصدار 3.0**؛ راجع `LICENSE` و`NOTICE`.

يُرفَق مع التطبيق ثلاثة برامج مستقلة تعمل كعمليات فرعية — محلل وسائط (yt-dlp)، ومحرك سكربتات (quickjs-ng)،
وأداة دمج وسائط (FFmpeg). وهي أعمال مجمّعة: فهذا التطبيق لا يربط نفسه بها ولا يدمجها داخله، وكل واحد منها
يحتفظ برخصته الخاصة. يسرد `THIRD_PARTY_LICENSES.md` لكل واحد منها المستودع الأصلي، ووسم الإصدار، والأصل،
وSHA-256، ونص الترخيص. FFmpeg بناء ثابت مرخّص بـ GPL، ويحزم محلل الوسائط مكوّنات GPL؛ ويسجّل `NOTICE`
العرض المكتوب لمصادرها المقابلة بموجب GPLv3 البند 6(ب)، ويتضمن كل أرشيف إصدار مصدر المحلل نفسه في
`vendor/yt-dlp-<tag>.tar.gz` بجانب `vendor/gpl-3.0.txt`.

## البناء من المصدر

تحتاج إلى **Rust 1.97+** و**nsh 0.9.x** (يُثبّت `nsh.json` النطاق `>=0.9, <0.10`):

```sh
curl -fsSL https://nsh.dev/install.sh | sh          # macOS وLinux
irm https://nsh.dev/install.ps1 | iex               # Windows (PowerShell)

git clone https://github.com/nextwhale/medioloader-lite.git
cd medioloader-lite
bash scripts/fetch-components.sh --os macos --arch arm64   # macos|windows|linux, arm64|x86_64
nsh run
```

في Linux ثبّت أولًا حزم تطوير GTK 4 / WebKitGTK 6.0
(`sudo apt-get install libgtk-4-dev libwebkitgtk-6.0-dev pkg-config clang` في Ubuntu 24.04). الاختبارات:
`cargo test` و`nsh test`. العبّئ الطريقة نفسها التي يتبعها CI:
`bash scripts/fetch-components.sh --os macos --arch arm64 && nsh package --target macos --arch arm64 -o dist`.

## المساهمة

تقارير الأخطاء وطلبات السحب مرحَّب بها في
[github.com/nextwhale/medioloader-lite](https://github.com/nextwhale/medioloader-lite)؛ اقرأ `CONTRIBUTING.md`
أولًا.
