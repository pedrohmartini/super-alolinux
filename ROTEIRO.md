# Roteiro de desenvolvimento — Super AloLinux

Marque `[x]` ao concluir. Cada fase termina com algo executável e testado.

## Fase 0 — Preparação

- [x] `git init`, remote `origin` (`git@github.com:pedrohmartini/super-alolinux.git`), `.gitignore`
- [x] Workspace Cargo (`pjsua-sys`, `pjsua`, `core`, `cli`; `ui` entra na fase 4)
- [x] `LICENSE` (GPL-2.0-or-later) e `README.md`
- [x] CI local básico: `fmt`, `clippy`, `test`
- [x] Asterisk de teste em Docker (`docker/`), ramais 1001 e 1002, codecs ulaw/alaw/g722/opus (Opus só em passagem direta, sem transcodificar), `network_mode: host`

## Fase 1 — PJSIP via FFI

- [x] `pjsua-sys/build.rs`: baixar versão fixa do pjproject, verificar checksum, compilar com Opus, TLS (OpenSSL) e ALSA; SRTP embutido
- [x] Gerar bindings com `bindgen` (só o necessário: `pjsua.h` e afins)
- [x] Cache do build (não recompila a cada `cargo build`; mudar versão/flags gera novo diretório; `cargo clean -p pjsua-sys` força)
- [x] Prova de vida (`crates/pjsua-sys/tests/smoke.rs`): create/init/transporte/start/destroy, versão 2.18 e codecs PCMU/PCMA/G722/Opus
- [x] Verificar build limpo no Debian testing, Ubuntu 24.04 e Ubuntu 26.04 (containers; `scripts/test-distros.sh`, rustup estável)

## Fase 2 — Registro e chamadas (CLI)

- [x] Wrapper seguro `pjsua`: `Endpoint`, contas, chamadas, `Drop` correto (um único `Endpoint` por processo)
- [x] Registro de thread (`pj_thread_register`, automático em cada chamada da API) e canal de eventos dos callbacks
- [x] Registro no servidor com digest auth, refresh e estado (`Registered`/`Failed`)
- [x] Config em TOML (servidor, ramal, transporte, codecs, dispositivo de áudio); senha fora do git (`ALOLINUX_PASSWORD` ou arquivo, com aviso de permissão)
- [x] Discar, receber, atender, recusar, desligar (INVITE/CANCEL/BYE)
- [x] G.711 (PCMU/PCMA), G.722 e Opus; prioridade de codecs configurável (codec negociado conferido em teste para cada um)
- [x] DTMF (RFC 4733) e mute
- [x] **Áudio:** listar dispositivos (`alolinux devices`); escolher o dispositivo ALSA de entrada/saída (`hw:`/`plughw:` direto ou `default`/`pulse`/`pipewire` via servidor de som)
- [x] Teste de chamada 1001 ↔ 1002 contra o Asterisk, com RTP nos dois sentidos (ver nota abaixo)
- [x] Testes unitários da lógica Rust (config, URIs, resolução de dispositivos, validação de DTMF, mapeamento de estados)

Rodar os testes de ponta a ponta:

```bash
docker compose -f docker/docker-compose.yml up -d --build
cargo test -p alolinux-cli --test e2e -- --ignored --test-threads=1
```

**Nota sobre o que o e2e prova e o que não prova:** os testes usam **áudio nulo** (sem placa de som) e conferem pacotes RTP, codec negociado, DTMF recebido e códigos de saída. Eles **não** provam que o áudio sai no alto-falante nem que o microfone é captado, e a escolha de dispositivo ALSA só foi testada até o `set_snd_dev` (sem abrir o hardware). A verificação com microfone/fone reais é manual. **Feita em 2026-11-28:** chamada ao ramal 600 com `capture_device`/`playback_device = "pipewire"` no microfone e alto-falantes internos do notebook: a voz foi e voltou, e o áudio do sistema seguiu normal depois. Com `plughw:` (acesso direto) a primeira tentativa não teve eco e o WirePlumber perdeu os nós da placa; a causa exata não foi determinada e não se repetiu usando `pipewire`.

## Fase 3 — Qualidade de áudio

- [x] Investigar a diferença de ruído ALSA × PulseAudio relatada com o Linphone. **Parcial:** o Linphone não está instalado nesta máquina, então não foi possível ver o que ele chama de "ALSA". Achado local: com PipeWire ativo, `hw:`/`plughw:` ficam indisponíveis (placa aberta pelo PipeWire) e abrir direto pode derrubar os nós do WirePlumber; `default`/`pulse`/`pipewire` passam todos pelo PipeWire.
- [x] Cancelamento de eco e supressão de ruído configuráveis: Speex (padrão), WebRTC e WebRTC AEC3 (`[audio]` no `config.toml`, ou `--echo-canceller` / `--noise-suppression` na linha de comando)
- [x] Medição objetiva com sinal sintético (`cargo test -p pjsua --test echo_processing -- --nocapture`)
- [x] **Teste de ouvido** (2026-11-28, fone P3 de celular, ambiente com a voz de outra pessoa ao lado): `webrtc3` pareceu melhor que `speex`; os dois captaram a conversa ao fundo (esperado: supressor de ruído não separa vozes)
- [x] Algoritmo padrão: **webrtc3** (melhor de ouvido e na medição sintética)
- [ ] Medir o ganho automático (`auto_gain`, só WebRTC AEC3): ainda não foi testado
- [x] `echo_tail_ms` e latência: **sem ajuste necessário** (2026-12-03, ninguém reclamou de eco nem de atraso). O `echo_tail_ms` ganhou campo em Configurações → Áudio (padrão 200 ms, o do PJSIP); a latência fica no padrão do PJSIP
- [x] ptime: fica no padrão de 20 ms (2026-12-03, sem problema)
- [ ] Jitter buffer: testar a qualidade numa VPN (áudio picotado ou robótico indicaria ajuste)
- [x] Teste de ouvido com o headset da empresa (Poly Blackwire C3210, microfone com cancelamento de ruído): resultado perfeito, segundo o usuário (2026-12-03)
- [x] ~~Comparar com o Linphone~~: **dispensado** pelo usuário (2026-12-03). O áudio via PipeWire já está funcionando perfeitamente, então a comparação deixou de ser necessária

