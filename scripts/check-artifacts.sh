#!/usr/bin/env bash
# SPDX-License-Identifier: GPL-3.0-only
#
# Checks a release staging directory before anything is published:
#
#   scripts/check-artifacts.sh [--bundles-only] <directory>
#
# The directory must hold the archives `nsh package` made, the DMG files made
# from them, and (unless --bundles-only) the `latest.json` + `latest.json.sig`
# that `nsh update-manifest` wrote. The check is the release contract:
#
#   * every file is named `MedioLoaderLite-<version>-<os>-<arch>.<ext>`, with
#     `macos-aarch64` (or its `macos-arm64` alias), `macos-x86_64`,
#     `windows-x86_64` or `linux-x86_64` as the platform;
#   * both macOS architectures are present, each with a tar.gz (the updater
#     archive) and a DMG (manual install);
#   * every archive contains THIRD_PARTY_LICENSES.md, LICENSE, NOTICE and the
#     vendored corresponding source that copy of THIRD_PARTY_LICENSES.md
#     names (`vendor/yt-dlp-<tag>.tar.gz` beside `vendor/gpl-3.0.txt`), and
#     the archive hashes to the SHA-256 recorded there, so no package claims a
#     source it does not carry;
#   * every ffmpeg inside a package that this host can execute reports the
#     version recorded beside it in `bin/<file>.version` — the plan's
#     "防上游偷换构建" assertion; a binary for another architecture is skipped
#     instead of run;
#   * (without --bundles-only) the manifest names `macos-aarch64`,
#     `macos-x86_64`, `windows-x86_64` and `linux-x86_64`, and every manifest
#     entry points at the asset of its own architecture with a URL, SHA-256 and
#     size that match that file.
#
# --bundles-only stops before the manifest and the cross-platform presence
# checks: a build job runs it on the runner that just made one archive, before
# `latest.json` exists. The publish job runs the full check.
#
# nsh 0.9.0 has no `--dry-run` for `nsh update-manifest` (the help lists no
# such flag), so the platform-set check below is the equivalent assertion.

set -euo pipefail

PROG="$(basename "$0")"
APP_ID="com.medioloader.lite"
NAME="MedioLoaderLite"
NAME_RE="^${NAME}-([0-9]+\.[0-9]+\.[0-9]+)-(macos-(aarch64|arm64|x86_64)|windows-x86_64|linux-x86_64)\.(dmg|zip|tar\.gz)$"

BUNDLES_ONLY=0
if [ "${1:-}" = "--bundles-only" ]; then
    BUNDLES_ONLY=1
    shift
fi

die() {
    printf '%s: error: %s\n' "$PROG" "$*" >&2
    exit 1
}

ok() {
    printf '%s: ok: %s\n' "$PROG" "$*"
}

skip() {
    printf '%s: skip: %s\n' "$PROG" "$*"
}

if [ "$#" -ne 1 ]; then
    die "usage: $PROG [--bundles-only] <artifact-directory>"
fi

DIR="${1%/}"
[ -d "$DIR" ] || die "not a directory: $DIR"
# jq is only needed for latest.json; --bundles-only never reads it, so the
# build job does not have to provide jq on every runner.
if [ "$BUNDLES_ONLY" = 0 ]; then
    command -v jq >/dev/null 2>&1 || die "jq is required but not on PATH"
fi

WORK=""
cleanup() {
    [ -z "$WORK" ] || rm -rf "$WORK"
}
trap cleanup EXIT

hash_file() {
    if command -v sha256sum >/dev/null 2>&1; then
        sha256sum "$1" | awk '{ print $1 }'
    else
        shasum -a 256 "$1" | awk '{ print $1 }'
    fi
}

# `nsh package` leaves the unpacked application next to the archives and the
# build job checks that directory directly: it is what the DMG is copied from.
staged=""
staged_name=""

version=""
mac_arm_tar=""
mac_arm_dmg=""
mac_x86_tar=""
mac_x86_dmg=""
windows_zip=""
linux_tar=""

