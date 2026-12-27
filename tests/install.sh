#!/usr/bin/env bash
# Offline installer tests. The fake downloader only accepts a versioned asset.
set -euo pipefail
cd "$(dirname "$0")/.."
work=$(mktemp -d)
work=$(cd "$work" && pwd -P)
trap 'rm -rf -- "$work"' EXIT
mkdir -p "$work/plugin/scripts" "$work/tools" "$work/pkg"
cp scripts/install.sh "$work/plugin/scripts/"
cp jump.tmux themes.txt "$work/plugin/"
cd "$work/plugin"
export PATH="$work/tools:$PATH" FIXTURES="$work"
cat > "$work/tools/uname" <<'SH'
#!/bin/sh
case "$1" in -s) echo "$OS";; -m) echo "$ARCH";; esac
SH
cat > "$work/tools/curl" <<'SH'
#!/bin/bash
set -eu
while [[ $1 != -o ]]; do shift; done
[[ $3 == "https://github.com/yayoi111/tmux-open-hints/releases/download/v$VERSION/$ASSET" ]]
echo "$3" >> "$FIXTURES/requests"
cp "$FIXTURES/$ASSET" "$2"
SH
cat > "$work/tools/make" <<'SH'
#!/bin/sh
touch "$FIXTURES/unexpected-build"
exit 1
SH
chmod +x "$work/tools/"*
cat > "$work/pkg/tmux-open-hints" <<'SH'
#!/bin/sh
echo "tmux-open-hints $VERSION"
SH
touch "$work/pkg/JumpOverlay"

fixture() {
    export OS=$1 ARCH=$2 VERSION=$3 ASSET="tmux-open-hints-v$3-$4.tar.gz"
    printf 'version = "%s"\n' "$VERSION" > Cargo.toml
    tar -czf "$work/$ASSET" -C "$work/pkg" tmux-open-hints JumpOverlay
    if command -v sha256sum >/dev/null; then
        (cd "$work" && sha256sum "$ASSET") > SHA256SUMS
    else
        (cd "$work" && shasum -a 256 "$ASSET") > SHA256SUMS
    fi
}
reject() {
    if ./scripts/install.sh >"$work/log" 2>&1; then
        echo "Unexpected install success" >&2
        exit 1
    fi
    cmp "$work/previous" prebuilt/tmux-open-hints
    cmp "$work/marker" prebuilt/.installed
}

fixture Linux x86_64 1.0.0 linux-x86_64
bin=$(./scripts/install.sh)
[[ -x $bin && ! -e prebuilt/JumpOverlay ]]
cp "$bin" "$work/previous"
cp prebuilt/.installed "$work/marker"
[[ $(./scripts/install.sh) == "$bin" && $(wc -l < "$work/requests") -eq 1 ]]

fixture Linux aarch64 1.1.0 linux-aarch64
echo corrupt > "$work/$ASSET"
reject
grep -q 'SHA-256 mismatch' "$work/log"
echo 'untrusted manifest' > SHA256SUMS
reject
printf '#!/bin/sh\necho "tmux-open-hints 0.0.1"\n' > "$work/pkg/tmux-open-hints"
fixture Linux arm64 1.1.0 linux-aarch64
reject
grep -q 'Unexpected binary version' "$work/log"
cp "$work/previous" "$work/pkg/tmux-open-hints"
fixture Linux aarch64 1.1.0 linux-aarch64
./scripts/install.sh >/dev/null
grep -q 'linux-aarch64' "$work/requests"
fixture Darwin arm64 1.2.0 macos-universal
./scripts/install.sh >/dev/null
[[ -x prebuilt/JumpOverlay ]]
ARCH=x86_64 ./scripts/install.sh >/dev/null
[[ $(wc -l < "$work/requests") -eq 5 && ! -e $work/unexpected-build ]]
echo 'Prebuilt installation, cache, upgrade and integrity checks passed.'

# Exercise the real TPM entry point with both installs already cached.
unset TMUX TMUX_PANE
export TERM=xterm-256color SHELL=/bin/sh
rm "$work/tools/make"
mkdir bin
cp prebuilt/tmux-open-hints bin/
echo 'all: bin/tmux-open-hints' > Makefile
server() { tmux -S "$work/server" -f /dev/null "$@"; }
server new-session -d -s reload 'sleep 60'
trap 'server kill-server 2>/dev/null || true; rm -rf -- "$work"' EXIT
reload() {
    server set-option -g @jump-build-from-source "$1"
    server set-option -g @jump-key "$2"
    server run-shell "$PWD/jump.tmux"
    server list-keys -T prefix "$2" | grep -Fq "$PWD/$3/tmux-open-hints"
}
reload on J bin
reload off K prebuilt
if server list-keys -T prefix J 2>/dev/null | grep -q jump-hint; then
    echo 'Old source binding survived the switch to prebuilt.' >&2
    exit 1
fi
reload on J bin
if server list-keys -T prefix K 2>/dev/null | grep -q jump-hint; then
    echo 'Old prebuilt binding survived the switch to source.' >&2
    exit 1
fi
server bind-key J display-message "$PWD/bin/tmux-open-hints"
reload off K prebuilt
server list-keys -T prefix J | grep -q display-message
echo 'Key changes across installation modes passed.'
