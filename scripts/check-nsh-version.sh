#!/usr/bin/env bash
# SPDX-License-Identifier: GPL-3.0-only
#
# Fails unless the nsh that will build a release is the one this repository
# allows:
#
#   scripts/check-nsh-version.sh [path-to-nsh]
#
# Two questions, both answered before anything is fetched or compiled:
#
#   * does `nsh --version` satisfy the range in nsh.json (`">=0.9, <0.10"`)?
#   * when the release workflow pins NSH_VERSION, is that the version that was
#     actually installed? The nsh.dev installers honour NSH_VERSION, but a
#     prepended PATH entry or an installer change would silently win; this
#     catches both instead of failing much later inside `nsh package`.
#
# Operators understood in the `nsh` range: >=, <=, >, < and =. Anything else
# fails closed, so a range this script cannot read is a release blocker rather
# than an assertion that quietly passes.

set -euo pipefail

ROOT="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
PROG="$(basename "$0")"

die() {
    printf '%s: error: %s\n' "$PROG" "$*" >&2
    exit 1
}

command -v jq >/dev/null 2>&1 || die "jq is required but not on PATH"
[ -f "$ROOT/nsh.json" ] || die "no nsh.json in $ROOT"

nsh_bin="${1:-nsh}"
command -v "$nsh_bin" >/dev/null 2>&1 || die "$nsh_bin is not on PATH"

range="$(jq -r '.nsh // empty' "$ROOT/nsh.json")"
[ -n "$range" ] || die "nsh.json declares no \"nsh\" range"

version="$("$nsh_bin" --version 2>/dev/null | awk 'NR == 1 { print $2 }')"
[ -n "$version" ] || die "cannot read $nsh_bin --version"
version="${version#v}"

# Numeric compare of dotted versions, missing components read as zero:
# prints -1, 0 or 1.
version_cmp() {
    awk -v a="$1" -v b="$2" 'BEGIN {
        n = split(a, av, "."); m = split(b, bv, ".")
        for (i = 1; i <= 3; i++) {
            x = (i <= n) ? av[i] + 0 : 0
            y = (i <= m) ? bv[i] + 0 : 0
            if (x < y) { print -1; exit }
            if (x > y) { print 1; exit }
        }
        print 0
    }'
}

printf '%s: nsh %s, nsh.json says "%s"\n' "$PROG" "$version" "$range"

saved_ifs="$IFS"
IFS=','
for clause in $range; do
    clause="${clause//[[:space:]]/}"
    [ -n "$clause" ] || continue
    case "$clause" in
        ">="*) op=">="; bound="${clause#>=}" ;;
        "<="*) op="<="; bound="${clause#<=}" ;;
        ">"*) op=">"; bound="${clause#>}" ;;
        "<"*) op="<"; bound="${clause#<}" ;;
        "="*) op="="; bound="${clause#=}" ;;
        *) die "unsupported clause in nsh.json range: $clause" ;;
    esac
    case "$bound" in
        "" | *[!0-9.]* | *..*) die "cannot read the version in clause $clause" ;;
    esac
    cmp="$(version_cmp "$version" "$bound")"
    case "$op" in
        ">=") [ "$cmp" -ge 0 ] || die "nsh $version is outside nsh.json's range \"$range\"" ;;
        "<=") [ "$cmp" -le 0 ] || die "nsh $version is outside nsh.json's range \"$range\"" ;;
        ">") [ "$cmp" -gt 0 ] || die "nsh $version is outside nsh.json's range \"$range\"" ;;
        "<") [ "$cmp" -lt 0 ] || die "nsh $version is outside nsh.json's range \"$range\"" ;;
        "=") [ "$cmp" -eq 0 ] || die "nsh $version is outside nsh.json's range \"$range\"" ;;
    esac
    printf '%s: ok: nsh %s satisfies %s %s\n' "$PROG" "$version" "$op" "$bound"
done
IFS="$saved_ifs"

if [ -n "${NSH_VERSION:-}" ] && [ "$NSH_VERSION" != "latest" ] && [ "$NSH_VERSION" != "nightly" ]; then
    pinned="${NSH_VERSION#v}"
    [ "$(version_cmp "$version" "$pinned")" -eq 0 ] \
        || die "NSH_VERSION=$NSH_VERSION is pinned but the installed nsh is $version (did the installer honour the pin?)"
    printf '%s: ok: the installed nsh is the pinned NSH_VERSION=%s\n' "$PROG" "$NSH_VERSION"
fi
