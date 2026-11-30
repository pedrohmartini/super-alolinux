#!/usr/bin/env bash
# Monta o .deb a partir de binários já compilados (usado por build-deb.sh e install-local.sh).
# Uso: scripts/pack-deb.sh <dir-dos-binários> <dir-de-saída>   (exige dpkg-dev)
set -euo pipefail
ROOT=$(cd "$(dirname "$0")/.." && pwd)
BIN=$(realpath "$1")
OUT=$(realpath "$2")
VERSION=$(sed -n 's/^version = "\(.*\)"/\1/p' "$ROOT/Cargo.toml" | head -1)
cd "$ROOT"
SHL=
ID=io.github.pedrohmartini.SuperAloLinux
PKG=$(mktemp -d)
trap 'rm -rf "$PKG" "$SHL"' EXIT
install -Dm755 "$BIN"/super-alolinux "$PKG/usr/bin/super-alolinux"
install -Dm755 "$BIN"/alolinux        "$PKG/usr/bin/alolinux"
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
SHL=$(mktemp -d)
mkdir -p "$SHL/debian" && cd "$SHL"
printf "Source: super-alolinux\n\nPackage: super-alolinux\nArchitecture: amd64\n" > debian/control
dpkg-shlibdeps -O -e"$PKG/usr/bin/super-alolinux" -e"$PKG/usr/bin/alolinux" 2>/dev/null \
  | sed "s/^shlibs:Depends=//" > "$SHL/deps"
cd "$ROOT"
echo "dependências automáticas: $(cat "$SHL/deps")"

SIZE=$(du -sk "$PKG/usr" | cut -f1)
mkdir -p "$PKG/DEBIAN"
cat > "$PKG/DEBIAN/control" <<CTL
Package: super-alolinux
Version: $VERSION
Architecture: amd64
Maintainer: Pedro Martini <pedro@invalid.example>
Installed-Size: $SIZE
Depends: $(cat "$SHL/deps")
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
dpkg-deb --root-owner-group --build "$PKG" "$OUT/super-alolinux_${VERSION}_amd64.deb" >/dev/null
