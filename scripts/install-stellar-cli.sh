#!/usr/bin/env bash
# Pinned official binaries, verified before installation. Used by CI and Docker.
set -euo pipefail
version=30.0.1
case "$(uname -s)-$(uname -m)" in
  Linux-aarch64|Linux-arm64)
    triple=aarch64-unknown-linux-gnu
    checksum=145785bb4bfd9711a7af1b4cf13a38ae31034421401a5fed061be35baf01373a ;;
  Linux-x86_64)
    triple=x86_64-unknown-linux-gnu
    checksum=48c70074020e09af0a3ebbd2bf62d53c9aec47935e49a112d3cd90fb4e37658f ;;
  Darwin-arm64)
    triple=aarch64-apple-darwin
    checksum=53e126c7be4ec096809a44cececdc7dee5131f261f3c8b85bdafb98053556d55 ;;
  Darwin-x86_64)
    triple=x86_64-apple-darwin
    checksum=46a11bfaa1dce67f75f024594aaea04ee69c50407ea5663891e52fa107568acf ;;
  *) echo 'Unsupported platform for the pinned Stellar CLI installer' >&2; exit 1 ;;
esac
destination=${1:-"$HOME/.local/bin"}
staging=$(mktemp -d)
trap 'rm -rf -- "$staging"' EXIT
asset="stellar-cli-$version-$triple.tar.gz"
curl --proto '=https' --fail --silent --show-error --location --retry 2 \
  "https://github.com/stellar/stellar-cli/releases/download/v$version/$asset" -o "$staging/$asset"
(
  cd "$staging"
  if command -v sha256sum >/dev/null; then
    printf '%s  %s\n' "$checksum" "$asset" | sha256sum --check
  else
    printf '%s  %s\n' "$checksum" "$asset" | shasum -a 256 --check
  fi
  tar -xzf "$asset"
)
mkdir -p "$destination"
install -m 0755 "$staging/stellar" "$destination/stellar"
"$destination/stellar" --version
