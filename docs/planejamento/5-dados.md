# 5. Dados

Não há banco de dados nem servidor. São arquivos no computador do usuário, em dois donos:

- **Claude Code** (`~/.claude`): conversas, configurações, skills, plugins, servidores, conta.
- **SharkAgent** (`%APPDATA%\SharkAgent`): só o que o Claude Code não guarda.

Regra: o app **não copia** dados do Claude Code. Ele os lê pelo SDK ou pelo `claude` e guarda apenas marcas ligadas pelo identificador da sessão.

## Relações

```mermaid
erDiagram
    SESSAO_CLAUDE ||--o| MARCA_SESSAO : "session_id"
    PASTA ||--o{ SESSAO_CLAUDE : "cwd"
    PASTA ||--o| MARCA_PROJETO : "folder"
    PASTA ||--o| CONFIANCA : "folder"
    CONVERSA_ANTIGA ||--o| SESSAO_CLAUDE : "se for do Claude"
```

## Arquivos do SharkAgent

### `sessions.json` (novo) — MARCA_SESSAO

| Campo | Tipo | Uso |
|---|---|---|
| `session_id` | texto, chave | A sessão do Claude Code |
| `pinned` | sim/não | Fixada na lateral |
| `section` | texto | Grupo criado pelo usuário |
| `unread` | sim/não | Não lida |
| `used` | sim/não | Já usada no app: não conta como feita por um programa |
| `work_dir` | texto | Projeto para onde foi movida; vazio usa a pasta original |
| `model`, `effort` | texto | Os últimos escolhidos no app |
| `style`, `fast` | texto, sim/não | Estilo e modo rápido desta conversa, quando diferentes do padrão |
| `mode` | texto | Último modo de permissão. Manual e "Sem perguntas" não são gravados |
| `display` | texto | Modo de exibição, quando não é o Resumido |
| `title` | texto | Nome dado em uma versão 1.x, enquanto o Claude Code não tiver um |
| `copy` | pasta e projeto | A cópia separada em que a conversa trabalha |
| `cut` | dois textos | Até onde a conversa vale depois de voltar, até a próxima mensagem |
| `undone` | lista | As ações que mudaram arquivos e foram desfeitas |

Só entram os campos com valor. Estar aberta no terminal (F19) fica só na memória.

O nome e o arquivamento **não** ficam aqui: são gravados no Claude Code, para valerem também no terminal. Marca de uma sessão que não existe mais é ignorada; ela só sai quando a conversa é apagada no app, porque a lista pode falhar ou vir incompleta.

### `trust.json` (novo) — CONFIANCA

| Campo | Tipo | Uso |
|---|---|---|
| `folder` | texto, chave | Caminho completo da pasta |
| `trusted` | sim/não | Resposta do usuário |
| `fingerprint` | texto | Soma do que foi mostrado, menos as permissões do `settings.local.json`, que mudam a cada "Permitir sempre". Se mudar, o app pergunta de novo |
| `answered_at` | número | Milissegundos desde 1970 |

### `settings.json` (muda)

| Campo | Situação |
|---|---|
| `theme`, `font`, `code_font`, `pane_closed`, `tabs`, `work_dir`, `model`, `effort`, `read_aloud`, `voice_speedup`, `speaker`, `updates_off` | Continuam |
| `projects` (`folder`, `name`, `section`, `pinned`, `archived`) — MARCA_PROJETO | Continua |
| `provider` | Deixa de ser usado |
| `mode` | Novo: último modo de permissão. "Sem perguntas" nunca é lembrado |
| `view` | Novo: modo de exibição padrão |
| `panel_width` | Novo: largura do painel à direita |
| `bypass_allowed` | Novo: mostra "Sem perguntas" no seletor. Desligado por padrão |
| `notices_off` | Novo: sem os avisos do Windows, que vêm ligados |
| `old_seen` | Novo: o aviso sobre os dados da versão 1.x já foi visto. O que já foi copiado não é anotado: o app olha o que o Claude Code tem |

### Demais

