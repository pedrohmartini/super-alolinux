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

Em **Configurações → Áudio → Dispositivos** escolha o microfone e o alto-falante pelo nome
do aparelho (ex.: o fone USB). "Padrão do sistema" segue o que estiver escolhido nas
Configurações de Som. O **Dispositivo do toque** pode ser outro, por exemplo o alto-falante
do notebook, para ouvir a chamada chegar mesmo sem o fone. Se aparecer o aviso de volume
baixo ou mudo, suba o volume daquele aparelho nas Configurações de Som do sistema.

## Segundo plano e bandeja

Fechar a janela **não encerra** o aplicativo: ele continua registrado e recebendo chamadas
(a janela e uma notificação aparecem quando alguém liga). Para sair de verdade use
**Sair** no menu da janela (Ctrl+Q) ou no ícone da bandeja. Em **Configurações → Janela**
dá para desligar isso ou iniciar o aplicativo junto com a sessão (já escondido).

O menu de sistema do GNOME (o do Wi-Fi/volume) **não** lista este aplicativo: essa lista só mostra Flatpak. O acesso é pelo ícone da bandeja, que aparece no Ubuntu (a extensão AppIndicator já vem ligada) e no KDE.
No GNOME puro (Debian) instale `gnome-shell-extension-appindicator` **e ligue-a** (instalar
não basta): `gnome-extensions enable ubuntu-appindicators@ubuntu.com` ou o aplicativo *Extensões*; sem ela o aplicativo funciona igual, só sem o ícone (abra-o de novo
pelo menu de aplicativos para trazer a janela de volta).

## Durante a chamada

O ícone de sinal na barra de título mostra a qualidade do áudio; clique nele para ver
latência, jitter e perda de pacotes. Se o Wi-Fi estiver com economia de energia ligada, a
janela avisa e mostra o comando para desligar.

## Linha de comando

`alolinux run --call 1002` liga direto para um ramal; `alolinux --help` mostra o resto.
