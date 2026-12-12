#!/bin/sh
# Install the ucache release binary for this host (Linux/macOS).
#
# Usage:
#   curl -fsSL https://raw.githubusercontent.com/ailuracollective/ucache/v0.1.0/scripts/install.sh | sh
#   sh install.sh [version]        # default: latest (or $UCACHE_VERSION)
#
# Environment:
#   UCACHE_INSTALL_DIR  destination directory (default: ~/.local/bin)
#   UCACHE_VERSION      release tag to install (default: latest)
#
# The asset name mirrors support::release in the Rust binary (the
# single tested definition); this copy exists because the installer
# must name the asset before any binary exists to ask. Windows users:
# use the GitHub Action or build from source (cargo install).
set -eu

VERSION="${1:-${UCACHE_VERSION:-latest}}"
INSTALL_DIR="${UCACHE_INSTALL_DIR:-$HOME/.local/bin}"

os_raw=$(uname -s)
arch_raw=$(uname -m)
case "$os_raw" in
  Linux) os="linux" ;;
  Darwin) os="darwin" ;;
  *) echo "ucache install: unsupported operating system '$os_raw' (use the GitHub Action or cargo install on Windows)" >&2; exit 1 ;;
esac
case "$arch_raw" in
  x86_64) arch="amd64" ;;
  arm64|aarch64) arch="arm64" ;;
  *) echo "ucache install: unsupported architecture '$arch_raw'" >&2; exit 1 ;;
esac

asset="ucache-${os}-${arch}"
if [ "$VERSION" = "latest" ]; then
  base="https://github.com/ailuracollective/ucache/releases/latest/download"
else
  base="https://github.com/ailuracollective/ucache/releases/download/${VERSION}"
fi

tmp=$(mktemp -d)
trap 'rm -rf "$tmp"' EXIT

echo "Downloading $asset from $base"
curl -fsSL -o "$tmp/$asset" "$base/$asset"
curl -fsSL -o "$tmp/checksums.txt" "$base/checksums.txt"

expected=$(awk -v a="$asset" '$2 == a || $2 == "*" a {print $1}' "$tmp/checksums.txt")
if [ -z "$expected" ]; then
  echo "ucache install: no checksum entry for $asset" >&2
  exit 1
fi
if command -v sha256sum >/dev/null 2>&1; then
  actual=$(sha256sum "$tmp/$asset" | awk '{print $1}')
elif command -v shasum >/dev/null 2>&1; then
  actual=$(shasum -a 256 "$tmp/$asset" | awk '{print $1}')
else
  echo "ucache install: need sha256sum or shasum to verify the download" >&2
  exit 1
fi
if [ "$actual" != "$expected" ]; then
  echo "ucache install: checksum mismatch for $asset" >&2
  exit 1
fi

mkdir -p "$INSTALL_DIR"
cp "$tmp/$asset" "$INSTALL_DIR/ucache"
chmod +x "$INSTALL_DIR/ucache"

echo "Installed $INSTALL_DIR/ucache"
"$INSTALL_DIR/ucache" --version
case ":$PATH:" in
  *":$INSTALL_DIR:"*) ;;
  *) echo "note: $INSTALL_DIR is not on your PATH; add it to run 'ucache' directly" ;;
esac
