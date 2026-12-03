# Super AloLinux

Softphone SIP para Linux, escrito em Rust, para uso interno da empresa com um servidor **FreePBX** (Asterisk + chan_pjsip). Uso interno, sem fins comerciais.

Repositório: `git@github.com:pedrohmartini/super-alolinux.git`
Roteiro de desenvolvimento: [ROTEIRO.md](ROTEIRO.md) — leia antes de começar qualquer tarefa e atualize os checkboxes ao concluir etapas.

## Decisões já tomadas (não rediscutir sem pedido do usuário)

- **Pilha SIP:** PJSIP (pjproject, API `pjsua`) via **FFI**, compilado **a partir do código-fonte** pelo `build.rs` do crate `-sys`. Não usar Rust puro para SIP/RTP.
- **Licença:** GPL-2.0-or-later (exigência do PJSIP).
- **Interface:** CLI na fase 2, **GTK4** (`gtk4-rs`) na fase 4.
- **Áudio:** o pjproject 2.18 só tem backend **ALSA** no Linux (não existe backend PulseAudio nativo). "ALSA × Pulse" = escolha do **dispositivo ALSA**: `hw:`/`plughw:` (direto no hardware) ou `default`/`pulse`/`pipewire` (via servidor de som). O usuário tem melhor supressão de ruído com ALSA direto no Linphone, então a seleção de dispositivo é de primeira classe. Com PipeWire, cada aparelho (alto-falante interno, fone USB) também entra na lista como `pipewire:NODE=<node.name>` (lido do `pw-dump` em `pjsua/src/pipewire.rs` e registrado com `pjmedia_aud_alsa_set_devices`, depois dos nomes ALSA de sempre, para não mudar o "padrão do sistema"); por isso `PJMEDIA_AUD_DEV_INFO_NAME_LEN` é 256 no `config_site.h`.
- **Servidor de teste:** Asterisk + PJSIP em Docker (dia a dia) e FreePBX real em VM KVM/QEMU (validação final).
- **Plataformas-alvo:** Ubuntu 24.04 e 26.04, Linux Mint 22, Debian 13 e testing. Não usar nada que exija toolchain/libs mais novas do que as disponíveis nelas sem checar.
- **Idioma:** código e identificadores em inglês; documentação, mensagens de commit e interface voltada ao usuário em português (pt-BR).

## Estrutura do workspace

```
super-alolinux/
├─ crates/
│  ├─ pjsua-sys/   # build.rs (baixa/compila pjproject) + bindgen; só FFI bruto
│  ├─ pjsua/       # wrapper seguro: Endpoint, Account, Call, eventos
│  ├─ core/        # pacote `alolinux-core` (não usar o nome `core`, conflita com a std): estado, config TOML, eventos
│  ├─ cli/         # pacote `alolinux-cli`, binário de linha de comando (fase 2)
│  └─ ui/          # pacote `alolinux-ui`, binário `super-alolinux` (GTK4 + libadwaita)
├─ docker/         # Asterisk de teste (docker-compose, pjsip.conf)
├─ ROTEIRO.md
└─ CLAUDE.md
```

## Regras de arquitetura

- **Threads e callbacks do PJSIP:** os callbacks (`on_incoming_call`, `on_reg_state2`, `on_call_state`, `on_call_media_state`, `on_dtmf_digit2`) rodam em threads do PJSIP. Eles **só enviam eventos para um canal** (`mpsc`) e nunca tocam na UI nem bloqueiam. A API do pjsua é thread-safe: cada método do `Endpoint` registra a thread chamadora (`pj_thread_register`) se preciso, então não há thread dedicada de comandos. Só pode existir um `Endpoint` por processo.
- Reconexão: a política é pura (`core::reconnect`, relógio como argumento). A `Session` cria duas threads de apoio (repasse de eventos e vigia, encerradas no `Drop`); a sonda de rede é injetável (`Session::start_with_net_check`) para testar com o PJSIP real. O evento `Event::Reconnecting` vem do core, não do PJSIP.
- **Plugins** (`core::plugins`, [docs/PLUGINS.md](docs/PLUGINS.md)): processos separados que só recebem eventos em JSON; nunca carregar `.so` no programa nem enviar senha. Campo novo no protocolo é compatível; remover ou mudar o sentido de um exige subir `PROTOCOL_VERSION`.
- `alolinux-core` é a API que CLI e GTK usam: `Session` (síncrona), `Backend` (thread + canais, para a GUI) e `CallModel` (estado puro, testável). A GUI só desenha o `CallModel`; lógica de estado não vai para os widgets.
- GTK: versões mínimas das distros-alvo (Ubuntu 24.04: GTK 4.14, libadwaita 1.5) → crates `gtk4 0.10` (`v4_14`) e `libadwaita 0.8` (`v1_5`); não usar API mais nova.
- **Nunca bloqueie a thread da interface** (GTK): chaveiro/Secret Service, D-Bus, DNS, disco e o pjsua podem demorar dezenas de segundos. Use thread própria + canal (`async_channel`) e um limite de tempo. (Isso já congelou a janela uma vez: ver ROTEIRO, Fase 4.)
- **Segundo plano:** `ui.background` (padrão ligado) faz fechar a janela só escondê-la; sair de verdade é `app.quit` (menu, Ctrl+Q, bandeja). A bandeja (`ksni`) fica em `ui/src/background.rs`, em thread própria, e só devolve `TrayEvent` por canal. A lista "Aplicativos em segundo plano" do GNOME só mostra Flatpak (testado): não depender do portal Background.
- Senha: busca `config.toml` → `ALOLINUX_PASSWORD` → chaveiro; `ALOLINUX_KEYRING=off` desliga o chaveiro (usado em testes automáticos).
- Nunca use `pkill -f <padrão>` em comandos de teste: ele casa com a própria linha de comando do shell. Use `pkill -x <nome>`.
- eles não falam com `pjsua-sys`.
- Todo `unsafe` fica em `pjsua-sys`/`pjsua`. `core`, `cli` e `ui` usam só a API segura.
- Senhas de ramal **nunca** vão para logs, commits ou arquivos de exemplo. Config de exemplo usa valores fictícios; credenciais reais ficam fora do git (usar o keyring do sistema quando chegar a fase de GUI).