for path in "$DIR"/*; do
    [ -e "$path" ] || continue
    base="${path##*/}"
    case "$base" in
        latest.json | latest.json.sig)
            continue
            ;;
    esac

    if [ -d "$path" ]; then
        if [ "$BUNDLES_ONLY" = 1 ]; then
            case "$base" in
                "MedioLoader Lite.app" | "MedioLoader Lite")
                    staged="$path"
                    staged_name="$base"
                    continue
                    ;;
                *)
                    # Whatever else `nsh package` leaves beside its own output
                    # is build noise; the publish job, which sees only the
                    # uploaded archives, stays strict.
                    skip "ignoring build output: $base"
                    continue
                    ;;
            esac
        fi
        die "unexpected directory or special file: $base"
    fi

    [ -f "$path" ] || die "unexpected directory or special file: $base"
    if [ "$BUNDLES_ONLY" = 1 ]; then
        case "$base" in
            .*)
                skip "ignoring build noise: $base"
                continue
                ;;
        esac
    fi
    if [[ ! "$base" =~ $NAME_RE ]]; then
        die "not a release asset name: $base"
    fi

    file_version="${BASH_REMATCH[1]}"
    platform="${BASH_REMATCH[2]}"
    ext="${BASH_REMATCH[4]}"

    if [ -z "$version" ]; then
        version="$file_version"
    elif [ "$version" != "$file_version" ]; then
        die "mixed versions in one release: $version and $file_version ($base)"
    fi

    case "$platform.$ext" in
        macos-aarch64.tar.gz | macos-arm64.tar.gz)
            [ -z "$mac_arm_tar" ] || die "two macOS arm64 archives: $mac_arm_tar and $base"
            mac_arm_tar="$base"
            ;;
        macos-aarch64.dmg | macos-arm64.dmg)
            [ -z "$mac_arm_dmg" ] || die "two macOS arm64 DMGs: $mac_arm_dmg and $base"
            mac_arm_dmg="$base"
            ;;
        macos-x86_64.tar.gz)
            [ -z "$mac_x86_tar" ] || die "two macOS x86_64 archives: $mac_x86_tar and $base"
            mac_x86_tar="$base"
            ;;
        macos-x86_64.dmg)
            [ -z "$mac_x86_dmg" ] || die "two macOS x86_64 DMGs: $mac_x86_dmg and $base"
            mac_x86_dmg="$base"
            ;;
        windows-x86_64.zip)
            [ -z "$windows_zip" ] || die "two Windows archives: $windows_zip and $base"
            windows_zip="$base"
            ;;
        linux-x86_64.tar.gz)
            [ -z "$linux_tar" ] || die "two Linux archives: $linux_tar and $base"
            linux_tar="$base"
            ;;
        *)
            die "unexpected artifact: $base"
            ;;
    esac
done

[ -n "$version" ] || die "no release assets in $DIR"

if [ "$BUNDLES_ONLY" = 0 ]; then
    [ -n "$mac_arm_tar" ] || die "missing the macOS arm64 update archive (macos-aarch64.tar.gz)"
    [ -n "$mac_arm_dmg" ] || die "missing the macOS arm64 DMG (macos-aarch64.dmg)"
    [ -n "$mac_x86_tar" ] || die "missing the macOS x86_64 update archive (macos-x86_64.tar.gz)"
    [ -n "$mac_x86_dmg" ] || die "missing the macOS x86_64 DMG (macos-x86_64.dmg)"
    [ -n "$windows_zip" ] || die "missing the Windows archive (windows-x86_64.zip)"
    [ -n "$linux_tar" ] || die "missing the Linux archive (linux-x86_64.tar.gz)"

    ok "both macOS architectures are present: $mac_arm_tar and $mac_x86_tar"
fi

# ---------------------------------------------------------------------------
# What a package must carry.

# The notice is generated by scripts/fetch-components.sh; read the two values
# the bundle itself claims, so a package cannot pass by promising one file and
# shipping another.
notice_archive_name() {
    awk -F'`' '
        /^### Corresponding source/ { inside = 1; next }
        inside && /^### / { exit }
        inside && /^\| Archive \|/ { print $2; exit }' "$1"
}

notice_archive_sha() {
    awk -F'`' '
        /^### Corresponding source/ { inside = 1; next }
        inside && /^### / { exit }
        inside && /^\| SHA-256 \|/ { print $2; exit }' "$1"
}

