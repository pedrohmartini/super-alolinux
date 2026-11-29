#!/usr/bin/env bash
# Gera a CA e os certificados de TESTE do Asterisk (TLS). Só para desenvolvimento: as chaves
# ficam em docker/certs (ignorada pelo git) e não valem para mais nada.
#   ca.crt            CA de teste (é o que o softphone recebe em network.tls_ca_file)
#   server.{crt,key}  certificado válido para 127.0.0.1 e localhost   -> porta 5061
#   badname.{crt,key} certificado de OUTRO nome (pbx.exemplo.test)     -> porta 5062
set -euo pipefail
cd "$(dirname "$0")"
OUT=certs
[ -f "$OUT/ca.crt" ] && { echo "certificados já existem em docker/$OUT (apague a pasta para gerar de novo)"; exit 0; }
mkdir -p "$OUT"
openssl req -x509 -newkey rsa:2048 -nodes -days 825 -subj "/CN=Super AloLinux CA de teste" \
  -keyout "$OUT/ca.key" -out "$OUT/ca.crt" 2>/dev/null

issue() { # nome  CN  SAN
  openssl req -newkey rsa:2048 -nodes -subj "/CN=$2" -keyout "$OUT/$1.key" -out "$OUT/$1.csr" 2>/dev/null
  printf 'subjectAltName=%s\nbasicConstraints=CA:FALSE\nkeyUsage=digitalSignature,keyEncipherment\nextendedKeyUsage=serverAuth\n' "$3" > "$OUT/$1.ext"
  openssl x509 -req -in "$OUT/$1.csr" -CA "$OUT/ca.crt" -CAkey "$OUT/ca.key" -CAcreateserial \
    -days 825 -extfile "$OUT/$1.ext" -out "$OUT/$1.crt" 2>/dev/null
  rm -f "$OUT/$1.csr" "$OUT/$1.ext"
}
issue server  localhost          "IP:127.0.0.1,DNS:localhost"
issue badname pbx.exemplo.test   "DNS:pbx.exemplo.test"
chmod 644 "$OUT"/*.crt "$OUT"/*.key   # o Asterisk no contêiner precisa ler (só chaves de teste)
echo "certificados de teste gerados em docker/$OUT"
