#!/usr/bin/env bash
# Gera e confere os pacotes Linux (.deb, .rpm e .tar.gz) num Ubuntu, como o CI.
# Rode antes o scripts/linux-docker-build.sh (mesmos volumes). Uso (na raiz do repositório):
#   docker run --rm -v "$PWD":/src:ro -v aurora-linux-target:/target -v aurora-linux-cargo:/root/.cargo/registry \
#     -v "$PWD/dist":/dist ubuntu:24.04 bash /src/scripts/linux-docker-package.sh
set -e
export DEBIAN_FRONTEND=noninteractive
apt-get update -qq
apt-get install -y -qq curl build-essential pkg-config dpkg-dev rpm file libasound2-dev libxkbcommon-dev \
  libxkbcommon-x11-dev libxcb1-dev >/dev/null
[ -x "$HOME/.cargo/bin/cargo" ] || curl -sSf https://sh.rustup.rs | sh -s -- -y --profile minimal >/dev/null
. "$HOME/.cargo/env"
command -v cargo-deb >/dev/null || cargo install --locked --root /target/tools cargo-deb cargo-generate-rpm 2>&1 | tail -1
export PATH="/target/tools/bin:$PATH" CARGO_TARGET_DIR=/target

# cargo-deb/generate-rpm leem `target/release/...` relativo ao projeto: copia para um diretório gravável.
rm -rf /work && mkdir /work && cp -r /src/Cargo.toml /src/Cargo.lock /src/LICENSE /src/README.md /src/build.rs /src/src /src/packaging /work/
mkdir -p /work/target/release && cp /target/release/aurora-player /work/target/release/
cd /work
bash packaging/linux/package.sh /dist
