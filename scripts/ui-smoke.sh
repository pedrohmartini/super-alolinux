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
# Recados antigos mostrariam o botão "Caixa postal" e deslocariam o layout (cliques por
# coordenada). Remover os arquivos não zera a contagem em memória: reinicia o Asterisk.
docker exec alolinux-asterisk sh -c "rm -f /var/spool/asterisk/voicemail/default/1001/INBOX/*" >/dev/null 2>&1 || true
docker restart -t 2 alolinux-asterisk >/dev/null 2>&1 || true
until docker exec alolinux-asterisk asterisk -rx "core waitfullybooted" >/dev/null 2>&1; do sleep 1; done
sleep 2
DISP=:97
export ALOLINUX_DATA_DIR=$TMP/data   # o histórico de teste não toca no seu
export ALOLINUX_RECORDINGS_DIR=$TMP/recordings
export DISPLAY=$DISP
fail=0

cargo build -q -p alolinux-ui -p alolinux-cli || exit 2
mkdir -p "$OUT"

for ext in 1001 1002 1003; do
  printf 'codecs = ["PCMU"]\n[account]\nserver = "127.0.0.1"\nusername = "%s"\n[ui]\nbackground = false\n' $ext > "$TMP/$ext.toml"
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
click 200 222; xdotool type --delay 60 1002; xdotool key Return
check "1002 atendeu (CONFIRMED)" wait_for "$TMP/callee.log" "estado: CONFIRMED" 15
sleep 1; shot 02-in-call
click 83 415; click 83 415                        # mudo liga e desliga (não deve dar erro)
click 317 415; sleep 2; shot 02b-recording        # REC: começa a gravar
click 317 415; sleep 1                            # REC: para
check "gravação salva (WAV com áudio)" bash -c "test \$(stat -c %s '$TMP'/recordings/*_1002.wav) -gt 30000"
click 239 415; sleep 0.5; shot 03-keypad          # abre o teclado
click 199 539; click 126 613; click 274 687       # 5 7 #
xdotool type --delay 300 '19*'                    # teclado físico
sleep 1
digits=$(grep -o 'DTMF recebido: .' "$TMP/callee.log" | sed 's/DTMF recebido: //' | tr -d '\n')
check "1002 recebeu os tons 57#19* (recebeu: '$digits')" test "$digits" = "57#19*"
click 200 387                                     # desligar (layout com teclado aberto)
check "1002 viu o desligamento" wait_for "$TMP/callee.log" "DISCONNECTED" 10
sleep 1; shot 04-after-hangup

echo "== B) chamada recebida: atender pela tela"
cli 1002 teste1002 "$TMP/caller.log" --call 1001 --duration 4
sleep 3
shot 05-incoming
click 256 498                                     # atender
check "1002 viu a chamada atendida" wait_for "$TMP/caller.log" "estado: CONFIRMED" 10
wait_for "$TMP/caller.log" "DISCONNECTED" 15
sleep 1

echo "== C) chamada recebida: recusar pela tela"
cli 1002 teste1002 "$TMP/caller2.log" --call 1001 --duration 4
sleep 4
click 144 498                                     # recusar
check "1002 viu o fim da chamada sem atendimento" wait_for "$TMP/caller2.log" "DISCONNECTED" 10
sleep 1; shot 06-after-decline

echo "== D) fechar a janela durante uma chamada"
cli 1002 teste1002 "$TMP/caller3.log" --call 1001 --duration 30
sleep 4; click 256 498
check "chamada atendida" wait_for "$TMP/caller3.log" "estado: CONFIRMED" 10
click 372 28                                      # fecha a janela
check "1002 viu o desligamento limpo" wait_for "$TMP/caller3.log" "DISCONNECTED (200" 10
sleep 2
check "a interface encerrou" bash -c '! pgrep -x super-alolinux >/dev/null'

echo "== histórico gravado pelas chamadas anteriores"
H="$TMP/data/history.toml"
check "histórico criado (0600)" test "$(stat -c %a "$H" 2>/dev/null)" = "600"
check "chamada feita e conversada (1002)" bash -c "grep -q 'outcome = \"answered\"' '$H' && grep -q 'direction = \"outgoing\"' '$H'"
check "chamada recusada registrada" grep -q 'outcome = "rejected"' "$H"

L="$TMP/data/eventos.log"
check "registro de eventos criado (0600)" test "$(stat -c %a "$L" 2>/dev/null)" = "600"
check "registro anotou o registro SIP e a conversa" bash -c "grep -q 'Ramal registrado: 200' '$L' && grep -q 'Conversa iniciada' '$L'"
check "registro sem a senha nem os tons" bash -c "! grep -qE 'teste1001|57#|19[*]' '$L'"

