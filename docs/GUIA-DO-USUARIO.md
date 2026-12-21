# Super AloLinux: guia de instalação e uso

O Super AloLinux é o telefone do computador: com ele você usa o seu ramal do PABX da
empresa (FreePBX) para ligar e atender pelo notebook, com fone de ouvido.

Funciona no Ubuntu 24.04 e 26.04, no Linux Mint 22 e no Debian 13.

## 1. Antes de começar

Peça ao responsável pelo PABX:

- o **endereço do servidor** (ex.: `pbx.empresa.local`);
- o número do seu **ramal** e a **senha** dele;
- se a empresa usa **TLS** (conexão criptografada) e, se usar, o arquivo da CA (`.pem`),
  quando o certificado do servidor for interno.

Use um **fone com microfone** (de preferência USB, com haste). O programa tira eco e ruído
constante (ventilador, ar-condicionado), mas não separa vozes: a conversa de quem está ao
lado continua passando se o microfone for o do notebook.

## 2. Instalar

1. Baixe o arquivo `super-alolinux_X.Y.Z_amd64.deb` (o número muda a cada versão).
2. Abra o terminal na pasta onde ele está (no Arquivos: botão direito na pasta → "Abrir no
   terminal") e rode:

   ```bash
   sudo apt install ./super-alolinux_X.Y.Z_amd64.deb
   ```

   Troque `X.Y.Z` pelo número do arquivo. O `./` no começo é necessário.
3. Procure **Super AloLinux** no menu de aplicativos.

**Atualizar** é igual: instale o arquivo da versão nova da mesma forma. As suas
configurações e contatos são mantidos.

**Desinstalar:** `sudo apt remove super-alolinux`.

## 3. Configurar o ramal

Na primeira vez que abre, o programa mostra as **Configurações** sozinho. Depois, elas ficam
no menu (☰ no canto da janela) → **Configurações**, ou com `Ctrl+,`.

Na aba **Conta**, preencha:

| Campo | O que pôr |
|---|---|
| Servidor | O endereço do PABX. Com uma porta diferente da padrão: `endereço:porta`. |
| Ramal | O número do seu ramal. |
| Senha | A senha do ramal. |
| Nome de exibição | Opcional: o nome que aparece para quem recebe a sua chamada. |
| Transporte | Deixe como está, a não ser que o responsável pelo PABX peça TLS. |

Ainda na aba **Conta**, em **Discagem**:

| Campo | O que pôr |
|---|---|
| Prefixo para ligações externas | O número que o PABX pede antes de um telefone de fora (por exemplo `0`). Vazio se não pede. |
| Dígitos dos ramais | Quantos dígitos têm os ramais da empresa (por exemplo `4`). |

Com o prefixo preenchido, você não precisa digitá-lo: o programa acrescenta sozinho a todo
número que não for ramal (inclusive 0800 e emergência). Se você digitar o prefixo por costume,
ele não é repetido.

Clique em **Salvar**. O ícone de conexão no topo da janela indica quando o ramal está
registrado (pronto para ligar e receber).

A senha fica guardada no chaveiro do sistema (o mesmo das senhas de Wi-Fi), não num arquivo
comum.

**Se não registrar:** confira servidor, ramal e senha. Depois de uma senha recusada, o
programa **não tenta de novo sozinho**, para o PABX não bloquear o seu computador por
excesso de tentativas. Corrija a senha e salve de novo.

## 4. Configurar o áudio

Em **Configurações → Áudio → Dispositivos**:

- **Microfone** e **Alto-falante / fone**: escolha o seu fone pelo nome (ex.: "Plantronics
  Blackwire…"). "Padrão do sistema" segue o que estiver escolhido nas Configurações de Som
  do Ubuntu.
- **Dispositivo do toque**: onde toca quando alguém liga. Vale escolher o alto-falante do
  notebook: assim você ouve a chamada chegando mesmo sem o fone na cabeça.

Se aparecer o aviso **"Volume baixo no sistema"** ou **"no mudo"**, o toque não vai ser
ouvido. Abra as Configurações de Som do Ubuntu, escolha aquele aparelho como saída, suba o
volume e volte para o fone. O sistema guarda um volume para cada aparelho.

Para testar o microfone, em **Microfone** ligue o teste de **Nível do microfone** e fale: a
barra deve se mexer. Se o outro lado reclamar que você está baixo, aumente o **Ganho do
microfone**.

**Teste de eco:** ligue para o número de teste de eco do PABX (no FreePBX costuma ser
`*43`) e fale. Você deve ouvir a própria voz de volta com clareza.

O restante (cancelamento de eco, supressão de ruído, codecs, rede) já vem ajustado. Só mude
se o responsável pelo PABX pedir.

## 5. Ligar e atender

- **Ligar:** na aba **Discar**, digite o número ou ramal e tecle `Enter` (ou o botão verde).
  Pode colar um telefone copiado de um site, como `(11) 3000-0000` ou `Tel: +55 11 3000-0000`:
  parênteses, espaços e traços saem sozinhos (e o `+55` também, se houver prefixo). Quando o prefixo de linha externa entra,
  aparece embaixo do campo, por exemplo, **Será discado: 0 1130000000**.
- **Atender ou recusar:** a janela aparece e mostra os botões, mesmo se estava escondida.
  Também aparece uma notificação com **Atender** e **Recusar**.
- **Durante a chamada**:
  - silenciar o microfone;
  - **colocar em espera**;
  - **teclado**, para os menus de atendimento ("digite 1…"); também dá para digitar os tons
    no teclado do computador (`0`–`9`, `*` e `#`, inclusive no numérico);
  - **REC**, para gravar;
  - **transferir**;
  - **desligar**.

  Abaixo dos botões há o ganho do microfone e o volume do fone, que valem na hora.
- **Transferir:** clique em **Transferir**, digite o destino e confirme. A chamada vai direto
  para lá.
- **Transferir avisando antes:** primeiro clique em **Nova chamada**. A chamada atual fica em
  espera enquanto você liga para o colega e conversa com ele. Depois, em **Transferir**,
  escolha **"Para …"** para juntar os dois.
- **Caixa postal:** quando há recado novo, aparece o botão **Caixa postal** na aba Discar.
  Clique nele para ouvir.

O ícone de sinal no topo mostra a qualidade da ligação. Clique nele para ver os detalhes.
Se ele indicar que o Wi-Fi está com economia de energia ligada, siga o comando que a janela
mostra: isso costuma picotar o áudio.

### Gravações

O botão **REC** grava a conversa (os dois lados) na pasta **Músicas → Super AloLinux**.
Para abrir a pasta, use o menu → **Abrir pasta de gravações**. O programa **não avisa o outro
lado** que a chamada está sendo gravada: informe a pessoa antes.

## 6. Recentes, contatos e favoritos

- **Recentes:** as últimas chamadas feitas e recebidas. O botão de ligar leva o número para a
  aba Discar, para você conferir antes de ligar.
- **Contatos:** use o **+** para cadastrar. Um contato pode ter vários telefones: nesse
  caso, o botão de ligar pergunta qual deles chamar. Para colegas da empresa, o programa
  mostra se o ramal está livre, tocando ou em chamada.
- **Favoritos:** os contatos marcados como favorito, para acesso rápido.

Os contatos ficam só no seu computador, no arquivo
`~/.config/super-alolinux/contacts.toml`.

## 7. Fechar a janela e o ícone da bandeja

Fechar a janela (o X) **não desliga o telefone**: o programa continua recebendo chamadas e
fica no ícone da bandeja, no topo da tela. Quando alguém liga, a janela volta sozinha.

- Para abrir a janela, clique no ícone da bandeja ou abra o programa de novo pelo menu de
  aplicativos.
- Para **sair de verdade**, use o menu da janela → **Sair** (`Ctrl+Q`) ou o ícone da
  bandeja → **Sair**. Fora do programa, você não recebe chamadas.

Em **Configurações → Janela** dá para:

- ligar **Iniciar com a sessão**, para o telefone já abrir escondido quando você entra no
  computador (recomendado);
- desligar o segundo plano, para o X fechar o programa de vez.

No **Debian**, o ícone da bandeja precisa de uma extensão do GNOME (o Ubuntu e o Mint já
vêm prontos):

```bash
sudo apt install gnome-shell-extension-appindicator
gnome-extensions enable ubuntu-appindicators@ubuntu.com
```

Saia da sessão e entre de novo. Sem a extensão o telefone funciona igual, só não aparece o
ícone.

## 8. Quando algo dá errado

| Problema | O que fazer |
|---|---|
| Não registra | Confira servidor, ramal e senha (seção 3). Veja o **Registro de eventos**. |
| A ligação não completa | Menu → **Registro de eventos** mostra o motivo que o PABX respondeu. Copie e envie ao responsável pelo PABX, com o horário. |
| Não ouço o toque | Veja o **Dispositivo do toque** e o volume daquele aparelho no sistema (seção 4). |
| O outro lado não me ouve | Veja o **Microfone** escolhido e faça o teste de nível. Confira se o botão de mudo está desligado. |
| Áudio picotado ou robótico | Prefira cabo ou um Wi-Fi melhor. Veja o ícone de qualidade e o aviso de economia de energia do Wi-Fi. |
| Ouço eco da minha voz | Use fone em vez do alto-falante do notebook. |
| Caiu a internet ou voltei da suspensão | Não precisa fazer nada: o programa registra de novo sozinho. |

Ao pedir ajuda, informe a **versão** (menu → **Sobre**) e o que aparece no **Registro de
eventos** (botão "Copiar tudo"). O registro não contém senhas.
