#!/usr/bin/env bash
# Teste do segundo plano, em X virtual com D-Bus privado (nada aparece no seu desktop e a sua
# instância aberta não é tocada). Exige o Asterisk de teste no ar:
#   docker compose -f docker/docker-compose.yml up -d
# Confere: fechar a janela esconde sem encerrar; o ramal segue registrado e uma chamada
# recebida traz a janela de volta; o ícone da bandeja (StatusNotifierItem) existe com o menu
# Abrir/Sair; "Sair" encerra de verdade; --background inicia escondido.
set -uo pipefail
cd "$(dirname "$0")/.."
if [ -z "${BG_SMOKE_INNER:-}" ]; then
  cargo build -q -p alolinux-ui -p alolinux-cli || exit 2
  DISP=:96
  Xvfb $DISP -screen 0 800x900x24 >/dev/null 2>&1 &
  XVFB=$!
  sleep 2
  DISPLAY=$DISP BG_SMOKE_INNER=1 dbus-run-session -- "$0" "$@"
  code=$?
  kill $XVFB 2>/dev/null
  exit $code
fi

GUI=$PWD/target/debug/super-alolinux
CLI=$PWD/target/debug/alolinux
TMP=$(mktemp -d)
export ALOLINUX_DATA_DIR=$TMP/data XDG_CONFIG_HOME=$TMP/xdg
export GDK_BACKEND=x11 GSK_RENDERER=cairo LIBGL_ALWAYS_SOFTWARE=1 ALOLINUX_PASSWORD=teste1001
APP=io.github.pedrohmartini.SuperAloLinux
fail=0
PIDS=()
cleanup() { for p in "${PIDS[@]}"; do kill "$p" 2>/dev/null; done; rm -rf "$TMP"; }
trap cleanup EXIT

check() { local what=$1; shift; if "$@"; then echo "  ok   $what"; else echo "  FALHOU  $what"; fail=1; fi; }
alive() { kill -0 "$1" 2>/dev/null; }
gone() { for _ in $(seq 40); do alive "$1" || return 0; sleep 0.25; done; return 1; }
visible() { [ -n "$(xdotool search --onlyvisible --pid "$1" 2>/dev/null)" ]; }
wait_visible() { for _ in $(seq 40); do visible "$1" && return 0; sleep 0.25; done; return 1; }
wait_hidden() { for _ in $(seq 40); do visible "$1" || return 0; sleep 0.25; done; return 1; }
contact() { docker exec alolinux-asterisk asterisk -rx 'pjsip show contacts' 2>/dev/null | grep -q "Contact:  1001/"; }
wait_contact() { for _ in $(seq 40); do contact && return 0; sleep 0.5; done; return 1; }
gaction() { gdbus call --session --dest $APP --object-path /io/github/pedrohmartini/SuperAloLinux \
  --method org.gtk.Actions.Activate "$1" '[]' '{}' >/dev/null 2>&1; }
tray_name() { busctl --user list 2>/dev/null | grep -o 'org.kde.StatusNotifierItem[^ ]*' | head -1; }
tray_menu() { busctl --user call "$(tray_name)" /MenuBar com.canonical.dbusmenu GetLayout iias 0 -- -1 0 2>&1; }

mkdir -p "$TMP/xdg/super-alolinux"
CFG=$TMP/xdg/super-alolinux/config.toml
printf 'codecs = ["PCMU"]\n[account]\nserver = "127.0.0.1"\nusername = "1001"\n[ui]\nbackground = true\nautostart = true\n' > "$CFG"

echo "== A) início normal: janela aparece"
"$GUI" --config "$CFG" --null-audio > "$TMP/gui.log" 2>&1 &
GP=$!; PIDS+=($GP)
check "janela visível" wait_visible $GP
check "registrou no Asterisk" wait_contact
check "ícone da bandeja registrado" bash -c "[ -n \"\$($(declare -f tray_name); tray_name)\" ]"
for item in Abrir Sair; do check "menu da bandeja tem \"$item\"" bash -c "$(declare -f tray_menu tray_name); tray_menu | grep -q '$item'"; done
check "autostart gravado com --background" grep -q -- '--background' "$TMP/xdg/autostart/$APP.desktop"

echo "== B) fechar a janela (X) esconde, não encerra"
WID=$(xdotool search --onlyvisible --pid $GP | head -1)
xdotool windowfocus "$WID" 2>/dev/null; xdotool mousemove 372 28 click 1   # botão de fechar do cabeçalho
check "janela escondida" wait_hidden $GP
check "processo continua vivo" alive $GP
sleep 2
check "segue registrado" contact

echo "== C) chamada recebida traz a janela de volta"
printf 'codecs = ["PCMU"]\n[account]\nserver = "127.0.0.1"\nusername = "1002"\n' > "$TMP/1002.toml"
ALOLINUX_PASSWORD=teste1002 "$CLI" -c "$TMP/1002.toml" \
  run --null-audio --call 1001 --duration 6 > "$TMP/caller.log" 2>&1 &
PIDS+=($!)
check "janela reaparece" wait_visible $GP
sleep 7

echo "== D) \"Abrir\" da bandeja e \"Sair\" encerram como esperado"
xdotool windowunmap "$WID" 2>/dev/null
gaction quit
check "Sair encerra o processo" gone $GP

echo "== E) --background inicia escondido (e abrir de novo mostra)"
"$GUI" --config "$CFG" --null-audio --background > "$TMP/gui2.log" 2>&1 &
GP=$!; PIDS+=($GP)
sleep 5
check "vivo e escondido" bash -c "kill -0 $GP"
check "sem janela visível" bash -c "$(declare -f visible); ! visible $GP"
check "ícone da bandeja presente" bash -c "[ -n \"\$($(declare -f tray_name); tray_name)\" ]"
"$GUI" --config "$CFG" --null-audio > "$TMP/gui3.log" 2>&1 &   # segunda execução ativa a primeira
check "segunda execução mostra a janela" wait_visible $GP
gaction quit
check "Sair encerra" gone $GP

echo "== F) ui.background = false: fechar a janela encerra"
printf 'codecs = ["PCMU"]\n[account]\nserver = "127.0.0.1"\nusername = "1001"\n[ui]\nbackground = false\n' > "$CFG"
"$GUI" --config "$CFG" --null-audio > "$TMP/gui4.log" 2>&1 &
GP=$!; PIDS+=($GP)
wait_visible $GP
WID=$(xdotool search --onlyvisible --pid $GP | head -1)
xdotool windowfocus "$WID" 2>/dev/null; xdotool mousemove 372 28 click 1
check "encerrou ao fechar" gone $GP

echo
[ $fail -eq 0 ] && echo "TUDO OK" || { echo "HOUVE FALHAS (logs em $TMP)"; trap - EXIT; }
exit $fail
