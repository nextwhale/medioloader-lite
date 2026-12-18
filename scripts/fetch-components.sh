#!/usr/bin/env bash
# SPDX-License-Identifier: GPL-3.0-only
#
# Fetches the three bundled programs for one target into build/bin/, archives
# the corresponding source of the GPL-licensed one into build/vendor/, and
# generates src/components_gen.rs plus THIRD_PARTY_LICENSES.md (spec §9.1,
# §13.2.2).
#
#   scripts/fetch-components.sh --os macos --arch x86_64 [--channel nightly|stable]
#   scripts/fetch-components.sh --print-vendor
#   scripts/fetch-components.sh --notice-only --os macos --arch x86_64
#
# --print-vendor prints the files a release package has to carry next to the
# application, one path per line relative to the repository root, and does no
# network I/O. --notice-only rebuilds THIRD_PARTY_LICENSES.md from the markers
# in build/bin and the archives in build/vendor: it downloads nothing and does
# not write src/components_gen.rs, so the notice of a release already fetched
# can be corrected without moving any pinned version.
#
# One copy of each component lands in build/bin/ under the name the package
# expects (spec §9.1). Each binary is accompanied by <file>.version (the
# upstream tag), <file>.sha256 and <file>.sha256.source (how that hash was
# established). A component already present at the same tag is not downloaded
# again.
#
# Version and asset discovery uses only GitHub's web endpoints, never the REST
# API (spec §9.2): the 302 from /releases/latest names the tag, and
# /releases/expanded_assets/<tag> lists the asset names plus their sha256
# digests. The two texts a release does not ship itself (GNU GPLv3, and the
# yt-dlp source tarball) come from gnu.org / FFmpeg's mirror and from that
# release's own tarball.

set -euo pipefail

ROOT="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
OUT="$ROOT/build/bin"
VENDOR="$ROOT/build/vendor"
UA="MedioLoader-Lite-fetch-components/0.1"
# Every request is bounded and retried. Without `--max-time` a connection that
# stalls holds the script until the runner cancels the whole job, and nothing
# on the way out says which URL was at fault; that is how a Windows release
# build loses 40 minutes to one dead socket.
CURL_META="--connect-timeout 15 --max-time 120 --retry 3 --retry-delay 2 --retry-all-errors"
CURL_FILE="--connect-timeout 15 --max-time 900 --retry 3 --retry-delay 5 --retry-all-errors"
GPLV3_URLS="https://www.gnu.org/licenses/gpl-3.0.txt https://raw.githubusercontent.com/FFmpeg/FFmpeg/master/COPYING.GPLv3"

OS=""
ARCH=""
CHANNEL="nightly"
NOTICE_ONLY=0
TABLE_ONLY=0
PRINT_VENDOR=0

usage() {
    cat <<'EOF'
Usage: scripts/fetch-components.sh --os <macos|windows|linux> \
                                   --arch <arm64|x86_64> \
                                   [--channel nightly|stable]

       scripts/fetch-components.sh --print-vendor
       scripts/fetch-components.sh --notice-only --os <os> --arch <arch>

  --os           target operating system
  --arch         target architecture
  --channel      yt-dlp release channel (default: nightly)
  --print-vendor list the files that must ship inside the package next to the
                 application (build/vendor/), then exit
  --notice-only  regenerate THIRD_PARTY_LICENSES.md from what is already on
                 disk; no downloads, no src/components_gen.rs
  --table-only   regenerate src/components_gen.rs from the recorded markers;
                 no downloads, no THIRD_PARTY_LICENSES.md

Writes build/bin/<component>{,.version,.sha256,.sha256.source},
build/vendor/ (archived corresponding source plus the license texts quoted in
THIRD_PARTY_LICENSES.md), src/components_gen.rs and THIRD_PARTY_LICENSES.md.
EOF
}

die() {
    printf 'error: %s\n' "$*" >&2
    exit 1
}

log() {
    printf '==> %s\n' "$*" >&2
}

while [ $# -gt 0 ]; do
    case "$1" in
        --os)
            [ $# -ge 2 ] || die "--os needs a value"
            OS="$2"
            shift 2
            ;;
        --arch)
            [ $# -ge 2 ] || die "--arch needs a value"
            ARCH="$2"
            shift 2
            ;;
        --channel)
            [ $# -ge 2 ] || die "--channel needs a value"
            CHANNEL="$2"
            shift 2
            ;;
        --notice-only)
            NOTICE_ONLY=1
            shift
            ;;
        --table-only)
            TABLE_ONLY=1
            shift
            ;;
        --print-vendor)
            PRINT_VENDOR=1
            shift
            ;;
        -h|--help)
            usage
            exit 0
            ;;
        *)
            die "unknown argument: $1 (see --help)"
            ;;
    esac
done

