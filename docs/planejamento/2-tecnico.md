# 2. Técnico

## Desenho

```mermaid
flowchart LR
    UI["ui/ (WinUI 3)"] --> ST["state/"]
    ST -->|Command| HO["agent/host.rs"]
    HO -->|Event| ST
    HO --> BR["agent/bridge.rs"]
    BR -->|JSON por linha| NO["Ponte: Node + Agent SDK"]
    NO -->|um processo por conversa| CC["claude.exe instalado"]
    BR -->|"plugin, mcp, auth"| CC
```

- **Rust** decide tudo: conversas, permissões, telas, arquivos.
- **Node** só traduz. A ponte recebe um pedido, chama o SDK e devolve a mensagem do SDK sem interpretar.
- **Claude Code** faz o trabalho: ferramentas, sessões, permissões, configurações.

## Tecnologias

| Parte | Escolha | Motivo |
|---|---|---|
| Janela e lógica | Rust + `windows-reactor` 0.101 (WinUI 3) | Já é a base do app |
| Integração | Node + [`@anthropic-ai/claude-agent-sdk`](https://www.npmjs.com/package/@anthropic-ai/claude-agent-sdk) | Decisão do usuário. É o caminho oficial: troca mensagens sem documentação por funções com tipos |
| Motor | Claude Code instalado, por `pathToClaudeCodeExecutable` | Usa o mesmo programa, login e versão do terminal |
| Linguagem da ponte | TypeScript executado direto pelo Node 24 | Dispensa etapa de compilação e empacotador |
| Dados do app | Arquivos JSON | Padrão atual; o volume é pequeno |
| Visor | WebView2, o componente do Edge, por `windows-webview` 0.101 (aprovado em 30/12/2026) | É do mesmo autor do `windows-reactor`, que já traz o controle. Mostra vídeo, áudio, PDF e HTML sem outro programa |

### Alternativas descartadas

- **Falar direto com o `claude`, sem Node** (como o `claude.rs` atual). Funciona, mas depende de mensagens sem documentação pública, e cada função nova exigiria descobrir o formato.
- **Usar o Claude Code que vem com o SDK.** Seria uma segunda cópia do programa (o instalado nesta máquina tem 328 MB), que pode ter versão diferente da do terminal.
- **Terminal embutido na janela.** Daria todas as funções de graça, mas não seria uma interface gráfica.

## Ponte

- Um só processo Node para o app. O SDK abre um `claude` por conversa.
- Entrada e saída por JSON, uma mensagem por linha. Erros e diagnóstico saem pelo `stderr` e vão para o log.
- Todo pedido tem `id`, e toda resposta o repete. Mensagens de conversa levam `chat`.

| Do app para a ponte | Uso no SDK |
|---|---|
| `start` | `query()`, com pasta, modelo, esforço, modo, `resume` e `settingSources` |
| `send`, `close` | entrada contínua e `close()` |
| `answer` | resposta ao `canUseTool` (permissão, pergunta ou plano) |
| `call` | uma função do `query()`, pelo nome, só entre as liberadas em `chat.mts` |
| `sessions` | `listSessions`, `getSessionMessages`, `renameSession`, `forkSession`, `archiveSession`, `unarchiveSession`, `deleteSession` |

Funções que `call` libera ou vai liberar, cada uma na etapa que a usa:

| Grupo | Funções do SDK |
|---|---|
| Prontas | `interrupt`, `setModel`, `setPermissionMode`, `applyFlagSettings`, `getSettings`, `rewindFiles`, `getContextUsage` e a de uso do plano |
| Ajustes | `updateSettings`, que só grava o estilo e o esforço padrão |
| Consultas | `supportedCommands`, `supportedModels`, `supportedAgents`, `getContextUsage`, `accountInfo`, `mcpServerStatus` |
| Voltar | Arquivos: `rewindFiles`, primeiro com `dryRun`. Conversa: `start` com `resume` e `resumeSessionAt` |
| Tarefas e servidores | `stopTask`, `reconnectMcpServer`, `toggleMcpServer`, `reloadPlugins`, `reloadSkills` |

| Da ponte para o app | Conteúdo |
|---|---|
| `ready` | versão do Node; a do Claude Code vem na resposta ao `start` |
| `message` | uma `SDKMessage`, sem mudança |
| `ask`, `ask_closed` | pedido do `canUseTool` e o fim dele |
| `reply` | resposta a um pedido, com `result` ou `error` |
| `closed` | a conversa terminou, com o motivo |

Opções ligadas em toda conversa: `includePartialMessages`, `enableFileCheckpointing`, `forwardSubagentText`, `perTaskStopAffordance`.

### O que o SDK não oferece

| Função | Caminho |
|---|---|
| Instalar, remover e atualizar plugins e lojas | `claude plugin …` |
| Adicionar e remover servidores MCP; login neles | `claude mcp …`, com o JSON pelo `stdin` para a chave não aparecer na linha de comando |
| Editar regras de permissão e desligar skills | O app altera só esses campos no `settings.json` da origem escolhida e mantém os demais. O SDK [não grava outros campos](https://code.claude.com/docs/en/agent-sdk/typescript) |
| Entrar e sair da conta | `claude auth login`, `logout`, `status` |
| Limites do plano | Evento `rate_limit_event` e a função de uso do SDK. O nome dela avisa que pode mudar, então a falha só esconde os números |

## Estrutura de pastas

```
bridge/                   novo
├── main.mts              leitura e escrita das mensagens
├── chat.mts              uma conversa: query() e respostas pendentes
├── sessions.mts          lista e histórico
└── test/                 SDK falso, para testar sem gastar cota
app/src/agent/
├── host.rs               conversas abertas e única saída de eventos (fica)
├── bridge.rs             novo: abre e religa a ponte; pedidos e respostas
├── claude.rs             refeito: SDKMessage → Event
├── cli.rs                novo: comandos plugin e mcp
├── extensions.rs         novo: skills, plugins, agentes e servidores, fora da fila
├── skills.rs             novo: skills e agentes, e o skillOverrides
├── plugins.rs, runs.rs   novos: plugins, lojas e o que eles podem executar
├── servers.rs            refeito: servidores do Claude Code e o formulário
├── rules.rs              novo: regras nos settings.json do Claude Code
├── memory.rs             novo: os CLAUDE.md e as anotações do Claude
├── fields.rs             novo: muda um campo e mantém os outros
├── sessions.rs           novo: sessões do Claude Code + marcas do app
├── trust.rs              novo: confiança na pasta
├── terminal.rs           novo: conversas abertas em um terminal
├── export.rs             novo: conversa em Markdown
├── migration.rs          novo: dados antigos
└── attach, disk, log, paths, secrets, shell, tree   (ficam)
```

**Saem:** `generic.rs`, `models.rs`, `tools.rs`, `kit.rs`, `mcp.rs`, `providers.rs`, `collection.rs`, `library.rs`. `source.rs`, `incoming.rs` e `adding.rs` ficam, só para as skills avulsas. A leitura da biblioteca e do `mcp.json` antigos vai para `migration.rs`.

**Dividem-se**, porque vão crescer: `state.rs` (2.777 linhas) em `state/` com um arquivo por assunto (conversa, sessões, permissões, extensões, voz); `ui/mod.rs` do mesmo modo.

## Regras que continuam

- Toda mensagem aceita termina com exatamente um `TurnEnd`, inclusive se a ponte cair.
- Todo pedido de permissão ou pergunta termina com um fechamento. Sem resposta, conta como negado.
- Chaves não entram em `protocol.rs`, e tudo o que sai do agente passa por `redact`.
- A ponte e os filhos entram em um `Tree`: se o app cair, tudo encerra junto.
- Caminho de rede só é tocado depois da permissão.

## Regras que mudam

- **Antes:** o app nunca altera `~/.claude`. **Agora:** altera só a pedido do usuário, na tela, e pelo próprio Claude Code (SDK ou `claude …`). As exceções são os `CLAUDE.md`, as anotações, as regras de permissão, o `autoMemoryEnabled` e o `skillOverrides` nos `settings.json`, gravados por `disk::replace`, e as pastas de skills e arquivos de agentes que ele instala ou apaga.
- **Antes:** só as skills da pasta pediam confiança. **Agora:** a confiança vale para tudo o que vem na pasta. Os tipos do SDK avisam que os hooks do projeto rodam sem perguntar, então a pasta sem confiança abre só com `settingSources: ['user']`.

## Segurança

- O login acontece só no programa da Anthropic. O app não lê `~/.claude/.credentials.json`.
- O Claude Code não é modificado nem distribuído pelo app.
- "Permitir sempre" mostra a regra exata e onde será gravada.
- Descrições de plugins, nomes de servidores e textos de ferramentas são dados de fora: nunca viram comando nem formatação ativa.
- O pacote do SDK só é usado se a soma conferir com a que está no app.

### Visor

- Um arquivo local chega por um endereço interno, que só alcança o que foi aberto. Nada de `file://`.
- Conteúdo local (HTML do Claude, diagrama, PDF) abre sem rede: todo pedido para fora é recusado. Uma página não consegue mandar o que leu.
- Imagem da internet nunca carrega sozinha: o endereço pode levar dados da conversa, e baixá-la avisa ao site. O cartão tem **Carregar imagem**, que a baixa do site mostrado, sem seguir para outro, e só aceita uma imagem.
- Vídeo e áudio só tocam na conversa se o começo do arquivo for de mídia: uma lista de endereços com nome de vídeo levaria à rede.
- Link abre em um perfil só do Visor, sem as contas do navegador. O endereço inteiro fica à vista. Downloads, janelas novas, câmera, microfone e localização são recusados.
- Uma aba é criada no primeiro uso e encerrada ao ser fechada. Até oito ficam vivas; as outras recarregam ao voltar.
- Caminho de rede (`\\servidor\…`) não é aberto nem consultado: a regra de `paths::is_remote` vale aqui.

## Versões

- O SDK e o Claude Code são publicados em par: o SDK 0.3.358 declara o Claude Code 2.1.358.
- O app fixa uma versão do SDK e uma versão mínima do Claude Code. O Claude Code se atualiza sozinho e pode ficar mais novo que o SDK.
- Campo ou mensagem desconhecida é ignorada e registrada no log. Nunca derruba a conversa.

## Testes

| Nível | Como |
|---|---|
| Ponte | `node --test`, com SDK falso |
| Agente em Rust | A ponte de verdade com um SDK falso, pelo `Fixture` |
| Estado da tela | Testes de `state/`, sem WinUI |
| De verdade | `cargo test -- --ignored real_claude`, que gasta cota do plano |
| Cobertura | Um teste compara os comandos informados pelo Claude Code com a classificação A, B, C, D |
| Instalador | As duas máquinas limpas do GitHub Actions, sem Node instalado |

## Publicação

- O pacote leva `node.exe` (94 MB em disco na versão desta máquina; o tamanho do instalador será medido na etapa 1).
- O SDK é baixado do npm no primeiro uso, com versão e soma fixas. Ele tem licença própria da Anthropic, e não ficou claro se podemos redistribuí-lo. São 5,7 MB sem o Claude Code embutido, que não é baixado.
- O pacote da Microsoft Store (`tools/store.ps1`) precisa levar o Node e rodar a ponte de dentro do pacote. Falta conferir as regras da loja; ver a pergunta 3 em `1-requisitos.md`.
- O `update.rs` e o fluxo de publicação continuam. Cada push e cada versão dependem do seu sim.

## Backup

- As conversas são do Claude Code e ficam em `~/.claude/projects`.
- Antes da migração, o app copia os próprios arquivos para `%APPDATA%\SharkAgent\backup-1.x`: as preferências, as conversas e o `providers.json`, que são os que ela pode regravar. A biblioteca e o `mcp.json` só são lidos, e as chaves deste não ganham uma cópia.
- O código antigo fica na marca `antes-da-reforma`.

## Custos

- Nenhum serviço novo. Cada pessoa usa a própria assinatura ou chave do Claude.
- Os testes comuns não gastam cota.

## Descobertas da etapa 3

- `resume` funciona de outra pasta e mantém o identificador. "Mover para projeto" é uma marca do app (`work_dir`); no terminal, a conversa continua na pasta original.
- Uma conversa criada no app **não aparece** na lista do `/resume` do terminal, que só mostra as que nasceram nele. `claude --resume <id>` a abre, e é o que "Abrir no terminal" faz.
- O Claude Code anota cada processo aberto em `~/.claude/sessions/<pid>.json`. Isso não tem documentação: se mudar, o app só deixa de ver os terminais que não abriu.
- `permissions.ask` não aceita uma skill só: enquanto houver na biblioteca uma skill não liberada, o Claude Code pergunta por todas. Acabou na etapa 8, com a biblioteca.

## Descobertas para o Visor (30/12/2026)

Testado em um programa à parte, com três visores na mesma janela:

- MP4, PDF e HTML abriram dentro da janela do WinUI. O primeiro ficou pronto em 0,9 s, e as páginas em cerca de 3 s, na versão de depuração e com o perfil vazio.
- Com a rede recusada, a imagem e o `fetch` da página não chegaram ao servidor de teste.
- Os três juntos usaram 353 MB em 11 processos, que se encerraram com a janela. Por isso só um fica vivo por vez.
- O `RichTextBlock` do `windows-reactor` 0.101 só dá negrito e itálico a um trecho, sem cor nem letra própria. O código colorido usa o WinUI direto, por `winrt.rs`, e foi provado: o `TextBlock` tem `TextHighlighters`, que pintam trechos sem mudar o texto.
  - Caminho: o aviso de foco (como em `menus.rs`) dá um elemento; dele saem o `XamlRoot` e o conteúdo da janela, e o `VisualTreeHelper` acha o `TextBlock` pelo texto.
  - Posições: `ITextBlock.TextHighlighters` 62, `ITextHighlighter.Ranges` 6, `put_Foreground` 8, `put_Background` 10, `Append` 13. Os trechos contam em UTF-16.
  - O fundo precisa ser posto como transparente.
  - 1.800 trechos em 1.200 linhas levaram 0,12 s na versão de depuração. Falta escolher como separar as palavras de cada linguagem, sem crate novo.
- Diagramas e fórmulas precisam de duas bibliotecas de JavaScript no pacote (Mermaid e KaTeX), aprovadas em 30/12/2026.

Na construção:

- O WebRTC mandava pacotes UDP mesmo com a rede recusada e com `webrtc 'block'` na CSP. Só `--webrtc-ip-handling-policy=disable_non_proxied_udp` o fecha.
- A pasta de dados, os argumentos e o fundo do WebView2 só entram por variáveis de ambiente. Trocá-las entre um Visor e outro funciona, e o perfil é conferido antes de abrir a página.
- Sem a `Microsoft.Web.WebView2.Core.dll`, o controle não abre nem avisa. O App Runtime 2.x instalado não a traz. O app espera 15 segundos e diz o que falta.
- Os processos do Visor saem cerca de 2 segundos depois de ele fechar.
- O `Hyperlink` do WinUI aceita ficar sem endereço e ganhar um `Click`: é assim que um link avisa o app.
- O WinUI 3 retirou o botão de tela inteira do tocador. `IsFullWindow` muda o valor, mas não o tamanho, e `SetMediaPlayer` com um arquivo em uso derruba o app. A tela inteira abre um segundo tocador e copia o ponto, o volume e o estado.

## Descobertas para a etapa 5 (30/12/2026)

- `supportedCommands` dá nome, descrição, argumento, `builtin`, `source` (`user`, `synced`) e `plugin`; alguns têm `menuDescription`, mais curta. `commands_changed` traz a lista inteira de novo.
- Um comando do próprio Claude Code responde com um `result` que tem `local_command`, sem gastar cota (menos `/compact`, que resume). Um comando que não existe vai para o modelo como texto.
- `/clear` troca o identificador da conversa (`conversation_reset`). No app, ele abre uma conversa nova.
- `@arquivo` e `@"arquivo com espaço"` são lidos pelo Claude Code. O app só completa o nome.
- Uma skill de plugin vem como `plugin:skill`, sem `source`: a origem sai do nome.
- No histórico, `/compact` deixa o resumo com `isCompactSummary` e `is_meta`, e a troca de modelo pelo app aparece como se fosse um `/model` digitado. O app mostra os dois como avisos. O resultado do `/context` não volta ao reabrir: fica em uma mensagem de sistema, que o SDK entrega sem o texto.
- `applyFlagSettings` muda `outputStyle` e `fastMode` só na conversa, sem gravar arquivo. `available_output_styles` lista os estilos, e `supportsFastMode`, os modelos com modo rápido.

## Descobertas para a etapa 6 (30/12/2026)

- O raciocínio vem vazio, a não ser que se peça. `settings: { showThinkingSummaries: true }` basta, e respeita quem desligou o raciocínio; `thinking: { display: 'summarized' }` o ligaria de volta. Vem como resumo, em geral em inglês, e o histórico guarda o que foi recebido.
- `interrupt` encerra também os subagentes em segundo plano, a não ser que se declare `perTaskStopAffordance: true`. Com ela, eles continuam, e `stopTask` para um só. Comandos em segundo plano continuam nos dois casos.
- `background_tasks_changed` traz sempre a lista inteira do que está vivo. `task_started`, `task_progress`, `task_updated` e `task_notification` dão a descrição, o passo atual, o tempo e o fim de cada tarefa.
- Com `forwardSubagentText`, o texto do subagente vem com `parent_tool_use_id`. Depois, `listSubagents` e `getSubagentMessages` o leem do histórico.
- Uma mensagem enviada durante a resposta entra na fila do Claude Code. Com `uuid`, `command_lifecycle` diz quando ela é lida (`queued`, `started`, `completed`, `cancelled`), e `cancelAsyncMessage` a retira. O `result` lista em `user_message_uuids` as que atendeu: podem ser várias.
- O `started` de uma mensagem que começa uma resposta vem antes do `init`; o de uma lida no meio, logo depois do `tool_result`. `cancelled` também chega para a mensagem em andamento, depois do `result`.
- `interrupt({ cancelQueued: true })` esvazia a fila e avisa cada `cancelled` antes do `result`.
- O identificador da tarefa de um subagente é o `agentId` do resultado e o `agentID` do `canUseTool`. O resultado vem com uma moldura em inglês em volta do relatório, que o app retira (`read_report`).
- Quando uma tarefa em segundo plano termina, o Claude Code pode começar uma resposta sozinho. O `result` dela não tem `user_message_uuids`, e não pode virar o `TurnEnd` de uma mensagem.

## Navegador usado pelo Claude: provado, para a etapa 6C (30/12/2026)

- A ponte pode oferecer ferramentas do app por um servidor MCP dentro do próprio processo (`mcpServers` com `type: "sdk"` e um objeto com `connect`), sem pacote novo. Cada uso passa pelo `canUseTool`.
- O WebView2 aceita o protocolo de depuração do Chromium por `call_dev_tools_protocol_method`: ler a página (`Accessibility.getFullAXTree`), escrever, clicar com clique real e fotografar. Não abre porta de rede, que qualquer programa poderia usar.
- O servidor MCP interno convive com o `--mcp-config` do app. O `tools/call` traz `_meta["claudecode/toolUseId"]`, que liga a ação ao cartão dela.
- `backendDOMNodeId` identifica um elemento enquanto o documento é o mesmo; `loaderId`, de `Page.getFrameTree`, diz se ainda é. `Page.createIsolatedWorld` roda os nossos scripts fora do alcance dos da página.
- Um site muda de endereço sem navegar (`history.pushState`): o endereço é lido do WebView2 a cada resposta.
- O texto do rótulo de uma lista inclui as opções dela, e uma caixa de marcar desenhada pelo site não tem tamanho: `look.js` trata os dois casos.

## Riscos

| Risco | O que fazer |
|---|---|
| Regras de uso do SDK com assinatura em app público | Consultar a Anthropic antes de publicar; ver a pergunta 1 em `1-requisitos.md` |
| Atualização do Claude Code quebra algo | Teste de cobertura a cada versão nova e a saída "Abrir no terminal" |
| Queda da ponte afeta todas as conversas | Religar sozinha e retomar cada uma por `resume` |
| Conversa aberta no app e no terminal ao mesmo tempo | O app fecha a dele antes de abrir o terminal (F19) |
| O app estragar um `settings.json` do Claude Code | Ler de novo antes de gravar, manter o texto dos campos desconhecidos, recusar arquivo inválido e gravar por inteiro ou nada |
| Windows 10 sem o WebView2 | O Visor diz o que falta, e os arquivos abrem pelo programa do Windows. A máquina windows-2022 do teste confere |
| Reforma longa sem versão utilizável | Cada etapa do `6-plano.md` termina com o app funcionando |

## Descobertas da etapa 8 (31/12/2026)

- `claude plugin list --available --json` traz a loja inteira da Anthropic, com mais de 8 mil plugins, em menos de um segundo e já na ordem de uso. Os instalados saem dessa lista.
- Pedir o que já está feito (ligar um plugin ligado) responde `outcome: "failed"` com `alreadyInGoalState`. O app trata como sucesso.
- `skillOverrides` usa o nome da pasta da skill, e não o do cabeçalho.
- `mcpServerStatus` responde em cerca de 0,4 s, com os servidores ainda em `pending`; o app pergunta de novo até eles se ligarem. Os de plugin se chamam `plugin:<plugin>:<nome>`.
- `toggleMcpServer` grava em `disabledMcpServers`, só da pasta. Não há comando para mudar um servidor: o app o retira e põe o novo; se o novo for recusado, o de antes volta.
- `claude mcp add-json <nome> -` lê a configuração pela entrada. Dentro de uma sessão do Claude Code ele a recusa, e por isso esse passo só foi testado com um Claude Code de mentira.

## Descobertas da etapa 9 (31/12/2026)

- As configurações do projeto são só as da pasta aberta. As das pastas acima, até a raiz do git, não são lidas.
- `resolveSettings({ settingSources: [] })` devolve só o que a empresa definiu, em cerca de 0,1 s e sem gastar cota.
- Dentro de uma regra, `(`, `)` e `\` levam uma `\` antes: `Bash(node -e "f\(1\)")`. Um caminho absoluto do Windows começa com duas barras: `Read(//d/Fotos/**)`.
- Os `CLAUDE.md` são lidos da pasta mais alta para a atual. O Claude Code não leu o `AGENTS.md`. Uma regra com `paths` no cabeçalho só entra com os arquivos que combinam.
- As anotações ficam na pasta com o nome da raiz do git; em uma cópia separada, a do repositório principal.
- Trocar um arquivo que outro programa está lendo dá "Acesso negado". `disk::replace` insiste por até 0,4 s.
