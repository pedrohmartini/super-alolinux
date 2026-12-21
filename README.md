# Super AloLinux

Softphone SIP para Linux, escrito em Rust, para uso interno com servidor **FreePBX**.
Usa o **PJSIP** (pjsua) via FFI para SIP, RTP, codecs e áudio (ALSA; dispositivos diretos ou via PulseAudio/PipeWire).

> Em desenvolvimento. Projeto feito para uso interno: o código é público, mas **não há suporte** nem garantia de funcionamento.
>
> **Para quem vai usar:** [guia de instalação e uso](docs/GUIA-DO-USUARIO.md).

## Requisitos (Debian/Ubuntu)

```bash
sudo apt install build-essential pkg-config libclang-dev libopus-dev \
  libssl-dev libasound2-dev uuid-dev libgtk-4-dev libadwaita-1-dev
```

Rust 1.85 ou mais novo, instalado pelo [rustup](https://rustup.rs) (o `rustc` do Ubuntu 24.04 é antigo demais). O primeiro `cargo build` compila o pjproject.

## Interface gráfica

```bash
cargo build --release
export ALOLINUX_PASSWORD='senha-do-ramal'
./target/release/super-alolinux          # usa ~/.config/super-alolinux/config.toml
```
Digite o número (ou use o teclado) e `Enter`. Na primeira execução a tela de **Configurações** abre sozinha (depois: menu ☰ ou `Ctrl+,`): preencha servidor, ramal e senha e clique em Salvar. A senha vai para o chaveiro do sistema (GNOME Keyring); sem chaveiro, ela fica no `config.toml` com permissão 600. `ALOLINUX_KEYRING=off` desliga o chaveiro.

### Discagem

Telefones colados com formatação (`(11) 3000-0000`, `Tel: +55 11 …`) ficam só com os dígitos. Se o PABX exige um prefixo para ligações externas, configure `[dial] outside_prefix` (ou Configurações → Conta → Discagem): o programa o acrescenta a todo número que não for ramal e mostra "Será discado: …" embaixo do campo. Durante a chamada, os tons DTMF também podem ser digitados no teclado do computador.

### Registro de eventos

Menu → "Registro de eventos" mostra o que aconteceu no registro do ramal e em cada chamada, com o código SIP e o motivo devolvidos pelo servidor. Útil quando uma ligação não completa: anote o horário e compare com o log do FreePBX (`/var/log/asterisk/full`). O arquivo fica em `~/.local/share/super-alolinux/eventos.log` (até cerca de 1 MB, mais o anterior em `eventos.log.1`). Ele contém números chamados, mas não senhas nem os tons do teclado.

### Gravação de chamadas

O botão **REC** da tela da chamada grava a conversa (os dois lados) em WAV, na pasta `Super AloLinux` dentro de Músicas (Menu → "Abrir pasta de gravações"). A gravação pausa enquanto a chamada está em espera e termina quando ela acaba. O programa não avisa o outro lado: informe-o antes de gravar.

## Uso (linha de comando)

```bash
cargo build --release
mkdir -p ~/.config/super-alolinux
./target/release/alolinux config-example > ~/.config/super-alolinux/config.toml
chmod 600 ~/.config/super-alolinux/config.toml    # edite servidor e ramal
export ALOLINUX_PASSWORD='senha-do-ramal'          # ou use account.password
./target/release/alolinux devices                  # lista dispositivos de áudio
./target/release/alolinux run                      # console interativo (digite `ajuda`)
```

**Reconexão automática:** se a rede cair, o servidor reiniciar ou o notebook voltar da suspensão, o softphone registra sozinho de novo (esperas de 2 a 60 s) e mostra o estado na janela. Se o servidor recusar a senha (401/403/404), ele **não** insiste, para não acionar o bloqueio por tentativas do FreePBX: corrija a configuração.

**TLS:** em `[account]` use `transport = "tls"` (porta 5061 se você não indicar outra). O certificado do servidor é validado, inclusive o nome. Se o FreePBX usa certificado de uma CA interna, aponte `[network] tls_ca_file` para o `.pem` da CA; `tls_verify = false` desliga a validação (cifra, mas aceita qualquer servidor: só para teste). No FreePBX, ligue o TLS em Configurações → Asterisk SIP Settings → Chan PJSIP.

**Áudio criptografado (SRTP):** com TLS, `srtp = "optional"` oferece criptografia e segue sem ela se o servidor não aceitar; `srtp = "required"` só completa a chamada com o áudio cifrado. Sem TLS o SRTP é recusado na configuração (as chaves iriam em claro). No ramal do FreePBX: Avançado → Media Encryption = SRTP via SDES. O comando `stats` mostra `srtp=<cifra>` ou `srtp=não`.

**Eco e ruído:** o padrão é WebRTC AEC3 com supressão de ruído (preferido em teste de ouvido). O supressor reduz ruído constante, mas **não separa vozes**: a conversa de quem está ao lado continua passando. Use um headset com microfone direcional (haste). Com PipeWire, `capture_device = "pipewire"` segue o microfone padrão do GNOME, então basta escolher o headset em Configurações > Som > Entrada.

**Comparar o tratamento de ruído/eco (de ouvido):** com fone, ligue para `600` (eco) e compare
`alolinux run --echo-canceller speex` com `alolinux run --echo-canceller webrtc3`
(e `--noise-suppression off` para ver a diferença). Com `-vvvv` o log mostra qual algoritmo
foi criado (`Creating WebRTC AEC3`, `has noise suppressor enabled`).

Comandos do console: `ligar <destino>`, `atender`, `recusar`, `desligar`, `dtmf <dígitos>`, `mudo`/`voz`, `stats`, `dispositivos`, `sair`.
Em `[audio]` do `config.toml`, escolha o dispositivo ALSA. **Em desktops com PipeWire/PulseAudio, use `pipewire` (ou `default`)**: `hw:`/`plughw:` falam direto com a placa, que normalmente já está aberta pelo servidor de som, e então aparecem como indisponíveis. Em um teste, abrir o hardware direto coincidiu com o WirePlumber perder os nós de áudio da placa (microfone sumiu até reiniciar o serviço).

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
