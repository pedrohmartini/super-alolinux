#!/usr/bin/env bash
# Gera o pacote .deb (amd64) em dist/. Compila em um container ubuntu:24.04, a plataforma-alvo
# mais antiga: um binário feito numa glibc mais nova não roda numa mais velha, e o contrário
# funciona (Ubuntu 24.04 e 26.04 e Debian testing).
# Uso: scripts/build-deb.sh [imagem-base]      (padrão: ubuntu:24.04)
# Se archive.ubuntu.com não responder, use um espelho:
#   UBUNTU_MIRROR=http://br.archive.ubuntu.com/ubuntu/ scripts/build-deb.sh
# O primeiro build compila o pjproject (alguns minutos).
set -euo pipefail
cd "$(dirname "$0")/.."
IMAGE=${1:-ubuntu:24.04}
VERSION=$(sed -n 's/^version = "\(.*\)"/\1/p' Cargo.toml | head -1)
mkdir -p dist
echo "== gerando super-alolinux_${VERSION}_amd64.deb em $IMAGE"

tar --exclude=./target --exclude=./.git --exclude=./dist --exclude=./docker/certs -cf - . |
  docker run --rm -i -v "$PWD/dist:/out" -e VERSION="$VERSION" \
    -e UBUNTU_MIRROR="${UBUNTU_MIRROR:-}" "$IMAGE" bash -euc '
    export DEBIAN_FRONTEND=noninteractive
    if [ -n "$UBUNTU_MIRROR" ]; then
      for f in /etc/apt/sources.list /etc/apt/sources.list.d/ubuntu.sources; do
        [ ! -f "$f" ] || sed -Ei "s#http://(archive|security)\.ubuntu\.com/ubuntu/?#$UBUNTU_MIRROR#g" "$f"
      done
    fi
    apt-get update -qq -o APT::Update::Error-Mode=any
    apt-get install -y -qq --no-install-recommends build-essential pkg-config libclang-dev \
      libopus-dev libssl-dev libasound2-dev uuid-dev libgtk-4-dev libadwaita-1-dev \
      curl ca-certificates dpkg-dev binutils gzip >/dev/null
    curl -sSf https://sh.rustup.rs | sh -s -- -y --profile minimal >/dev/null 2>&1
    . "$HOME/.cargo/env"
    mkdir /work && tar -xf - -C /work && cd /work
    cargo build --release -p alolinux-ui -p alolinux-cli 2>&1 | tail -3

    scripts/pack-deb.sh target/release /out
    chown -R "$(stat -c %u:%g /out)" /out
  '
ls -l "dist/super-alolinux_${VERSION}_amd64.deb"
