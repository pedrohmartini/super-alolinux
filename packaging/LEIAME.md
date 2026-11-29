# Super AloLinux

Telefone SIP para os ramais do FreePBX da empresa.

## Primeiro uso

1. Abra **Super AloLinux** no menu de aplicativos (ou rode `super-alolinux`).
2. Na primeira vez a janela de **Configurações** abre sozinha. Preencha:
   - **Servidor**: o endereço do FreePBX (ex.: `pbx.empresa.local`);
   - **Ramal** e **senha** do seu ramal. A senha vai para o chaveiro do sistema
     (GNOME Keyring ou KWallet), não para o arquivo de configuração.
3. Salve. O indicador no topo muda para *Registrado* quando o ramal conecta.

A configuração fica em `~/.config/super-alolinux/config.toml`.

## Áudio

Em **Configurações → Áudio** escolha o microfone e o alto-falante (ou o fone USB).
`pipewire` e `default` passam pelo servidor de som do sistema; `plughw:` fala direto
com o hardware, mas só funciona se nenhum outro programa estiver usando a placa.

## Durante a chamada

O ícone de sinal na barra de título mostra a qualidade do áudio; clique nele para ver
latência, jitter e perda de pacotes. Se o Wi-Fi estiver com economia de energia ligada, a
janela avisa e mostra o comando para desligar.

## Linha de comando

`alolinux run --call 1002` liga direto para um ramal; `alolinux --help` mostra o resto.