### Resultados da medição sintética (dB; negativo = reduziu)

Cada cenário roda separado, com fundo contínuo e 4 s de adaptação; voz = rajadas sintéticas.

| Configuração | Ruído constante | Ruído + voz: ruído / voz | Fala de fundo + voz: fundo / voz |
|---|---|---|---|
| Speex (padrão) | -8,3 | -11,4 / -0,2 | -3,5 / +2,0 |
| WebRTC AEC3 + NS | -11,7 | -10,1 / -1,0 | -7,8 / -0,9 |
| WebRTC AEC3 sem NS | 0,0 | 0,1 / 0,0 | 0,2 / 0,0 |
| WebRTC antigo + NS | -6,0 | -5,8 / -1,7 | -5,4 / -2,0 |

Conclusões e limites:

- O **Speex do PJSIP já suprime ruído** (pré-processador com denoise sempre ligado); a flag `noise_suppression` só liga a supressão nos algoritmos WebRTC. A documentação do PJSIP sugere o contrário; vale o que foi medido e lido no código (`echo_speex.c`).
- A "agressividade" do WebRTC antigo controla o **eco**, não o ruído (resultados idênticos nos três níveis).
- A "fala de fundo" sintética (3 vozes com harmônicos regulares) é mais fácil de suprimir do que fala real. **Os números não provam nada sobre pessoas conversando de verdade ao redor.**
- **Hardware pesa mais que software:** a voz de pessoas ao lado só diminui com microfone direcional (headset com haste) ou afastando a fonte; nenhum algoritmo aqui separa vozes.
- Uma primeira versão do experimento, com trechos curtos alternando tipos de sinal, deu resultados muito diferentes: esses supressores se adaptam em segundos. Por isso o experimento usa fundo contínuo; um instrumento mal montado levaria a conclusões erradas.

## Fase 4 — Interface GTK4 (libadwaita)

**Defeito encontrado e corrigido nesta fase:** a primeira versão guardava a senha no chaveiro na thread da janela; com o chaveiro travado (serviço esperando destravar), a interface inteira congelou por mais de um minuto. Agora o chaveiro roda em outra thread com limite de 10 s. Regra: nenhuma chamada que possa bloquear (D-Bus, chaveiro, DNS, disco lento) na thread da interface.

Base testável fora da janela (`alolinux-core`): `Backend` (thread dona da sessão; comandos e eventos por canais, a interface nunca bloqueia) e `CallModel` (máquina de estados da chamada, com 12 testes unitários).

- [x] Janela principal: discador (teclado na tela e digitação + Enter), status do registro, tela de chamada (nome, cronômetro, mudo, teclado DTMF, desligar)
- [x] Chamada recebida: tela com atender/recusar; chamada que chega durante outra recebe 486 (ocupado)
- [x] Avisos curtos na própria janela (encerrada com duração, recusada, perdida, não completada, erros)
- [x] Fechar a janela durante uma chamada desliga a chamada e encerra o programa sem deixar processo
- [x] Teste de fumaça automático da interface (`scripts/ui-smoke.sh`): Xvfb + D-Bus privado + `xdotool`, contra o Asterisk de teste. Cobre discar, DTMF, mudo, desligar, atender, recusar e fechar em chamada, com capturas de tela
- [x] **Notificação do desktop** de chamada recebida, com botões Atender/Recusar (`gio::Notification`). **Verificada no GNOME/Wayland em 2026-11-28**, atendendo pela notificação. Requisito: o GNOME só mostra notificações de apps com um `.desktop` de mesmo id (`io.github.pedrohmartini.SuperAloLinux`); sem ele, a notificação é descartada em silêncio. O arquivo está em `data/`; para desenvolvimento, `scripts/dev-desktop.sh install|remove` instala uma cópia oculta (`NoDisplay=true`) em `~/.local/share/applications`. A instalação definitiva é da Fase 7
- [x] Teste no **Wayland do GNOME** (sessão real do usuário, 2026-11-28): janela, chamada recebida e notificação funcionaram. Ainda não verificado de ouvido: o áudio da chamada pela janela (só o eco 600 pela CLI foi ouvido)
- [x] Toque de chamada para chamadas recebidas: gerador de tom do próprio PJSIP (`pjmedia_tonegen`, sem arquivo de som nem dependência nova) ligado ao dispositivo de reprodução da conta, via `Endpoint::set_ringtone`. Dois toques: "ring-ring" (440+480 Hz) quando não há outra chamada, e dois bipes baixos quando a chamada chega durante uma conversa. Quem decide é o `RingTracker` do `Backend` (testado sem áudio): para na hora ao atender/recusar/desligar ou quando o chamador desiste. Opção `audio.ringtone` (padrão ligada) e interruptor nas configurações. **Testado:** `crates/pjsua/tests/ringtone.rs` mede o sinal chegando ao dispositivo de som (e o silêncio ao parar) com áudio nulo. **Não testado:** ouvir de verdade (volume, timbre, saída no fone × alto-falante) e o smoke da interface com o Asterisk (o Linphone do usuário estava ocupando a UDP 5060). **Dispositivo próprio do toque** (`audio.ringtone_device`, combo "Dispositivo do toque" nas configurações; vazio = "Mesmo da chamada"): o gerador de tom ganha uma saída de som própria (`pjmedia_snd_port`), fora do bridge da chamada, então o toque pode sair no alto-falante do notebook enquanto a conversa fica no fone. Se o nome não resolver, cai no dispositivo da chamada. `crates/pjsua/tests/ringtone_device.rs` (`--ignored`, toca ~2 s de verdade) passou no dispositivo padrão; **Testado pelo usuário** com dois aparelhos (chamada no fone USB Plantronics, toque no alto-falante do notebook), escolhidos pelo nome do PipeWire (`pipewire:NODE=…`). Se o toque "não toca", confira o volume do alto-falante no sistema: o GNOME guarda um por aparelho (as Configurações avisam abaixo de 20% ou no mudo).
- [x] Janela de configurações (menu ☰ ou `Ctrl+,`): conta, dispositivos de áudio (só os utilizáveis; aviso para `hw:`/`plughw:`), eco/ruído, codecs (liga/desliga; a ordem de preferência é fixa, sem arrastar) e rede. Salvar grava o `config.toml` (600) e **reinicia a sessão SIP** sem fechar o programa; bloqueado durante uma chamada. Verificada em X11 virtual; **não verificada no seu Wayland**, e o aviso de hardware direto só tem teste unitário (não havia dispositivo `hw:` livre)
- [x] Senha no chaveiro do sistema (Secret Service, crate `keyring` em Rust puro, sem pacote novo). Ordem de busca: `config.toml` → `ALOLINUX_PASSWORD` → chaveiro. Se o chaveiro falhar ou não responder em 10 s, a senha fica no `config.toml` (600) e o usuário é avisado. `ALOLINUX_KEYRING=off` desliga o chaveiro. **Verificado:** ida e volta no chaveiro REAL do GNOME (teste do core) e o plano B pela interface. **Não verificado:** o caminho feliz "chaveiro responde" pela interface
- [x] Primeira execução sem `config.toml`: as configurações abrem sozinhas (coberto por `scripts/ui-smoke.sh`, cenário E)