#
# The files a release package must carry next to the application: the archived
# corresponding source of the GPL-licensed executable, and the license text
# that governs it. Printed relative to the repository root so a packaging step
# can copy them without knowing which tag is current. Exactly one archive: two
# would mean the release cannot say which source belongs to the binary inside
# the package.
if [ "$PRINT_VENDOR" = 1 ]; then
    vendor_list=""
    vendor_count=0
    for archive in "$VENDOR"/yt-dlp-*.tar.gz; do
        [ -s "$archive" ] || continue
        vendor_list="${vendor_list}${vendor_list:+$'\n'}${archive#"$ROOT"/}"
        vendor_count=$((vendor_count + 1))
    done
    [ "$vendor_count" -eq 1 ] || die "build/vendor/ holds $vendor_count yt-dlp source archives, need exactly one (run a full fetch for the target first)"
    [ -s "$VENDOR/gpl-3.0.txt" ] || die "build/vendor/gpl-3.0.txt is missing (run a full fetch for the target first)"
    printf '%s\n' "$vendor_list" "build/vendor/gpl-3.0.txt"
    exit 0
fi

[ -n "$OS" ] || die "--os is required"
[ -n "$ARCH" ] || die "--arch is required"
case "$OS" in
    macos|windows|linux) ;;
    *) die "--os must be macos, windows or linux (got $OS)" ;;
esac
case "$ARCH" in
    arm64|x86_64) ;;
    *) die "--arch must be arm64 or x86_64 (got $ARCH)" ;;
esac
case "$CHANNEL" in
    nightly|stable) ;;
    *) die "--channel must be nightly or stable (got $CHANNEL)" ;;
esac
[ "$NOTICE_ONLY" = 1 ] && [ "$TABLE_ONLY" = 1 ] \
    && die "choose one of --notice-only and --table-only"

mkdir -p "$OUT" "$VENDOR"

sha_file() {
    if command -v sha256sum >/dev/null 2>&1; then
        sha256sum "$1" | awk '{ print $1 }'
    else
        shasum -a 256 "$1" | awk '{ print $1 }'
    fi
}

# The tag /releases/latest redirects to. `-L` follows GitHub's canonical
# redirect; the final URL ends in /releases/tag/<tag>.
latest_tag() {
    local repo="$1" url
    url="$(curl -fsSIL -A "$UA" $CURL_META -o /dev/null -w '%{url_effective}' \
        "https://github.com/$repo/releases/latest")" \
        || return 1
    case "$url" in
        */releases/tag/*) printf '%s\n' "${url##*/releases/tag/}" ;;
        *)
            printf 'error: %s/releases/latest did not resolve to a tag (%s)\n' \
                "$repo" "$url" >&2
            return 1
            ;;
    esac
}

expanded_assets() {
    local repo="$1" tag="$2"
    curl -fsSL -A "$UA" $CURL_META "https://github.com/$repo/releases/expanded_assets/$tag"
}

asset_exists() {
    local html="$1" tag="$2" asset="$3"
    case "$html" in
        *"/releases/download/$tag/$asset\""*) return 0 ;;
        *) return 1 ;;
    esac
}

# GitHub prints every release asset's sha256 on that same expanded-assets
# page, so a hash is cross-checkable without the REST API and without a second
# request.
page_digest_for() {
    local html="$1" asset="$2"
    printf '%s' "$html" | tr '\n' ' ' | sed -n \
        's/.*clipboard-button-sha256:\([0-9a-f]\{64\}\)"[^>]*aria-label="Copy to clipboard digest for '"$asset"'".*/\1/p'
}

download_url() {
    printf 'https://github.com/%s/releases/download/%s/%s\n' "$1" "$2" "$3"
}

# ---------------------------------------------------------------------------
# Which upstream asset feeds which in-package name (spec §9.1).

ytdlp_repo() {
    case "$CHANNEL" in
        nightly) printf 'yt-dlp/yt-dlp-nightly-builds\n' ;;
        stable) printf 'yt-dlp/yt-dlp\n' ;;
    esac
}

ytdlp_asset() {
    case "$OS/$ARCH" in
        macos/arm64|macos/x86_64) printf 'yt-dlp_macos\n' ;;
        windows/x86_64) printf 'yt-dlp.exe\n' ;;
        linux/x86_64) printf 'yt-dlp_linux\n' ;;
        linux/arm64) printf 'yt-dlp_linux_aarch64\n' ;;
        *) die "yt-dlp has no supported asset for $OS/$ARCH" ;;
    esac
}

ytdlp_target() {
    case "$OS/$ARCH" in
        macos/arm64) printf 'yt-dlp-macos-arm64\n' ;;
        macos/x86_64) printf 'yt-dlp-macos-x86_64\n' ;;
        windows/x86_64) printf 'yt-dlp-win-x86_64.exe\n' ;;
        linux/x86_64) printf 'yt-dlp-linux-x86_64\n' ;;
        linux/arm64) printf 'yt-dlp-linux-aarch64\n' ;;
        *) die "yt-dlp has no package name for $OS/$ARCH" ;;
    esac
}

qjs_asset() {
    case "$OS/$ARCH" in
        macos/arm64) printf 'qjs-darwin-arm64\n' ;;
        macos/x86_64) printf 'qjs-darwin-x86_64\n' ;;
        windows/x86_64) printf 'qjs-windows-x86_64.exe\n' ;;
        linux/x86_64) printf 'qjs-linux-x86_64\n' ;;
        linux/arm64) printf 'qjs-linux-aarch64\n' ;;
        *) die "qjs has no supported asset for $OS/$ARCH" ;;
    esac
}

qjs_target() {
    qjs_asset
}

