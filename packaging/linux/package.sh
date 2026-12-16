#!/usr/bin/env bash
# Empacota o binário já compilado (target/release/aurora-player) em .deb, .rpm e .tar.gz.
# Requer cargo-deb e cargo-generate-rpm. Uso (na raiz do repositório): packaging/linux/package.sh <saída>
set -euo pipefail

out=${1:?uso: $0 <pasta de saída>}
mkdir -p "$out"
version=$(grep -m1 '^version' Cargo.toml | cut -d'"' -f2)
arch=$(uname -m) # x86_64 | aarch64
bin=target/release/aurora-player
test -x "$bin"

cargo deb --no-build --no-strip --output "$out/"
cargo generate-rpm --output "$out/"

name=Aurora-$version-Linux-$arch
stage=$(mktemp -d)/aurora-player-$version-$arch
mkdir -p "$stage"
cp "$bin" packaging/linux/aurora-player.desktop packaging/linux/install.sh LICENSE "$stage/"
cp -r packaging/linux/icons "$stage/"
tar -C "$(dirname "$stage")" -czf "$out/$name.tar.gz" "$(basename "$stage")"

ls -l "$out"