check_package_tree() {
    local label="$1" pkg="$2"
    local res vendor notice archive_name archive_sha candidate expected want first out

    res="$pkg"
    [ ! -d "$pkg/Contents/Resources" ] || res="$pkg/Contents/Resources"

    local f
    for f in THIRD_PARTY_LICENSES.md LICENSE NOTICE; do
        [ -f "$res/$f" ] || die "$label: $f is missing from the package"
    done

    vendor="$res/vendor"
    [ -d "$vendor" ] \
        || die "$label: vendor/ is missing; the corresponding source has to travel with the binary"

    notice="$res/THIRD_PARTY_LICENSES.md"
    archive_name="$(notice_archive_name "$notice")"
    [ -n "$archive_name" ] \
        || die "$label: THIRD_PARTY_LICENSES.md names no corresponding source archive"
    archive_name="${archive_name##*/}"
    case "$archive_name" in
        yt-dlp-*.tar.gz) ;;
        *) die "$label: the corresponding source is not a yt-dlp source archive ($archive_name)" ;;
    esac

    archive_sha="$(notice_archive_sha "$notice")"
    [ -n "$archive_sha" ] \
        || die "$label: THIRD_PARTY_LICENSES.md records no SHA-256 for the corresponding source"
    [ -f "$vendor/$archive_name" ] \
        || die "$label: vendor/$archive_name (named in THIRD_PARTY_LICENSES.md) is missing"
    [ "$(hash_file "$vendor/$archive_name")" = "$archive_sha" ] \
        || die "$label: vendor/$archive_name does not hash to the SHA-256 in THIRD_PARTY_LICENSES.md"
    [ -f "$vendor/gpl-3.0.txt" ] \
        || die "$label: vendor/gpl-3.0.txt is missing"
    ok "$label: carries LICENSE, NOTICE, vendor/$archive_name (hash matches the notice) and vendor/gpl-3.0.txt"

    ffmpeg_bins=0

    # The version is recorded beside the binary inside the package itself, so
    # this runs the same way in the build job and in the publish job.
    for candidate in "$res"/bin/ffmpeg-*; do
        [ -f "$candidate" ] || continue
        case "$candidate" in
            *.version | *.selfreport | *.sha256 | *.sha256.source) continue ;;
        esac
        ffmpeg_bins=$((ffmpeg_bins + 1))
        expected="$(cat "$candidate.version" 2>/dev/null || true)"
        [ -n "$expected" ] \
            || die "$label: $(basename "$candidate") has no .version marker beside it"
        if out="$("$candidate" -hide_banner -version 2>/dev/null)"; then
            first="${out%%$'\n'*}"
            # Prefer what the fetcher read off the binary itself: an upstream
            # release tag can be rebuilt with another version inside it, which
            # is exactly what eugeneware/ffmpeg-static did to its b6.1.1 Linux
            # assets (they report 7.0.2-static).
            selfreport="$(cat "$candidate.selfreport" 2>/dev/null || true)"
            want="${selfreport:-${expected#b}}"
            marker="$(basename "$candidate").$([ -n "$selfreport" ] && printf selfreport || printf version)"
            case "$first" in
                "ffmpeg version $want"*) ;;
                *)
                    die "$label: $(basename "$candidate") reports '$first' but $marker says '$want'"
                    ;;
            esac
            ok "$label: $(basename "$candidate") reports version $want, matching its $marker"
        else
            skip "$label: $(basename "$candidate") cannot run on this host; its version is not re-checked here"
        fi
    done
    [ "$ffmpeg_bins" -gt 0 ] \
        || die "$label: no ffmpeg binary in bin/ (the package would have nothing to mux with)"
}

