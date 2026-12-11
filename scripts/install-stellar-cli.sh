#!/usr/bin/env bash
# Pinned official binaries, verified before installation. Used by CI and Docker.
set -euo pipefail

verify_checksum() {
  # macOS also ships a sha256sum, but it is not GNU sha256sum and does not
  # support the same check mode. Choose the verifier by platform, not presence.
  case "$(uname -s)" in
    Darwin) printf '%s  %s\n' "$2" "$1" | /usr/bin/shasum -a 256 --check ;;
    Linux) printf '%s  %s\n' "$2" "$1" | sha256sum --check ;;
    *) echo 'Unsupported platform for checksum verification' >&2; return 1 ;;
  esac
}

# The subshell keeps the EXIT cleanup trap scoped to this installation, even
# when the functions are sourced by the offline regression tests.
install_stellar_cli() (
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
    verify_checksum "$asset" "$checksum"
    tar -xzf "$asset"
  )
  mkdir -p "$destination"
  install -m 0755 "$staging/stellar" "$destination/stellar"
  "$destination/stellar" --version
)

if [[ "${BASH_SOURCE[0]}" == "$0" ]]; then
  install_stellar_cli "$@"
fi
