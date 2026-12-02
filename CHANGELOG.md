# Changelog

Versionamento [SemVer](https://semver.org/lang/pt-BR/) com `0.`: **MINOR** para funcionalidade
nova, **PATCH** para correção e ajuste de texto/layout. A versão fica no `Cargo.toml`; cada
release ganha a tag `vX.Y.Z` (veja `empacotamento/bump-versao.sh`).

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