## Fase 5 — Recursos de PBX

Dividida em fatias, cada uma testada e commitada.

**5A — Controle de chamada no `pjsua`/CLI** (feito)
- [x] Hold/retomar (`pjsua_call_set_hold` / reinvite UNHOLD); evento de estado de mídia (ativo, em espera por nós, em espera pelo outro lado)
- [x] Transferência **cega** (REFER) e **assistida** (REFER com Replaces); evento com o andamento (`100 Trying` … `200 OK`). Depois de uma transferência confirmada, quem transferiu desliga a própria chamada (`transfer_completed`, regra única usada pela CLI e pelo `Backend`)
- [x] CLI com várias chamadas: `ligar` com chamada ativa põe a atual em espera; `atender` uma segunda chamada põe a atual em espera; `trocar`, `espera`, `retomar`, `transferir`, `transferir-com`, `chamadas`
- [x] E2E com 3 ramais (`hold_and_resume`, `blind_transfer`, `attended_transfer`; o ramal de teste 1003 foi adicionado). A assistida confere no Asterisk que 1002 e 1003 ficaram ligados e o 1001 saiu

**5B — Modelo com várias chamadas** (feito): `CallModel` guarda a lista de chamadas (`current()`, `waiting()`, `held()`, `can_add_call()`), acompanha espera local/remota pelos eventos de mídia; 36 testes no core
**5C — Interface** (feito, testado em X virtual): botões de espera, nova chamada e transferir; aviso de chamada em espera (atender coloca a atual em espera); lista de chamadas em espera com retomar/desligar; diálogo de transferência cega ou assistida (para a chamada em espera). `scripts/ui-smoke.sh` cobre os cenários E (espera/troca) e G (consulta + transferência assistida, conferida no Asterisk). Ainda não verificado no desktop real (Wayland) nem com áudio
**5D — Histórico e favoritos** (feito, testado em X virtual): módulo `store` no core (TOML atômico 0600; histórico de 200 chamadas em `~/.local/share/super-alolinux/history.toml`, favoritos em `favorites.toml` ao lado do `config.toml`; `ALOLINUX_DATA_DIR` desvia a pasta de dados nos testes). A janela ganhou abas Discar/Recentes/Favoritos: ligar de volta, estrela para favoritar, adicionar favorito à mão, limpar histórico. Resultados: recebida, feita, perdida, recusada, sem resposta. Gravação na thread da interface (arquivos de poucos KB). Smoke cobre o histórico (cenário H)
**5G — Cadastro de contatos** (feito, testado em X virtual). Contato = nome, empresa/setor opcional, um ou mais números com rótulo fixo (Ramal, Celular, Fixo, Outro; o primeiro é o principal) e a marca de **favorito** (favorita-se o contato, não o número). Cadastro manual; sem importação nem agenda central por enquanto. Abas: Discar, Recentes, Favoritos, Contatos.
- [x] Cadastro no core (`core::contacts`, testado): `contacts.toml` ao lado do `config.toml` (0600); um número pertence a um só contato; busca sem diferenciar acentos; número exato primeiro, senão os 8 dígitos finais (só se um único contato servir); BLF só dos ramais dos favoritos. O `favorites.toml` antigo é convertido na primeira abertura e vira `favorites.toml.bak`. Arquivo ilegível é preservado: a aba Contatos mostra o erro e nada é gravado
- [x] Aba Contatos (busca, novo, editar, excluir com confirmação) e aba Favoritos refeita (estrela tira só a marca; botão liga para o principal; menu com os outros números). A estrela em Recentes marca o contato ou abre o cadastro preenchido. **Testado** em X virtual (contêiner Ubuntu 26.04 + Asterisk de teste): migração, cadastro, número repetido, ordem dos números, busca, ligar, estado "Livre", exclusão. **Não testado:** desktop real; "Tocando"/"Em chamada" na linha do favorito
- [x] Nome do contato na tela de chamada (também espera, transferência e qualidade), em Recentes, no aviso de fim e na notificação; o histórico continua gravando o nome enviado pelo PBX. "Salvar contato" em Recentes cria um contato ou junta o número a um existente (abre o formulário para conferir). **Testado** em X virtual: juntar a um contato, Recentes, chamada recebida, aviso de recusa. **Não testado:** a notificação do desktop, chamada em espera/transferência/qualidade com nome, "Criar novo contato"
- [x] Sugestões ao digitar na aba Discar (até 3, por nome, empresa ou parte do número; começo antes do meio, favoritos primeiro). Clicar preenche o campo, o botão liga; com um nome digitado, o primeiro Enter preenche o número e o segundo liga. As sugestões ocupam o espaço acima do campo, para o teclado não se mover. **Testado** em X virtual: busca por nome, as 3 linhas, clique, Enter duas vezes até a chamada. **Não testado:** o botão ☎ da sugestão, busca por número na tela (só no teste unitário) e janela mais baixa que o padrão (a lista rola)

