#!/usr/bin/env bash
# Build limpo e testes (sem os e2e, que exigem o Asterisk) do workspace em containers das plataformas-alvo.
# Uso: scripts/test-distros.sh [imagem...]   (padrão: ubuntu:24.04 ubuntu:26.04 debian:testing)
set -uo pipefail
cd "$(dirname "$0")/.."
images=("$@")
[ ${#images[@]} -eq 0 ] && images=(ubuntu:24.04 ubuntu:26.04 debian:testing)
fail=0
for img in "${images[@]}"; do
  echo "=== $img ==="
  if tar --exclude=./target --exclude=./.git -cf - . | docker run --rm -i "$img" bash -euc '
      export DEBIAN_FRONTEND=noninteractive
      apt-get update -qq
      apt-get install -y -qq --no-install-recommends build-essential pkg-config libclang-dev \
        libopus-dev libssl-dev libasound2-dev uuid-dev libgtk-4-dev libadwaita-1-dev curl ca-certificates >/dev/null
      curl -sSf https://sh.rustup.rs | sh -s -- -y --profile minimal >/dev/null 2>&1
      . "$HOME/.cargo/env"
      mkdir /work && tar -xf - -C /work && cd /work
      rc=0; cargo test --workspace > /tmp/out.log 2>&1 || rc=$?
      grep -E "^error|test result|panicked|checksum" /tmp/out.log || tail -20 /tmp/out.log
      exit $rc
    '; then echo "--- $img: concluído"; else echo "--- $img: FALHOU"; fail=1; fi
done
exit $fail
