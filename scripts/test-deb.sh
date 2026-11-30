#!/usr/bin/env bash
# Instala o .deb de dist/ em containers limpos das plataformas-alvo e confere que os
# programas abrem (bibliotecas resolvidas, interface sobe em X virtual).
# Uso: scripts/test-deb.sh [imagem...]   (padrão: ubuntu:24.04 ubuntu:26.04 debian:testing)
# UBUNTU_MIRROR=<url> troca o espelho do Ubuntu (ver build-deb.sh).
set -uo pipefail
cd "$(dirname "$0")/.."
DEB=$(ls -t dist/super-alolinux_*_amd64.deb | head -1)
images=("$@")
[ ${#images[@]} -eq 0 ] && images=(ubuntu:24.04 ubuntu:26.04 debian:testing)
fail=0
for img in "${images[@]}"; do
  echo "=== $img"
  if docker run --rm -v "$PWD/$DEB:/pkg.deb:ro" \
      -e UBUNTU_MIRROR="${UBUNTU_MIRROR:-}" "$img" bash -euc '
      export DEBIAN_FRONTEND=noninteractive
      if [ -n "$UBUNTU_MIRROR" ]; then
        for f in /etc/apt/sources.list /etc/apt/sources.list.d/ubuntu.sources; do
          [ ! -f "$f" ] || sed -Ei "s#http://(archive|security)\.ubuntu\.com/ubuntu/?#$UBUNTU_MIRROR#g" "$f"
        done
      fi
      apt-get update -qq -o APT::Update::Error-Mode=any
      apt-get install -y -qq --no-install-recommends /pkg.deb xvfb xauth dbus-x11 >/dev/null
      echo "instalado: $(dpkg-query -W -f="\${Version}" super-alolinux)"
      alolinux --version
      super-alolinux --version
      ! ldd /usr/bin/super-alolinux /usr/bin/alolinux | grep "not found"
      test -f /usr/share/applications/io.github.pedrohmartini.SuperAloLinux.desktop
      test -f /usr/share/icons/hicolor/scalable/apps/io.github.pedrohmartini.SuperAloLinux.svg
      # a janela sobe em um X virtual e continua viva por alguns segundos
      export HOME=$(mktemp -d) GDK_BACKEND=x11 GSK_RENDERER=cairo LIBGL_ALWAYS_SOFTWARE=1 ALOLINUX_KEYRING=off
      xvfb-run -a dbus-run-session -- bash -c "super-alolinux --null-audio >/tmp/gui.log 2>&1 & p=\$!; sleep 6; kill -0 \$p && echo \"interface viva\"; kill \$p"
      # a primeira execução abre a configuração, não deve haver arquivo ainda
      apt-get remove -y -qq super-alolinux >/dev/null
      ! test -e /usr/bin/super-alolinux && echo "removido sem sobras"
    '; then echo "--- $img: ok"; else echo "--- $img: FALHOU"; fail=1; fi
done
exit $fail
