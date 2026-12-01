#!/bin/sh
# Plugin de exemplo: cada linha recebida é um evento em JSON (veja docs/PLUGINS.md).
# O laço termina sozinho quando o Super AloLinux fecha a entrada.
umask 077
arquivo="$ALOLINUX_PLUGIN_DATA_DIR/ligacoes.jsonl"
while IFS= read -r linha; do
  printf '%s\n' "$linha" >> "$arquivo"
done
