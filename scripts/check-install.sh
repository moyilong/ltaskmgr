#!/bin/sh
# Offline end-to-end test: real tar/hash/install operations, mocked HTTPS and OS.
set -eu
root=$(CDPATH= cd -- "$(dirname -- "$0")/.." && pwd)
work=$(mktemp -d "${TMPDIR:-/tmp}/ltaskmgr-install-test.XXXXXXXX")
trap 'rm -rf -- "$work"' EXIT
mkdir -p "$work/mock" "$work/assets" "$work/payload" "$work/home"
export FIXTURES="$work/assets" HOME="$work/home"
export PATH="$work/mock:$PATH"
cat > "$work/mock/uname" <<'EOF'
#!/bin/sh
case "$1" in -s) echo "${TEST_OS:-Linux}";; -m) echo "${TEST_ARCH:-x86_64}";; esac
EOF
cat > "$work/mock/sysctl" <<'EOF'
#!/bin/sh
echo 0
EOF
cat > "$work/mock/curl" <<'EOF'
#!/bin/sh
set -eu
output=
url=
while [ "$#" -gt 0 ]; do
    case "$1" in
        --output) output=$2; shift 2;;
        https://*) url=$1; shift;;
        *) shift;;
    esac
done
case "$url" in
    */releases/latest) printf 'https://github.com/moyilong/ltaskmgr/releases/tag/v1.2.3';;
    */releases/download/v1.2.3/*) cp "$FIXTURES/${url##*/}" "$output";;
    *) exit 22;;
esac
EOF
chmod +x "$work/mock/"*
for target in x86_64-unknown-linux-musl aarch64-unknown-linux-musl aarch64-apple-darwin; do
    name=ltaskmgr-v1.2.3-$target
    mkdir -p "$work/payload/$name"
    printf '#!/bin/sh\nprintf "fixture CLI\\n"\n' > "$work/payload/$name/ltaskmgr"
    tar -czf "$work/assets/$name.tar.gz" -C "$work/payload" "$name"
done
checksum() {
    (cd "$work/assets" && if command -v sha256sum >/dev/null 2>&1; then
        sha256sum *.tar.gz
    else
        shasum -a 256 *.tar.gz
    fi) > "$work/assets/SHA256SUMS.txt"
}
checksum
sh "$root/scripts/install.sh" --install-dir "$work/bin with spaces"
[ "$("$work/bin with spaces/ltaskmgr")" = 'fixture CLI' ]
sh "$root/scripts/install.sh" --version v1.2.3 --install-dir "$work/bin with spaces"
TEST_ARCH=aarch64 sh "$root/scripts/install.sh" --version 1.2.3
TEST_OS=Darwin TEST_ARCH=arm64 sh "$root/scripts/install.sh" --version 1.2.3
if TEST_OS=Darwin TEST_ARCH=x86_64 sh "$root/scripts/install.sh" --version 1.2.3; then
    echo 'Intel macOS should be rejected' >&2; exit 1
fi
if sh "$root/scripts/install.sh" --version '../bad'; then
    echo 'Invalid version should be rejected' >&2; exit 1
fi
printf 'damaged archive' >> "$work/assets/ltaskmgr-v1.2.3-x86_64-unknown-linux-musl.tar.gz"
if sh "$root/scripts/install.sh" --version 1.2.3 --install-dir "$work/bin with spaces"; then
    echo 'Bad checksum should be rejected' >&2; exit 1
fi
[ "$("$work/bin with spaces/ltaskmgr")" = 'fixture CLI' ]
printf 'Installer checks passed\n'
