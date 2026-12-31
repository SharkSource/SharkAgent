# CLAUDE.md

This file provides guidance to Claude Code (claude.ai/code) when working with code in this repository.

SharkAgent (antes FinAgent; só a pasta mantém o nome antigo) é uma interface gráfica para o Claude Code, para Windows. Um único crate Rust em `app/`, com interface WinUI 3 pelo `windows-reactor`, e uma ponte em Node, em `bridge/`, que fala com ele. A reforma 2.0 em andamento está em `docs/planejamento/`. O `README.md` descreve o uso, o formato do `providers.json` e a função de cada arquivo.

## Comandos

Tudo roda a partir de `app/`, menos os testes da ponte (`node --test`, em `bridge/`; o Node 24 precisa estar no PATH, também para os testes do app):

```powershell
cargo run -- C:\projeto                        # janela
cargo run -- --console C:\projeto              # modo texto; exercita o agente sem interface
cargo clippy --all-targets                     # deve ficar sem avisos
cargo fmt --check                              # max_width = 110
cargo test
cargo test nome_do_teste                       # um só teste
cargo test -- --ignored real_claude            # usa o Claude Code instalado e gasta cota do plano
cargo test -- --ignored real_github            # lista e baixa repositórios do GitHub; não instala
cargo test -- --ignored real_preparation       # modelo de voz instalado, sem som (real_voice toca de verdade)
cargo test -- --ignored real_transcription     # o ditado transcreve a voz do app, sem som
cargo test -- --ignored real_conversation      # conversa por voz simulada, sem som nem microfone
cargo test -- --ignored --nocapture real_comparison  # texto falado x texto entendido; SHARKAGENT_TEXTS troca as frases
cargo build --release                          # target\release\SharkAgent.exe
```

- **Versão para outras máquinas:** uma tag `v…` igual à `version` do `Cargo.toml` roda `.github/workflows/publish.yml`, que empacota (`examples/package.rs`), testa a instalação em máquinas limpas (`examples/test_installer.rs`, compilado antes e levado pronto) e publica. `SHARKAGENT_PACKAGE` faz o `build.rs` levar o Windows App Runtime junto; sem ela, o app usa o instalado, e a DLL do WebView2 vem do que o setup já baixou (`copy_viewer`). Os modelos de voz e de ditado não vão no pacote: o instalador (`installer/sharkagent.iss`) os baixa, presos a uma revisão e a uma soma. Trocar um modelo exige mudar a lista lá e no README.
- O build de release falha enquanto o `SharkAgent.exe` gerado estiver aberto. Ao abrir uma versão nova, feche antes a janela anterior.
- Para testar sem tocar nos dados reais, aponte `SHARKAGENT_CONFIG` para outro `providers.json`: as conversas, o `settings.json`, o log, as cópias separadas (`copies`), as imagens coladas (`pasted`) e as pastas `voice` e `dictation` (modelos) ficam ao lado dele. `CLAUDE_CONFIG_DIR` muda a pasta do Claude Code, inclusive a das conversas, que são as de verdade se ela não mudar. Para ver a janela com conversas fictícias, ponha o `fake-sdk.mjs` como `bridge/sdk-<versão>/sdk.mjs` ao lado do `providers.json`, com as conversas em `sessions/`.
- Em debug, `SHARKAGENT_MICROPHONE` põe um arquivo (16 bits, 16 kHz, sem cabeçalho) no lugar do microfone da conversa por voz, para testar a janela.
- Em debug, o diagnóstico sai no console; em release, vai para `sharkagent.log`.

## Arquitetura

Duas metades que só se falam por canais, com os tipos de `protocol.rs`: a interface envia `Command` e recebe `Event`.

```
ui/ (WinUI) ── state/ ──Command──▶ agent/host.rs ──▶ claude.rs ──▶ bridge.rs ──▶ Node (bridge/) ──▶ claude
console.rs ◀───────────────Event──── (Outlet: redact)
```

