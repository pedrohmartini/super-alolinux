#!/usr/bin/env bash
# Instala/remove um .desktop de DESENVOLVIMENTO em ~/.local/share/applications.
# O GNOME só mostra notificações (GNotification) de apps com um .desktop de mesmo id.
# A cópia usa o binário de debug do projeto e NoDisplay=true (não aparece no menu).
#   scripts/dev-desktop.sh install | remove
set -euo pipefail
ID=io.github.pedrohmartini.SuperAloLinux
DEST=${XDG_DATA_HOME:-$HOME/.local/share}/applications/$ID.desktop
ROOT=$(cd "$(dirname "$0")/.." && pwd)
case "${1:-}" in
  install)
    mkdir -p "$(dirname "$DEST")"
    sed -e "s|^Exec=.*|Exec=$ROOT/target/debug/super-alolinux %u|" "$ROOT/data/$ID.desktop" > "$DEST"
    echo "NoDisplay=true" >> "$DEST"
    command -v update-desktop-database >/dev/null && update-desktop-database "$(dirname "$DEST")" || true
    echo "instalado: $DEST" ;;
  remove)
    rm -f "$DEST"
    command -v update-desktop-database >/dev/null && update-desktop-database "$(dirname "$DEST")" || true
    echo "removido: $DEST" ;;
  *) echo "uso: $0 install|remove"; exit 2 ;;
esac