**5E — BLF (estado dos ramais) e MWI (caixa postal)** ✅
- BLF: cada favorito vira uma assinatura SIP `dialog` (dialog-info). A lista de Favoritos mostra uma bolinha e o texto "Livre", "Tocando" ou "Em chamada". O app reassina sozinho ao registrar e quando os favoritos mudam. CLI: `--watch <ramal>` e o comando `monitorar`.
- MWI: o NOTIFY `message-summary` vira o aviso "Novo recado na caixa postal" e um botão "Caixa postal • N novas" na tela de discagem, que liga para `*97`. O botão só aparece quando há recado novo.
- O Asterisk de teste ganhou `hint` para 1001–1003, caixas postais (`voicemail.conf`, `modules.conf` para carregar o app_voicemail de arquivos), o ramal 700 (deixa recado no 1001) e `*97`.
- Limitações:
  - O pjsua só admite uma assinatura por contato, então não dá para assinar `presence` junto: ramal não registrado aparece como "Livre" (sem "Offline").
  - A faixa de "Tocando" não está no teste automático (o auto-atender é rápido demais). Está só coberta no mapeamento unitário.
  - O número de acesso à caixa postal (`*97`) é fixo no código.
**5F — Validação final contra um FreePBX real em VM KVM** (em andamento)

FreePBX 17 (ISO oficial, Debian 12, Asterisk 22) em VM KVM com rede NAT padrão do libvirt (192.168.122.x; bridge não funciona em placa Wi-Fi). Ramais de teste 2001 e 2002 criados pelo painel (Conectividade → Ramais → Add New SIP [chan_pjsip]); credenciais só no `.env` local (fora do git); `freepbx.local.toml` sem senha.
- [x] Registro do ramal (`200 OK`, UDP)
- [x] Chamada 2001 → 2002, com RTP nos dois sentidos (~200 pacotes em 4 s, sem perda), com G722, PCMA e PCMU. **Testado só com áudio nulo**, sem ouvir voz de verdade
- [x] Opus: vem desligado no FreePBX (`488 Not Acceptable Here`); habilitado em Configurações → Asterisk SIP Settings → Audio Codecs (ordem `opus, g722, alaw, ulaw`, sem gsm/g726) + Apply Config. Depois disso, com a lista completa oferecida, o FreePBX negocia `opus/48000` (~196 pacotes em 4 s, sem perda). Antes, com a ordem padrão dele, escolhia PCMU
- [x] Hold e retomar: o console confirma, o áudio volta e o RTP flui nos dois sentidos depois de retomar (~150 pacotes em 3 s)
- [x] DTMF (RFC 2833): `123*#` chega inteiro e na ordem ao outro ramal
- [x] Transferência cega: 2001 → 2002 e transferência de 2002 para `*43` (eco). O FreePBX aceitou o REFER e o progresso foi `Accepted → Trying → Ringing → 200 OK (final)`; quem transferiu desligou sozinho. Com **dois** ramais; ainda sem um terceiro humano do outro lado
- [x] Transferência assistida (2001 fala com 2002, consulta 2003, `transferir-com`): o FreePBX aceitou o REFER (`200 OK (final)`), o 2001 saiu e 2002 e 2003 ficaram ligados entre si, com RTP nos dois sentidos (opus/48000)
- [x] Transferência cega entre três ramais (2002 liga para 2001, que transfere para 2003): 2003 atende, 2002 segue na chamada (agora com o 2003) e o RTP flui (opus/48000)
- [ ] O que o outro lado mostra ao receber hold: o log do CLI não mostra nada (e não verificamos com telefone real)
- [x] BLF (`--watch`): o FreePBX cria os hints dos ramais sozinho; a sequência vista foi `livre → tocando → em chamada → livre`
- [x] Caixa postal: com o voicemail ligado no ramal (Ramais → aba "Correio de Voz" → Enable = Yes + Apply Config; vem desligado por padrão), `*2001` atende, o recado é gravado e o 2001 recebe o aviso MWI (`0 nova(s)` → `1 nova(s), 0 antiga(s) (há recados)`). O `*97` também atende
- [ ] Áudio real com headset e supressão de ruído