- **`agent/` não conhece a interface.** O `host.rs` mantém as conversas (várias podem trabalhar ao mesmo tempo, separadas por `session_id`) e é a única saída de eventos.
- **As conversas são do Claude Code.** `sessions.rs` as lista, lê, renomeia, ramifica, arquiva e apaga pelo SDK (`bridge/sessions.mts`), todas as do computador, e guarda no `sessions.json` só o que ele não tem (`Mark`). O `session_id` é o mesmo nos dois. As feitas por programas vêm com `automatic` e só aparecem em Procurar, até serem usadas no app. `store.rs` só lê as conversas das versões 1.x; as que o Claude Code ainda tem viram marcas (`Host::adopt`).
- **Uma conversa aberta em um terminal só é lida** (`ConversationItem::outside`). `terminal.rs` descobre quais são pelas anotações de `~/.claude/sessions`, que não têm documentação, e o `host.rs` as olha a cada 3 segundos. Ao fechar o terminal, a tela relê o histórico (`Conversation::outdated`).
- **Decisões** (permissão, pergunta e plano) chegam pelo `canUseTool` do SDK e são um só `PermissionRequest`. `asks.rs` diz o que mostrar (`Terms`) e traduz a resposta (`Answer`): "Permitir sempre" devolve só as sugestões do Claude Code que a tela mostrou, com o lugar escolhido, e é ele quem grava a regra. Gravada na pasta, ela não faz a confiança ser perguntada de novo (`keep_trust`). Na tela, `state/decision.rs` tem a lógica e `ui/decision.rs` o desenho.
- **Modo de permissão** (`protocol::Mode`) é de cada conversa e fica em `Mark.mode`; o Claude também o muda sozinho, e o app acompanha pela mensagem `status`. "Sem perguntas" (`bypassPermissions`) exige abrir a conversa com `allowDangerouslySkipPermissions`: o `host.rs` a reabre e nunca o guarda.
- **Confiança na pasta** (`trust.rs`, `trust.json`): o que vem nela e pode rodar é mostrado antes, e sem o sim o Claude Code abre só com `settingSources: ["user"]`. A resposta vale para a soma do que foi mostrado; se mudar, pergunta-se de novo.
- **Só o Claude.** `claude.rs` traduz as mensagens do Agent SDK; ferramentas, permissões e histórico são os do Claude Code. As versões 1.x tinham outros provedores: o que há deles no `providers.json` é preservado e ignorado (`config.rs`), e as conversas feitas com eles só podem ser lidas (`ConversationItem::old`).
- **Situação da conversa e limites.** `Status` (modelo e esforço) é de cada conversa e fica salvo com ela; `Limits` é do plano e vale para todas. Vêm de `getSettings` e da função de uso do SDK, que não gastam cota, e o esforço muda por `applyFlagSettings`; `CheckLimits` pergunta sem conversa aberta, em um processo curto. A lista de modelos, com o nome e o esforço padrão de cada um, também é perguntada a ele (`claude::describe`); "default" é só um apelido e nunca aparece na tela.
- **Caixa de mensagem.** O que o Claude Code oferece em uma pasta (`Catalog`: comandos, agentes e estilos) é perguntado uma vez por pasta, em um processo curto que não gasta cota (`claude::catalog`), e a conversa o renova (`commands_changed`). `state/commands.rs` diz o que cada comando faz aqui: `OWN` são os do app, `USELESS` os que não servem na janela, `TERMINAL` os que o Claude Code não informa; um teste cobra que todo comando documentado esteja em um só lugar. `state/draft.rs` tem o texto, os anexos e a lista de `/` e `@` (`Mention`). Modelo, esforço, estilo e modo rápido mudam por `Command::Tune`; os dois últimos ficam só na marca da conversa. O que o próprio Claude Code responde vem com o modelo `<synthetic>`.
- **Fila, raciocínio e tarefas.** A fila é a do Claude Code: `claude.rs` envia a mensagem na hora, com um `uuid`, e segue o `command_lifecycle` dela; a tela a mostra acima da caixa (`Conversation::queue`) até o `Reading`. As ações têm o `id` do Claude Code (`protocol::Call`), e por ele chegam o resultado (`ToolResult`), o pedido de permissão e o que um subagente fez (`Inside`); no histórico, o que ele fez só é lido quando o cartão é aberto (`ReadHelper`). `Task` é um subagente ou algo em segundo plano. Uma conversa ocupada, com fila ou com tarefas vivas não é fechada nem reaberta pelo app (`Session::is_needed`). O raciocínio vem por `showThinkingSummaries`, sem ligar o de quem o desligou. O modo de exibição (`Display`) fica na marca da conversa, e a tela desenha só as últimas partes (`Conversation::parts`). `ui/work.rs` tem o desenho disso tudo; o tempo que passa é de cada texto (`Elapsed`), para não refazer a janela a cada segundo.
- **Voltar a um ponto.** Os arquivos são do Claude Code (`enableFileCheckpointing` e `rewindFiles`, pelo UUID da mensagem, que é o que o app deu a ela). O `Host::go_back` confere de novo o que a tela mostrou, copia a conversa, volta os arquivos e só então corta. O corte (`resumeSessionAt`) só vale para o Claude Code na mensagem seguinte: até lá fica em `Mark.cut`, com a última mensagem que havia (`last`). Se já não for a última, a conversa seguiu em outro lugar, e o corte é esquecido. Antes da primeira mensagem não há o que manter: a conversa inteira é arquivada. Na tela, `state/back.rs`.
- **Alterações e contexto** (`state/changes.rs`, `ui/changes.rs`): `Conversation::changes` soma as edições prontas e é refeita só quando uma ação muda. As da pasta vêm de `agent/git.rs`, fora da fila. A aba delas é `Shown::Changes`, do Visor, mas sem WebView2. O contexto vem de `getContextUsage`, que precisa da conversa aberta (`Host::wake`) e não gasta cota.
- **Cópia separada:** um `git worktree` em `copies`, ao lado do `providers.json`, e `Mark.copy` diz de que projeto é. Para agrupar conversas use `ConversationItem::project`, e não `work_dir`.
- **Anexos.** `paste.rs` lê a área de transferência e grava a imagem colada em `pasted`, reduzida até caber em `attach::MAX_IMAGE`. Só o `Border` aceita arquivos soltos: `ui/mod.rs` envolve com um a conversa inteira.
- **A ponte** é um só processo Node para todas as conversas, aberto no primeiro uso e de novo se cair; quem estava respondendo recebe um erro e um `TurnEnd`, e a mensagem seguinte retoma a conversa (`is_alive`). O código dela vai dentro do executável (`include_str!`) e é gravado na pasta `bridge`, ao lado do `providers.json`. O SDK não pode ser redistribuído: `bridge.rs` o baixa do npm, com versão e soma fixas, que mudam juntas. Funções do SDK só são chamadas se estiverem em `METHODS` (`chat.mts`); `getSettings` e a de uso não têm documentação e são o primeiro lugar a olhar se uma versão nova quebrar algo.
- **Extensões** (skills, plugins, agentes e servidores MCP) são as do Claude Code; o app não guarda cópia. `extensions.rs` (`Keeper`) atende as telas fora da fila do `host.rs`, porque quase tudo espera a rede: um pedido novo do mesmo assunto derruba o anterior, e as mudanças são feitas uma por vez. Depois de cada uma, `Job::Renew` fecha as conversas paradas e marca as ocupadas para reabrir, porque o Claude Code só lê isso ao abrir. A lista chega antes do `Extended`, que encerra o andamento do item (`Extension::item`).
  - `cli.rs` roda `claude plugin …` e `claude mcp …`. O nome vai sempre depois de `--`, e a configuração de um servidor, pela entrada: na linha de comando, as chaves ficariam à vista. Em uma pasta sem confiança, ele roda fora dela.
  - `skills.rs` lê as pastas de skills e agentes. Ligar e desligar é o campo `skillOverrides`, indexado pelo nome da **pasta** da skill, e não tem comando: o app grava só esse campo e mantém o texto dos outros (`Fields`). O da pasta vai para o `settings.local.json`.
  - `plugins.rs` instala e desliga em seguida (`install`). As lojas somam milhares de plugins: a lista fica no agente (`Shelves`), e a tela recebe os 60 que mais combinam.
  - Os servidores são perguntados ao SDK (`mcpServerStatus`), em um processo curto que os liga. Ligar e desligar vale só na pasta. O formulário tem chaves: a janela grava por `servers::save` e só depois avisa o agente (`Extension::ServerSaved`); `protocol::Server` leva o endereço sem nada que possa ser uma.
  - O que o usuário muda na pasta pelo app não faz a confiança ser perguntada de novo (`trust::keep`).
