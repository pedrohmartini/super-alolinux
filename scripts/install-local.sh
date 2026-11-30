#!/usr/bin/env bash
# Compila no próprio computador (com cache do target/), monta o .deb e instala.
# Rápido para testar no notebook; o .deb gerado usa a glibc local, então para distribuir
# use scripts/build-deb.sh (compila no Ubuntu 24.04).
# Uso: scripts/install-local.sh [--sem-instalar]
set -euo pipefail
if [ "$(id -u)" -eq 0 ]; then
  echo "Não rode com sudo: o script usa o seu cargo e chama o sudo sozinho na instalação." >&2
  exit 1
fi
cd "$(dirname "$0")/.."
VERSION=$(sed -n 's/^version = "\(.*\)"/\1/p' Cargo.toml | head -1)
DEB="dist/super-alolinux_${VERSION}_amd64.deb"
mkdir -p dist
cargo build --release -p alolinux-ui -p alolinux-cli
scripts/pack-deb.sh target/release dist
ls -l "$DEB"
[ "${1:-}" = "--sem-instalar" ] && exit 0
sudo apt-get install -y --reinstall "./$DEB"
# O .desktop de desenvolvimento (scripts/dev-desktop.sh) tem o mesmo id, esconde o atalho do
# pacote (NoDisplay=true) e aponta para o binário de debug: remove para o menu usar o do .deb.
scripts/dev-desktop.sh remove
