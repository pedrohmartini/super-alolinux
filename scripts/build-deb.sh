#!/usr/bin/env bash
# Gera o pacote .deb (amd64) em dist/. Compila em um container ubuntu:24.04, a plataforma-alvo
# mais antiga: um binário feito numa glibc mais nova não roda numa mais velha, e o contrário
# funciona (Ubuntu 24.04 e 26.04 e Debian testing).
# Uso: scripts/build-deb.sh [imagem-base]      (padrão: ubuntu:24.04)
# O primeiro build compila o pjproject (alguns minutos).
set -euo pipefail
cd "$(dirname "$0")/.."
IMAGE=${1:-ubuntu:24.04}
VERSION=$(sed -n 's/^version = "\(.*\)"/\1/p' Cargo.toml | head -1)
mkdir -p dist
echo "== gerando super-alolinux_${VERSION}_amd64.deb em $IMAGE"

tar --exclude=./target --exclude=./.git --exclude=./dist --exclude=./docker/certs -cf - . |
  docker run --rm -i -v "$PWD/dist:/out" -e VERSION="$VERSION" "$IMAGE" bash -euc '
    export DEBIAN_FRONTEND=noninteractive
    apt-get update -qq
    apt-get install -y -qq --no-install-recommends build-essential pkg-config libclang-dev \
      libopus-dev libssl-dev libasound2-dev uuid-dev libgtk-4-dev libadwaita-1-dev \
      curl ca-certificates dpkg-dev binutils gzip >/dev/null
    curl -sSf https://sh.rustup.rs | sh -s -- -y --profile minimal >/dev/null 2>&1
    . "$HOME/.cargo/env"
    mkdir /work && tar -xf - -C /work && cd /work
    cargo build --release -p alolinux-ui -p alolinux-cli 2>&1 | tail -3

    ID=io.github.pedrohmartini.SuperAloLinux
    PKG=/tmp/pkg
    install -Dm755 target/release/super-alolinux "$PKG/usr/bin/super-alolinux"
    install -Dm755 target/release/alolinux        "$PKG/usr/bin/alolinux"
    strip --strip-unneeded "$PKG/usr/bin/super-alolinux" "$PKG/usr/bin/alolinux"
    install -Dm644 "data/$ID.desktop" "$PKG/usr/share/applications/$ID.desktop"
    install -Dm644 "data/icons/$ID.svg" "$PKG/usr/share/icons/hicolor/scalable/apps/$ID.svg"
    install -Dm644 packaging/copyright "$PKG/usr/share/doc/super-alolinux/copyright"
    install -Dm644 packaging/LEIAME.md "$PKG/usr/share/doc/super-alolinux/LEIAME.md"
    install -Dm644 /dev/null "$PKG/usr/share/doc/super-alolinux/changelog"
    printf "super-alolinux (%s) stable; urgency=low\n\n  * Versão %s.\n\n -- Pedro Martini <pedro@invalid.example>  %s\n" \
      "$VERSION" "$VERSION" "$(date -R)" | gzip -9n > "$PKG/usr/share/doc/super-alolinux/changelog.gz"
    rm "$PKG/usr/share/doc/super-alolinux/changelog"

    # Dependências de biblioteca: calculadas a partir dos binários (dpkg-shlibdeps exige um
    # debian/control mínimo no diretório atual).
    mkdir -p /tmp/shl/debian && cd /tmp/shl
    printf "Source: super-alolinux\n\nPackage: super-alolinux\nArchitecture: amd64\n" > debian/control
    dpkg-shlibdeps -O -e"$PKG/usr/bin/super-alolinux" -e"$PKG/usr/bin/alolinux" 2>/dev/null \
      | sed "s/^shlibs:Depends=//" > /tmp/deps
    cd /work
    echo "dependências automáticas: $(cat /tmp/deps)"

    SIZE=$(du -sk "$PKG/usr" | cut -f1)
    mkdir -p "$PKG/DEBIAN"
    cat > "$PKG/DEBIAN/control" <<CTL
Package: super-alolinux
Version: $VERSION
Architecture: amd64
Maintainer: Pedro Martini <pedro@invalid.example>
Installed-Size: $SIZE
Depends: $(cat /tmp/deps)
Recommends: pipewire-alsa | pulseaudio, gnome-keyring | kwalletmanager
Suggests: iw, network-manager
Section: net
Priority: optional
Homepage: https://github.com/pedrohmartini/super-alolinux
Description: Softphone SIP para FreePBX
 Telefone SIP para uso interno, para ramais de um servidor FreePBX (Asterisk com
 chan_pjsip). Registra por UDP, TCP ou TLS, com SRTP, reconexão automática, lista
 de recentes e favoritos, estado dos ramais (BLF), caixa postal, transferência e
 monitoramento da qualidade da chamada. Usa o PJSIP embutido no programa.
CTL
    find "$PKG" -type d -exec chmod 755 {} +
    dpkg-deb --root-owner-group --build "$PKG" "/out/super-alolinux_${VERSION}_amd64.deb" >/dev/null
    chown -R "$(stat -c %u:%g /out)" /out
  '
ls -l "dist/super-alolinux_${VERSION}_amd64.deb"