echo "== E) chamada em espera: atender a segunda coloca a primeira em espera; retomar troca"
GDK_BACKEND=x11 GSK_RENDERER=cairo LIBGL_ALWAYS_SOFTWARE=1 ALOLINUX_PASSWORD=teste1001 \
  dbus-run-session -- "$GUI" --config "$TMP/1001.toml" --null-audio > "$TMP/gui3.log" 2>&1 &
sleep 5
cli 1002 teste1002 "$TMP/f1.log" --call 1001 --duration 40
sleep 4; click 256 498                            # atende a primeira (1002)
check "1002 conectou" wait_for "$TMP/f1.log" "estado: CONFIRMED" 10
cli 1003 teste1003 "$TMP/f2.log" --call 1001 --duration 40
sleep 4; shot 10-waiting
click 354 575                                     # atender a chamada em espera (verde)
check "1003 conectou" wait_for "$TMP/f2.log" "estado: CONFIRMED" 10
sleep 2; shot 11-second-active
click 312 575                                     # retomar a 1002 (troca)
sleep 2; shot 12-swapped
click 161 459                                     # espera a 1002 de novo
sleep 2; shot 13-all-held
click 372 28                                      # fecha a janela: encerra todas
check "1002 viu o desligamento" wait_for "$TMP/f1.log" "DISCONNECTED" 10
check "1003 viu o desligamento" wait_for "$TMP/f2.log" "DISCONNECTED" 10
sleep 2

echo "== G) nova chamada (consulta) e transferência assistida pela tela"
pkill -x alolinux; sleep 2   # sobras do cenário anterior
GDK_BACKEND=x11 GSK_RENDERER=cairo LIBGL_ALWAYS_SOFTWARE=1 ALOLINUX_PASSWORD=teste1001 \
  dbus-run-session -- "$GUI" --config "$TMP/1001.toml" --null-audio > "$TMP/gui4.log" 2>&1 &
sleep 5
cli 1002 teste1002 "$TMP/g1.log" --call 1001 --duration 40
sleep 4; click 256 498                            # atende a 1002
check "1002 conectou" wait_for "$TMP/g1.log" "estado: CONFIRMED" 10
cli 1003 teste1003 "$TMP/g2.log" --auto-answer --exit-after-call
check "1003 registrou" wait_for "$TMP/g2.log" "registrado" 15
click 122 537                                     # nova chamada
sleep 1; shot 14-add-call-dialog
xdotool type --delay 60 1003; xdotool key Return
check "1003 atendeu a consulta" wait_for "$TMP/g2.log" "estado: CONFIRMED" 15
sleep 2; shot 15-consulting
click 278 537                                     # transferir
sleep 1; shot 16-transfer-dialog
click 200 427                                     # "Para 1002": assistida (1002 em espera -> 1003)
sleep 4
chans=$(docker exec alolinux-asterisk asterisk -rx 'core show channels concise')
check "1002 e 1003 ficaram ligados entre si" bash -c "echo '$chans' | grep -q 'PJSIP/1002-' && echo '$chans' | grep -q 'PJSIP/1003-'"
check "1001 saiu da chamada" bash -c "! echo '$chans' | grep -q 'PJSIP/1001-'"
shot 17-after-transfer
click 372 28; sleep 2

echo "== H) recentes, contatos e favoritos"
GDK_BACKEND=x11 GSK_RENDERER=cairo LIBGL_ALWAYS_SOFTWARE=1 ALOLINUX_PASSWORD=teste1001 \
  dbus-run-session -- "$GUI" --config "$TMP/1001.toml" --null-audio > "$TMP/gui5.log" 2>&1 &
sleep 5
click 155 712; sleep 1; shot 18-recents
click 312 135; sleep 1                              # estrela de número sem contato: abre o cadastro
xdotool type --delay 60 "Contato Teste"; xdotool key Return
sleep 1; shot 19-after-star
click 245 712; sleep 1; shot 20-favorites
check "favorito gravado" grep -q 'favorite = true' "$TMP/contacts.toml"
sleep 2
check "BLF: o favorito virou assinatura 'dialog' no Asterisk" bash -c "docker exec alolinux-asterisk asterisk -rx 'pjsip show subscriptions inbound' | grep -q '/dialog'"
click 372 28; sleep 2

echo "== F) primeira execução: configurar pela tela, salvar e registrar (ramal 1002)"
NEW="$TMP/novo/config.toml"
GDK_BACKEND=x11 GSK_RENDERER=cairo LIBGL_ALWAYS_SOFTWARE=1 ALOLINUX_KEYRING=off \
  dbus-run-session -- "$GUI" --config "$NEW" --null-audio > "$TMP/gui2.log" 2>&1 &
sleep 6; shot 07-first-run
click 150 264; xdotool type --delay 50 "127.0.0.1"
click 150 319; xdotool type --delay 50 "1002"
click 150 374; xdotool type --delay 50 "teste1002"
click 150 429; xdotool type --delay 50 "Teste Dois"
shot 08-first-run-filled
click 347 117                                        # Salvar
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