Notas do que se aprendeu na 5A:
- Pedir a transferência milissegundos depois de atender faz o Asterisk responder `400/500`: ele ainda está montando a ponte entre as pernas (o REFER é aceito com `202` antes de o outro lado confirmar). Nenhuma pessoa faz isso, mas um teste automático precisa esperar o outro lado confirmar. Registrado no próprio teste.
- Processos de teste mortos sem desligar deixam canais pendurados no Asterisk. O servidor de teste agora tem `rtp_timeout=20` (limpa sozinho) e cada teste e2e limpa o Asterisk antes e depois.
- **Ainda não testado:** o que o outro lado (um telefone real) mostra ao receber hold; com `moh_passthrough=no` (padrão do Asterisk de teste) o 1002 não é avisado do hold, só ouve música de espera.

## Fase 6 — Rede e segurança

- [x] TCP e TLS (5061) com validação de certificado. `transport = "tcp"` ou `"tls"` na conta; no TLS, `[network] tls_verify` (padrão: ligado) e `tls_ca_file` (CA da empresa; vazio = CAs do sistema). A janela de Configurações ganhou a opção TLS, a chave de validação e o campo da CA. Sem porta no servidor, o TLS usa a 5061.
  - **Bug achado e corrigido:** TCP e TLS nunca tinham funcionado de verdade. Depois de registrar, o pjsua assinava o aviso de caixa postal (MWI) por **UDP** (a URI não diz o transporte), e como só existia o transporte TCP/TLS o PJSIP caía numa asserção interna (`pjsip_dlg_dec_lock`) e derrubava o processo. A conta agora fica presa ao transporte criado (`transport_id`).
  - **Testado** (Asterisk do Docker, `docker/gen-certs.sh` gera CA e certificados de teste): TCP e TLS registram e completam chamada com RTP nos dois sentidos; TLS **recusa** CA desconhecida e certificado de **outro nome** (`PJSIP_TLS_ECERTVERIF`, então o nome do servidor é conferido); `tls_verify = false` aceita ambos. UDP segue passando em todos os 14 testes e2e.
  - **Não testado:** TCP/TLS no FreePBX real (vêm desligados; ligar em Configurações → Asterisk SIP Settings → aba Chan PJSIP) e a CA do sistema contra um certificado público de verdade (Let's Encrypt).
- [x] SRTP (SDES). `[account] srtp = "off" | "optional" | "required"` (padrão: `off`); a janela de Configurações tem o seletor. **Exige `transport = "tls"`**: as chaves viajam no SDP, então a config recusa SRTP em UDP/TCP com uma mensagem clara em vez de cair em silêncio para áudio aberto. O comando `stats` mostra `srtp=<cifra>` (ex.: `AES_CM_128_HMAC_SHA1_80`) ou `srtp=não`, lido do estado **ativo** da mídia, não só do pedido.
  - **Achado:** o pjsua só considera a sinalização segura se a URI de destino tiver `;transport=tls` ou se o primeiro Route da conta for TLS; senão recusa o SRTP com `PJSIP_ESESSIONINSECURE`, mesmo em TLS. Por isso contas TLS agora têm um proxy de saída `sip:servidor;transport=tls;lr`.
  - **Testado** (Asterisk do Docker, ramais 1101/1102 com `media_encryption=sdes`): obrigatório → chamada completa com SRTP ativo e RTP nos dois sentidos (com o `600` e entre 1101 e 1102); obrigatório contra ramal sem SRTP → recusada (`488`), nunca com áudio aberto; opcional contra ramal sem SRTP → segue aberta e o `stats` diz `srtp=não`. Os 18 testes e2e e o smoke da interface passam; UDP no FreePBX real segue OK.
  - **Não testado:** SRTP no FreePBX real (precisa de TLS ligado lá e, no ramal, Avançado → Media Encryption = SRTP via SDES); o caso de o servidor responder áudio aberto a uma oferta cifrada (o Asterisk não faz isso, então a checagem do próprio pjsua não foi exercitada); DTLS-SRTP (só SDES); a interface não mostra um cadeado na chamada (só o `stats` do CLI).
- [x] STUN/ICE, `rport`, keep-alive. `[network] stun_server` (`host[:porta]`) e `ice` (padrão: desligados; a janela de Configurações tem os dois campos). O keep-alive já existia (`keepalive_secs`, 15 s).
  - **STUN** com `stun_ignore_failure`: um STUN fora do ar não impede de registrar nem de ligar.
  - **`rport` e reescrita de NAT:** o `rport` já ia no Via por padrão do PJSIP; agora Contact, Via e SDP também são reescritos com o endereço que o servidor viu (`allow_*_rewrite`). Conferido no log: o Via saiu com `192.168.89.106` e passou a `127.0.0.1` depois da resposta do servidor.
  - **Bug achado:** com ICE ligado, o pjsua oferecia um **IPv6 link-local (`fe80::`)** como endereço principal do áudio (`c=`), que nenhum PBX alcança. A mídia da conta agora é só IPv4 (sem ICE nunca aconteceu).
  - **Testado** (Asterisk do Docker, agora com `ice_support=yes`; STUN falso em UDP local dentro do teste): o pjsua consulta o STUN; STUN morto não atrapalha; chamada com ICE tem RTP nos dois sentidos, e o SDP leva `a=candidate` com `c=IP4`. Os 22 testes e2e passam.
  - **Não testado:** NAT de verdade (todo o teste foi em `localhost`/LAN); STUN público; ICE contra o FreePBX real; TURN (não está nos planos: a empresa usa o PBX na LAN ou VPN).
- [x] Reconexão automática (queda de rede, suspensão do notebook). Política pura em `core::reconnect` (testada sem rede) + uma thread vigia dentro da `Session` (vale para o CLI e para a janela). Espera crescente de 2, 5, 10, 20, 30 e 60 s (com um jitter por processo), recomeçando do zero quando a rede volta. **Nunca reenvia depois de `401/403/404`** (senha errada ou ramal inexistente): cada tentativa conta para o fail2ban do FreePBX, que bloquearia o IP de todos atrás do mesmo NAT. O estado aparece na janela ("Sem conexão. Nova tentativa em 5 s", "A rede mudou. Reconectando…", "Voltou da suspensão. Reconectando…") e no CLI (`[registro] reconectando ...`).
  - **Como detecta:** TCP/TLS: o próprio PJSIP percebe a conexão caída (o retry dele ficou ligado só como detector: 1 s depois da queda; o ritmo das tentativas é nosso). Suspensão: o relógio de parede anda mais que o monotônico (o do Linux não conta o tempo suspenso). Troca de rede: muda o IP de saída para o servidor, ou a rota volta depois de sumir. Sem dependência de NetworkManager/D-Bus.
  - **Bug achado:** com o retry do pjsua em 0 (a primeira ideia) o programa ficava "registrado" com a conexão TCP morta, sem avisar. Com o padrão (300 s) ele percebia mas só tentava de novo 5 minutos depois.
  - **Testado** (Asterisk do Docker): TCP: o servidor para e volta e ele registra sozinho (`503` → esperas de 2, 5, 10 s → `200`); com o PJSIP real, suspensão e troca de rede (sonda injetada) disparam um REGISTER novo e informam a causa; senha errada é enviada **uma só vez**, mesmo com a "rede" mudando duas vezes; a decisão (espera, limites, suspensão, IP) tem testes unitários. Os 19 e2e do CLI, os testes do núcleo e o smoke da interface passam; UDP no FreePBX real segue OK.
  - **Limites e não testado:** (1) **UDP**: se o servidor some sem o IP mudar, o cliente só percebe no próximo refresh do registro (até 5 min). Reiniciar o Asterisk é inofensivo (ele guarda o contato; a chamada para o ramal funcionou depois do reinício). (2) **Suspensão e troca de IP reais** não foram provocadas (precisaria de root/suspender o notebook): só a sonda injetada e os testes da decisão. (3) **Chamada em andamento** durante a queda não é tratada (a mídia pode ficar muda até o servidor derrubar por falta de RTP). (4) Reconexão contra o **FreePBX real reiniciando**: não testada (sem SSH). (5) Um registro no FreePBX real não respondeu em 30 s numa execução e não se repetiu em 15 seguidas (causa não achada).

## Fase 7 — Integração e distribuição

- [x] Handler de URI `tel:`, `callto:`, `sip:` e `sips:`: o `.desktop` declara os `x-scheme-handler/*` e usa `Exec=... %u`; a janela é `HANDLES_OPEN` e, com o programa já aberto, o GApplication entrega o link à instância existente (D-Bus). O destino é interpretado por `core::uri::parse_dial_target` (pura, testada: tira separadores do `tel:`, parâmetros e cabeçalhos do `sip:`). **Decisão:** o link só preenche o campo de discagem, não liga sozinho (um link de página web não deve iniciar chamada sem o usuário ver). **Testado** em X virtual: com a janela aberta, `super-alolinux tel:...` preenche o campo sem abrir segunda instância. **Não testado:** clique em link de um navegador real e `xdg-mime default` (o `.deb` só instala o `.desktop`; falta rodar `update-desktop-database`/escolher o app padrão no desktop).
- [x] Segundo plano, ícone de bandeja e inicialização com a sessão (`crates/ui/src/background.rs`). `[ui] background` (padrão: ligado): fechar a janela só a **esconde** (`window.set_visible(false)` + `app.hold()`); o registro SIP e as chamadas continuam, e uma chamada recebida mostra a janela e a notificação. Fechar com chamada ativa **não desliga** (avisa por notificação); "Sair" (menu da janela, Ctrl+Q, ou bandeja) desliga as chamadas e encerra. `ui.background = false` volta ao comportamento antigo (fechar = sair). `[ui] autostart` grava `~/.config/autostart/<app-id>.desktop` com `Exec=... --background` (inicia escondido; um segundo `super-alolinux` mostra a janela); as duas opções estão em Configurações → Janela.
  - **Bandeja:** StatusNotifierItem via `ksni` (zbus + async-io, thread própria; clique = abrir, menu = estado/Abrir/Sair). `assume_sni_available`: sem o *watcher* o aplicativo funciona igual e o ícone aparece quando a extensão for ligada. **Ubuntu 24.04/26.04 já vêm com a extensão AppIndicator ligada; Debian/GNOME puro precisa de `gnome-shell-extension-appindicator` **instalada e ligada** (`gnome-extensions enable ubuntu-appindicators@ubuntu.com`; o pacote do Debian não a liga sozinho, e o UUID é o do Ubuntu).** KDE e outros têm bandeja nativa.
  - **A lista "Aplicativos em segundo plano" do menu do GNOME NÃO mostra este app** (testado no GNOME 51 / xdg-desktop-portal 1.22, instalado por `.deb`): `org.freedesktop.background.Monitor.BackgroundApps` fica `[]` com o app escondido, mesmo registrando o ID (`host.portal.Registry.Register`) e chamando `RequestBackground`. Ela só lista apps Flatpak, e `SetStatus` responde `NotAllowed: Only sandboxed applications can set background status`. Por isso o código do portal (`ashpd`) foi removido. **Sem Flatpak, o caminho é a bandeja.**
  - **Testado** (`scripts/background-smoke.sh`, X virtual + D-Bus privado + Asterisk): fechar esconde e mantém o registro; chamada recebida traz a janela de volta; ícone na bandeja com o menu Abrir/Sair (lido por D-Bus); Sair encerra; `--background` inicia sem janela; segunda execução mostra a janela; `ui.background=false` encerra ao fechar; autostart gravado. O `ui-smoke.sh` agora usa `background = false` nas configs dele.
  - **Não testado / não sei:** (1) Ubuntu 24.04/26.04 e a lista do GNOME: ver acima (não vale esperar por ela). (2) O **ícone visto de verdade** na barra (sem a extensão AppIndicator nesta máquina; só o D-Bus foi conferido). (3) Clique no ícone e no menu **da bandeja** com o mouse (as ações usam o mesmo caminho do `app.quit` e do `present`, testados). (4) Wayland: o `present()` de uma janela escondida pode ser contido pelo compositor (aparece como notificação "está pronto"); a notificação de chamada com "Atender/Recusar" funciona de qualquer jeito. (5) Ubuntu 24.04/26.04: só o build; o `.deb` precisa ser regerado e `scripts/test-deb.sh` rodado.
- [x] Pacote `.deb` (amd64) (scripts substituídos, ver o item seguinte): `scripts/build-deb.sh` gera `dist/super-alolinux_<versão>_amd64.deb` (3,2 MB) compilando num container **Ubuntu 24.04** (a distro-alvo mais antiga: um binário feito numa glibc mais nova não roda numa mais velha). Instala `super-alolinux` (janela) e `alolinux` (CLI), o `.desktop`, o ícone e um LEIAME. As dependências de biblioteca vêm do `dpkg-shlibdeps`; recomenda `pipewire-alsa` e um chaveiro. **Testado** (`scripts/test-deb.sh`): instala, abre a janela em X virtual e remove sem sobras em Ubuntu 24.04, 26.04 e Debian testing. **Não testado:** em um desktop real de colega (GNOME/KDE), o ícone no menu, e o chaveiro. O e-mail do mantenedor no pacote é um marcador (`pedro@invalid.example`). Flatpak, handler `sip:`/`tel:`, bandeja e início com a sessão ficam de fora (decisão: só o `.deb`).
- [x] Empacotamento padronizado (igual ao do Super RDP): um único `./gerar-deb.sh`, que substituiu `build-deb.sh`, `pack-deb.sh`, `install-local.sh` e `test-deb.sh`. **Testado** em 2026-11-30: pacote aprovado em Ubuntu 24.04 e 26.04, Mint 22.3, Debian 13 e testing (containers).
- [x] Medidor de nível do microfone nas configurações ("Nível do microfone" + botão "Testar"): `Endpoint::start_mic_monitor` abre o microfone escolhido num `pjmedia_snd_port` próprio (dá para testar uma escolha antes de salvar) e o `Backend` envia `MicLevel` a cada 60 ms. Escala em dB (-60 a 0). Exige a sessão ativa (precisa do pjsua iniciado) e não funciona durante chamada; termina ao fechar a janela. **Testado:** `crates/pjsua/tests/mic_monitor.rs` (`--ignored`) com o microfone real, que registrou sinal (pico 0,93). **Não testado:** a barra animando na janela com voz, e dispositivos `hw:` ocupados pelo PipeWire. **Ganho do microfone** (`audio.mic_gain`, % de 0 a 200, padrão 100; slider "Ganho do microfone" acima da barra): ajusta o nível do slot 0 do bridge (`pjsua_conf_adjust_rx_level`, junto com o mudo: mudo sempre vence), vale na hora enquanto a janela está aberta, a barra do teste mostra o efeito, e Cancelar volta ao valor salvo. 200% = +6 dB (limite do bridge). **Na tela da chamada** (abaixo dos botões) há dois controles: ganho do microfone e **volume do fone** (`audio.speaker_volume`, % de 0 a 200, no `pjsua_conf_adjust_tx_level` do slot 0); valem na hora e são gravados no `config.toml` 1 s depois do último ajuste (em outra thread). Cada controle tem uma **barra de nível** (a mesma da tela de configurações: azul até 60 %, amarelo até 85 %, vermelho acima; a barra inteira muda de cor) ao lado: microfone (já com ganho e mudo) e fone (com o volume), lidas do slot 0 do bridge (`pjsua_conf_get_signal_level`) a cada ~60 ms durante a chamada. Layout e cores vistos em captura (com níveis forçados); **não visto** com áudio real, porque o teste de chamada usa áudio nulo, sem sinal. A escala vem do bridge (0-255, tipo μ-law), então os limites de cor podem precisar de ajuste ao ouvir. **Atenção:** o `scripts/ui-smoke.sh` clica por coordenadas e ficou desatualizado com o novo layout (rodapé da conta, controles da chamada, janela mais alta): a chamada completa, mas vários passos falham por clicar fora do lugar; precisa recalibrar as coordenadas. É ganho digital simples: amplifica também ruído e pode saturar (o ganho automático do WebRTC segue separado).
- [x] Documentação de instalação e configuração para os colegas da empresa: [docs/GUIA-DO-USUARIO.md](docs/GUIA-DO-USUARIO.md).

## Fase 8 — Plugins

Base para integrações (a primeira prevista: sistema de chamados) sem mexer na função de ligar. **A integração com os chamados ainda não será desenvolvida** (o sistema não está pronto) e segue em aberto se ela ficará em um plugin ou no servidor (no servidor há um registro só por ligação, mesmo com fila, transferência ou PC desligado). Formato e uso: [docs/PLUGINS.md](docs/PLUGINS.md).

- [x] Protocolo e execução no core (`core::plugins`): plugin = pasta com `plugin.toml` + executável, processo separado que recebe uma linha JSON por evento (`hello`, `call_started`, `call_answered`, `call_ended`); só recebe, não controla chamadas. `CallFeed` (puro) deriva os eventos do `CallModel`; `PluginHost` (thread própria, fila de 256 por plugin) instala, remove, liga, desliga e encerra. Plugin novo entra desligado; `ALOLINUX_PASSWORD` é retirada do ambiente dele.
- [x] Plugin de exemplo (`examples/plugins/registro-ligacoes`) e teste com o Asterisk (`backend_e2e`: `example_plugin_records_a_real_call`).
- [x] Tela Menu → Plugins (`ui/src/app/plugins.rs`).
- **Testado** em 2026-12-01: testes unitários (plugin travado, que encerra, sem permissão de execução, links na pasta, manifesto inválido); Asterisk do Docker; janela em X virtual num container Ubuntu 24.04 (ligar o plugin, recusar uma chamada, atender outra e sair no meio dela, remover, adicionar pela escolha de pasta).
- **Não testado:** desktop real (GNOME/KDE, seletor de pasta pelo portal), FreePBX real, o pacote `.deb` com plugins. O CLI não executa plugins. O exemplo não vai no `.deb`.

## Gravação de chamadas (feito)

Botão **REC** na tela da chamada (só habilita com a chamada atendida). Gravador WAV do pjsua: microfone (slot 0, já com ganho e mudo) e chamada ligados à mesma porta, 16 kHz mono 16 bits (cerca de 1,9 MB por minuto). Arquivo `AAAA-MM-DD_HH-MM-SS_<número>.wav` (0600, nunca sobrescreve) em `<Músicas>/Super AloLinux` (`ALOLINUX_RECORDINGS_DIR` desvia nos testes).

- A gravação é por chamada. Em espera (nossa), o microfone e a chamada saem do gravador, para uma consulta em paralelo não entrar no arquivo; volta ao retomar. Termina ao desligar ou ao sair do programa.
- **Limitações:** o cabeçalho do WAV só é preenchido ao terminar; se o processo for morto (queda, `kill`, desligar a sessão), o arquivo fica com o cabeçalho incompleto. A CLI não grava. Não há aviso sonoro ao outro lado: informar a gravação é responsabilidade de quem grava.
- **Testado:** Asterisk do Docker (`backend_e2e`: gravar, espera e retomada, desligar; sair no meio da chamada com áudio do ramal 601).
- **Não testado:** microfone real; ouvir o arquivo; FreePBX real.

## Monitoramento de desempenho (feito)

Como no super-rdp, mas para voz: o ícone de sinal na barra de título aparece durante a conversa (cor e ícone pela nota); o clique abre um gráfico dos últimos 5 minutos (latência, jitter, perda) e o resumo (latência atual/média/mín-máx, jitter, perda, MOS, codec, criptografia). Ao desligar, o aviso inclui "qualidade boa, perda 0,2 %".
- **Como mede:** a cada 2 s o `Backend` lê as estatísticas RTCP do pjsua (RTT, jitter, perda nos dois sentidos). A conta fica em `core::quality` (estado puro, testado): perda **por intervalo** (os contadores do RTCP são acumulados), nota MOS pelo modelo E da ITU-T G.107 simplificado (atraso e perda; a mesma conta para todos os codecs, então para o Opus é conservadora), situação pela **média dos últimos 30 s** (um pico isolado não derruba a nota) e a causa principal (perda, latência ou jitter).
- **Aviso do Wi-Fi** (`core::wifi`, rodando em outra thread): se a economia de energia do rádio está ligada, a janela explica e mostra o comando para desligar. O programa nunca altera a rede.
- **Achado:** a primeira leitura de jitter do pjsua vem absurda (23 568 ms numa chamada local; o estimador do RFC 3550 parte de um valor arbitrário). Ela é descartada como aquecimento.
- **Testado:** 18 testes unitários da qualidade e do Wi-Fi; o `Backend` contra o Asterisk (leituras chegam, nota "excelente" em localhost, resumo depois de desligar); o smoke da interface.
- **Não testado:** a janela de detalhes **não foi vista na tela** (o smoke não a abre; confira o gráfico e as cores); a nota com perda ou latência **reais** (só valores sintéticos); o aviso do Wi-Fi num notebook.
- **Intermitência no smoke:** em uma execução, "a interface encerrou" falhou (fechar a janela durante a chamada demorou 22 s); numa segunda, o Asterisk de teste parou sozinho (desligamento limpo) e derrubou duas checagens. Não repetiu com o Asterisk recém-iniciado (1,1 s). Causa não achada; se voltar, desconfie primeiro do estado do Asterisk.

## Registro de eventos (feito)

Diagnóstico de chamadas que não completam. `core::eventlog` descreve comandos e eventos em texto (puro, testado); o `Backend` grava em `eventos.log` (0600, gira em 1 MB); a janela (Menu → "Registro de eventos"; própria, redimensionável e com maximizar) lê o arquivo em outra thread.

- Motivação: em 2026-12-01 várias ligações externas não completaram e o PBX tocou uma mensagem em inglês (o mesmo no Linphone); o histórico não guarda o motivo.
- **Limitações:** só o código e o texto SIP finais; o cabeçalho `Reason` (causa Q.850 do tronco) não é lido; a CLI não grava o arquivo.
- **Testado:** testes unitários; Asterisk do Docker (`backend_e2e`: número inexistente e chamada de eco); a janela vista num X virtual em container Ubuntu 26.04.
- **Não testado:** áudio antes do atendimento (183) contra um servidor real (só unitário); botões Atualizar e Copiar; as checagens novas do `ui-smoke.sh` (faltam `Xvfb` e `xdotool` na máquina); FreePBX real.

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
