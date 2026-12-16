#!/usr/bin/env bash
# Gera o cask e a fórmula do Homebrew a partir dos modelos desta pasta.
# Uso: packaging/homebrew/render.sh <versão> <dmg> <tar.gz x86_64> <tar.gz aarch64> <pasta do tap>
# Escreve <pasta do tap>/Casks/aurora-player.rb e <pasta do tap>/Formula/aurora-player.rb.
set -euo pipefail

if [ $# -ne 5 ]; then
  echo "uso: $0 <versão> <dmg> <tar.gz x86_64> <tar.gz aarch64> <pasta do tap>" >&2
  exit 2
fi
version=$1 dmg=$2 linux_x86_64=$3 linux_aarch64=$4 tap=$5
here="$(cd "$(dirname "$0")" && pwd)"

sha() { shasum -a 256 "$1" | cut -d' ' -f1; }
sha_macos=$(sha "$dmg")
sha_x86_64=$(sha "$linux_x86_64")
sha_aarch64=$(sha "$linux_aarch64")

mkdir -p "$tap/Casks" "$tap/Formula"
render() {
  sed -e "s/@VERSION@/$version/g" \
    -e "s/@SHA256_MACOS@/$sha_macos/g" \
    -e "s/@SHA256_LINUX_X86_64@/$sha_x86_64/g" \
    -e "s/@SHA256_LINUX_AARCH64@/$sha_aarch64/g" \
    "$1" > "$2"
  if grep -q '@[A-Z0-9_]*@' "$2"; then
    echo "marcador não substituído em $2" >&2
    exit 1
  fi
}
render "$here/aurora-player.rb.cask.tmpl" "$tap/Casks/aurora-player.rb"
render "$here/aurora-player.rb.formula.tmpl" "$tap/Formula/aurora-player.rb"
echo "cask e fórmula $version gerados em $tap"
