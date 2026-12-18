# MedioLoader Lite

**Um navegador de downloads para desktop gratuito e de código aberto. Três sites de vídeo baixam gratuitamente — até 720p.**

O MedioLoader Lite é um navegador a partir do qual você pode baixar. Abra um vídeo no YouTube, TikTok ou X (Twitter),
pressione **Recursos de mídia**, escolha uma qualidade de até 720p, e o arquivo chega ao seu disco. Ele é escrito em
Rust com [Native Shell](https://nsh.dev), não tem backend e não envia dados para lugar nenhum.

Ele não baixa playlists, canais, álbuns ou perfis inteiros, não grava transmissões ao vivo e nunca
transcodifica. Outros sites (Instagram, Twitch, Vimeo, Reddit e mais de 2.000), resoluções mais altas e downloads em lote
são do
[**MedioLoader Pro**](https://www.medioloader-pro.com/?utm_source=oss-lite&utm_medium=readme&utm_campaign=oss-lite).

**Leia em:** [English](README.md) · [简体中文](README_zh.md) · [Français](README_fr.md) ·
[Português](README_pt.md) · [Español](README_es.md) · [日本語](README_ja.md) · [한국어](README_ko.md) ·
[العربية](README_ar.md) · [हिन्दी](README_hi.md) · [Tiếng Việt](README_vn.md) · [Bahasa Indonesia](README_id.md)

![A página de nova aba: blocos do YouTube, TikTok e X, blocos Pro bloqueados e o guia de três passos](docs/images/main-en.png)

![Um vídeo em reprodução enquanto seu download gratuito em 720p roda na lista de Downloads](docs/images/download-en.png)

## Download

Pegue o arquivo para sua plataforma e arquitetura na
[última versão](https://github.com/nextwhale/medioloader-lite/releases/latest):

| Plataforma | Arquitetura | Arquivo |
| --- | --- | --- |
| macOS 14+ | Apple silicon (arm64) | `MedioLoaderLite-<version>-macos-aarch64.dmg` |
| macOS 14+ | Intel (x86_64) | `MedioLoaderLite-<version>-macos-x86_64.dmg` |
| Windows 10/11 | x86_64 | `MedioLoaderLite-<version>-windows-x86_64.zip` |
| Linux | x86_64 | `MedioLoaderLite-<version>-linux-x86_64.tar.gz` |

As duas compilações para macOS são separadas de propósito: escolha a que corresponde à sua máquina (menu Apple → Sobre Este
Mac). No macOS, instale a partir do `.dmg` — ele traz o guia de primeira execução.

## Primeira execução

As compilações não são notarizadas pela Apple e não têm certificado pago do Windows, então a primeira execução mostra um aviso.
Não é um vírus: o código-fonte deste aplicativo e de cada programa que ele distribui está listado na página de versões.

- **macOS:** abra o `.dmg`, arraste o **MedioLoader Lite** para **Aplicativos**, depois **clique com o botão direito → Abrir** e
  pressione **Abrir** novamente. Se a mensagem disser que o aplicativo está "danificado", permita em
  **Ajustes do Sistema → Privacidade e Segurança → Abrir Mesmo Assim**.
- **Windows:** descompacte o arquivo e execute `MedioLoaderLite.exe`; no aviso do SmartScreen, pressione
  **Mais informações → Executar assim mesmo**.
- **Linux:** extraia o arquivo e execute `MedioLoader Lite/MedioLoaderLite`.

## Sites compatíveis

Os downloads gratuitos cobrem exatamente estes três sites, até 720p; resoluções mais altas e todos os outros sites são
do MedioLoader Pro.

| Site | Um vídeo é |
| --- | --- |
| YouTube | uma página de exibição, um link `youtu.be`, um Short, um embed, uma página `/live/` ou uma página de exibição do YouTube Music |
| TikTok | uma publicação `/@user/video/<id>` |
| X (Twitter) | uma publicação `/status/<id>` com um vídeo |

## Requisitos de sistema

| Plataforma | Mínimo |
| --- | --- |
| macOS | 14 (Sonoma) ou posterior, Apple silicon ou Intel (compilação correspondente) |
| Windows | Windows 10 1809+ ou Windows 11, x86_64, com [WebView2 Runtime](https://developer.microsoft.com/microsoft-edge/webview2/) |
| Linux | x86_64, glibc 2.39+, GTK 4.14+, WebKitGTK 6.0 e GStreamer 1.14+ (compilação de melhor esforço) |

## Privacidade

- Sem servidor, sem conta, sem telemetria. O aplicativo não envia nada sobre você.
- As configurações, a fila, os cookies importados e os logs ficam no diretório de dados de aplicativos da plataforma:
  `~/Library/Application Support/Medioloader-lite` (macOS), `%APPDATA%\Medioloader-lite` (Windows),
  `$XDG_DATA_HOME/Medioloader-lite` ou `~/.local/share/Medioloader-lite` (Linux). Uma pasta `com.medioloader.lite`
  de uma versão mais antiga é movida para lá na próxima inicialização; a pasta `MedioLoader` da edição profissional
  nunca é lida nem gravada.
- Os downloads concluídos vão para uma pasta fixa: `~/Downloads/MedioLoader Lite/` (Windows:
  `%USERPROFILE%\Downloads\MedioLoader Lite\`). **Configurações → Downloads → Abrir pasta** leva você até lá.
- O navegador integrado navega desconectado. Quando uma página exige login, o painel de mídia oferece importar cookies
  do seu navegador (ou de um arquivo `cookies.txt`), usados apenas para o download, e pode remover esse login novamente.
- As únicas requisições vão para os sites que você visita, para o GitHub em busca de atualizações do aplicativo e dos
  componentes, e para o site Pro quando você clica em um link promocional. Os links externos carregam parâmetros UTM;
  nada é relatado pelo aplicativo.
- O navegador integrado mantém os dados do site (cookies, armazenamento local) enquanto você navega, como qualquer navegador faz.

## Licença

O MedioLoader Lite é licenciado sob a **GNU General Public License v3.0**; consulte `LICENSE` e `NOTICE`.

Ele distribui três programas autônomos como processos filhos — um resolvedor de mídia (yt-dlp), um mecanismo de script
(quickjs-ng) e um unificador de mídia (FFmpeg). Eles são obras agregadas: este aplicativo não se vincula a eles nem os
incorpora, e cada um mantém sua própria licença. O `THIRD_PARTY_LICENSES.md` lista o repositório upstream, a tag de
versão, o ativo, o SHA-256 e o texto da licença de cada um. O FFmpeg é uma compilação estática licenciada sob GPL e o
resolvedor inclui componentes GPL; o `NOTICE` registra a oferta por escrito de seu código-fonte correspondente sob a
GPLv3 §6(b), e cada arquivo de versão carrega o próprio código-fonte do resolvedor em `vendor/yt-dlp-<tag>.tar.gz` ao
lado de `vendor/gpl-3.0.txt`.

## Compilar a partir do código-fonte

Você precisa de **Rust 1.97+** e **nsh 0.9.x** (`nsh.json` fixa `>=0.9, <0.10`):

```sh
curl -fsSL https://nsh.dev/install.sh | sh          # macOS and Linux
irm https://nsh.dev/install.ps1 | iex               # Windows (PowerShell)

git clone https://github.com/nextwhale/medioloader-lite.git
cd medioloader-lite
bash scripts/fetch-components.sh --os macos --arch arm64   # macos|windows|linux, arm64|x86_64
nsh run
```

No Linux, instale primeiro os pacotes de desenvolvimento do GTK 4 / WebKitGTK 6.0
(`sudo apt-get install libgtk-4-dev libwebkitgtk-6.0-dev pkg-config clang` no Ubuntu 24.04). Testes:
`cargo test` e `nsh test`. Empacote como a CI faz:
`bash scripts/fetch-components.sh --os macos --arch arm64 && nsh package --target macos --arch arm64 -o dist`.

## Contribuindo

Relatórios de bugs e pull requests são bem-vindos em
[github.com/nextwhale/medioloader-lite](https://github.com/nextwhale/medioloader-lite); leia o `CONTRIBUTING.md`
primeiro.
