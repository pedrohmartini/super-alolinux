# Roteiro de desenvolvimento — Super AloLinux

Marque `[x]` ao concluir. Cada fase termina com algo executável e testado.

## Fase 0 — Preparação

- [x] `git init`, remote `origin` (`git@github.com:pedrohmartini/super-alolinux.git`), `.gitignore`
- [x] Workspace Cargo (`pjsua-sys`, `pjsua`, `core`, `cli`; `ui` entra na fase 4)
- [x] `LICENSE` (GPL-2.0-or-later) e `README.md`
- [x] CI local básico: `fmt`, `clippy`, `test`
- [x] Asterisk de teste em Docker (`docker/`), ramais 1001 e 1002, codecs ulaw/alaw/g722 (Opus não vem no Asterisk do Ubuntu; testar no FreePBX real), `network_mode: host`

## Fase 1 — PJSIP via FFI

- [x] `pjsua-sys/build.rs`: baixar versão fixa do pjproject, verificar checksum, compilar com Opus, TLS (OpenSSL) e ALSA; SRTP embutido
- [x] Gerar bindings com `bindgen` (só o necessário: `pjsua.h` e afins)
- [x] Cache do build (não recompila a cada `cargo build`; mudar versão/flags gera novo diretório; `cargo clean -p pjsua-sys` força)
- [x] Prova de vida (`crates/pjsua-sys/tests/smoke.rs`): create/init/transporte/start/destroy, versão 2.18 e codecs PCMU/PCMA/G722/Opus
- [x] Verificar build limpo no Debian testing, Ubuntu 24.04 e Ubuntu 26.04 (containers; `scripts/test-distros.sh`, rustup estável)

## Fase 2 — Registro e chamadas (CLI)

- [ ] Wrapper seguro `pjsua`: `Endpoint`, `Account`, `Call`, `Drop` correto
- [ ] Registro de thread (`pj_thread_register`) e canal de eventos dos callbacks
- [ ] Registro no servidor com digest auth, refresh e estado (`Registered`/`Failed`)
- [ ] Config em TOML (servidor, ramal, transporte, codecs, dispositivo de áudio); senha fora do git
- [ ] Discar, receber, atender, recusar, desligar (INVITE/CANCEL/BYE)
- [ ] G.711 (PCMU/PCMA), depois Opus e G.722; prioridade de codecs configurável
- [ ] DTMF (RFC 4733) e mute
- [ ] **Áudio:** listar dispositivos; escolher o dispositivo ALSA de entrada/saída (`hw:`/`plughw:` direto ou `default`/`pulse`/`pipewire` via servidor de som)
- [ ] Teste de chamada 1001 ↔ 1002 contra o Asterisk, com áudio nos dois sentidos
- [ ] Testes unitários do que for lógica Rust (config, máquina de estados)

## Fase 3 — Qualidade de áudio

- [ ] Investigar a diferença de ruído ALSA × PulseAudio relatada com o Linphone (qual dispositivo/processamento cada backend usa)
- [ ] Cancelamento de eco (AEC) e ajuste de latência/tail
- [ ] Supressão de ruído e AGC (avaliar Speex/WebRTC; tornar configurável)
- [ ] Jitter buffer e ajuste de ptime
- [ ] Teste em ambiente barulhento, comparando com o Linphone

## Fase 4 — Interface GTK4

- [ ] Janela principal: discador, status do registro, tela de chamada (tempo, mute, DTMF, desligar)
- [ ] Chamada recebida (atender/recusar) e notificação do desktop
- [ ] Configurações: conta, codecs, backend e dispositivos de áudio
- [ ] Senha no keyring do sistema (libsecret)
- [ ] Teste em Wayland (GNOME) e X11

## Fase 5 — Recursos de PBX

- [ ] Hold/retomar
- [ ] Transferência cega e assistida (REFER)
- [ ] Segunda chamada / chamada em espera
- [ ] Histórico de chamadas
- [ ] Agenda / favoritos
- [ ] BLF/presença de ramais
- [ ] MWI (indicador de caixa postal)
- [ ] Validação final contra **FreePBX real em VM KVM** (ramal PJSIP criado pela interface do FreePBX)

## Fase 6 — Rede e segurança

- [ ] TCP e TLS (5061) com validação de certificado
- [ ] SRTP
- [ ] STUN/ICE, `rport`, keep-alive
- [ ] Reconexão automática (queda de rede, suspensão do notebook)

## Fase 7 — Integração e distribuição

- [ ] Handler de URI `sip:` / `tel:` e arquivo `.desktop`
- [ ] Ícone de bandeja (opcional; GNOME exige extensão) e inicialização com a sessão
- [ ] Pacote `.deb` (Debian/Ubuntu) e/ou Flatpak
- [ ] Documentação de instalação e configuração para os colegas da empresa

## Riscos conhecidos

| Risco | Mitigação |
|---|---|
| Build do pjproject lento/frágil | Versão e checksum fixos, cache do build, testar em containers |
| Callbacks do PJSIP em threads externas | Registrar threads; callbacks só enviam eventos ao canal |
| Ruído via servidor de som | Dispositivo ALSA direto selecionável; fase 3 dedicada |
| Ubuntu 24.04 com libs mais antigas | Build em container Ubuntu 24.04 desde a fase 1 |
| GNOME sem bandeja | Notificações primeiro; bandeja opcional |

## Decisões em aberto

- Formato do pacote final (`.deb`, Flatpak ou ambos).
- Uso de vídeo: fora do escopo por enquanto.
