# Super AloLinux

Softphone SIP para Linux, escrito em Rust, para uso interno com servidor **FreePBX**.
Usa o **PJSIP** (pjsua) via FFI para SIP, RTP, codecs e áudio (ALSA; dispositivos diretos ou via PulseAudio/PipeWire).

> Em desenvolvimento. Veja o andamento em [ROTEIRO.md](ROTEIRO.md).

## Requisitos (Debian/Ubuntu)

```bash
sudo apt install build-essential pkg-config libclang-dev libopus-dev \
  libssl-dev libasound2-dev uuid-dev libgtk-4-dev
```

Rust estável (edição 2021). O primeiro `cargo build` compila o pjproject.

## Servidor de teste

Asterisk com PJSIP em Docker (ramais 1001 e 1002, senhas de teste em `docker/asterisk/pjsip.conf`):

```bash
docker compose -f docker/docker-compose.yml up -d --build
docker exec alolinux-asterisk asterisk -rx 'pjsip show endpoints'
docker compose -f docker/docker-compose.yml stop
```

Ramais especiais: `600` (eco) e `601` (gravação de teste).

## Licença

GPL-2.0-or-later (por causa do PJSIP). Veja [LICENSE](LICENSE).
