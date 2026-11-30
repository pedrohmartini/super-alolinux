#!/usr/bin/env bash
# Roda DENTRO de um container limpo de cada alvo (chamado por gerar-deb.sh): instala o
# pacote, confere as bibliotecas, abre a janela em um X virtual e remove.
set -euo pipefail
. /empacotamento/projeto.conf
export DEBIAN_FRONTEND=noninteractive

if [ -n "${UBUNTU_MIRROR:-}" ]; then
  find /etc/apt -name '*.list' -o -name '*.sources' | xargs -r sed -Ei \
    "s#http://(archive|security)\.ubuntu\.com/ubuntu/?#$UBUNTU_MIRROR#g"
fi
apt-get update -qq -o APT::Update::Error-Mode=any
apt-get install -y -qq --no-install-recommends /pkg.deb xvfb xauth dbus-x11 >/dev/null

instalada=$(dpkg-query -W -f='${Version}' "$NOME")
[ "$instalada" = "$VERSAO" ] || { echo "versão instalada $instalada, esperada $VERSAO"; exit 1; }
for binario in "${BINARIOS[@]}"; do
  bibliotecas=$(ldd "/usr/bin/$binario")
  if grep "not found" <<<"$bibliotecas"; then echo "$binario: biblioteca ausente"; exit 1; fi
done
test -f "/usr/share/applications/$ID.desktop"
test -f "/usr/share/icons/hicolor/scalable/apps/$ID.svg"
bash -euc "$TESTE_EXTRA"

# A janela precisa continuar aberta por 8 s (o timeout encerra com 124).
export HOME=$(mktemp -d) GDK_BACKEND=x11 GSK_RENDERER=cairo LIBGL_ALWAYS_SOFTWARE=1
codigo=0
env "${TESTE_AMBIENTE[@]}" xvfb-run -a dbus-run-session -- timeout 8 "${TESTE_JANELA[@]}" || codigo=$?
[ "$codigo" -eq 124 ] || { echo "a janela encerrou com código $codigo"; exit 1; }

apt-get remove -y -qq "$NOME" >/dev/null
for binario in "${BINARIOS[@]}"; do
  [ ! -e "/usr/bin/$binario" ] || { echo "$binario sobrou após remover"; exit 1; }
done
echo "ok"
