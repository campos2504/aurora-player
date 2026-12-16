#!/usr/bin/env bash
# Compila e testa o Aurora num Ubuntu 24.04 (mesmas dependências do CI).
# Uso (na raiz do repositório):
#   docker run --rm -v "$PWD":/src:ro -v aurora-linux-target:/target -v aurora-linux-cargo:/root/.cargo/registry \
#     ubuntu:24.04 bash /src/scripts/linux-docker-build.sh
set -e
export DEBIAN_FRONTEND=noninteractive
apt-get update -qq
apt-get install -y -qq libasound2-dev libxkbcommon-dev libxkbcommon-x11-dev libwayland-dev \
  libvulkan-dev libfontconfig-dev libfreetype-dev libx11-xcb-dev libxcb1-dev libdbus-1-dev pkg-config \
  curl build-essential file >/dev/null
[ -x "$HOME/.cargo/bin/cargo" ] || curl -sSf https://sh.rustup.rs | sh -s -- -y --profile minimal >/dev/null
. "$HOME/.cargo/env"
rustc --version
cd /src
export CARGO_TARGET_DIR=/target
echo "== BUILD RELEASE"
cargo build --release 2>&1 | grep -vE "^\s+Compiling" 
echo "== TESTS (lib)"
cargo test --lib 2>&1 | grep -vE "^\s+Compiling|^test .* ok$"
echo "== BINARY"
file /target/release/aurora-player
ls -lh /target/release/aurora-player
