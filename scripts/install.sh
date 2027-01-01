#!/bin/sh
# Install the release CLI only; no root access or shell profile changes.
set -eu

fail() { printf 'ltaskmgr: %s\n' "$*" >&2; exit 1; }
usage() {
    printf '%s\n' 'Usage: sh install.sh [--version VERSION] [--install-dir DIR]' \
        'Default: latest stable release, installed into $HOME/.local/bin.' \
        'Supports Linux x86_64/ARM64 and macOS Apple Silicon.'
}
version=latest
install_dir=${HOME:?HOME is not set}/.local/bin
while [ "$#" -gt 0 ]; do
    case "$1" in
        --version|--install-dir)
            [ "$#" -ge 2 ] || fail "Missing value for $1"
            case "$1" in --version) version=$2;; --install-dir) install_dir=$2;; esac
            shift 2 ;;
        -h|--help) usage; exit 0 ;;
        *) fail "Unknown argument: $1" ;;
    esac
done
[ -n "$install_dir" ] || fail 'Install directory is empty'
case "$install_dir" in /*) ;; *) install_dir=$PWD/$install_dir;; esac
os=$(uname -s)
arch=$(uname -m)
# A shell running under Rosetta can report x86_64 on an Apple Silicon Mac.
if [ "$os" = Darwin ] && [ "$(sysctl -n hw.optional.arm64 2>/dev/null || true)" = 1 ]; then
    arch=arm64
fi
case "$os/$arch" in
    Linux/x86_64|Linux/amd64) target=x86_64-unknown-linux-musl ;;
    Linux/aarch64|Linux/arm64) target=aarch64-unknown-linux-musl ;;
    Darwin/aarch64|Darwin/arm64) target=aarch64-apple-darwin ;;
    *) fail "Unsupported platform: $os/$arch" ;;
esac
for tool in curl tar awk mktemp; do
    command -v "$tool" >/dev/null 2>&1 || fail "Required command not found: $tool"
done
if command -v sha256sum >/dev/null 2>&1; then
    hash_tool=sha256sum
elif command -v shasum >/dev/null 2>&1; then
    hash_tool=shasum
else
    fail 'Required command not found: sha256sum or shasum'
fi
repo=https://github.com/moyilong/ltaskmgr
if [ "$version" = latest ]; then
    release_url=$(curl --fail --location --silent --show-error --retry 3 \
        --proto '=https' --proto-redir '=https' --output /dev/null \
        --write-out '%{url_effective}' "$repo/releases/latest")
    case "$release_url" in
        "$repo"/releases/tag/*) version=${release_url##*/} ;;
        *) fail 'Could not resolve the latest release tag' ;;
    esac
fi
version=${version#v}
case "$version" in *[!0-9A-Za-z.-]*) fail "Invalid version: $version";; esac
printf '%s\n' "$version" | LC_ALL=C grep -Eq '^[0-9]+\.[0-9]+\.[0-9]+(-[0-9A-Za-z]+([.-][0-9A-Za-z]+)*)?$' \
    || fail "Invalid version: $version"
tag=v$version
name=ltaskmgr-$tag-$target
archive=$name.tar.gz
base=$repo/releases/download/$tag
work=$(mktemp -d "${TMPDIR:-/tmp}/ltaskmgr.XXXXXXXX")
staged=
cleanup() {
    [ -z "$staged" ] || rm -f -- "$staged"
    rm -rf -- "$work"
}
trap cleanup EXIT
trap 'exit 130' INT
trap 'exit 143' TERM
download() {
    curl --fail --location --progress-bar --show-error --retry 3 \
        --proto '=https' --proto-redir '=https' --output "$2" "$1"
}
printf 'Downloading %s\n' "$archive"
download "$base/SHA256SUMS.txt" "$work/SHA256SUMS.txt"
download "$base/$archive" "$work/$archive"
expected=$(awk -v name="$archive" '$2 == name || $2 == "*" name { print $1 }' "$work/SHA256SUMS.txt")
printf '%s\n' "$expected" | LC_ALL=C grep -Eq '^[0-9a-fA-F]{64}$' || fail 'Missing or ambiguous SHA256 checksum'
if [ "$hash_tool" = sha256sum ]; then
    actual=$(sha256sum "$work/$archive" | awk '{print $1}')
else
    actual=$(shasum -a 256 "$work/$archive" | awk '{print $1}')
fi
expected=$(printf '%s' "$expected" | tr 'A-F' 'a-f')
[ "$actual" = "$expected" ] || fail 'SHA256 mismatch; installation cancelled'
# Stream just the CLI entry: do not extract archive paths or links onto disk.
tar -xOzf "$work/$archive" "$name/ltaskmgr" > "$work/ltaskmgr"
[ -s "$work/ltaskmgr" ] || fail 'Archive contains no nonempty CLI'
mkdir -p -- "$install_dir"
destination=$install_dir/ltaskmgr
[ ! -L "$destination" ] && [ ! -d "$destination" ] || fail 'Destination is a symlink or directory'
staged=$(mktemp "$install_dir/.ltaskmgr.XXXXXXXX")
cat "$work/ltaskmgr" > "$staged"
chmod 755 "$staged"
mv -f -- "$staged" "$destination"
staged=
printf 'Installed %s to %s\n' "$tag" "$destination"
case :${PATH:-}: in
    *:"$install_dir":*) ;;
    *) printf 'Add this directory to PATH: %s\n' "$install_dir" ;;
esac