ffmpeg_asset() {
    case "$OS/$ARCH" in
        macos/arm64) printf 'ffmpeg-darwin-arm64\n' ;;
        macos/x86_64) printf 'ffmpeg-darwin-x64\n' ;;
        windows/x86_64) printf 'ffmpeg-win32-x64\n' ;;
        linux/x86_64) printf 'ffmpeg-linux-x64\n' ;;
        linux/arm64) printf 'ffmpeg-linux-arm64\n' ;;
        *) die "ffmpeg has no supported asset for $OS/$ARCH" ;;
    esac
}

ffmpeg_target() {
    case "$OS/$ARCH" in
        windows/x86_64) printf 'ffmpeg-win32-x64.exe\n' ;;
        *) ffmpeg_asset ;;
    esac
}

# ---------------------------------------------------------------------------
# Resolve the releases.

YTDLP_REPO="$(ytdlp_repo)"
QJS_REPO="quickjs-ng/quickjs"
FFMPEG_REPO="eugeneware/ffmpeg-static"

# The in-package names depend only on the target, so both modes know them.
YTDLP_ASSET="$(ytdlp_asset)"
QJS_ASSET="$(qjs_asset)"
FFMPEG_ASSET="$(ffmpeg_asset)"
YTDLP_TARGET="$(ytdlp_target)"
QJS_TARGET="$(qjs_target)"
FFMPEG_TARGET="$(ffmpeg_target)"

read_version() {
    local marker="$OUT/$1.version"
    [ -s "$marker" ] \
        || die "$marker is missing; run a full fetch for $OS/$ARCH first"
    cat "$marker"
}

YTDLP_HTML=""
QJS_HTML=""
FFMPEG_HTML=""
YTDLP_SHA_EXPECTED=""
if [ "$NOTICE_ONLY" = 1 ] || [ "$TABLE_ONLY" = 1 ]; then
    # Read the versions back instead of resolving them: these are the ones
    # src/components_gen.rs pins, so regenerating either generated file must
    # not move one.
    log "reading the recorded versions from build/bin"
    YTDLP_TAG="$(read_version "$YTDLP_TARGET")"
    QJS_TAG="$(read_version "$QJS_TARGET")"
    FFMPEG_TAG="$(read_version "$FFMPEG_TARGET")"
else
    log "resolving latest releases"
    YTDLP_TAG="$(latest_tag "$YTDLP_REPO")" || die "could not resolve $YTDLP_REPO"
    QJS_TAG="$(latest_tag "$QJS_REPO")" || die "could not resolve $QJS_REPO"
    FFMPEG_TAG="$(latest_tag "$FFMPEG_REPO")" || die "could not resolve $FFMPEG_REPO"

    YTDLP_HTML="$(expanded_assets "$YTDLP_REPO" "$YTDLP_TAG")"
    QJS_HTML="$(expanded_assets "$QJS_REPO" "$QJS_TAG")"
    FFMPEG_HTML="$(expanded_assets "$FFMPEG_REPO" "$FFMPEG_TAG")"

    asset_exists "$YTDLP_HTML" "$YTDLP_TAG" "$YTDLP_ASSET" \
        || die "$YTDLP_REPO $YTDLP_TAG has no asset $YTDLP_ASSET"
    asset_exists "$QJS_HTML" "$QJS_TAG" "$QJS_ASSET" \
        || die "$QJS_REPO $QJS_TAG has no asset $QJS_ASSET"
    asset_exists "$FFMPEG_HTML" "$FFMPEG_TAG" "$FFMPEG_ASSET" \
        || die "$FFMPEG_REPO $FFMPEG_TAG has no asset $FFMPEG_ASSET"

    # yt-dlp is the only release that ships a checksum file; its entry is the
    # strongest claim, and the release page digest cross-checks all three.
    if asset_exists "$YTDLP_HTML" "$YTDLP_TAG" "SHA2-256SUMS"; then
        sums="$(curl -fsSL -A "$UA" $CURL_META "$(download_url "$YTDLP_REPO" "$YTDLP_TAG" "SHA2-256SUMS")")" \
            || die "could not download $YTDLP_REPO $YTDLP_TAG SHA2-256SUMS"
        YTDLP_SHA_EXPECTED="$(printf '%s\n' "$sums" \
            | awk -v a="$YTDLP_ASSET" '$2 == a { found = $1 } END { if (found != "") print found }')"
        [ -n "$YTDLP_SHA_EXPECTED" ] \
            || die "SHA2-256SUMS has no entry for $YTDLP_ASSET"
    fi
fi

log "yt-dlp   $YTDLP_REPO @ $YTDLP_TAG ($CHANNEL)"
log "qjs      $QJS_REPO @ $QJS_TAG"
log "ffmpeg   $FFMPEG_REPO @ $FFMPEG_TAG"

# ---------------------------------------------------------------------------
# Install one component, skipping it when the same tag is already there.

# How a recorded hash was established: one of three states, so a self-computed
# value never looks like an upstream-verified one.
sha_state() {
    local actual="$1" sums_sha="$2" page_sha="$3"
    if [ -n "$sums_sha" ] && [ "$actual" = "$sums_sha" ]; then
        printf 'verified upstream (SHA2-256SUMS)\n'
    elif [ -n "$page_sha" ] && [ "$actual" = "$page_sha" ]; then
        printf 'verified upstream (release page digest)\n'
    else
        printf 'self-computed\n'
    fi
}

