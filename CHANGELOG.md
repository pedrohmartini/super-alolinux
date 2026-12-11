# Changelog

Versionamento [SemVer](https://semver.org/lang/pt-BR/) com `0.`: **MINOR** para funcionalidade
nova, **PATCH** para correção e ajuste de texto/layout. A versão fica no `Cargo.toml`; cada
release ganha a tag `vX.Y.Z` (veja `empacotamento/bump-versao.sh`).

## [0.6.1] — 2026-12-11

- Durante a chamada, dá para digitar os tons pelo teclado do computador (`0`–`9`, `*` e `#`,
  inclusive no teclado numérico): o botão correspondente é acionado na tela.
- O teclado da chamada é liberado assim que o servidor começa a falar, mesmo antes de a
  ligação ser atendida. Resolve a URA que pede um código ou `#` para completar a ligação
  enquanto a tela ainda mostra "Tocando…".

## [0.6.0] — 2026-12-04

- Telefone colado no campo de discagem (de um site, por exemplo) fica só com os dígitos:
  `(11) 3000-0000` vira `1130000000`, e `Tel: +55 11 3000-0000` também é aproveitado. Vale
  também para o que for digitado com parênteses, espaços ou traços, nas transferências e na CLI.
- Prefixo para ligações externas (Configurações → Conta → Discagem, ou `[dial]` no
  `config.toml`): com `0`, o programa acrescenta o prefixo a todo número que não for ramal
  (ramal = exatamente 4 dígitos, configurável), inclusive 0800 e emergência. Se o prefixo
  já foi digitado por costume, não é repetido; o `+55` sai sozinho. Embaixo do campo aparece
  "Será discado: 0 …". O histórico e os contatos continuam com o número sem prefixo.

## [0.5.1] — 2026-12-03

- Sobre: o diálogo mostra o logo do programa acima do nome.

## [0.5.0] — 2026-12-03

- Volume do toque de chamada (Configurações → Áudio → Toque), de 0 a 200%, com botão
  **Testar** para ouvir antes de salvar. Também em `config.toml`: `audio.ringtone_volume`.
- Dispositivos de áudio: com PipeWire, cada aparelho aparece pelo nome (ex.: "Áudio interno
  Estéreo analógico", "Plantronics Blackwire 3210 Series") na entrada, na saída e no
  **Dispositivo do toque**. Assim dá para deixar a chamada no fone e o toque sempre no
  alto-falante do notebook. Um aparelho escolhido que estiver desconectado cede lugar ao
  padrão do sistema, sem impedir o programa de iniciar.
- Aviso em Configurações → Áudio → Dispositivos quando o aparelho onde o toque vai tocar
  está no mudo ou abaixo de 20% de volume nas configurações de som do sistema (o GNOME guarda
  um volume para cada aparelho: o alto-falante pode ficar baixo enquanto se usa o fone).
- Com PipeWire, a lista curta de dispositivos mostra só esses aparelhos; os nomes do ALSA
  (`pipewire`, `default`, `hw:`…) ficam em "Mostrar todos os dispositivos". Os filtros dos
  plugins do ALSA (`speex`, `upmix`, `vdownmix`, `jack`, `oss`…) não aparecem mais em lista
  nenhuma: não servem para chamadas e o `speex` se confundia com o cancelamento de eco.
- Duração do eco (Configurações → Áudio → Microfone): quanto eco o cancelador apaga, de 50 a
  800 ms (padrão 200). Fica desabilitada com o cancelamento de eco desligado.
- Contatos e favoritos: num contato com mais de um telefone, o botão de ligar abre uma lista
  para escolher o número (com o estado do ramal, quando conhecido). A setinha "Outros
  números" ao lado saiu; com um telefone só, o botão liga direto como antes.
- Avisos informativos (chamada encerrada, perdida ou que não completou, chamada transferida,
  recado novo, gravação salva) não aparecem mais por cima dos botões da janela. Com a janela
  escondida na bandeja ou minimizada, viram notificação do sistema. Erros e respostas a um
  clique (ex.: "Não é possível ligar agora") continuam aparecendo na janela.
- Configurações organizadas em abas (**Conta**, **Áudio**, **Codecs**, **Rede** e **Janela**)
  abaixo do cabeçalho, no mesmo estilo do Super RDP, em vez de uma lista única e comprida.
  Áudio e Rede ganharam subgrupos (Dispositivos, Microfone, Toque; Conexão, TLS, NAT).
- "Ganho automático do microfone": a legenda deixou de dizer "Ainda não medido".
- Supressão de ruído e ganho automático ficam desabilitados quando o cancelamento de eco
  escolhido não os suporta (ruído: só WebRTC e WebRTC AEC3; ganho: só WebRTC AEC3).
- Correção: "Padrão do sistema" na entrada e na saída não funcionava em alguns computadores.
  O programa usava o primeiro dispositivo da lista do ALSA, que podia ser um plugin ligado
  direto ao hardware (ex.: `lavrate`) e brigar com o PipeWire. Agora usa o `default` do
  sistema, que segue o aparelho escolhido nas Configurações do GNOME.
- Bandeja: abrir a janela pelo ícone (clique ou menu "Abrir") ou sair pelo menu "Sair" não
  deixa mais o cursor do mouse com o símbolo de "ocupado" por vários segundos.

## [0.4.1] — 2026-12-02

- Recentes: o botão de ligar não liga mais na hora. Ele abre a aba **Discar** com o número
  já preenchido, para conferir (ou editar) e confirmar com Enter ou o botão Ligar.

## [0.4.0] — 2026-12-01

- Registro de eventos (Menu → "Registro de eventos"): mostra, com data e hora, o registro do
  ramal e o andamento de cada chamada, com o código e o motivo devolvidos pelo servidor
  (ex.: `503 Service Unavailable`) e quando o PBX toca uma mensagem antes do atendimento.
  Abre em janela própria, que pode ser maximizada, com botão para copiar tudo. Senhas e
  tons do teclado não são anotados.

## [0.3.0] — 2026-12-01

- Gravação de chamadas: botão **REC** na tela da chamada. O arquivo WAV (você e o outro lado
  misturados) vai para a pasta `Super AloLinux` dentro de Músicas; Menu → "Abrir pasta de
  gravações". A gravação termina com a chamada e pausa enquanto ela está em espera.

## [0.2.0] — 2026-12-01

- Plugins (Menu → Plugins): adicionar, remover, ligar e desligar programas que recebem os
  eventos das ligações, para integrações com outros sistemas. As ligações não dependem deles.
  Como criar um: `docs/PLUGINS.md`; exemplo em `examples/plugins/registro-ligacoes`.

## [0.1.1] — 2026-11-30

Início do changelog. As versões anteriores não foram registradas aqui; consulte o `git log`.