## Comandos

```bash
cargo build                      # o primeiro build compila o pjproject (demorado)
cargo test --workspace
cargo clippy --workspace --all-targets -- -D warnings
cargo fmt --all
docker/gen-certs.sh   # certificados de TESTE para o TLS do Asterisk (uma vez; ficam fora do git)
docker compose -f docker/docker-compose.yml up -d --build   # Asterisk de teste
cargo test -p alolinux-cli --test e2e -- --ignored --test-threads=1   # e2e (exige o Asterisk acima)
scripts/ui-smoke.sh   # teste de fumaça da interface em X virtual (exige o Asterisk)
scripts/background-smoke.sh   # segundo plano, bandeja e --background em X virtual (exige o Asterisk)
scripts/test-distros.sh   # build limpo em Ubuntu 24.04/26.04 e Debian testing (~6 min)
./gerar-deb.sh            # gera e testa o .deb nos 5 alvos (Docker) → dist/
```

Dependências de sistema (Debian/Ubuntu): `build-essential pkg-config libclang-dev libopus-dev libssl-dev libasound2-dev uuid-dev libgtk-4-dev libadwaita-1-dev`. SRTP e Speex vêm embutidos no pjproject.

## Pacote .deb

- Gerado **somente** por `./gerar-deb.sh`: compila em Ubuntu 24.04, instala e abre a janela em Ubuntu 24.04 e 26.04, Mint 22.3, Debian 13 e testing, e só então grava em `dist/` (os anteriores vão para `dist/antigos/`). Não criar outro caminho de empacotamento nem gerar o pacote no host (um pacote do host já falhou no Mint por exigir glibc mais nova).
- `gerar-deb.sh` e `empacotamento/` (`Dockerfile`, `montar.sh`, `testar.sh`, `bump-versao.sh`) são iguais aos do Super RDP (`../Super RDP`): ao mudar em um, copiar para o outro. O que é deste projeto fica em `empacotamento/projeto.conf`. Esses arquivos usam nomes em português por serem compartilhados.
- **Versionamento:** SemVer `0.MINOR.PATCH`. Ao concluir uma tarefa que muda o comportamento do programa (não vale para docs, testes ou refatoração sem efeito visível), **proponha** a nova versão (MINOR = funcionalidade nova; PATCH = correção ou ajuste de texto/layout), escreva a entrada em `CHANGELOG.md` (pt-BR, seção `## [X.Y.Z] — data`) e **peça confirmação** antes de rodar `empacotamento/bump-versao.sh X.Y.Z` (commita e cria a tag `vX.Y.Z`, sem push). Nunca suba versão ou crie tag sem o OK do usuário.
- Quem usou `scripts/dev-desktop.sh install` deve rodar `scripts/dev-desktop.sh remove` antes de usar o pacote instalado (o atalho de desenvolvimento esconde o do pacote).

## Convenções

- `cargo fmt` e `clippy` limpos antes de cada commit.
- Commits pequenos, uma etapa do roteiro por vez.
- Nunca fazer `git push` sem o usuário pedir.
- Rust mínimo **1.85** (`rust-version` no workspace; exigido por `toml` e dependências). O `rustc` dos repositórios do Ubuntu 24.04 é mais antigo: instalar o Rust pelo rustup. Edição 2021.
- O pacote `asterisk` não existe no Debian 12/13; a imagem de teste usa `ubuntu:24.04` (Asterisk 20.6; Opus passa direto entre ramais, sem transcodificar). Ainda falta validar contra o FreePBX real.
- Testar contra o Asterisk de teste antes de dizer que uma etapa de chamada funciona; se não foi possível testar, dizer isso explicitamente.
- RTP no Docker: usar `network_mode: host` (ou o range 10000-20000/udp) para evitar problemas de NAT.