matches_upstream() {
    local actual="$1" sums_sha="$2" page_sha="$3"
    [ -z "$sums_sha" ] || [ "$actual" = "$sums_sha" ] || return 1
    [ -z "$page_sha" ] || [ "$actual" = "$page_sha" ] || return 1
    return 0
}

install_component() {
    local comp="$1" repo="$2" tag="$3" asset="$4" target="$5" html="$6" sums_sha="$7"
    local path="$OUT/$target"
    local version_marker="$OUT/$target.version"
    local sha_marker="$OUT/$target.sha256"
    local state_marker="$OUT/$target.sha256.source"
    local page_sha actual state url tmp

    page_sha="$(page_digest_for "$html" "$asset")"

    if [ -f "$path" ] && [ "$(cat "$version_marker" 2>/dev/null || true)" = "$tag" ]; then
        actual="$(sha_file "$path")"
        if matches_upstream "$actual" "$sums_sha" "$page_sha"; then
            state="$(sha_state "$actual" "$sums_sha" "$page_sha")"
            printf '%s\n' "$actual" > "$sha_marker"
            printf '%s\n' "$state" > "$state_marker"
            log "$comp: $target $tag already installed, skipping ($state)"
            return 0
        fi
        log "$comp: the existing copy is not what upstream publishes for $tag, replacing"
    fi

    url="$(download_url "$repo" "$tag" "$asset")"
    tmp="$OUT/.$target.part"
    log "$comp: downloading $asset ($tag)"
    if ! curl -fL -A "$UA" $CURL_FILE -o "$tmp" "$url"; then
        rm -f "$tmp"
        die "$comp: download failed: $url"
    fi
    [ -s "$tmp" ] || {
        rm -f "$tmp"
        die "$comp: downloaded $asset is empty"
    }

    actual="$(sha_file "$tmp")"
    if ! matches_upstream "$actual" "$sums_sha" "$page_sha"; then
        rm -f "$tmp"
        die "$comp: SHA-256 mismatch for $asset (computed $actual; SHA2-256SUMS says '${sums_sha:-nothing}', the release page says '${page_sha:-nothing}')"
    fi

    state="$(sha_state "$actual" "$sums_sha" "$page_sha")"
    chmod 755 "$tmp"
    mv -f "$tmp" "$path"
    printf '%s\n' "$tag" > "$version_marker"
    printf '%s\n' "$actual" > "$sha_marker"
    printf '%s\n' "$state" > "$state_marker"
    log "$comp: installed $target ($tag, sha256 $actual, $state)"
}

if [ "$NOTICE_ONLY" != 1 ] && [ "$TABLE_ONLY" != 1 ]; then
    install_component "yt-dlp" "$YTDLP_REPO" "$YTDLP_TAG" "$YTDLP_ASSET" "$YTDLP_TARGET" "$YTDLP_HTML" "$YTDLP_SHA_EXPECTED"
    install_component "qjs" "$QJS_REPO" "$QJS_TAG" "$QJS_ASSET" "$QJS_TARGET" "$QJS_HTML" ""
    install_component "ffmpeg" "$FFMPEG_REPO" "$FFMPEG_TAG" "$FFMPEG_ASSET" "$FFMPEG_TARGET" "$FFMPEG_HTML" ""
fi

YTDLP_SHA="$(cat "$OUT/$YTDLP_TARGET.sha256")"
YTDLP_STATE="$(cat "$OUT/$YTDLP_TARGET.sha256.source")"
QJS_SHA="$(cat "$OUT/$QJS_TARGET.sha256")"
QJS_STATE="$(cat "$OUT/$QJS_TARGET.sha256.source")"
FFMPEG_SHA="$(cat "$OUT/$FFMPEG_TARGET.sha256")"
FFMPEG_STATE="$(cat "$OUT/$FFMPEG_TARGET.sha256.source")"

# One implementation for both modes: a full fetch rewrites the table after it
# has downloaded and hashed everything, and --table-only rewrites it from the
# markers a previous fetch left beside the binaries.
write_table() {
    local table="$ROOT/src/components_gen.rs"
    {
        printf '// SPDX-License-Identifier: GPL-3.0-only\n'
        printf '// @generated by scripts/fetch-components.sh -- do not edit by hand.\n'
        printf '//\n'
        printf '// Target: %s/%s. yt-dlp %s @ %s; qjs %s @ %s; ffmpeg %s @ %s.\n' \
            "$OS" "$ARCH" "$CHANNEL" "$YTDLP_TAG" "$QJS_REPO" "$QJS_TAG" "$FFMPEG_REPO" "$FFMPEG_TAG"
        printf 'pub const COMPONENTS: [CompVer; 3] = [\n'
        printf '    // %s\n' "$YTDLP_STATE"
        printf '    (Comp::Ytdlp, "%s", "%s"),\n' "$YTDLP_TAG" "$YTDLP_SHA"
        printf '    // %s\n' "$QJS_STATE"
        printf '    (Comp::Qjs, "%s", "%s"),\n' "$QJS_TAG" "$QJS_SHA"
        printf '    // %s\n' "$FFMPEG_STATE"
        printf '    (Comp::Ffmpeg, "%s", "%s"),\n' "$FFMPEG_TAG" "$FFMPEG_SHA"
        printf '];\n'
    } > "$table"
    log "wrote src/components_gen.rs"
}

