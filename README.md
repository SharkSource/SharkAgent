<h1 align="center">
  <picture>
    <source media="(prefers-color-scheme: dark)" srcset="app/assets/shark-nome-escuro.svg">
    <img src="app/assets/shark-nome.svg" width="473" alt="SharkAgent">
  </picture>
</h1>

Cliente desktop de IA para programação, para uso pessoal, com vários provedores:
Claude, OpenAI, Gemini e modelos locais (Ollama, LM Studio etc.).

## Instalação

Baixe o `sharkagent-…-instalador.exe` na [página de versões](https://github.com/SharkSource/SharkAgent/releases)
e abra-o. Serve para Windows 10 (1809) ou 11 de 64 bits, não pede administrador e não precisa de
nada instalado antes. A opção **Voz e ditado** baixa os modelos do Hugging Face (1,5 GB); para
incluí-los depois, abra o instalador de novo. O `.zip` é o mesmo app, sem instalação nem voz.

O programa não tem assinatura digital, então o Windows pode exibir um aviso na primeira vez. Para usar
o Claude, instale também o Claude Code. Desinstalar mantém as conversas e as configurações, a não ser que
você peça para apagá-las.

O app se atualiza sozinho: procura a versão nova no GitHub uma vez por dia, confere a soma do que baixou
e instala quando está fechado. Dá para desligar nos **Ajustes**. A cópia do `.zip` não se atualiza sozinha.

## Código

Tudo em Rust, em um só executável:

```
app/src/
├── main.rs           argumentos e escolha do modo (janela ou console)
├── protocol.rs       mensagens entre a interface e o agente
├── agent/            fala com os provedores; não conhece a interface
│   ├── host.rs       conversas abertas, inclusive em segundo plano
│   ├── adapter.rs    trait AgentAdapter e pedidos de permissão
│   ├── providers.rs  liga cada "type" do providers.json a um adaptador
│   ├── claude.rs     Claude, pelo Claude Code instalado
│   ├── bridge.rs     abre a ponte em Node (pasta bridge/) e baixa o Agent SDK
│   ├── generic.rs    agente próprio, para os demais provedores
│   ├── models.rs     formatos de API: Chat Completions, Responses e Gemini
│   ├── tools.rs      ferramentas do agente próprio (com paths.rs, shell.rs e tree.rs)
│   ├── store.rs      conversas salvas em disco
│   ├── library.rs    skills e plugins: leitura e entrega aos agentes
│   ├── collection.rs biblioteca em disco: importar, remover e escolhas
│   ├── source.rs     o que há em uma pasta ou em um repositório do GitHub
│   ├── incoming.rs   baixar, mostrar e só então instalar ou atualizar
│   ├── kit.rs        agentes e ferramentas que os plugins acrescentam
│   ├── mcp.rs        cliente dos servidores MCP
│   ├── servers.rs    servidores MCP do usuário (mcp.json)
│   ├── attach.rs     arquivos anexados às mensagens
│   ├── config.rs     leitura e alteração do providers.json
│   ├── protect.rs    cifra das chaves do providers.json
│   ├── secrets.rs    remove chaves de tudo que sai do agente
│   └── tests.rs      testes com um provedor falso
├── state.rs          estado da interface, sem nada de WinUI
├── ui/               janela: tema, navegação, conversa, listas e ajustes
├── voice/            leitura das respostas em voz alta
│   ├── script.rs     do Markdown ao que é falado
│   ├── model.rs      modelo de voz: texto em códigos, códigos em som
│   └── player.rs     saída de som e velocidade
├── dictation.rs      microfone, transcrição e conversa por voz
├── hearing.rs        quando a pessoa começa e termina de falar
├── onnx.rs           abertura dos modelos locais de voz e ditado
├── action.rs         traduz chamadas de ferramenta: verbo, alvo, alteração
├── diff.rs           comparação linha a linha
├── markdown.rs       leitura das respostas
├── update.rs         atualização do app pelo GitHub
├── settings.rs       tema, letras, lateral, abas, voz e últimas escolhas
├── picker.rs         seletor de pastas e arquivos do Windows
├── caret.rs          cursor do campo de texto
├── font.rs           letra dos controles do WinUI
├── icon.rs           ícone da janela
├── clipboard.rs      copiar texto
├── console.rs        modo texto
└── terminal.rs       abre um console quando o .exe não tem um
```

## Para desenvolver

- Windows com o Windows App Runtime 2.x, que só a versão empacotada leva junto
- Rust com a toolchain MSVC
- Para o Claude: Claude Code 2.1.261 ou mais novo, com login feito ou `apiKey` no `providers.json`, e
  o Node 24 no PATH. O Agent SDK é baixado do npm no primeiro uso, para `%APPDATA%\SharkAgent\bridge`

## Rodando

```powershell
cd app
cargo run -- C:\caminho\do\projeto                 # janela
cargo run -- --console C:\caminho\do\projeto       # modo texto
cargo run -- --console --provider ollama --model qwen3 C:\caminho\do\projeto
```

Sem a pasta, a janela usa a da última conversa, e o modo console, a atual. No console, `/ajuda` lista os comandos.

Em um `cargo build --release`, o diagnóstico vai para `%APPDATA%\SharkAgent\sharkagent.log`, refeito a cada execução.

### Publicar uma versão

Mude a `version` no `app/Cargo.toml`, faça o commit e envie uma tag com o mesmo número:

```powershell
git tag v0.2.0
git push origin v0.2.0
```

O GitHub testa o código, gera o zip e o instalador (`app/examples/package.rs` e
`installer/sharkagent.iss`), instala, abre, atualiza e desinstala em duas máquinas limpas
(`app/examples/test_installer.rs`) e só então publica. Para gerar o zip neste computador, rode
`cargo run --example package` em `app/`.
Iniciado à mão, o fluxo **Publicar** faz tudo, menos publicar.

## Configuração

Os provedores, as chaves, o tema e as letras ficam em **Ajustes**, dentro do app; a seção
**Provedores** tem os dois primeiros. Os dados são
gravados em `%APPDATA%\SharkAgent`: `providers.json` (provedores e chaves, cifradas pelo
Windows para a sua conta), `mcp.json` (servidores MCP e as chaves deles, em texto puro) e `settings.json` (tema, letras,
lateral, abas, voz e últimas escolhas). O formato do primeiro, para quem quiser editar:

```json
{
  "providers": [
    { "id": "claude", "type": "claude-code", "name": "Claude", "models": [] },
    { "id": "openai", "type": "openai", "name": "OpenAI", "apiKey": "sk-...", "models": [] },
    { "id": "gemini", "type": "google", "name": "Gemini", "apiKey": "...", "models": [] },
    { "id": "ollama", "type": "openai-compatible", "name": "Ollama", "baseUrl": "http://localhost:11434/v1", "models": [] }
  ]
}
```

| campo     | uso                                                                  |
|-----------|----------------------------------------------------------------------|
| `id`      | identificador único                                                  |
| `type`    | `claude-code`, `openai`, `google` ou `openai-compatible`             |
| `name`    | nome na interface (opcional)                                         |
| `models`  | modelos do seletor; vazio consulta a lista no próprio provedor       |
| `apiKey`  | chave; no Claude é opcional e substitui o login                      |
| `baseUrl` | obrigatório em `openai-compatible`, opcional em `openai` e `google`  |

Uma chave colada no arquivo vale na hora, e o app a troca pela forma cifrada (`dpapi:…`) na primeira
leitura. Ela só abre na mesma conta do mesmo computador: em outro, cole a chave de novo.

O Ollama costuma usar uma janela de contexto pequena e corta o início da conversa sem
avisar. Para usar ferramentas, aumente-a (variável `OLLAMA_CONTEXT_LENGTH`) e escolha um
modelo com suporte a tools.

## Conversas

Cada conversa é um arquivo JSON em `%APPDATA%\SharkAgent\conversations`, salvo ao fim de
cada resposta. Ao reabrir uma, a próxima mensagem continua com o contexto anterior. Uma
conversa em andamento segue trabalhando enquanto outra está na tela; o ponto ao
lado do título, na navegação, fica cheio quando ela espera uma decisão sua.

Embaixo da caixa de mensagem ficam a pasta do projeto, o modelo, o esforço e os limites. O esforço
só aparece nos modelos do Claude que o aceitam, e pode mudar no meio da conversa. `Enter` envia, e
`Shift+Enter` quebra a linha. **Limites** mostra quanto já foi usado do provedor escolhido e quando
renova: o Claude informa o plano (5 horas e semanal) a qualquer momento; a OpenAI e alguns
compatíveis informam pedidos e tokens junto com cada resposta; o Google e os modelos locais não
informam nada.

Cada conversa aberta ganha uma aba na barra de título, com o mesmo ponto: vazado enquanto o agente
trabalha, cheio quando espera você. `Ctrl+Tab` e `Ctrl+Shift+Tab` passam de uma a outra, e
`Ctrl+W`, o X ou o botão do meio do mouse fecham. Fechar a aba não exclui a conversa nem para o
agente. As abas voltam quando o app é reaberto.

Na lateral, **Criar** (`Ctrl+N`) começa uma conversa e **Procurar** (`Ctrl+P`) abre a lista de
todas, com um campo de busca: `Enter` abre a primeira encontrada e `Esc` volta para onde você
estava. O botão `…` de uma
conversa da lateral, ou o botão direito nela, permite:

- **Marcar como não lida**: o nome fica em negrito até você abri-la.
- **Fixar** e **Mudar o nome**.
- **Mover para projeto**: o agente passa a trabalhar na pasta escolhida, a partir da próxima
  mensagem. Nenhum arquivo é movido.
- **Mover para a seção**: agrupa conversas na lateral com um nome seu.
- **Arquivar**: tira da lateral. As arquivadas ficam no fim de **Procurar**, e enviar uma
  mensagem a uma delas a traz de volta.
- **Apagar**: do computador, sem volta.

Os projetos têm um menu parecido. O nome que você der a um projeto só vale no app: a pasta
não é renomeada. Arquivar ou apagar um projeto faz o mesmo com as conversas dele, e nunca
mexe nos arquivos da pasta. Os arquivados ficam no fim da página de projetos.

Clicar em um projeto da lateral começa uma conversa na pasta dele. O botão de menu, na
barra de título, recolhe a lateral aos ícones; em janelas estreitas ela já começa
recolhida e, quando aberta, fica por cima da página.

Com o Claude, o contexto fica no histórico do próprio Claude Code: se ele for apagado, a
conversa ainda pode ser lida, mas não continuada.

## Anexos

O `+` da caixa de mensagem adiciona arquivos, de qualquer pasta:

- **Imagens** (PNG, JPEG, GIF e WebP, até 3,7 MB) vão como imagens. O modelo escolhido
  precisa aceitá-las, o que nem todo modelo local faz.
- **Textos** vão junto da mensagem, até 200 KB somados.
- **Os demais** são só citados pelo caminho, e o agente os abre com as ferramentas dele.

O `providers.json` é recusado, porque contém as chaves. Fora do Claude, o conteúdo dos
anexos fica guardado no arquivo da conversa, para ela poder ser continuada.

## Voz

O alto-falante embaixo de uma resposta a lê em voz alta, e o mesmo botão para a leitura. Em
**Ajustes** dá para ler todas automaticamente, enquanto são escritas, e escolher a velocidade e a saída de som.
Trechos de código não são lidos. Enviar uma mensagem, ditar ou sair da conversa cala a voz.

Tudo roda neste computador: o texto em códigos de fala no processador, o som na placa de
vídeo, por DirectML. O modelo ocupa 800 MB em disco e cerca de 1,2 GB de memória. Com a
leitura automática ligada, ele abre junto com o app, para a primeira leitura não esperar; sem ela, só
quando você pede para ouvir. Sai da memória após meia hora sem uso. Um programa pesado aberto, como um jogo, atrasa a voz.

O instalador baixa os arquivos do modelo para `%APPDATA%\SharkAgent\voice`; sem eles, o botão não
aparece. Eles são o Chatterbox multilíngue v3 em ONNX:

| Origem, no Hugging Face | Arquivos |
| --- | --- |
| `Masterx/chatterbox-multilingual-v3-ONNX` | `tokenizer.json`, `embed_tokens.onnx`, `language_model_q4.onnx` e os `.onnx_data` deles |
| `KitsuMate/chatterbox-multilingual-v3-onnx` | `flow_prepare_slim.onnx`, `flow_step_fp16.onnx`, `vocoder_prefix_sum.onnx` e os `.onnx.data` deles |

## Ditado

O microfone da caixa de mensagem, ou `Ctrl+R`, começa a ouvir. `Enter` ou o mesmo botão
termina, e o texto, já pontuado, aparece na caixa para revisar e enviar; `Esc` descarta. A
gravação para sozinha em cinco minutos. O áudio não é salvo nem sai deste computador.

O instalador baixa os arquivos para `%APPDATA%\SharkAgent\dictation` (670 MB); sem eles, o botão não
aparece. Eles vêm de
`istupakov/parakeet-tdt-0.6b-v3-onnx`, no Hugging Face: `vocab.txt`, `nemo128.onnx`,
`encoder-model.int8.onnx` e `decoder_joint-model.int8.onnx`. O modelo é o Parakeet TDT 0.6B v3,
da NVIDIA (CC BY 4.0), e roda em processadores de qualquer marca.

## Conversa por voz

O fone de ouvido da caixa de mensagem abre o microfone e o deixa aberto: cada fala vira uma
mensagem quando você faz uma pausa de quase um segundo, e a resposta é falada enquanto é
escrita. Falar por cima cala a voz e interrompe o agente; se não eram palavras, ela continua de
onde parou. Com caixas de som funciona, mas com fone é mais fácil interromper.

Pedidos de permissão são avisados em voz alta, mas só valem com clique, porque o microfone
também ouve outras pessoas. `Esc`, o mesmo botão ou sair da conversa fecham o microfone, e ele
fecha sozinho após dez minutos sem ninguém falar. Precisa dos modelos de voz e de ditado.

## Skills e plugins

O SharkAgent tem a sua própria biblioteca, em `%APPDATA%\SharkAgent\library`, e só o que está
nela vale nas conversas, com qualquer provedor. Há duas formas de trazer itens, nas seções Skills e
Plugins dos **Ajustes**:

- **Importar do Claude Code** copia o que você marcar; o original não muda, e cada plugin chega
  ligado ou desligado como está lá.
- **Adicionar** procura em um repositório público do GitHub (`dono/repositório` ou o endereço da
  página, inclusive o de uma pasta dentro dele) ou em uma pasta do computador. Você marca o que quer,
  confere os arquivos e o que eles podem executar, e só então instala. Tudo chega desligado.

Nenhuma skill ou plugin se atualiza sozinho. No menu do item, **Buscar atualização** traz a versão nova da mesma origem
e mostra o que muda antes de trocar; suas escolhas continuam. O que você alterou à mão nos arquivos da
biblioteca aparece como diferença e se perde se você confirmar.

A lista do que pode ser executado ajuda a decidir, mas não é garantia: instruções em texto também
podem pedir que o agente rode comandos. Instale só de quem você confia.

**Skills** são instruções para uma tarefa. Cada uma pode ser usada de quatro formas:

- **Chamada por você:** digite `@` em qualquer ponto da mensagem e escolha; as setas movem,
  `Enter` ou `Tab` completa e `Esc` fecha a lista. Dá para chamar mais de uma.
- **Sugerida pelo agente:** ele pede para usar uma skill, e você permite ou nega.
- **Automática:** no menu da skill, "Deixar o agente usar sozinho" dispensa a pergunta.
- **Sempre, em um projeto:** no mesmo menu, "Usar sempre em" põe as instruções em toda conversa
  daquela pasta. Elas ocupam a memória do modelo; o menu mostra quanto.

As skills que vêm em `.claude/skills` na pasta do projeto só são usadas depois que você permite. O app
pergunta uma vez por pasta.

**Plugins** são pacotes de skills, agentes e servidores MCP. Um botão liga o plugin em todos os
provedores. O Claude os usa por inteiro; para os demais, o app adapta o que tem formato aberto:

| Parte do plugin | Nos demais provedores |
| --- | --- |
| Skills e comandos | `@plugin:nome` envia as instruções; a ferramenta `use_skill` deixa o agente escolher |
| Agentes | ferramenta `use_agent`; o agente só recebe as ferramentas que o arquivo dele permite |
| Servidores MCP | ferramentas `find_plugin_tools` e `call_plugin_tool`; o servidor só liga quando é usado |
| Hooks, LSP e mudanças na tela do Claude Code | não funcionam |

Uma skill que dependa de recursos próprios do Claude Code pode funcionar só em parte.

## Servidores MCP

Um servidor MCP dá ferramentas novas ao agente, como acesso a um banco de dados. Em **Ajustes**, na
seção **MCP**, **Adicionar** aceita dois tipos:

- **Programa neste computador:** o comando que o inicia, como
  `npx -y @modelcontextprotocol/server-memory`, e as variáveis de ambiente de que ele precisa.
- **Endereço na internet:** o endereço e os cabeçalhos, como `Authorization: Bearer sua-chave`. Não há
  login pelo navegador (OAuth) nem suporte ao formato antigo, SSE, fora do Claude.

Ao salvar, o app liga o servidor uma vez, conta as ferramentas dele e mostra o motivo se não der certo;
**Testar**, no menu, repete isso. Cada servidor tem um botão, que vale para todos os provedores. A seção
lista também os servidores dos plugins ligados, que ligam e desligam com o plugin.

O `mcp.json` usa o formato do Claude Code (`mcpServers`), com os desligados em `disabledMcpServers`. Os
valores aceitam `${VARIAVEL}`, trocada pela variável de ambiente do Windows.

## Claude

Para valer só a biblioteca, o Claude roda no app sem as suas configurações pessoais do Claude Code:
plugins, skills, agentes, hooks, permissões já liberadas e o `CLAUDE.md` global. Continuam valendo o
`CLAUDE.md` e as configurações do projeto, as skills que já vêm no Claude Code e os conectores da sua
conta. Dos servidores MCP, ele recebe os do app. Fora dele, nada muda.

## Permissões e segurança

- **Claude:** valem as regras do Claude Code, incluindo as suas configurações e as do
  projeto aberto (que podem conter hooks). Abra só pastas em que confia.
- **Demais provedores:** `write_file`, `edit_file` e `run_command` sempre pedem
  permissão. `read_file`, `list_dir` e `search_text` são livres na pasta de trabalho e
  pedem permissão fora dela. `call_plugin_tool` sempre pede, e os agentes de plugins
  seguem estas mesmas regras.
- **Servidores MCP:** um servidor local é um programa e roda com os seus privilégios. As chaves dos que
  vêm em plugins saem das variáveis de ambiente; as dos seus ficam no `mcp.json`.
- Um comando autorizado roda com os seus privilégios, sem sandbox.
- As ferramentas de arquivo recusam o `providers.json` e o `mcp.json`, e as chaves são trocadas por
  `[REDACTED]` nos eventos, nos logs, nas conversas salvas e nos resultados de ferramentas.

## Como as partes conversam

A interface envia `Command` e recebe `Event` (em `protocol.rs`) por canais. Regras:

- Todo `UserMessage` aceito termina com exatamente um `TurnEnd`.
- Várias conversas podem trabalhar ao mesmo tempo; `session_id` diz de qual é cada evento.
- `Session` pode se repetir: o Claude só informa o modelo real no primeiro turno.

O Claude é conduzido pelo Agent SDK oficial, em um processo Node que serve a todas as
conversas: a ponte, na pasta `bridge/`. Ela troca com o app uma mensagem JSON por linha e só
repassa o que o SDK diz; `agent/bridge.rs` a abre e a religa se cair, e `agent/claude.rs`
interpreta as mensagens. O SDK não vai no pacote, porque a licença dele não permite: a versão e
a soma ficam fixas em `agent/bridge.rs`.

## Novo provedor

Se ele fala o formato da OpenAI, basta uma entrada `openai-compatible` no
`providers.json`. Se tem um formato HTTP próprio, acrescente uma variante a `Api`, em
`agent/models.rs`. Nos outros casos, implemente `AgentAdapter`. Os dois são ligados a um
`type` em `agent/providers.rs`, e a interface não muda.

## Testes

```powershell
cd app
cargo test
cargo test -- --ignored real_claude    # usa o Claude real e um pouco da cota
cargo test -- --ignored real_preparation   # gera uma frase com o modelo de voz, sem som
cargo test -- --ignored real_transcription # o ditado transcreve a voz do app, sem som
cargo clippy --all-targets
cd ../bridge
node --test                            # a ponte, com um SDK de mentira
```

## Licença

[PolyForm Noncommercial 1.0.0](LICENSE.md): uso, cópia e mudanças livres para fins não comerciais. As bibliotecas usadas
e os modelos de voz têm as próprias licenças. O SharkAgent não tem vínculo com os provedores de IA citados.
