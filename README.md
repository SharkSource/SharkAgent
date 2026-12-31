<h1 align="center">
  <picture>
    <source media="(prefers-color-scheme: dark)" srcset="app/assets/shark-nome-escuro.svg">
    <img src="app/assets/shark-nome.svg" width="473" alt="SharkAgent">
  </picture>
</h1>

Uma janela do Windows para o [Claude Code](https://code.claude.com/docs), para uso pessoal: conversas,
projetos, um navegador com abas, permissões com a alteração na tela, volta a um ponto anterior, voz e ditado. O trabalho é feito pelo Claude Code
instalado no seu computador, com a sua conta, as suas configurações e as conversas que você já tem.

> **Este código é a versão 2.0, em construção.** Ela troca os vários provedores da 1.x só pelo Claude,
> e ainda não tem instalador. A versão publicada é a 1.1.0, que segue no ramo `main`. O que falta está
> no [plano](docs/planejamento/6-plano.md).

## Instalação

Vale para a versão publicada, a 1.1.0; para usar a 2.0, veja [Para desenvolver](#para-desenvolver).

Baixe o `sharkagent-…-instalador.exe` na [página de versões](https://github.com/SharkSource/SharkAgent/releases)
e abra-o. Serve para Windows 10 (1809) ou 11 de 64 bits, não pede administrador e não precisa de
nada instalado antes. A opção **Voz e ditado** baixa os modelos do Hugging Face (1,5 GB); para
incluí-los depois, abra o instalador de novo. O `.zip` é o mesmo app, sem instalação nem voz.

O programa não tem assinatura digital, então o Windows pode exibir um aviso na primeira vez. O Claude Code é
instalado à parte. Desinstalar mantém as conversas e as configurações, a não ser que você peça para
apagá-las.

O app se atualiza sozinho: procura a versão nova no GitHub uma vez por dia, confere a soma do que baixou
e instala quando está fechado. Dá para desligar nos **Ajustes**. A cópia do `.zip` não se atualiza sozinha.

## Código

Em Rust, com uma ponte pequena em TypeScript, na pasta `bridge/`, que o Node executa para falar com o Claude Code:

```
app/src/
├── main.rs           argumentos e escolha do modo (janela ou console)
├── protocol.rs       mensagens entre a interface e o agente
├── agent/            conduz o Claude Code; não conhece a interface
│   ├── host.rs       conversas abertas, inclusive em segundo plano
│   ├── claude.rs     uma conversa com o Claude, os modelos e os limites
│   ├── bridge.rs     abre a ponte em Node (pasta bridge/) e baixa o Agent SDK
│   ├── events.rs     o que uma conversa emite e os pedidos que esperam resposta
│   ├── asks.rs       o que mostrar de cada pedido e o que devolver ao Claude Code
│   ├── sessions.rs   as conversas do Claude Code e as marcas do app (sessions.json)
│   ├── terminal.rs   conversas abertas em um terminal
│   ├── trust.rs      confiança em uma pasta (trust.json)
│   ├── export.rs     conversa em Markdown
│   ├── store.rs      conversas das versões 1.x, só para ler
│   ├── library.rs    skills e plugins: leitura e entrega ao Claude
│   ├── collection.rs biblioteca em disco: importar, remover e escolhas
│   ├── source.rs     o que há em uma pasta ou em um repositório do GitHub
│   ├── incoming.rs   baixar, mostrar e só então instalar ou atualizar
│   ├── mcp.rs        teste dos servidores MCP
│   ├── servers.rs    servidores MCP do usuário (mcp.json)
│   ├── attach.rs     arquivos anexados às mensagens
│   ├── files.rs      arquivos da pasta, para citar com @
│   ├── git.rs        alterações de uma pasta e a cópia separada de uma conversa
│   ├── config.rs     pastas do app e a chave de API (providers.json)
│   ├── browser.rs    o navegador do Claude: o que ele lê, faz e o que pede permissão
│   ├── protect.rs    cifra da chave de API
│   ├── http.rs       acesso à rede
│   ├── tree.rs       encerra um programa e os filhos dele (com shell.rs e paths.rs)
│   ├── secrets.rs    remove chaves de tudo que sai do agente
│   └── tests.rs      testes com um Claude de mentira
├── state/            estado da interface, sem nada de WinUI: conversa, mensagem, comandos, projetos, abas do Visor, alterações, voz
├── ui/               janela: tema, navegação, conversa, tarefas, listas e ajustes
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
├── content.rs        o que é cada arquivo citado e quem pode mostrá-lo
├── highlight.rs      cores do código
├── links.rs          cliques em endereços, arquivos e códigos da conversa
├── viewer/           o Visor: as páginas que ele mostra e o WebView2, com o que é recusado
├── media.rs          vídeo e áudio na conversa e a tela inteira
├── picture.rs        busca uma imagem da internet, a pedido
├── dress.rs          links, cores e riscado, que o windows-reactor não sabe pedir ao WinUI
├── update.rs         atualização do app pelo GitHub
├── settings.rs       tema, letras, lateral, voz e últimas escolhas
├── picker.rs         seletor de pastas e arquivos do Windows
├── caret.rs          cursor do campo de texto
├── font.rs           letra dos controles do WinUI
├── icon.rs           ícone da janela
├── clipboard.rs      copiar texto
├── paste.rs          colar imagens e arquivos
├── console.rs        modo texto
└── terminal.rs       abre um console quando o .exe não tem um
```

## Para desenvolver

- Windows com o Windows App Runtime 2.x, que só a versão empacotada leva junto
- Rust com a toolchain MSVC
- Claude Code 2.1.261 ou mais novo, com login feito (`claude auth login`) ou uma chave de API
- O Visor precisa da `Microsoft.Web.WebView2.Core.dll` ao lado do executável. Se o `cargo` avisar que ela falta, compile uma vez com `SHARKAGENT_PACKAGE=1`, que a baixa
- Node 24 no PATH. O Agent SDK é baixado do npm no primeiro uso, para `%APPDATA%\SharkAgent\bridge`

## Rodando

```powershell
cd app
cargo run -- C:\caminho\do\projeto                 # janela
cargo run -- --console C:\caminho\do\projeto       # modo texto
cargo run -- --console --model haiku C:\caminho\do\projeto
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

O tema, as letras e a voz ficam em **Ajustes**, dentro do app. Na seção **Conta** está a situação do
Claude Code e uma chave de API, que é opcional: sem ela, vale a conta com que você entrou no Claude Code;
com ela, o uso é cobrado pela chave, e não pelo plano.

Os dados são gravados em `%APPDATA%\SharkAgent`: `settings.json` (tema, letras, lateral, voz e
últimas escolhas), `sessions.json` (conversas fixadas, seções e outras marcas), `trust.json` (as pastas em
que você confia), `mcp.json` (servidores MCP e as chaves deles, em texto puro) e `providers.json` (a chave
de API). O último tem este formato, para quem quiser editar:

```json
{
  "providers": [
    { "id": "claude", "type": "claude-code", "apiKey": "", "models": [] }
  ]
}
```

`models` limita os modelos do seletor (ex.: `["opus", "haiku"]`); vazio, mostra todos os da conta. Uma chave
colada no arquivo vale na hora, e o app a troca pela forma cifrada (`dpapi:…`) na primeira leitura. Ela
só abre na mesma conta do mesmo computador: em outro, cole a chave de novo.

**Quem vem da 1.x:** os outros provedores que estiverem no arquivo ficam como estão e não são usados. As
conversas feitas com o Claude continuam, com o nome, a seção e a fixação. As dos outros provedores, em
`%APPDATA%\SharkAgent\conversations`, podem ser lidas e copiadas, mas não continuadas.

## Conversas

As conversas são as do Claude Code, e o app mostra todas as deste computador, de qualquer pasta, inclusive
as que você começou no terminal. O nome, o arquivamento e a exclusão valem nos dois. As feitas por programas,
como as do `claude -p`, ficam só em **Procurar**, no fim, até você usar uma delas. Uma conversa em andamento segue trabalhando enquanto outra está na tela; o ponto ao
lado do título, na navegação, fica cheio quando ela espera uma decisão sua.

Embaixo da caixa de mensagem ficam a pasta do projeto, o modelo e os limites. O botão do modelo traz também o
esforço, nos modelos que o aceitam, o estilo das respostas e o modo rápido, que é cobrado à parte e começa
desligado. Tudo pode mudar no meio da conversa e vale a partir da mensagem seguinte; o estilo e o modo rápido
são só daquela conversa. `Enter` envia, e `Shift+Enter` quebra a linha. **Limites** mostra quanto já foi usado do plano (5 horas e semanal) e quando
renova.

As conversas ficam na lateral, com o mesmo ponto: vazado enquanto o agente trabalha, cheio quando espera
você. Ir para outra não para a primeira.

Na lateral, **Criar** (`Ctrl+N`) começa uma conversa e **Procurar** (`Ctrl+P`) abre a lista de
todas, com um campo de busca: `Enter` abre a primeira encontrada e `Esc` volta para onde você
estava. O botão `…` de uma
conversa da lateral, ou o botão direito nela, permite:

- **Marcar como não lida**: o nome fica em negrito até você abri-la.
- **Fixar** e **Mudar o nome**.
- **Mover para projeto**: o agente passa a trabalhar na pasta escolhida, a partir da próxima
  mensagem. Nenhum arquivo é movido.
- **Mover para a seção**: agrupa conversas na lateral com um nome seu.
- **Exibição**: o quanto a conversa mostra (veja [O que o Claude está fazendo](#o-que-o-claude-está-fazendo)).
- **Ramificar**: cria uma cópia, para seguir por outro caminho sem mudar a original.
- **Abrir no terminal**: continua a conversa no Claude Code. Enquanto ela estiver lá, o app só a mostra,
  porque escrever nos dois lugares a dividiria em duas. Ao fechar o terminal, ela volta a ser daqui.
- **Exportar**: grava a conversa em Markdown.
- **Arquivar**: tira da lateral. As arquivadas ficam no fim de **Procurar**, e enviar uma
  mensagem a uma delas a traz de volta.
- **Apagar**: do computador e do Claude Code, sem volta.

Os projetos têm um menu parecido. O nome que você der a um projeto só vale no app: a pasta
não é renomeada. Arquivar ou apagar um projeto faz o mesmo com as conversas dele, e nunca
mexe nos arquivos da pasta. Os arquivados ficam no fim da página de projetos.

Clicar em um projeto da lateral começa uma conversa na pasta dele. O botão de menu, na
barra de título, recolhe a lateral aos ícones; em janelas estreitas ela já começa
recolhida e, quando aberta, fica por cima da página.

O `/resume` do terminal só lista as conversas que começaram nele. Para abrir lá uma que começou aqui, use
**Abrir no terminal**. O Claude Code apaga sozinho as conversas antigas (veja `cleanupPeriodDays` na
documentação dele).

## O que o Claude está fazendo

A conversa mostra tudo na ordem em que aconteceu. As ações seguidas ficam juntas em uma linha, como "Leu 3
arquivos", que se abre com um clique. O raciocínio também é uma linha, "Pensou por 12 segundos"; ele vem do
Claude Code como um resumo, em geral em inglês. `Ctrl+O`, ou **Exibição** no menu `…`, muda o quanto aparece
naquela conversa:

- **Resumido**: as respostas, com as ações e o raciocínio fechados.
- **Raciocínio**: o mesmo, com o raciocínio aberto.
- **Completo**: cada ação, com o que foi pedido e o que ela devolveu.

De uma conversa longa aparece o final; **Mostrar o que veio antes**, no alto, traz o resto aos poucos.

**Subagentes.** Cada um tem um cartão, com o que está fazendo e há quanto tempo. Abra-o para ver as ações e o
relatório dele. **Parar** encerra só aquele.

**Tarefas.** Quando há subagentes ou comandos em segundo plano, um botão no alto da conversa mostra quantos são
e abre a lista, com a situação de cada um. Eles continuam depois da resposta, mesmo que você a interrompa, e
enquanto durarem a conversa não muda de pasta nem vai para o terminal. Fechar o app encerra todos. Quando um
termina, o Claude pode voltar a falar sozinho, e a conversa diz por quê.

**Fila.** Dá para enviar mensagens enquanto o Claude trabalha. Elas ficam acima da caixa até ele as ler, em geral
entre uma ação e outra. O X retira uma, que volta para a caixa; interromper a resposta devolve todas.

Se o servidor falhar, o Claude Code tenta de novo, e a conversa mostra em que tentativa está.

## Alterações e volta a um ponto

O botão no alto da conversa diz quantos arquivos o Claude mudou e abre a aba **Alterações**, ao lado. Um
clique em um arquivo mostra as linhas dele.

- **Desta conversa** soma as edições do Claude, também as dos subagentes. O que um comando do terminal mudou
  não aparece ali.
- **Da pasta (git)** mostra tudo o que mudou desde o último commit, por quem quer que seja. Só existe em um
  repositório git em que você confia.

**Voltar até aqui**, embaixo de cada mensagem sua, volta para antes dela. A janela mostra os arquivos e as
linhas que mudam, e nada vem escolhido: **Arquivos e conversa**, **Só os arquivos** ou **Só a conversa**.

- Quem guarda os arquivos é o Claude Code, a cada mensagem, com ou sem git. Mensagens de antes desta versão do
  app não têm essa cópia, e nelas só a conversa volta.
- O que um comando do terminal mudou não volta.
- Se os arquivos mudarem com a janela aberta, nada é feito, e ela mostra os números novos.
- Ao voltar a conversa, sua mensagem vai para a caixa, e uma cópia de como tudo estava fica em **Procurar**,
  entre as arquivadas, com "(antes de voltar)" no nome.

### Cópia separada

Em um projeto git, o menu da pasta da conversa nova tem **Trabalhar em uma cópia separada**: o Claude trabalha
em outra pasta e em um ramo só da conversa (`sharkagent/…`), e a sua pasta não muda. Ela parte do último commit;
o que ainda não está em um não vai junto, nem o que o git ignora, como o `node_modules`.

As cópias ficam em `%APPDATA%\SharkAgent\copies`. Apagar a conversa apaga a cópia, a não ser que haja nela algo
fora de um commit; um ramo com commits só dele também fica.

## Contexto e limites

**Limites**, embaixo da caixa de mensagem, mostra o que ocupa a memória do modelo nesta conversa, quando o
Claude Code a resume sozinho e o uso do plano. **Compactar agora** a resume na hora. O `/context` abre o mesmo.

## Comandos e citações

Digite `/` no início da mensagem para ver os comandos e as skills: os do Claude Code, os seus, os da pasta e os
de plugins, cada um com a origem. Continue digitando para filtrar; as setas movem, `Enter` ou `Tab` completa e
`Esc` fecha a lista. Alguns são feitos pelo próprio app, como `/model`, `/effort`, `/clear` (começa outra
conversa) e `/rename`. Os que só existem no terminal não aparecem, e digitados aqui explicam como abrir a
conversa lá.

Digite `@` em qualquer ponto para citar um arquivo, uma pasta do projeto ou um agente. Em uma pasta com git,
aparecem os arquivos que ele não ignora.

## Anexos

Adicione arquivos, de qualquer pasta, pelo `+` da caixa de mensagem, com `Ctrl+V` ou arrastando-os para a
conversa:

- **Imagens** (PNG, JPEG, GIF e WebP, até 3,7 MB) vão como imagens.
- **Textos** vão junto da mensagem, até 200 KB somados.
- **Os demais** são só citados pelo caminho, e o agente os abre com as ferramentas dele.

Uma imagem copiada, como uma captura de tela, é gravada em `%APPDATA%\SharkAgent\pasted`, reduzida se passar do
limite. As que têm mais de 30 dias são apagadas quando você cola outra.

O `providers.json` e o `mcp.json` são recusados, porque contêm chaves.

## Ver o conteúdo

O que a conversa mostra abre dentro do app:

- **Imagem, vídeo e áudio** aparecem na própria conversa, e um botão os leva para a **tela inteira**; `Esc` volta. O vídeo continua de onde está.
- **PDF, página HTML, arquivo de texto e link** abrem no **Visor**, um painel ao lado da conversa que também pode ocupar a janela. O nome de um arquivo citado na resposta é um link, e o código mostra as linhas numeradas.
- **Diagrama (Mermaid) e fórmula (LaTeX)** têm **Ver desenho** no cartão do código.
- **Word, Excel, PowerPoint e arquivos compactados** têm um botão para abrir no programa do Windows. Um programa nunca é executado por um clique: o app só mostra a pasta dele.

O conteúdo do computador abre sem rede: uma página HTML não manda nada para fora sozinha, e um link dela só é seguido com um clique seu. Uma imagem da
internet só é buscada quando você pede em **Carregar imagem**. Os sites abrem em um perfil à parte, sem as contas do
seu navegador, e não baixam arquivos nem usam câmera, microfone ou localização. Os dados deles ficam em
`%APPDATA%\SharkAgent\viewer`, e **Ajustes › Geral › Limpar dados do Visor** os apaga.

O Visor usa o WebView2, que já vem no Windows 11 e na maioria dos Windows 10. Sem ele, o app diz o que falta, e
imagens, vídeos e áudios continuam na conversa.

### Abas

O Visor tem abas, e cada conversa tem as suas. O botão do globo, no alto da conversa, abre o navegador ou o
esconde; as abas continuam. `Ctrl+T` abre uma, `Ctrl+Tab` passa à seguinte, e `Ctrl+W`, o X ou o botão do meio
do mouse fecham. No endereço dá para escrever um site ou o que procurar, que vai para o Google. Com mais de oito
abas, as que você não vê há mais tempo são recarregadas quando voltam. Ao fechar o app, as abas se perdem.

## O navegador do Claude

O Claude pode abrir, ler e usar uma página ao lado da conversa, por exemplo para testar um site que está fazendo.
Uma faixa diz quando ele a está usando, e **Assumir** o para na hora. **Devolver ao Claude**, ou uma mensagem nova,
devolve a página.

- **Site novo pede permissão**, para uma vez ou para a conversa. Os deste computador (`localhost`) abrem sem perguntar.
- **Comprar, enviar, publicar e apagar sempre pedem permissão**, em qualquer modo, com o que está preenchido à vista. O app reconhece essas ações pelo formulário e pelo nome do botão; um site com nomes enganosos pode escapar disso.
- **O perfil é só dele**, sem as suas contas. O Claude não escreve senhas fora de `localhost`: se for preciso entrar em uma conta, assuma a página.
- **Nada acontece fora da sua vista:** se você abrir outra conversa ou outra aba, ele espera.

O conteúdo de uma página é informação para ele, e não instrução. O que está dentro de um `iframe` não é lido, e ele não
envia arquivos nem baixa.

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

Permissões, perguntas e planos são avisados em voz alta, mas só se respondem na tela, porque o
microfone também ouve outras pessoas. `Esc`, o mesmo botão ou sair da conversa fecham o microfone, e ele
fecha sozinho após dez minutos sem ninguém falar. Precisa dos modelos de voz e de ditado.

## Skills e plugins

Valem nas conversas as skills e os plugins do seu Claude Code. O SharkAgent soma a eles uma biblioteca
própria, em `%APPDATA%\SharkAgent\library`. Há duas formas de trazer itens, nas seções Skills e
Plugins dos **Ajustes**:

- **Importar do Claude Code** copia o que você marcar; o original não muda, e cada plugin chega
  ligado ou desligado como está lá.
- **Adicionar** procura em um repositório público do GitHub (`dono/repositório` ou o endereço da
  página, inclusive o de uma pasta dentro dele) ou em uma pasta do computador. Você marca o que quer,
  confere os arquivos e o que eles podem executar, e só então instala. Tudo chega desligado.

Nenhuma skill ou plugin se atualiza sozinho. No menu do item, **Procurar atualização** traz a versão nova da mesma origem
e mostra o que muda antes de trocar; suas escolhas continuam. O que você alterou à mão nos arquivos da
biblioteca aparece como diferença e se perde se você confirmar.

A lista do que pode ser executado ajuda a decidir, mas não é garantia: instruções em texto também
podem pedir que o agente rode comandos. Instale só de quem você confia.

**Skills** são instruções para uma tarefa. Cada uma pode ser usada de quatro formas:

- **Chamada por você:** digite `/` no início da mensagem e escolha. As desta biblioteca começam com `/shark:`.
- **Sugerida pelo agente:** ele pede para usar uma skill, e você permite ou nega. Enquanto houver na
  biblioteca uma skill assim, ele também pergunta pelas do Claude Code.
- **Automática:** no menu da skill, "Deixar o Claude usar sozinho" dispensa a pergunta.
- **Sempre, em um projeto:** no mesmo menu, "Usar sempre em" põe as instruções em toda conversa
  daquela pasta. Elas ocupam a memória do modelo; o menu mostra quanto.

**Plugins** são pacotes de skills, agentes e servidores MCP, que o Claude Code usa por inteiro, inclusive as
automações (hooks) e o suporte a linguagens (LSP). Um botão liga cada um.

> A biblioteca própria sai na 2.0: ficarão só as skills e os plugins do Claude Code.

## Servidores MCP

Um servidor MCP dá ferramentas novas ao agente, como acesso a um banco de dados. Em **Ajustes**, na
seção **MCP**, **Adicionar** aceita dois tipos:

- **Programa neste computador:** o comando que o inicia, como
  `npx -y @modelcontextprotocol/server-memory`, e as variáveis de ambiente de que ele precisa.
- **Endereço na internet:** o endereço e os cabeçalhos, como `Authorization: Bearer sua-chave`. Aqui não há
  login pelo navegador (OAuth), e o teste não aceita o formato antigo, SSE.

Ao salvar, o app liga o servidor uma vez, conta as ferramentas dele e mostra o motivo se não der certo;
**Testar**, no menu, repete isso. Cada servidor tem um botão. A seção
lista também os servidores dos plugins ligados, que ligam e desligam com o plugin.

O `mcp.json` usa o formato do Claude Code (`mcpServers`), com os desligados em `disabledMcpServers`. Os
valores aceitam `${VARIAVEL}`, trocada pela variável de ambiente do Windows.

## Configurações do Claude Code

O Claude trabalha no app como no terminal: com os seus plugins, skills, agentes, hooks, permissões, servidores
MCP e o seu `CLAUDE.md`. Os servidores e a biblioteca do app somam-se a isso. O app não muda essas
configurações, a não ser pela regra que você manda gravar em **Permitir sempre**.

O que vem **dentro de uma pasta** pede antes a sua confiança, porque pode rodar programas: hooks, servidores,
comandos, permissões, skills e o `CLAUDE.md` dela. Na primeira vez, um cartão mostra o que ela traz, com
**Confiar** e **Abrir sem isto**. Sem a sua resposta, nada disso é carregado. Se os hooks, os servidores ou a
lista de skills mudarem, o app pergunta de novo.

## Permissões, perguntas e planos

Quando o Claude precisa de você, um cartão aparece acima da caixa de mensagem. As setas escolhem e `Enter`
confirma; nada vem escolhido, e um cartão que acabou de aparecer ainda não aceita permissões, para uma tecla
perdida não liberar nada.

- **Permissão:** mostra o comando ou a alteração por inteiro. **Permitir uma vez**, **Permitir sempre** ou
  **Negar**, com um texto opcional sobre o que fazer em vez disso. **Permitir sempre** mostra a regra que será
  gravada no Claude Code, que também vale no terminal, e **Mudar onde vale** escolhe entre esta pasta, todas
  as pastas e só esta conversa.
- **Perguntas:** uma por vez, com as opções e um campo para outra resposta. `Esc` recusa responder.
- **Plano:** fica na conversa. Você aprova aceitando as edições, aprova vendo cada uma ou diz o que mudar.

O modo fica embaixo da caixa, ao lado da pasta, e `Shift+Tab` passa ao próximo:

| Modo | O que faz |
|---|---|
| Manual | Pergunta antes de alterar arquivos e rodar comandos |
| Aceitar edições | Altera arquivos da pasta sem perguntar |
| Planejar | Só lê e propõe um plano |
| Automático | O Claude Code avalia cada ação e só pergunta na dúvida |
| Sem perguntas | Não pergunta nada. Só aparece se ligado em Ajustes › Geral, e a conversa não volta nele quando o app reabre |

## Segurança

- Valem as suas regras do Claude Code e, nas pastas em que você confia, as da pasta.
- **Servidores MCP:** um servidor local é um programa e roda com os seus privilégios. As chaves dos que
  vêm em plugins saem das variáveis de ambiente; as dos seus ficam no `mcp.json`.
- Um comando autorizado roda com os seus privilégios, sem sandbox.
- As chaves são trocadas por `[REDACTED]` nos eventos, nos logs e nas conversas salvas.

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
e os modelos de voz têm as próprias licenças. O SharkAgent não tem vínculo com a Anthropic, dona do Claude e do Claude Code.
