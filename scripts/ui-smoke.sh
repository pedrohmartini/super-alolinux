#!/usr/bin/env bash
# Teste de fumaça da interface GTK, em um X virtual isolado (Xvfb + D-Bus privado):
# nada aparece no seu desktop. Exige o Asterisk de teste no ar:
#   docker compose -f docker/docker-compose.yml up -d
# Uso: scripts/ui-smoke.sh [pasta-das-capturas]
# As coordenadas dos cliques dependem da janela 400x700 sem gerenciador de janelas.
set -uo pipefail
cd "$(dirname "$0")/.."
GUI=$PWD/target/debug/super-alolinux
CLI=$PWD/target/debug/alolinux
OUT=${1:-$(mktemp -d)}
TMP=$(mktemp -d)
DISP=:97
export DISPLAY=$DISP
fail=0

cargo build -q -p alolinux-ui -p alolinux-cli || exit 2
mkdir -p "$OUT"

for ext in 1001 1002; do
  printf 'codecs = ["PCMU"]\n[account]\nserver = "127.0.0.1"\nusername = "%s"\n' $ext > "$TMP/$ext.toml"
done

Xvfb $DISP -screen 0 800x900x24 >/dev/null 2>&1 &
XVFB=$!
cleanup() { pkill -x super-alolinux 2>/dev/null; pkill -x alolinux 2>/dev/null; kill $XVFB 2>/dev/null; rm -rf "$TMP"; }
trap cleanup EXIT
sleep 2

check() { # descrição, comando...
  local what=$1; shift
  if "$@"; then echo "  ok   $what"; else echo "  FALHOU  $what"; fail=1; fi
}
click() { xdotool mousemove "$1" "$2" click 1; sleep 0.4; }
shot() { import -window root "$OUT/$1.png"; }
has() { grep -q -- "$2" "$1"; }

cli() { # ramal senha log args...
  local ext=$1 pass=$2 log=$3; shift 3
  ALOLINUX_PASSWORD=$pass "$CLI" -c "$TMP/$ext.toml" run --null-audio "$@" > "$log" 2>&1 &
}
wait_file() { for _ in $(seq $(( $2 * 4 ))); do [ -s "$1" ] && return 0; sleep 0.25; done; return 1; }
wait_contact() { # ramal segundos
  for _ in $(seq $(( $2 * 2 ))); do
    docker exec alolinux-asterisk asterisk -rx 'pjsip show contacts' 2>/dev/null | grep -q "Contact:  $1/" && return 0
    sleep 0.5
  done; return 1
}
wait_for() { # arquivo texto segundos
  for _ in $(seq $(( $3 * 4 ))); do has "$1" "$2" && return 0; sleep 0.25; done; return 1
}

echo "== iniciando a interface (ramal 1001)"
GDK_BACKEND=x11 GSK_RENDERER=cairo LIBGL_ALWAYS_SOFTWARE=1 ALOLINUX_PASSWORD=teste1001 \
  dbus-run-session -- "$GUI" --config "$TMP/1001.toml" --null-audio > "$TMP/gui.log" 2>&1 &
sleep 5
shot 01-idle
echo "== A) ligar para 1002 digitando + Enter, DTMF pelo teclado da tela, desligar"
cli 1002 teste1002 "$TMP/callee.log" --auto-answer --exit-after-call
wait_for "$TMP/callee.log" "registrado" 15 || { echo "  1002 não registrou"; fail=1; }
click 200 206; xdotool type --delay 60 1002; xdotool key Return
check "1002 atendeu (CONFIRMED)" wait_for "$TMP/callee.log" "estado: CONFIRMED" 15
sleep 1; shot 02-in-call
click 118 458; click 118 458                      # mudo liga e desliga (não deve dar erro)
click 282 458; sleep 0.5; shot 03-keypad          # abre o teclado
click 199 460; click 126 534; click 274 608       # 5 7 #
sleep 1
digits=$(grep -o 'DTMF recebido: .' "$TMP/callee.log" | sed 's/DTMF recebido: //' | tr -d '\n')
check "1002 recebeu os tons 57# (recebeu: '$digits')" test "$digits" = "57#"
click 200 308                                     # desligar (layout com teclado aberto)
check "1002 viu o desligamento" wait_for "$TMP/callee.log" "DISCONNECTED" 10
sleep 1; shot 04-after-hangup

echo "== B) chamada recebida: atender pela tela"
cli 1002 teste1002 "$TMP/caller.log" --call 1001 --duration 4
sleep 3
shot 05-incoming
click 256 458                                     # atender
check "1002 viu a chamada atendida" wait_for "$TMP/caller.log" "estado: CONFIRMED" 10
wait_for "$TMP/caller.log" "DISCONNECTED" 15
sleep 1

echo "== C) chamada recebida: recusar pela tela"
cli 1002 teste1002 "$TMP/caller2.log" --call 1001 --duration 4
sleep 4
click 144 458                                     # recusar
check "1002 viu o fim da chamada sem atendimento" wait_for "$TMP/caller2.log" "DISCONNECTED" 10
sleep 1; shot 06-after-decline

echo "== D) fechar a janela durante uma chamada"
cli 1002 teste1002 "$TMP/caller3.log" --call 1001 --duration 30
sleep 4; click 256 458
check "chamada atendida" wait_for "$TMP/caller3.log" "estado: CONFIRMED" 10
click 372 28                                      # fecha a janela
check "1002 viu o desligamento limpo" wait_for "$TMP/caller3.log" "DISCONNECTED (200" 10
sleep 2
check "a interface encerrou" bash -c '! pgrep -x super-alolinux >/dev/null'

echo "== E) primeira execução: configurar pela tela, salvar e registrar (ramal 1002)"
NEW="$TMP/novo/config.toml"
GDK_BACKEND=x11 GSK_RENDERER=cairo LIBGL_ALWAYS_SOFTWARE=1 ALOLINUX_KEYRING=off \
  dbus-run-session -- "$GUI" --config "$NEW" --null-audio > "$TMP/gui2.log" 2>&1 &
sleep 6; shot 07-first-run
click 150 184; xdotool type --delay 50 "127.0.0.1"
click 150 239; xdotool type --delay 50 "1002"
click 150 294; xdotool type --delay 50 "teste1002"
click 150 349; xdotool type --delay 50 "Teste Dois"
shot 08-first-run-filled
click 347 57                                         # Salvar
check "config.toml criado" wait_file "$NEW" 15
check "permissão 600 (modo: $(stat -c %a "$NEW" 2>/dev/null))" test "$(stat -c %a "$NEW" 2>/dev/null)" = "600"
check "servidor e ramal gravados" bash -c "grep -q 'server = \"127.0.0.1\"' '$NEW' && grep -q 'username = \"1002\"' '$NEW'"
check "senha no arquivo (chaveiro desativado)" grep -q 'password = "teste1002"' "$NEW"
check "o ramal 1002 registrou no Asterisk" wait_contact 1002 20
shot 09-first-run-registered
click 372 28; sleep 2

echo
[ $fail -eq 0 ] && echo "TUDO OK (capturas em $OUT)" || echo "HOUVE FALHAS (capturas em $OUT, logs em $TMP)"
[ $fail -eq 0 ] || trap - EXIT
exit $fail