- **Adicionar e atualizar uma skill** segue três passos, com os comandos `Browse`, `Prepare` (ou `PrepareUpdate`) e `Install`: `source.rs` lista os arquivos de uma pasta ou de um repositório, e `incoming.rs` baixa os escolhidos para `incoming`, descreve-os e só depois os move para `~/.claude/skills`, desligados. Instala-se a cópia que foi mostrada, nunca uma baixada de novo. A origem de cada uma fica no `skills.json`. O `ticket` descarta respostas de uma busca abandonada. Do lado da tela, a lógica está em `adding.rs`.
- **Ver o conteúdo.** `content.rs` diz o que é cada arquivo (`Kind`) e acha o citado em uma resposta (`mention`, `find`). `ui/answer.rs` procura os nomes quando a resposta acaba (`search`), e só os achados viram links. `ui/files.rs` desenha imagens, tocadores e cartões. Um clique passa por `links.rs` (`open`, com o endereço `sharkagent:` de um arquivo, ou `show`, com um trecho da conversa) e chega como `Message::Follow`.
- **O Visor** (`state/viewer.rs`, `ui/viewer.rs`, `viewer/`) tem abas, separadas por conversa (`Viewer::owner`); a de maior `used` é a que aparece. Cada uma é um WebView2, recriado a cada conteúdo (`serial`), e as que não estão à vista continuam vivas embaixo, até oito (`AWAKE`). Imagem, vídeo e áudio em tela inteira não são abas (`whole`). O que só a página pode fazer vai por `State::errands`, com o número da aba. As conversas não têm abas, por pedido do usuário. `viewer/mod.rs` monta as páginas (`reply`) e diz aonde cada uma pode ir (`allows`); `viewer/web.rs` abre o controle. A pasta de dados, os argumentos e o fundo só entram por variáveis de ambiente, postas antes de criá-lo e retiradas depois (`prepare`, `forget`), e o perfil é conferido antes de navegar. `assets/viewer` tem o Mermaid e o KaTeX, presos a uma soma.
- **O navegador do Claude** (`agent/browser.rs`) são ferramentas do app, `mcp__sharkagent__browser_*`, que a ponte oferece por um servidor MCP interno (`bridge/tools.mts`), só com janela (`Paths::window`). O agente decide tudo e a tela só executa: ele pede por `Event::Page` (`PageAsk`: abrir, olhar ou chamar uma função do protocolo de depuração do WebView2) e ela responde por `Command::PageReply`. `State::page_ask` recusa se a conversa ou a aba dele não está à vista (`Away`, e o agente tenta de novo) ou se o usuário assumiu a página (`Held`). A permissão é pedida na execução, e não no `canUseTool`, porque depende do que está na página: `assets/browser/look.js` descreve o elemento e `Target::is_final` diz se usá-lo não tem volta. Uma `ref` só vale no documento da última leitura.
- **Vídeo e áudio** usam o `MediaPlayerElement` do WinUI, criado por XAML em `media.rs` ao lado de um texto escondido que marca o lugar. O WinUI não passa um arquivo que está tocando de um tocador para outro (`SetMediaPlayer` derruba o app): a tela inteira abre um segundo e copia ponto, volume e estado. `IsFullWindow` não serve: muda o valor, mas não o tamanho. Só toca o que tem o começo de um arquivo de mídia (`plays`): uma lista de endereços levaria à rede.
- **`dress.rs` completa os textos** que o windows-reactor não sabe pedir: um link que avisa o app, as cores do código, o riscado e os tocadores. Os componentes anotam o que falta ao desenhar, e uma passada na árvore da janela, 50 e 500 ms depois, acha cada um pelo texto.
- **`voice/` lê as respostas em voz alta** com um modelo ONNX local e não passa pelos canais do agente. `state/speech.rs` diz o que ler (`reading`) e entrega só as frases completas (`next_parts`), e `Chat::follow_reading` as repassa ao `Narrator`. Cada leitura tem uma vez (`turn`); pedir outra encerra a anterior. O grafo `flow_step_fp16` roda com tamanho fixo de 600 quadros: sem isso, o DirectML fica umas quatro vezes mais lento. Por isso nenhuma parte pode passar de nove segundos de fala (`script.rs`).
- **`dictation.rs` grava e transcreve**; o texto vai para o rascunho de onde o ditado começou. Os modelos dos dois abrem por `onnx.rs`, que guarda duas armadilhas: o ONNX Runtime só aceita um ambiente por processo, e sem `with_precise_qmm` um modelo de 8 bits devolve lixo em processadores sem VNNI, como o desta máquina. Som e microfone rodam sempre em thread própria: as do `spawn_background` podem ter o COM em um modo que o `cpal` não aceita.
- **A conversa por voz junta os dois:** `Listener::converse` mantém o microfone aberto, `hearing.rs` decide pelo volume quando há fala (e desconta o eco da voz do app), e `State::said` envia o texto, interrompendo o agente se preciso. Enquanto alguém fala a leitura fica em pausa (`Narrator::pause`), e retoma se não eram palavras. A voz nunca concede permissões.
- **`state/` é a interface sem WinUI**, dividida por assunto (`event` e o `State` ficam em `mod.rs`): métodos recebem eventos ou ações e devolvem os `Commands` a enviar. A tela é refeita a cada tecla; o que for caro (a descrição das ações, os projetos dos menus) é calculado uma vez, ali. Lógica nova de tela entra ali, onde dá para testar; `ui/` só desenha e encaminha: `mod.rs` tem a janela e o que vai ao agente, e `message.rs`, as mensagens e o que só muda a tela. Cores, medidas e peças comuns ficam em `ui/theme.rs`.
- **`update.rs` atualiza o app.** Uma vez por dia o app abre outro processo dele mesmo (`--atualizar`), sem janela, que baixa o instalador do GitHub, confere a soma e espera todos os SharkAgent fecharem para instalar. O instalador e o app conversam por arquivos na pasta `update` (`instalando`, `reabrir`). O desenho é o mesmo dos outros SharkApps.