if [ "$TABLE_ONLY" = 1 ]; then
    write_table
    exit 0
fi

# ---------------------------------------------------------------------------
# The corresponding source of the GPL-licensed executable, plus the list of GPL
# components upstream says it bundles. yt-dlp's releases ship no ready-made
# third-party license file: they generate one at build time from the dependency
# table in devscripts/generate_third_party_licenses.py, so the GPL rows are
# read out of that file inside the tarball.

YTDLP_ARCHIVE="$VENDOR/yt-dlp-$YTDLP_TAG.tar.gz"
if [ "$NOTICE_ONLY" = 1 ]; then
    [ -s "$YTDLP_ARCHIVE" ] \
        || die "--notice-only needs $YTDLP_ARCHIVE; run a full fetch for $OS/$ARCH first"
    [ -s "$YTDLP_ARCHIVE.sha256" ] \
        || die "--notice-only needs $YTDLP_ARCHIVE.sha256; run a full fetch for $OS/$ARCH first"
    YTDLP_SOURCE_SHA="$(cat "$YTDLP_ARCHIVE.sha256")"
    [ -s "$YTDLP_ARCHIVE.sha256.source" ] \
        || die "--notice-only needs $YTDLP_ARCHIVE.sha256.source; run a full fetch for $OS/$ARCH first"
    YTDLP_SOURCE_STATE="$(cat "$YTDLP_ARCHIVE.sha256.source")"
else
    if [ -s "$YTDLP_ARCHIVE" ]; then
        log "yt-dlp: vendored source already present ($(basename "$YTDLP_ARCHIVE"))"
    else
        log "yt-dlp: downloading the corresponding source (yt-dlp.tar.gz)"
        if ! curl -fL -A "$UA" $CURL_FILE -o "$YTDLP_ARCHIVE.part" \
            "$(download_url "$YTDLP_REPO" "$YTDLP_TAG" "yt-dlp.tar.gz")"; then
            rm -f "$YTDLP_ARCHIVE.part"
            die "yt-dlp: could not vendor the source tarball"
        fi
        mv -f "$YTDLP_ARCHIVE.part" "$YTDLP_ARCHIVE"
    fi

    YTDLP_SOURCE_SHA="$(sha_file "$YTDLP_ARCHIVE")"
    YTDLP_SOURCE_PAGE="$(page_digest_for "$YTDLP_HTML" "yt-dlp.tar.gz")"
    if [ -n "$YTDLP_SOURCE_PAGE" ] && [ "$YTDLP_SOURCE_SHA" != "$YTDLP_SOURCE_PAGE" ]; then
        die "yt-dlp: source tarball SHA-256 mismatch (computed $YTDLP_SOURCE_SHA, the release page says $YTDLP_SOURCE_PAGE)"
    fi
    if [ -n "$YTDLP_SOURCE_PAGE" ]; then
        YTDLP_SOURCE_STATE="verified upstream (release page digest)"
    else
        YTDLP_SOURCE_STATE="self-computed"
    fi
    printf '%s\n' "$YTDLP_SOURCE_SHA" > "$YTDLP_ARCHIVE.sha256"
    printf '%s\n' "$YTDLP_SOURCE_STATE" > "$YTDLP_ARCHIVE.sha256.source"
fi

YTDLP_LICENSE="$(tar xzf "$YTDLP_ARCHIVE" -O yt-dlp/LICENSE)" \
    || die "yt-dlp: no LICENSE inside $(basename "$YTDLP_ARCHIVE")"
YTDLP_DEP_SCRIPT="$(tar xzf "$YTDLP_ARCHIVE" -O yt-dlp/devscripts/generate_third_party_licenses.py)" \
    || die "yt-dlp: no devscripts/generate_third_party_licenses.py inside the source tarball"
printf '%s\n' "$YTDLP_LICENSE" > "$VENDOR/yt-dlp-LICENSE.txt"
printf '%s\n' "$YTDLP_DEP_SCRIPT" > "$VENDOR/yt-dlp-generate_third_party_licenses.py"

YTDLP_GPL_ROWS="$(printf '%s\n' "$YTDLP_DEP_SCRIPT" | awk -F"'" '
    $1 ~ /name=$/ { name = $2 }
    $1 ~ /license=$/ { lic = $2 }
    $1 ~ /comment=$/ { comment = $2 }
    /^[[:space:]]*\)/ {
        if (lic ~ /GPL/) printf "| %s | %s | %s |\n", name, lic, comment
        name = lic = comment = ""
    }')"
[ -n "$YTDLP_GPL_ROWS" ] \
    || die "yt-dlp: the vendored source lists no GPL components; its dependency table changed shape"

YTDLP_OFFER="$(printf '%s\n' "$YTDLP_DEP_SCRIPT" \
    | awk '/maintainers@yt-dlp.org/ && !seen { print; seen = 1 }')"
[ -n "$YTDLP_OFFER" ] || YTDLP_OFFER="Source of bundled components is available from the original projects."

# ---------------------------------------------------------------------------
# The license texts that no release publishes as an asset. A full fetch writes
# them into build/vendor/ as well, so a later --notice-only run quotes the
# same bytes with no network at all.

