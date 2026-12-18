# MedioLoader Lite

**Un navegador de escritorio para descargar, gratis y de código abierto. Tres sitios de video se descargan gratis — hasta 720p.**

MedioLoader Lite es un navegador desde el que puedes descargar. Abre un video en YouTube, TikTok o X (Twitter), pulsa
**Recursos multimedia**, elige una calidad hasta 720p y el archivo queda en tu disco. Está escrito en Rust con
[Native Shell](https://nsh.dev), no tiene backend y no envía datos a ningún sitio.

No descarga listas de reproducción, canales, álbumes ni perfiles enteros, no graba transmisiones en directo y nunca
transcodifica. Los demás sitios (Instagram, Twitch, Vimeo, Reddit y más de 2.000), las resoluciones más altas y las
descargas en lote son de
[**MedioLoader Pro**](https://www.medioloader-pro.com/?utm_source=oss-lite&utm_medium=readme&utm_campaign=oss-lite).

**Leer esto en:** [English](README.md) · [简体中文](README_zh.md) · [Français](README_fr.md) ·
[Português](README_pt.md) · [Español](README_es.md) · [日本語](README_ja.md) · [한국어](README_ko.md) ·
[العربية](README_ar.md) · [हिन्दी](README_hi.md) · [Tiếng Việt](README_vn.md) · [Bahasa Indonesia](README_id.md)

![La página de pestaña nueva: mosaicos de YouTube, TikTok y X, mosaicos de Pro bloqueados y la guía de tres pasos](docs/images/main-en.png)

![Un video reproduciéndose mientras su descarga gratuita en 720p avanza en la lista de Descargas](docs/images/download-en.png)

## Descargar

Obtén el archivo para tu plataforma y arquitectura desde el
[último lanzamiento](https://github.com/nextwhale/medioloader-lite/releases/latest):

| Plataforma | Arquitectura | Archivo |
| --- | --- | --- |
| macOS 14+ | Apple silicon (arm64) | `MedioLoaderLite-<version>-macos-aarch64.dmg` |
| macOS 14+ | Intel (x86_64) | `MedioLoaderLite-<version>-macos-x86_64.dmg` |
| Windows 10/11 | x86_64 | `MedioLoaderLite-<version>-windows-x86_64.zip` |
| Linux | x86_64 | `MedioLoaderLite-<version>-linux-x86_64.tar.gz` |

Las dos compilaciones de macOS son separadas a propósito: elige la que corresponda a tu equipo (menú Apple →
Acerca de este Mac). En macOS, instala desde el `.dmg` — incluye la guía del primer arranque.

## Primer arranque

Las compilaciones no están certificadas por Apple ni llevan un certificado de pago para Windows, así que el primer
arranque muestra una advertencia. No es un virus: el código fuente de esta aplicación y de cada programa que incluye
está listado en la página de lanzamientos.

- **macOS:** abre el `.dmg`, arrastra **MedioLoader Lite** a **Aplicaciones** y luego pulsa
  **clic derecho → Abrir** y vuelve a pulsar **Abrir**. Si el mensaje dice que la aplicación está "dañada",
  permítela en **Ajustes del sistema → Privacidad y seguridad → Abrir de todos modos**.
- **Windows:** descomprime el archivo y ejecuta `MedioLoaderLite.exe`; en el aviso de SmartScreen pulsa
  **Más información → Ejecutar de todos modos**.
- **Linux:** extrae el archivo y ejecuta `MedioLoader Lite/MedioLoaderLite`.

## Sitios admitidos

Las descargas gratuitas cubren exactamente estos tres sitios, hasta 720p; las resoluciones más altas y todos los
demás sitios son de MedioLoader Pro.

| Sitio | Un video es |
| --- | --- |
| YouTube | una página de reproducción, un enlace `youtu.be`, un Short, una inserción, una página `/live/` o una página de reproducción de YouTube Music |
| TikTok | una publicación `/@user/video/<id>` |
| X (Twitter) | una publicación `/status/<id>` con video |

## Requisitos del sistema

| Plataforma | Mínimo |
| --- | --- |
| macOS | 14 (Sonoma) o posterior, Apple silicon o Intel (compilación correspondiente) |
| Windows | Windows 10 1809+ o Windows 11, x86_64, con [WebView2 Runtime](https://developer.microsoft.com/microsoft-edge/webview2/) |
| Linux | x86_64, glibc 2.39+, GTK 4.14+, WebKitGTK 6.0 y GStreamer 1.14+ (compilación experimental) |

## Privacidad

- Sin servidor, sin cuenta, sin telemetría. La aplicación no sube nada sobre ti.
- Los ajustes, la cola, las cookies importadas y los registros viven en el directorio de datos de aplicación de la
  plataforma: `~/Library/Application Support/Medioloader-lite` (macOS), `%APPDATA%\Medioloader-lite` (Windows),
  `$XDG_DATA_HOME/Medioloader-lite` o `~/.local/share/Medioloader-lite` (Linux). Una carpeta `com.medioloader.lite`
  de una versión anterior se mueve ahí al siguiente arranque; nunca se lee ni se escribe la carpeta `MedioLoader`
  de la edición profesional.
- Las descargas terminadas van a una carpeta fija: `~/Downloads/MedioLoader Lite/` (Windows:
  `%USERPROFILE%\Downloads\MedioLoader Lite\`). **Ajustes → Descargas → Abrir carpeta** te lleva ahí.
- El navegador integrado navega sin sesión iniciada. Cuando una página necesita sesión, el panel de medios ofrece
  importar cookies de tu navegador (o de un archivo `cookies.txt`), usadas solo para la descarga, y puede volver a
  eliminar esa sesión.
- Las únicas peticiones van a los sitios que visitas, a GitHub para las actualizaciones de la aplicación y de los
  componentes, y al sitio de Pro cuando pulsas un enlace promocional. Los enlaces externos llevan parámetros UTM;
  desde la aplicación no se informa de nada.
- El navegador integrado conserva los datos de los sitios (cookies, almacenamiento local) mientras navegas, como
  cualquier navegador.

## Licencia

MedioLoader Lite se licencia bajo la **GNU General Public License v3.0**; consulta `LICENSE` y `NOTICE`.

Incluye tres programas independientes como procesos hijos — un resolver de medios (yt-dlp), un motor de scripts
(quickjs-ng) y una herramienta de multiplexado (FFmpeg). Son obras agregadas: esta aplicación ni se enlaza contra
ellas ni las incrusta, y cada una conserva su propia licencia. `THIRD_PARTY_LICENSES.md` lista el repositorio
original, la etiqueta de lanzamiento, el asset, el SHA-256 y el texto de licencia de cada uno. FFmpeg es una
compilación estática bajo GPL y el resolver incluye componentes GPL; `NOTICE` deja constancia de la oferta por
escrito del código fuente correspondiente según la GPLv3 §6(b), y cada archivo de lanzamiento lleva el código fuente
propio del resolver en `vendor/yt-dlp-<tag>.tar.gz` junto a `vendor/gpl-3.0.txt`.

## Compilar desde el código fuente

Necesitas **Rust 1.97+** y **nsh 0.9.x** (`nsh.json` fija `>=0.9, <0.10`):

```sh
curl -fsSL https://nsh.dev/install.sh | sh          # macOS and Linux
irm https://nsh.dev/install.ps1 | iex               # Windows (PowerShell)

git clone https://github.com/nextwhale/medioloader-lite.git
cd medioloader-lite
bash scripts/fetch-components.sh --os macos --arch arm64   # macos|windows|linux, arm64|x86_64
nsh run
```

En Linux instala primero los paquetes de desarrollo de GTK 4 / WebKitGTK 6.0
(`sudo apt-get install libgtk-4-dev libwebkitgtk-6.0-dev pkg-config clang` en Ubuntu 24.04). Pruebas:
`cargo test` y `nsh test`. Empaqueta como lo hace CI:
`bash scripts/fetch-components.sh --os macos --arch arm64 && nsh package --target macos --arch arm64 -o dist`.

## Contribuir

Los informes de errores y las solicitudes de cambio son bienvenidos en
[github.com/nextwhale/medioloader-lite](https://github.com/nextwhale/medioloader-lite); lee primero `CONTRIBUTING.md`.