## Regras que o código precisa manter

- Toda `UserMessage` acaba em um `Reading` (o Claude começou a lê-la) ou em um `Withdrawn` (não foi e não será lida). Toda resposta começa em um `Reading` e acaba em exatamente um `TurnEnd`, inclusive em erro e interrupção; uma resposta pode ler várias mensagens. A que o Claude começa sozinho, quando algo em segundo plano termina, tem `Reading { id: None }` e um aviso com o motivo.
- Um subagente que a resposta esperava não passa dela: se o aviso do fim não veio, `end_turn` o dá como parado. Senão a conversa ficaria ocupada para sempre.
- Interromper a resposta não encerra o que está em segundo plano nem nega o que um subagente de lá pediu.
- Tudo o que o Claude Code pede para confirmar passa pelo `PermissionGate`. Sem resposta, conta como negado.
- Nada no cartão de decisão vem escolhido, e um que acabou de aparecer não concede nada por 400 ms (`SETTLING`). O que uma resposta libera aparece por inteiro antes.
- Chaves nunca entram em `protocol.rs`: a tela de ajustes as grava direto no arquivo, por `agent::config` e `agent::servers`, e a interface só recebe `has_key` ou os nomes dos campos. Nenhum anexo abre o `providers.json`, o `mcp.json` das versões 1.x nem o `.claude.json` (`paths::Protected`). Todo valor secreto novo deve ser registrado em `secrets::register`, e tudo o que sai do agente passa por `redact`. Erros de configuração citam o campo, nunca o conteúdo.
- O app só altera o que é do Claude Code (`~/.claude`) a pedido do usuário, na tela, e pelo próprio Claude Code (SDK ou `claude …`). Direto, ele só grava o `skillOverrides`, instala e apaga skills e apaga agentes.
- O app não escreve em uma conversa aberta em um terminal: ela se dividiria em duas.
- O conteúdo do computador abre no Visor sem rede nenhuma, inclusive a do WebRTC (`OFFLINE`), e só alcança o que foi aberto; nada de `file://`. Uma página HTML não lê os arquivos ao lado, só os mostra.
- O texto de uma página nunca concede nada. Ação sem volta no navegador do Claude pede permissão em qualquer modo, sem opção de "sempre", e o elemento é conferido de novo depois do sim. Só o nome que está na página vai para o cartão, não o que o Claude disse.
- Enquanto o Claude usa a página, ela só vai a sites liberados (`browser::may_go`, em `Guard`), e nada acontece nela fora da tela.
- Nada da internet carrega sozinho: uma imagem só é buscada com um clique, e o endereço de um link fica à vista. O Visor recusa downloads, janelas, câmera, microfone e localização.
- O app não executa um arquivo citado: programas e scripts só têm **Mostrar na pasta** (`Found::can_launch`).
- O git só roda em uma pasta em que o usuário confia, sem hooks nem `fsmonitor`: a configuração de um repositório executa programas.
- Voltar a um ponto só faz o que a tela mostrou. O que um comando do terminal mudou não volta, e a janela diz isso.
- Um caminho de rede (`\\servidor\…`) é reconhecido pelo texto (`paths::is_remote`) e a tela não pergunta por ele: perguntar se ele existe já entrega ao servidor a senha cifrada do usuário.
- Todo `PermissionRequest` termina com um `PermissionClosed`. A ação negada, ou que ficou sem resposta, é gravada com `denied` e nunca aparece como feita.
- O cliente HTTP não segue redirecionamento para outro servidor, porque as chaves iriam junto.
- Arquivos do app são gravados por `disk::replace`, que nunca os deixa pela metade.
- Nada do que vem em uma pasta de trabalho é carregado antes de o usuário confiar nela, e a pergunta mostra tudo, sem cortar.
- O que vem de fora chega desligado e sem permissões herdadas, e o usuário vê o que é antes de ligar. Nomes de arquivos e pastas de fora passam por `source::is_safe` e `skills::check_name`.
- Processos filhos são criados sem janela de console (`shell.rs`) e entram em um `Tree` (`tree.rs`), o grupo do Windows que encerra a árvore toda, inclusive se o app cair. Quem termina sozinho é liberado (`release`), para não fechar o que deixou aberto.

