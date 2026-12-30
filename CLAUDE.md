# CLAUDE.md

This file provides guidance to Claude Code (claude.ai/code) when working with code in this repository.

SharkAgent (antes FinAgent; só a pasta mantém o nome antigo) é um cliente desktop de IA para programação, para Windows, com vários provedores. Um único crate Rust em `app/`, com interface WinUI 3 pelo `windows-reactor`, e uma ponte em Node, em `bridge/`, que fala com o Claude Code. A reforma 2.0 em andamento está em `docs/planejamento/`. O `README.md` descreve o uso, o formato do `providers.json` e a função de cada arquivo.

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
cargo test -- --ignored real_plugins           # liga os servidores MCP da biblioteca; usa a rede
cargo test -- --ignored real_github            # lista e baixa repositórios do GitHub; não instala
cargo test -- --ignored real_preparation       # modelo de voz instalado, sem som (real_voice toca de verdade)
cargo test -- --ignored real_transcription     # o ditado transcreve a voz do app, sem som
cargo test -- --ignored real_conversation      # conversa por voz simulada, sem som nem microfone
cargo test -- --ignored --nocapture real_comparison  # texto falado x texto entendido; SHARKAGENT_TEXTS troca as frases
cargo build --release                          # target\release\SharkAgent.exe
```

- **Versão para outras máquinas:** uma tag `v…` igual à `version` do `Cargo.toml` roda `.github/workflows/publish.yml`, que empacota (`examples/package.rs`), testa a instalação em máquinas limpas (`examples/test_installer.rs`, compilado antes e levado pronto) e publica. `SHARKAGENT_PACKAGE` faz o `build.rs` levar o Windows App Runtime junto; sem ela, o app usa o instalado. Os modelos de voz e de ditado não vão no pacote: o instalador (`installer/sharkagent.iss`) os baixa, presos a uma revisão e a uma soma. Trocar um modelo exige mudar a lista lá e no README.
- O build de release falha enquanto o `SharkAgent.exe` gerado estiver aberto. Ao abrir uma versão nova, feche antes a janela anterior.
- Para testar sem tocar nos dados reais, aponte `SHARKAGENT_CONFIG` para outro `providers.json`: as conversas, o `settings.json`, o log, a biblioteca (`library`) e as pastas `voice` e `dictation` (modelos) ficam ao lado dele. `CLAUDE_CONFIG_DIR` muda a pasta de onde se importam skills e plugins.
- Em debug, `SHARKAGENT_MICROPHONE` põe um arquivo (16 bits, 16 kHz, sem cabeçalho) no lugar do microfone da conversa por voz, para testar a janela.
- Em debug, o diagnóstico sai no console; em release, vai para `sharkagent.log`.

## Arquitetura

Duas metades que só se falam por canais, com os tipos de `protocol.rs`: a interface envia `Command` e recebe `Event`.

```
ui/ (WinUI) ── state.rs ──Command──▶ agent/host.rs ──▶ AgentAdapter ─┬─ claude.rs ─▶ bridge.rs ─▶ Node (bridge/) ─▶ claude
console.rs ◀───────────────Event──── (Outlet: redact)                └─ generic.rs ─▶ models.rs, tools.rs, kit.rs
```

- **`agent/` não conhece a interface.** O `host.rs` mantém as conversas (várias podem trabalhar ao mesmo tempo, separadas por `session_id`), grava em disco e é a única saída de eventos.
- **Dois adaptadores.** `claude.rs` traduz as mensagens do Agent SDK; ferramentas, permissões e histórico são os do Claude Code. `generic.rs` é o agente próprio dos demais provedores: alterna modelo (`models.rs`, três formatos de API) e ferramentas (`tools.rs`, e `kit.rs` para as de plugins).
- **Situação da conversa e limites.** `Status` (modelo e esforço) é de cada conversa e fica salvo com ela; `Limits` é do provedor e vale para todas. No Claude vêm de `getSettings` e da função de uso do SDK, que não gastam cota, e o esforço muda por `applyFlagSettings`; `CheckLimits` pergunta sem conversa aberta, em um processo curto. Nos demais, os limites vêm do cabeçalho das respostas (`models.rs`). A lista de modelos do Claude, com o nome e o esforço padrão de cada um, também é perguntada a ele (`claude::models`); "default" é só um apelido e nunca aparece na tela.
- **A ponte** é um só processo Node para todas as conversas, aberto no primeiro uso e de novo se cair; quem estava respondendo recebe um erro e um `TurnEnd`, e a mensagem seguinte retoma a conversa (`is_alive`). O código dela vai dentro do executável (`include_str!`) e é gravado na pasta `bridge`, ao lado do `providers.json`. O SDK não pode ser redistribuído: `bridge.rs` o baixa do npm, com versão e soma fixas, que mudam juntas. Funções do SDK só são chamadas se estiverem em `METHODS` (`chat.mts`); `getSettings` e a de uso não têm documentação e são o primeiro lugar a olhar se uma versão nova quebrar algo.
- **Provedor novo:** compatível com a OpenAI, só uma entrada no `providers.json`; outro formato HTTP, uma variante de `Api` em `models.rs`; o resto, um `AgentAdapter`. O registro é em `providers.rs`, e a interface não muda.
- **Skills e plugins são do SharkAgent**, não dos provedores: ficam na pasta `library`, copiados do Claude Code por `collection.rs`, que também guarda as escolhas do usuário (`library.json`). `library.rs` os lê e entrega. Ao Claude, `delivery` dá as pastas por `--plugin-dir`, esconde o que é do Claude Code pessoal (`--setting-sources=project,local` e `--settings`) e faz toda skill pedir permissão, que o adaptador concede sozinho às liberadas; as skills soltas chegam a ele como o plugin `shark`. Aos demais, `expand` troca `@nome` pelas instruções, `use_skill` deixa o modelo escolher uma, e `kit.rs` e `mcp.rs` oferecem agentes e servidores. As ativadas em um projeto (`guide`) entram nas instruções de sistema; no Claude isso exige `--system-prompt-snapshot=off`, senão a conversa retomada repetiria as da primeira mensagem.
- **Servidores MCP do usuário** ficam no `mcp.json`, ao lado do `providers.json` (`servers.rs`), no formato do Claude Code, que o recebe por `--mcp-config`; os desligados ficam em `disabledMcpServers`, campo que ele ignora. Para os demais provedores, juntam-se aos dos plugins em `library::kit`. Têm chaves: a janela grava direto no arquivo e só depois avisa o agente (`ServerChange::Saved`), e `protocol::Server` leva o endereço sem nada que possa ser uma.
- **Adicionar e atualizar** seguem três passos, com os comandos `Browse`, `Prepare` (ou `PrepareUpdate`) e `Install`: `source.rs` lista os arquivos de uma pasta ou de um repositório, e `incoming.rs` baixa os escolhidos para `library/staging`, descreve-os e só depois os move. Instala-se a cópia que foi mostrada, nunca uma baixada de novo. Os dois primeiros usam a rede e rodam fora da fila do `host.rs`; o último entra nela. O `ticket` descarta respostas de uma busca abandonada. Do lado da tela, a lógica está em `adding.rs`.
- **Skills soltas desligadas** ficam em `library.json` (`off`) e são escondidas do Claude pela lista `skills` do manifesto que `delivery` grava em `library/skills/.claude-plugin`: `skillOverrides` e `permissions.deny` não valem para skills de plugin.
- **`voice/` lê as respostas em voz alta** com um modelo ONNX local e não passa pelos canais do agente. `state.rs` diz o que ler (`reading`) e entrega só as frases completas (`next_parts`), e `Chat::follow_reading` as repassa ao `Narrator`. Cada leitura tem uma vez (`turn`); pedir outra encerra a anterior. O grafo `flow_step_fp16` roda com tamanho fixo de 600 quadros: sem isso, o DirectML fica umas quatro vezes mais lento. Por isso nenhuma parte pode passar de nove segundos de fala (`script.rs`).
- **`dictation.rs` grava e transcreve**; o texto vai para o rascunho de onde o ditado começou. Os modelos dos dois abrem por `onnx.rs`, que guarda duas armadilhas: o ONNX Runtime só aceita um ambiente por processo, e sem `with_precise_qmm` um modelo de 8 bits devolve lixo em processadores sem VNNI, como o desta máquina. Som e microfone rodam sempre em thread própria: as do `spawn_background` podem ter o COM em um modo que o `cpal` não aceita.
- **A conversa por voz junta os dois:** `Listener::converse` mantém o microfone aberto, `hearing.rs` decide pelo volume quando há fala (e desconta o eco da voz do app), e `State::said` envia o texto, interrompendo o agente se preciso. Enquanto alguém fala a leitura fica em pausa (`Narrator::pause`), e retoma se não eram palavras. A voz nunca concede permissões.
- **`state.rs` é a interface sem WinUI:** métodos recebem eventos ou ações e devolvem os `Commands` a enviar. A tela é refeita a cada tecla; o que for caro (a descrição das ações, os projetos dos menus) é calculado uma vez, ali. Lógica nova de tela entra ali, onde dá para testar; `ui/` só desenha e encaminha. Cores, medidas e peças comuns ficam em `ui/theme.rs`.
- **`update.rs` atualiza o app.** Uma vez por dia o app abre outro processo dele mesmo (`--atualizar`), sem janela, que baixa o instalador do GitHub, confere a soma e espera todos os SharkAgent fecharem para instalar. O instalador e o app conversam por arquivos na pasta `update` (`instalando`, `reabrir`). O desenho é o mesmo dos outros SharkApps.

## Regras que o código precisa manter

- Todo `UserMessage` aceito termina com exatamente um `TurnEnd`, inclusive em erro e interrupção.
- Ferramenta que altera algo, acesso fora da pasta de trabalho e chamada a servidor MCP passam pelo `PermissionGate`. Sem resposta, conta como negado.
- Chaves nunca entram em `protocol.rs`: a tela de ajustes as grava direto no arquivo, por `agent::config` e `agent::servers`, e a interface só recebe `has_key` ou os nomes dos campos. Nenhuma ferramenta ou anexo abre o `providers.json` nem o `mcp.json` (`paths::protected`). Todo valor secreto novo deve ser registrado em `secrets::register`, e todo resultado de ferramenta passa por `redact`. Erros de configuração citam o campo, nunca o conteúdo.
- O app nunca altera a configuração do Claude Code (`~/.claude`); dele só se copia.
- Um caminho de rede (`\\servidor\…`) é reconhecido pelo texto (`paths::is_remote`) e só é tocado depois da permissão: perguntar se ele existe já entrega ao servidor a senha cifrada do usuário.
- Todo `PermissionRequest` termina com um `PermissionClosed`. A ação negada, ou que ficou sem resposta, é gravada com `denied` e nunca aparece como feita.
- Uma resposta que para antes do fim (conexão caída, limite do modelo) é erro: as ferramentas pedidas nela não rodam.
- O cliente HTTP não segue redirecionamento para outro servidor, porque as chaves iriam junto.
- Arquivos do app são gravados por `disk::replace`, que nunca os deixa pela metade.
- As skills que vêm na pasta de trabalho não são usadas, em nenhum provedor, antes de o usuário permitir naquela pasta.
- O que vem de fora chega desligado e sem permissões herdadas, e nada entra na biblioteca antes de o usuário ver. Nomes de arquivos e pastas de fora passam por `source::is_safe` e `collection::check_name`.
- Processos filhos são criados sem janela de console (`shell.rs`) e entram em um `Tree` (`tree.rs`), o grupo do Windows que encerra a árvore toda, inclusive se o app cair. Quem termina sozinho é liberado (`release`), para não fechar o que deixou aberto.

## Testes

`agent/tests.rs` roda o agente inteiro contra um provedor falso, por HTTP de verdade, e o Claude pela ponte de verdade com um SDK falso (`bridge/test/fake-sdk.mjs`, em que a primeira palavra da mensagem diz o que fazer; `Fixture::with_claude`): `Fixture::started(|requisição| Reply::…)` cria pastas temporárias e um servidor local, e `until` espera um evento. Prefira esse caminho para mudanças no agente; os demais módulos têm testes no próprio arquivo.

## Convenções

- Rust sempre que possível; outra linguagem só quando ele não der conta. A ponte é a exceção: TypeScript que o Node executa direto, sem compilar nem instalar pacotes, e que não decide nada.
- Nomes em inglês; comentários, textos da interface e mensagens de erro em português.
- O visual segue o Fluent Design do Windows 11 e o FinLauncher (`D:\DEV\Projetos\FinLancher`, só referência, não editar). Escala tipográfica, cores e cantos são os do WinUI 3, reproduzidos em `ui/theme.rs`: use as constantes de lá, não valores soltos. Cantos de 4 px nos controles e 8 px no que flutua; ícones da Segoe Fluent Icons.

## Particularidades do windows-reactor 0.101

- Em um controle, `.menu()` e `.tooltip()` vêm por último na cadeia.
- O `TextBox` não expõe o cursor; por isso existe `caret.rs`.
- O lado em que um `.menu()` abre também não é exposto: `menus.rs` o ajusta direto no WinUI, quando o botão recebe o foco. `winrt.rs` é a base comum dele e de `font.rs`.
- Só o `TextBlock` tem `.font_family()`. Nos controles e no `RichTextBlock` a letra vem dos recursos do WinUI, que `font.rs` troca, e só vale para o que nasce depois: por isso a chave do corpo da janela inclui a letra.
- A `NavigationView` esconde o `pane_header` quando recolhida; por isso o botão de abrir a lateral é também um item dela.
- Na `TitleBar` só os controles interativos recebem o mouse; o resto, mesmo um `Border` com eventos, arrasta a janela. Essa área só é recalculada quando a barra muda de tamanho (`tabs::nudge`).
- `on_toggled` do `ToggleSwitch` também dispara quando o próprio app muda o valor.