# Unpack one archive and run the content checks above on it. A host without
# the extractor (or a binary for another architecture) skips instead of
# failing: the publish job repeats the check for tar.gz and zip on Linux.
check_package_archive() {
    local label="$1" path="$2"
    local work root entries

    case "$path" in
        *.tar.gz)
            command -v tar >/dev/null 2>&1 || {
                skip "$label: tar is not on PATH; contents are not checked here"
                return 0
            }
            work="$(mktemp -d "${TMPDIR:-/tmp}/mll-check.XXXXXX")"
            tar -xzf "$path" -C "$work" || die "$label: cannot be extracted"
            ;;
        *.zip)
            command -v unzip >/dev/null 2>&1 || {
                skip "$label: unzip is not on PATH; contents are not checked here"
                return 0
            }
            work="$(mktemp -d "${TMPDIR:-/tmp}/mll-check.XXXXXX")"
            unzip -qq "$path" -d "$work" || die "$label: cannot be extracted"
            ;;
        *)
            return 0
            ;;
    esac

    shopt -s nullglob
    entries=("$work"/*)
    shopt -u nullglob
    [ "${#entries[@]}" -eq 1 ] || die "$label: expected exactly one top-level entry, found ${#entries[@]}"
    root="${entries[0]}"
    check_package_tree "$label" "$root"
    rm -rf "$work"
}

checked=0
for pair in "macOS arm64:$mac_arm_tar" "macOS x86_64:$mac_x86_tar" "Windows:$windows_zip" "Linux:$linux_tar"; do
    label="${pair%%:*}"
    file="${pair#*:}"
    [ -n "$file" ] || continue
    check_package_archive "$label ($file)" "$DIR/$file"
    checked=$((checked + 1))
done

if [ -n "$staged" ]; then
    check_package_tree "$staged_name" "$staged"
fi
[ "$checked" -gt 0 ] || die "no archive in $DIR could be inspected (a package has to carry its source)"

if [ "$BUNDLES_ONLY" = 1 ]; then
    ok "bundles-only: the package contents pass; latest.json is checked by the publish job"
    printf '%s: all inspected %s %s assets pass\n' "$PROG" "$NAME" "$version"
    exit 0
fi

# ---------------------------------------------------------------------------
# The update manifest.

MANIFEST="$DIR/latest.json"
SIGNATURE="$DIR/latest.json.sig"
[ -f "$MANIFEST" ] || die "missing latest.json"
[ -s "$SIGNATURE" ] || die "missing or empty latest.json.sig"

[ "$(jq -r '.id // empty' "$MANIFEST")" = "$APP_ID" ] \
    || die "latest.json id is not $APP_ID"
[ "$(jq -r '.version // empty' "$MANIFEST")" = "$version" ] \
    || die "latest.json version is not $version"
ok "latest.json is for $APP_ID $version, with a signature"

for key in macos-aarch64 macos-x86_64 windows-x86_64 linux-x86_64; do
    jq -e --arg key "$key" '.platforms | type == "object" and has($key)' "$MANIFEST" >/dev/null 2>&1 \
        || die "latest.json has no platform $key"
done
ok "latest.json has macos-aarch64, macos-x86_64, windows-x86_64 and linux-x86_64"

check_asset() {
    local key="$1" file="$2"
    local path="$DIR/$file"
    local url sha size actual_sha actual_size url_file

    [ -f "$path" ] || die "$file is missing"
    url="$(jq -r --arg key "$key" '.platforms[$key].url // empty' "$MANIFEST")"
    sha="$(jq -r --arg key "$key" '.platforms[$key].sha256 // empty' "$MANIFEST")"
    size="$(jq -r --arg key "$key" '.platforms[$key].size // empty' "$MANIFEST")"

    [ -n "$url" ] || die "latest.json $key has no url"
    [ -n "$sha" ] || die "latest.json $key has no sha256"
    [ -n "$size" ] || die "latest.json $key has no size"

    url_file="${url##*/}"
    [ "$url_file" = "$file" ] \
        || die "latest.json $key points at $url_file, not $file (wrong architecture in the manifest)"

    actual_sha="$(hash_file "$path")"
    [ "$sha" = "$actual_sha" ] || die "$file: manifest sha256 does not match the file"

    actual_size="$(wc -c <"$path" | tr -d '[:space:]')"
    [ "$size" = "$actual_size" ] || die "$file: manifest size $size does not match $actual_size"

    ok "$key -> $file (url, sha256 and size match)"
}

check_asset macos-aarch64 "$mac_arm_tar"
check_asset macos-x86_64 "$mac_x86_tar"
check_asset windows-x86_64 "$windows_zip"
check_asset linux-x86_64 "$linux_tar"

printf '%s: all %s %s assets pass\n' "$PROG" "$NAME" "$version"