## Testes

`agent/tests.rs` roda o agente inteiro pela ponte de verdade, com um SDK falso (`bridge/test/fake-sdk.mjs`, em que a primeira palavra da mensagem diz o que fazer: `eco`, `grava`, `demora`, `opcoes`, `pergunta`, `planeja`, `pensa`, `passos`, `delega`, `fundo`, `termina`, `usa`, `escreve`…). `fake-claude.mjs` faz o papel dos comandos `claude plugin` e `claude mcp`, com o estado na pasta `claude` do teste, que os dois leem. `Fixture::new()` cria pastas temporárias e um servidor local, que faz de GitHub e de servidor MCP; `Fixture::started()` também abre uma conversa; `reply` envia e devolve a resposta, e `until` espera um evento. Os `real_claude` criam conversas de verdade junto das do usuário: `Fixture::close` as apaga (`made`), e nenhum deles pode mostrar ou mudar as outras. Prefira esse caminho para mudanças no agente; os demais módulos têm testes no próprio arquivo.

## Convenções

- Rust sempre que possível; outra linguagem só quando ele não der conta. A ponte é a exceção: TypeScript que o Node executa direto, sem compilar nem instalar pacotes, e que não decide nada.
- Nomes em inglês; comentários, textos da interface e mensagens de erro em português.
- O visual segue o Fluent Design do Windows 11 e o FinLauncher (`D:\DEV\Projetos\FinLancher`, só referência, não editar). Escala tipográfica, cores e cantos são os do WinUI 3, reproduzidos em `ui/theme.rs`: use as constantes de lá, não valores soltos. Cantos de 4 px nos controles e 8 px no que flutua; ícones da Segoe Fluent Icons.