QJS_LICENSE_URL="https://raw.githubusercontent.com/$QJS_REPO/$QJS_TAG/LICENSE"
if [ "$NOTICE_ONLY" = 1 ]; then
    for text in gpl-3.0.txt qjs-LICENSE.txt; do
        [ -s "$VENDOR/$text" ] \
            || die "--notice-only needs build/vendor/$text; run a full fetch for $OS/$ARCH first"
    done
    GPLV3_TEXT="$(cat "$VENDOR/gpl-3.0.txt")"
    QJS_LICENSE="$(cat "$VENDOR/qjs-LICENSE.txt")"
else
    GPLV3_TEXT=""
    for gpl_url in $GPLV3_URLS; do
        if GPLV3_TEXT="$(curl -fsSL -A "$UA" $CURL_META "$gpl_url")" && [ -n "$GPLV3_TEXT" ]; then
            log "got the GNU GPLv3 text from $gpl_url"
            break
        fi
        GPLV3_TEXT=""
    done
    [ -n "$GPLV3_TEXT" ] || die "could not fetch the GNU GPLv3 text from any source"
    printf '%s\n' "$GPLV3_TEXT" > "$VENDOR/gpl-3.0.txt"

    QJS_LICENSE="$(curl -fsSL -A "$UA" $CURL_META "$QJS_LICENSE_URL")" \
        || die "could not fetch the quickjs-ng MIT text from $QJS_LICENSE_URL"
    printf '%s\n' "$QJS_LICENSE" > "$VENDOR/qjs-LICENSE.txt"
fi

# ---------------------------------------------------------------------------
# What the fetched ffmpeg binary itself claims. A package built for another
# architecture cannot run its asset here, so this degrades to an explicit
# "unverified on this build host" note instead of guessing from the tag.

FFMPEG_REPORT=""
FFMPEG_LICENSE_TERMS=""
FFMPEG_SELFREPORT=""
if FFMPEG_OUT="$("$OUT/$FFMPEG_TARGET" -hide_banner -version 2>/dev/null)"; then
    FFMPEG_REPORT="$(printf '%s\n' "$FFMPEG_OUT" | awk '/^ffmpeg version/ || /^configuration:/ { print }')"
    # What the binary itself says, beside it, so a package can be checked
    # against the bytes it carries rather than against a release tag that
    # upstream may have rebuilt. `eugeneware/ffmpeg-static`'s b6.1.1 assets
    # have been seen to report 7.0.2-static on Linux.
    FFMPEG_SELFREPORT="$(printf '%s\n' "$FFMPEG_OUT" | awk '/^ffmpeg version/ { print $3; exit }')"
    if [ -n "$FFMPEG_SELFREPORT" ]; then
        printf '%s\n' "$FFMPEG_SELFREPORT" > "$OUT/$FFMPEG_TARGET.selfreport"
        [ "${FFMPEG_SELFREPORT%%-*}" = "${FFMPEG_TAG#b}" ] \
            || log "ffmpeg: $FFMPEG_TARGET reports $FFMPEG_SELFREPORT, not the $FFMPEG_TAG it was fetched as"
    fi
    case "$FFMPEG_OUT" in
        *--enable-version3*) FFMPEG_LICENSE_TERMS='GPLv3 (this build configures --enable-gpl together with --enable-version3)' ;;
        *--enable-gpl*) FFMPEG_LICENSE_TERMS='GPLv2+ (this build configures --enable-gpl)' ;;
        *) FFMPEG_LICENSE_TERMS='LGPLv2.1+ (this build enables no GPL component)' ;;
    esac
    log "ffmpeg: self-reports $FFMPEG_LICENSE_TERMS"
else
    FFMPEG_LICENSE_TERMS='as stated in the upstream license below (a GPL-enabled build; not self-reported on this host)'
    log "ffmpeg: the $OS/$ARCH asset cannot run on this build host, its self-report is unverified"
fi

# ---------------------------------------------------------------------------
# The compiled-in table (spec §9.1, §13.2.2).

if [ "$NOTICE_ONLY" != 1 ]; then
    write_table
fi

# ---------------------------------------------------------------------------
# THIRD_PARTY_LICENSES.md (spec §3.3).

FFMPEG_BASE="${FFMPEG_ASSET#ffmpeg-}"
FFMPEG_LICENSE_FILE="$VENDOR/ffmpeg-$FFMPEG_BASE.LICENSE"
FFMPEG_README_FILE="$VENDOR/ffmpeg-$FFMPEG_BASE.README"
if [ "$NOTICE_ONLY" = 1 ]; then
    for text in "$FFMPEG_LICENSE_FILE" "$FFMPEG_README_FILE"; do
        [ -s "$text" ] \
            || die "--notice-only needs ${text#"$ROOT"/}; run a full fetch for $OS/$ARCH first"
    done
    FFMPEG_LICENSE="$(cat "$FFMPEG_LICENSE_FILE")"
    FFMPEG_README="$(cat "$FFMPEG_README_FILE")"