| Caminho | Uso |
|---|---|
| `skills.json` | De onde veio cada skill que o app instalou (GitHub ou pasta), para buscar a versão nova |
| `incoming\` | Skills baixadas que esperam a confirmação. Esvaziada ao abrir o app |
| `bridge\` | O código da ponte, que o app grava, e o SDK baixado em `sdk-<versão>\`, conferido pela soma |
| `voice\`, `dictation\`, `update\` | Continuam iguais |
| `viewer\` | Dados do Visor: `web` (cache e cookies dos sites abertos nele), `claude` (os dos sites que o Claude usa), `local` (perfil sem rede, do conteúdo do computador) e `images` (imagens da internet que o usuário carregou). Separado do Edge; Ajustes › Geral tem "Limpar dados do Visor" |
| `sharkagent.log` | Diagnóstico, sem conteúdo de conversa nem chaves |
| `backup-1.x\` | Cópia das preferências, das conversas e do `providers.json`, feita uma vez, antes de a 2.0 gravar algo |

### Antigos: só leitura

| Caminho | O que acontece |
|---|---|
| `conversations\*.json` — CONVERSA_ANTIGA | Do Claude: viram marcas, se a sessão ainda existir. As outras continuam na lista, só para ler |
| `library\`, `mcp.json` | Oferecidos para copiar ao Claude Code. Um nome que já existe lá não é trocado: o app mostra e pula |
| `providers.json` | Só a entrada `claude-code` é lida, por causa da chave opcional, que `protect.rs` decifra. As chaves dos outros só são apagadas a pedido, na página Dados da versão 1.x, e também da cópia |

## Dados do Claude Code

| Dado | Tela que usa | Ler | Alterar |
|---|---|---|---|
| Sessões e mensagens | Conversa, Procurar, Projetos | SDK | SDK: nome, ramificar, arquivar, apagar |
| Comandos, modelos, agentes | Início, Conversa, Ajustes › Agentes | SDK | Agentes: abrir e apagar o arquivo |
| Contexto e uso | Contexto, Limites | SDK | Não se altera |
| Tarefas | Tarefas | Eventos da conversa | SDK: parar |
| Alterações | Alterações | Git e ações da conversa | SDK: voltar a um ponto |
| Plugins e lojas | Ajustes › Plugins | `claude plugin list` | `claude plugin …` |
| Skills | Ajustes › Skills | Pastas `skills` | Campo `skillOverrides` do `settings.json` |
| Servidores MCP | Ajustes › MCP | SDK (`mcpServerStatus`) | `claude mcp …`; ligar e desligar, SDK |
| Regras, pastas extras e hooks | Ajustes › Permissões | `settings.json` de cada origem; os da empresa, SDK (`resolveSettings`) | Campo `permissions` do `settings.json`; hooks não se alteram pelo app |
| `CLAUDE.md` e `.claude/rules` | Ajustes › Memória | Arquivo | Arquivo, por `disk::replace` |
| Anotações do Claude | Ajustes › Memória | `~/.claude/projects/<projeto>/memory` | Arquivo; ligar e desligar, `autoMemoryEnabled` do `settings.json` |
| Conta | Primeiro uso, Ajustes › Conta | SDK (`accountInfo`) ou `claude auth status` | `claude auth login` e `logout` |
| Instalação e versão | Primeiro uso, Ajustes › Conta | `claude --version` | Instalador oficial e `claude update` |

## Índices

Não há índice em disco. A lista de sessões vem do SDK e fica na memória, por `session_id` e por pasta. O histórico só é lido quando a conversa abre.

## Login e acesso

- Um só usuário por instalação: a conta do Windows. Os arquivos têm a proteção do perfil dele.
- A conta do Claude pertence ao Claude Code. O app mostra o e-mail e o plano, e não os grava.
- Quem altera o quê:

| Ação | Usuário na tela | Claude, na conversa | Pasta aberta |
|---|---|---|---|
| Alterar arquivos do projeto | Sim | Conforme o modo e as regras | Não |
| Gravar regra de permissão | Sim | Só por "Permitir sempre", na tela | Só se houver confiança |
| Instalar plugin ou servidor | Sim | Só com permissão | Não |
| Ler `providers.json` e `mcp.json` antigos | Só pela migração | Não | Não |
| Responder permissão por voz | Não | Não | Não |

## Dados pessoais (LGPD)

| Dado | Onde fica | Sai do computador? |
|---|---|---|
| Conversas, código e anexos | `~/.claude` | Sim, para a Anthropic, pelo Claude Code, conforme a conta do usuário |
| E-mail da conta | Só na memória do app | Não pelo app |
| Áudio da voz e do ditado | Não é gravado | Não |
| Imagens coladas | `%APPDATA%\SharkAgent\pasted`, por 30 dias | Sim, na mensagem em que vão |
| Preferências e marcas | `%APPDATA%\SharkAgent` | Não |

- O app não tem telemetria. Ele acessa sozinho apenas o GitHub (atualização), o npm (SDK) e o Hugging Face (modelos de voz).
- Apagar uma conversa a apaga também do Claude Code, e a janela de confirmação diz isso.
- Desinstalar pergunta se apaga os dados do SharkAgent. Os do Claude Code nunca são apagados.