## Particularidades do windows-reactor 0.101

- Em um controle, `.menu()` e `.tooltip()` vêm por último na cadeia.
- `AcceleratorKey` só tem algumas teclas; para as outras (o `O` de `Ctrl+O`), há o `on_preview_key_down` da janela.
- O `TextBox` não expõe o cursor; por isso existe `caret.rs`.
- O lado em que um `.menu()` abre também não é exposto: `menus.rs` o ajusta direto no WinUI, quando o botão recebe o foco. `winrt.rs` é a base comum dele e de `font.rs`.
- O `MenuItem` não aceita ícone: use `menus::item` e `menus::submenu`, que anotam o ícone pelo rótulo, e `menus.rs` o põe no WinUI antes de o menu abrir. Os itens com a marca de escolhido (`checked`) ficam sem ícone.
- Um botão com ícone e rótulo é `theme::named_button`, que segue a cor do botão e dá o nome aos leitores de tela. Ícone novo entra em `theme::glyph` e precisa existir nas duas fontes do Windows, `SegoeIcons.ttf` (11) e `segmdl2.ttf` (10).
- Só o `TextBlock` tem `.font_family()`. Nos controles e no `RichTextBlock` a letra vem dos recursos do WinUI, que `font.rs` troca, e só vale para o que nasce depois: por isso a chave do corpo da janela inclui a letra.
- A `NavigationView` esconde o `pane_header` quando recolhida; por isso o botão de abrir a lateral é também um item dela.
- Um `Flyout` rico não fecha com um clique dentro dele: `menus::close_panel` o fecha.
- Na `TitleBar` só os controles interativos recebem o mouse; o resto, mesmo um `Border` com eventos, arrasta a janela. Essa área só é recalculada quando a barra muda de tamanho (`header::nudge`).
- `on_toggled` do `ToggleSwitch` também dispara quando o próprio app muda o valor.