else
    FFMPEG_LICENSE="$(curl -fsSL -A "$UA" $CURL_META "$(download_url "$FFMPEG_REPO" "$FFMPEG_TAG" "$FFMPEG_BASE.LICENSE")")" \
        || die "could not download $FFMPEG_BASE.LICENSE"
    printf '%s\n' "$FFMPEG_LICENSE" > "$FFMPEG_LICENSE_FILE"
    FFMPEG_README="$(curl -fsSL -A "$UA" $CURL_META "$(download_url "$FFMPEG_REPO" "$FFMPEG_TAG" "$FFMPEG_BASE.README")")" \
        || die "could not download $FFMPEG_BASE.README"
    printf '%s\n' "$FFMPEG_README" > "$FFMPEG_README_FILE"
fi

licenses="$ROOT/THIRD_PARTY_LICENSES.md"
{
    cat <<'EOF'
# Third-party licenses

MedioLoader Lite is licensed under GPL-3.0 (see `LICENSE`). It
distributes the unmodified programs below as separate executables in its
application package. Each is launched as a child process; none is linked
into, embedded in, or otherwise combined with MedioLoader Lite's own
executable.

This file is generated by `scripts/fetch-components.sh` from the releases
that were actually fetched, for the target named below; do not edit it by
hand. The same facts are recorded beside each binary in
`build/bin/<file>.version`, `<file>.sha256` and `<file>.sha256.source`, and
in the generated `src/components_gen.rs` table.

The license texts that distribution obligations attach to are reproduced in
this file rather than merely linked: the GNU GPL v3, the quickjs-ng MIT
notice, and yt-dlp's own license statement. `build/vendor/` holds those texts
plus the archived corresponding source of the yt-dlp executable, and that
archive is copied into every release package itself (see "Corresponding
source" under yt-dlp).

EOF

    cat <<EOF
**Generated for target:** \`$OS/$ARCH\` · **yt-dlp channel:** \`$CHANNEL\`

## Media resolver: yt-dlp

| | |
|---|---|
| Upstream release | <https://github.com/$YTDLP_REPO/releases/tag/$YTDLP_TAG> |
| Upstream asset | \`$YTDLP_ASSET\` |
| Packaged as | \`$YTDLP_TARGET\` (installed as \`yt-dlp\`) |
| SHA-256 | \`$YTDLP_SHA\` |
| SHA-256 established by | $YTDLP_STATE |
| License | yt-dlp source: Unlicense (text below); the official executable additionally contains GPL-licensed components (listed below) |

yt-dlp's own source code is released into the public domain under the
Unlicense, reproduced verbatim in the appendix "Unlicense (yt-dlp source)".
The official single-file executable is a PyInstaller bundle that also
contains GPL-licensed code; it is redistributed here unmodified and is only
ever executed as a separate process, and the GNU GPL v3 text governing those
components is reproduced in the appendix "GNU General Public License v3".

### GPL components inside the yt-dlp executable

Upstream publishes no ready-made third-party license file in its releases; it
generates one at build time from the dependency table in
\`devscripts/generate_third_party_licenses.py\`. The GPL-family entries of
that table, read out of this release's source tarball (\`$YTDLP_TAG\`):

| Component | License | Upstream note |
|---|---|---|
$YTDLP_GPL_ROWS

### Corresponding source

yt-dlp's own source is the release's \`yt-dlp.tar.gz\`. \`scripts/fetch-components.sh\` downloads it, checks its
SHA-256 against the digest GitHub prints for it on the same release page, and
keeps it in \`build/vendor/\`:

| | |
|---|---|
| Archive | \`build/vendor/$(basename "$YTDLP_ARCHIVE")\` |
| SHA-256 | \`$YTDLP_SOURCE_SHA\` |
| SHA-256 established by | $YTDLP_SOURCE_STATE |

Every release package carries that exact archive inside itself, so yt-dlp's source
travels with the binary and no download link has to stay alive:

| Platform | Where inside the download |
|---|---|
| macOS (the \`.app\` in both the DMG and the tar.gz) | \`Contents/Resources/vendor/\` |
| Windows (the directory in the zip) | \`vendor/\` |
| Linux (the directory in the tar.gz) | \`vendor/\` |

That directory also holds \`gpl-3.0.txt\`, a plain-text copy of the GNU GPL v3
reproduced in the appendix below. \`scripts/check-artifacts.sh\` refuses to
release a package that lacks either file, and refuses one whose archive does
not hash to the SHA-256 recorded in that package's own copy of this file.

The tarball does not contain the GPL-family libraries that PyInstaller bundled
into the executable: upstream publishes no per-build inventory of their
versions, so this file cannot name their sources, and they are not shipped.
Upstream's own offer, quoted from the file that lists those components:

> $YTDLP_OFFER

### What this file cannot settle

- The exact versions of the Python and library blobs inside \`$YTDLP_ASSET\`
  are not published by upstream, so a per-build inventory would have to be
  extracted from the binary itself; the GPL rows above are upstream's own
  dependency table, read out of the same tarball.
- Those blobs are covered by the written offer in \`NOTICE\`, not by the
  archive in \`vendor/\`: ask there for the source of any GPL component in the
  resolver that the shipped archive does not contain.

EOF

    cat <<EOF
## Script engine: QuickJS (quickjs-ng)

| | |
|---|---|
| Upstream release | <https://github.com/$QJS_REPO/releases/tag/$QJS_TAG> |
| Upstream asset | \`$QJS_ASSET\` |
| Packaged as | \`$QJS_TARGET\` (installed as \`qjs\`) |
| SHA-256 | \`$QJS_SHA\` |
| SHA-256 established by | $QJS_STATE |
| License | MIT (full text below, verbatim from upstream) |

The binary is unmodified. The copyright lines and permission notice are
reproduced verbatim from \`$QJS_LICENSE_URL\` in the appendix "MIT License
(quickjs-ng)". Source code: <https://github.com/$QJS_REPO/tree/$QJS_TAG>.

EOF

    cat <<EOF
## Muxing tool: FFmpeg

| | |
|---|---|
| Upstream release | <https://github.com/$FFMPEG_REPO/releases/tag/$FFMPEG_TAG> |
| Upstream asset | \`$FFMPEG_ASSET\` |
| Packaged as | \`$FFMPEG_TARGET\` (installed as \`ffmpeg\`) |
| SHA-256 | \`$FFMPEG_SHA\` |
| SHA-256 established by | $FFMPEG_STATE |
| License | $FFMPEG_LICENSE_TERMS |

This is an unmodified static FFmpeg build redistributed by the
\`eugeneware/ffmpeg-static\` release process; its \`-version\` output names the
build host, \`https://evermeet.cx/ffmpeg/\`. It is invoked as a separate
process to mux downloaded streams.

### What the binary itself reports

EOF

    if [ -n "$FFMPEG_REPORT" ]; then
        printf 'The fetched asset was run as `%s -hide_banner -version` when this file was generated:\n\n' "$FFMPEG_TARGET"
        printf '%s\n' "$FFMPEG_REPORT" | sed 's/^/    /'
        printf '\n'
    else
        printf 'Not verified: the `%s` asset for `%s/%s` cannot be executed on this\nbuild host, so it did not self-report when this file was generated. Its\nversion and license terms below come from the release metadata only.\n\n' "$FFMPEG_ASSET" "$OS" "$ARCH"
    fi

    cat <<'EOF'
### Upstream release notes beside the asset

The `<platform>.README` asset describes the recipe the maintainers used, and
it can lag behind or outright disagree with the binary stored under the same
tag: observed on `b6.1.1`, where `darwin-x64.README` names FFmpeg 8.0 and an
`ffmpeg-8.0.7z` download while the shipped asset self-reports 6.1.1. Treat
the `-version` output above as authoritative for what is redistributed, and
this README as background only.

EOF

    printf '#### `%s.README`\n\n' "$FFMPEG_BASE"
    printf '%s\n' "$FFMPEG_README" | sed 's/^/    /'
    printf '\n#### `%s.LICENSE`\n\n' "$FFMPEG_BASE"
    printf '%s\n' "$FFMPEG_LICENSE" | sed 's/^/    /'
    printf '\n'

    cat <<EOF
That statement is FFmpeg's own \`COPYING.LICENSE\` summary: the base work is
LGPL v2.1+, configuring with \`--enable-gpl\` makes the result GPL, and the
referenced \`COPYING.GPLv2\` / \`COPYING.GPLv3\` / \`COPYING.LGPLv2.1\` texts live
in the FFmpeg tree rather than in this asset. The GNU GPL v3 text that this
build's configuration attaches to is reproduced in the appendix "GNU General
Public License v3".

What the corresponding source for this binary consists of:

- the FFmpeg release sources for the version the binary self-reports: the
  first line above names it (\`6.1.1\` in \`6.1.1-tessus\`), and every release
  is published at <https://ffmpeg.org/releases/>;
- the \`configuration:\` line above, the configure invocation this binary was
  built with;
- the external library names and versions in the README asset, each with its
  own upstream URL.

No tarball is vendored for it: the version is known only by running the
binary, which a fetch meant for another target cannot do, and a package that
claims to carry "the" FFmpeg source has to be able to name it exactly.

### Written offer for the FFmpeg source

\`NOTICE\`, shipped next to this file inside every package, carries the
project's written offer under GPLv3 §6(b): on request, for at least three
years after the release that shipped this binary, the project will send
anyone who received it a copy of that corresponding source at no charge
beyond the cost of sending it. Ask through
<https://github.com/nextwhale/medioloader-lite/issues>.

EOF

    cat <<'EOF'
---

## Appendix: GNU General Public License v3

Applies to the GPL-licensed components bundled in the yt-dlp executable, and
to the FFmpeg build above.

EOF

    printf '%s\n' "$GPLV3_TEXT" | sed 's/^/    /'

    cat <<'EOF'


## Appendix: MIT License (quickjs-ng)

Verbatim copy of the upstream `LICENSE` file at the release tag named above.

EOF

    printf '%s\n' "$QJS_LICENSE" | sed 's/^/    /'

    cat <<'EOF'


## Appendix: Unlicense (yt-dlp source)

Verbatim copy of the `LICENSE` file inside the vendored source tarball.
yt-dlp's own code is public domain; the GPL obligations above come from the
components bundled into its executable, not from its source.

EOF

    printf '%s\n' "$YTDLP_LICENSE" | sed 's/^/    /'
    printf '\n'
} > "$licenses"
log "wrote THIRD_PARTY_LICENSES.md"

log "done: $OUT, $VENDOR"