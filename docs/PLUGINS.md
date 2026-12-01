# Plugins do Super AloLinux

Um plugin é um **programa separado** que recebe o que acontece nas ligações. Serve para
integrar o telefone a outros sistemas sem mexer no programa. Pode ser escrito em qualquer
linguagem. Se ele travar ou quebrar, as ligações continuam normalmente.

Nesta versão o plugin **só recebe eventos**: não disca, não atende, não desliga e não cria
telas. Só a janela (`super-alolinux`) executa plugins; o `alolinux` de linha de comando, não.

## Usar

Menu → **Plugins**:

- **Adicionar…**: escolha a pasta do plugin. Ela é copiada e o plugin entra **desligado**.
- **Chave**: liga ou desliga. Os ligados iniciam junto com o programa.
- **Lixeira**: remove o plugin. Os arquivos que ele gravou são mantidos.

Para atualizar um plugin, remova e adicione de novo.

> **Segurança:** o plugin roda com as permissões do usuário e recebe os dados das ligações.
> Instale apenas plugins de confiança. A senha do ramal não é enviada a ele, mas, como
> qualquer programa do usuário, um plugin mal-intencionado pode ler os arquivos e o
> chaveiro da sessão.

## Arquivos

Em `~/.local/share/super-alolinux/`:

| Caminho | Conteúdo |
|---|---|
| `plugins/<id>/` | O plugin instalado (`<id>` é o nome da pasta) |
| `plugin-data/<id>/` | Arquivos que o plugin grava |
| `plugin-logs/<id>.log` | O que ele escreveu na saída e na saída de erro na última execução |
| `plugins.toml` | Quais estão ligados |

## Criar um plugin

O exemplo completo está em [`examples/plugins/registro-ligacoes`](../examples/plugins/registro-ligacoes).

A pasta (nome só com letras sem acento, números, `-`, `_` e `.`) precisa de um `plugin.toml`:

```toml
name = "Registro de ligações"   # mostrado na tela
version = "1.0"
description = "Opcional"
protocol = 1                    # versão do formato dos eventos
command = "registrar.sh"        # executável dentro da pasta
args = []                       # opcional
```

O `command` precisa ter permissão de execução (`chmod +x`) e, se for um script, a linha
`#!` no início. Links simbólicos não são aceitos na pasta.

### Execução

- O programa roda `command` com a pasta do plugin como diretório atual.
- A variável `ALOLINUX_PLUGIN_DATA_DIR` aponta para a pasta onde o plugin deve gravar.
- Os eventos chegam pela **entrada padrão**, um objeto JSON por linha (UTF-8).
- Ao desligar o plugin ou sair do programa, a entrada é fechada. O plugin tem **2 segundos**
  para terminar; depois é encerrado à força. Processos filhos criados por ele são
  responsabilidade dele.
- Se o plugin encerrar sozinho, a tela mostra a falha. Ele não é reiniciado
  automaticamente: desligue e ligue de novo.
- Leia a entrada sem demora. Há uma fila de 256 eventos; com ela cheia, os novos são
  descartados. Trabalho lento (chamar uma API, por exemplo) deve ter fila própria no plugin.
- Eventos **não são reenviados**: o que acontecer com o plugin desligado, falho ou antes de
  ele ser ligado se perde. Uma integração que não pode perder ligações deve ser feita no
  servidor.

## Eventos (protocolo 1)

Ignore campos e eventos desconhecidos: versões novas do programa podem acrescentá-los sem
mudar o número do protocolo.

A primeira linha é sempre:

```json
{"event":"hello","protocol":1,"app_version":"0.2.0"}
```

Cada chamada gera `call_started`, depois `call_answered` (se for atendida) e `call_ended`:

```json
{"event":"call_started","call_id":"1796130000-1","direction":"incoming","number":"1002","name":"Maria","extension":"1001","started_at":1796130000,"answered_at":null}
{"event":"call_answered","call_id":"1796130000-1","direction":"incoming","number":"1002","name":"Maria","extension":"1001","started_at":1796130000,"answered_at":1796130005}
{"event":"call_ended","call_id":"1796130000-1","direction":"incoming","number":"1002","name":"Maria","extension":"1001","started_at":1796130000,"answered_at":1796130005,"ended_at":1796130070,"duration_secs":65,"outcome":"answered"}
```

| Campo | Significado |
|---|---|
| `call_id` | Identifica a chamada do começo ao fim |
| `direction` | `incoming` (recebida) ou `outgoing` (feita) |
| `number` | Número ou ramal do outro lado |
| `name` | Nome enviado pelo servidor, ou o próprio número (não é o nome dos Contatos) |
| `extension` | O ramal deste telefone |
| `started_at`, `answered_at`, `ended_at` | Segundos desde 1970 (UTC) |
| `duration_secs` | Tempo de conversa; 0 se não foi atendida |
| `outcome` | `answered`, `missed` (recebida não atendida), `rejected` (recusada) ou `unanswered` (feita que não completou) |

Cuidados:

- Um plugin ligado no meio de uma chamada pode receber `call_ended` sem o `call_started`.
- Cada telefone só vê a própria parte. Numa fila ou grupo de toque, vários ramais recebem a
  mesma ligação (`missed` em quem não atendeu), e uma transferência aparece como chamadas
  separadas em cada ramal.
