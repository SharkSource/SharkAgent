# 6. Plano de construção

Regras para todas as etapas:

- O app abre e funciona no fim de cada uma.
- Pronto exige `cargo fmt --check`, `cargo clippy --all-targets` sem avisos, `cargo test` e, a partir da etapa 1, `node --test` na ponte.
- `README.md` e `CLAUDE.md` são atualizados na mesma etapa que muda o que eles descrevem.
- Etapa com tela nova começa pelos modelos visuais, e a construção espera a escolha.
- Commit, push e versão dependem do seu sim, cada vez.

## Etapa 0 — Salvar e juntar o que existe

- **O quê:** salvar as alterações pendentes no ramo `reforma-2.0`, juntar a 1.1.0 publicada, testar e marcar `antes-da-reforma`.
- **Atende:** nenhuma função; protege o que existe (S5).
- **Depende de:** seu sim para o commit.
- **Conferir:** testes, e o app aberto com uma conversa real.
- **Pronto:** `git status` limpo e a marca criada.

## Etapa 1 — Uma conversa pela ponte

- **O quê:** criar `bridge/` e `agent/bridge.rs`. O Claude passa a responder pelo SDK, na janela atual. Baixar o SDK com a soma conferida. Dizer o que falta quando não há Claude Code ou login.
- **Atende:** F1, F2 (só detectar).
- **Depende de:** etapa 0.
- **Conferir:** enviar, interromper, permitir, negar e retomar. Encerrar o Node à força no meio de uma resposta. Fechar o app e ver que nenhum `node` ou `claude` dele sobrou.
- **Pronto:** tudo o que o Claude fazia antes funciona pela ponte, e o `claude.rs` antigo saiu. Tamanho do pacote com o Node medido.
- **Situação:** feita em 30/12/2026. O Node 24.22.3 ocupa 90 MB e acrescenta cerca de 35 MB ao pacote, que hoje tem 44 MB. Uma versão publicada antes da etapa 12 não levaria o Node.

## Etapa 2 — Só Claude

- **O quê:** retirar os outros provedores e dividir `state.rs` e `ui/mod.rs`. A biblioteca antiga ainda funciona até a etapa 8.
- **Atende:** prepara F3 a F15.
- **Depende de:** etapa 1.
- **Conferir:** os mesmos testes da etapa 1. `providers.json` e conversas antigas intactos.
- **Pronto:** nenhuma tela ou menu cita outro provedor.
- **Situação:** feita em 30/12/2026. As conversas com outros provedores podem ser lidas e copiadas, mas não continuadas. A chave de API do Claude segue no `providers.json` até a etapa 10.

## Etapa 3 — Configuração real, confiança e sessões

- **O quê:** usar a configuração do Claude Code. Perguntar a confiança por pasta. Listar as sessões dele, com as marcas em `sessions.json`. Abrir no terminal.
- **Atende:** F8, F19, F23.
- **Depende de:** etapa 2.
- **Conferir:** criar uma sessão no terminal e continuá-la no app, e o contrário. Abrir uma pasta com um hook de teste sem confiar: o hook não roda.
- **Pronto:** a mesma pergunta usa as mesmas skills e o mesmo `CLAUDE.md` no app e no terminal.
- **Situação:** feita em 30/12/2026. Todas as conversas deste computador abrem. Em uma mesma pasta, app e terminal carregam as mesmas skills, plugins, servidores e agentes. A biblioteca do app soma-se ao que é do Claude Code até a etapa 8.

## Etapa 4 — Decisões

- **O quê:** cartão de decisão para permissão, pergunta e plano. Modos de permissão na faixa.
- **Atende:** F4, F5.
- **Depende de:** etapa 3.
- **Conferir:** "Permitir sempre" grava a regra mostrada, e o terminal a respeita. Perguntas com uma e com várias escolhas. Plano aprovado e plano recusado. `Enter` em digitação não concede nada.
- **Pronto:** nenhum pedido do Claude fica sem tela ou sem fechamento.
- **Situação:** feita em 30/12/2026. Conferido com o Claude Code: a regra mostrada é a gravada, vale no terminal e só naquela pasta; perguntas de uma e de várias escolhas; plano recusado com um pedido e depois aprovado.

## Etapa 5 — Caixa de mensagem

- **O quê:** menu `/`, citações `@`, modelo, esforço, modo rápido, estilo, e anexos por arrastar e colar.
- **Atende:** F6, F7, F17.
- **Depende de:** etapa 3.
- **Conferir:** uma skill pessoal, uma de plugin e `/compact` pelo menu. Trocar o modelo no meio da conversa. O teste de cobertura dos comandos passa.
- **Pronto:** todo comando informado pelo Claude Code aparece ou está classificado.
- **Escolhas do usuário (30/12/2026):** menu `/` com duas linhas por comando; modelo, esforço, estilo e modo rápido em um só menu, com submenus.
- **Situação:** feita em 30/12/2026. Conferido com o Claude Code: `/context`, `/compact`, uma skill da pasta, uma da biblioteca (entregue como plugin), um arquivo citado e a troca de modelo no meio da conversa. As skills pessoais aparecem no menu, mas nenhuma foi executada no teste. O modo rápido não foi usado de verdade, porque é cobrado à parte e está indisponível na conta de teste.

## Etapa 6 — Conversa completa

- **O quê:** raciocínio, subagentes, modos de exibição, fila de mensagens e painel Tarefas.
- **Atende:** F3, F12.
- **Depende de:** etapa 4.
- **Conferir:** pedir dois subagentes e um comando em segundo plano. Interromper a resposta e ver que continuam. Parar um só.
- **Pronto:** uma conversa longa do terminal, aberta no app, mostra tudo na ordem certa e rola sem travar.
- **Escolhas do usuário (30/12/2026):** o raciocínio é uma linha que se abre ("Pensou por 12 segundos"); cada subagente tem um cartão, com **Parar**; as mensagens na fila ficam acima da caixa, com um X; as tarefas ficam em um botão no alto da conversa, com uma lista.
- **Situação:** feita em 30/12/2026. Conferido com o Claude Code: com dois subagentes e um comando em segundo plano, interromper a resposta não encerra nenhum, e parar um só deixa os outros; uma mensagem enviada durante uma ação é lida logo depois dela, e a retirada não chega ao Claude. Uma conversa fictícia de 3.000 mensagens abre em 0,6 s e rola sem travar: aparecem as 60 partes finais, e as anteriores vêm a pedido.

## Etapa 6B — Visor

- **O quê:** o painel Visor, miniaturas, cartões de arquivo, código recolhido, links e o que falta no Markdown (itálico, riscado, tarefas, endereços soltos).
- **Atende:** F24.
- **Depende de:** etapas 5 e 6.
- **Escolhas do usuário (30/12/2026):** painel ao lado da conversa, com botão para ocupar a janela; miniaturas e cartões baixos na conversa; código com linhas que quebram, recolhido quando longo, e números de linha só no Visor. O crate `windows-webview`, o Mermaid e o KaTeX estão aprovados.
- **Conferir:** abrir cada tipo da tabela Conteúdo. Uma página de teste não alcança a rede. Um link não vê as contas do navegador. Fechar o Visor encerra os processos dele. Repetir na máquina windows-2022.
- **Pronto:** nada que a conversa mostra exige outro programa, menos os tipos listados em F24.
- **Mudança pedida pelo usuário (30/12/2026):** imagem, vídeo e áudio aparecem na conversa, com opção de expandir para a tela inteira; PDF e sites ficam no painel lateral. Substitui as miniaturas e os cartões de vídeo e áudio.
- **Situação:** feita em 30/12/2026. Conferido na janela, nos dois temas: cada tipo da tabela Conteúdo, o arquivo que não abre, a falta do WebView2 e uma conversa de 3.000 mensagens. Uma página de teste não alcançou o servidor local por nenhum dos caminhos tentados (`fetch`, imagem, WebSocket, `sendBeacon`, `iframe`, WebRTC, janela nova e navegação). Falta a máquina windows-2022, que só roda pelo GitHub Actions.

## Etapa 6C — Navegador usado pelo Claude

- **O quê:** o Claude abre, lê, clica e escreve em páginas no painel do Visor, com a faixa "O Claude está usando esta página" e o botão **Assumir**.
- **Atende:** F25.
- **Depende de:** etapa 6B.
- **Regras:** perfil próprio, sem as contas do usuário. Permissão na primeira vez em cada site; `localhost` pode ficar liberado. Comprar, enviar formulário, publicar e apagar sempre pedem confirmação. O texto de uma página é dado, nunca instrução.
- **Conferir:** testar um site local do começo ao fim. Um site novo pede permissão. **Assumir** para o Claude na hora. Uma página com instruções escondidas não concede nada.
- **Pronto:** nenhuma ação em página acontece sem aparecer no painel.
- **Situação:** feita em 30/12/2026. Conferido na janela, com um site local e um Claude de teste: abrir, ler, preencher, marcar, clicar, enviar e voltar; site novo; link para fora; **Assumir** com um pedido na tela; e uma página que mandava enviar sem perguntar, que não concedeu nada. O Claude Code de verdade usou as mesmas ferramentas em uma página simulada.
- **Mudança pedida pelo usuário (30/12/2026):** as conversas não têm mais abas; quem tem é o navegador integrado. Conferido na janela, nos dois temas.

## Etapa 7 — Alterações e pontos

- **O quê:** painel Alterações, "Voltar até aqui", painel Contexto, Limites e cópia separada do projeto.
- **Atende:** F9, F10, F11, F16.
- **Depende de:** etapa 6.
- **Conferir:** alterar três arquivos, voltar e comparar com o git. Repetir em uma pasta sem git. Criar uma conversa em cópia separada.
- **Pronto:** os números mostrados antes de voltar são os que mudam de fato.
- **Escolhas (30/12/2026):** alterações em uma aba do painel ao lado; volta em uma janela com tudo, sem nada escolhido; cópia arquivada de como a conversa estava; contexto dentro de **Limites**.
- **Situação:** construída em 30/12/2026. Conferido com o Claude Code de verdade: alterar, ver os números e voltar, com e sem git; quatro turnos cortados de uma vez, com o Claude lembrando só do que ficou; e a medida do contexto. As telas foram conferidas na janela, nos dois temas, com o SDK falso. Nessa conferência: a cópia separada passou a mostrar "Da pasta (git)", o esforço continua na faixa depois de voltar, e `Ctrl+T`, `Ctrl+Tab` e `Ctrl+W` passaram a valer com o foco dentro de uma página. A pedido do usuário, os menus, a lateral, a faixa da caixa, os botões e os Ajustes ganharam ícones.

## Etapa 8 — Extensões

- **O quê:** Ajustes de Skills, Plugins, Agentes e MCP, ligados ao Claude Code. A biblioteca própria sai.
- **Atende:** F13, F14.
- **Depende de:** etapa 3.
- **Conferir:** instalar, desligar e remover um plugin e um servidor no app, e comparar com `claude plugin list` e `claude mcp list`. Um servidor com login.
- **Pronto:** app e terminal mostram a mesma lista.
- **Escolhas (31/12/2026):** um plugin chega desligado, com o que ele traz à vista; skills avulsas do GitHub ou de uma pasta continuam possíveis e vão para `~/.claude/skills`; um servidor é desligado só na pasta atual; agentes podem ser lidos e apagados, e quem os cria é o Claude.
- **Situação:** construída em 31/12/2026. Conferido na janela com o Claude Code de verdade, em uma configuração temporária: adicionar e remover uma loja; instalar, ligar, atualizar, desligar e remover um plugin, com `claude plugin list` igual a cada passo. Servidores de uma pasta e skills desligadas também foram conferidos com ele. **Falta conferir com o Claude Code de verdade:** adicionar um servidor pela janela e o login de um servidor pelo navegador, testados só com um de mentira. A pedido do usuário, a Cascadia Mono ficou mais leve (peso 350).

## Etapa 9 — Regras e memória

- **O quê:** Ajustes de Permissões e Memória.
- **Atende:** F15.
- **Depende de:** etapas 4 e 8.
- **Conferir:** criar e apagar uma regra em cada origem. Editar um `CLAUDE.md` que mudou no disco enquanto estava aberto.
- **Pronto:** nenhuma edição apaga campos que o app não conhece.
- **Escolhas (31/12/2026):** regras agrupadas pelo efeito, com a origem à direita; um formulário monta a regra e a mostra antes de gravar, e também aceita uma escrita à mão; o `CLAUDE.md` é editado no app, com a diferença se ele mudou no disco; as anotações do Claude podem ser lidas, editadas, apagadas e desligadas; hooks só são mostrados.
- **Situação:** construída em 31/12/2026. Regras criadas, trocadas e apagadas nas três origens, com o resto do arquivo igual. Com o Claude Code de verdade, uma regra e um `CLAUDE.md` gravados pelo app foram seguidos. **Limites:** o que não foi salvo no editor se perde ao fechar o app; `claudeMdExcludes` não é levado em conta; as regras da empresa só foram testadas com um exemplo.

## Etapa 10 — Dados antigos

- **O quê:** cópia de segurança, marcas das conversas do Claude, conversas antigas só para leitura, e cópia opcional de skills, plugins e servidores.
- **Atende:** F21.
- **Depende de:** etapas 3 e 8.
- **Conferir:** rodar sobre uma cópia dos dados reais, por `SHARKAGENT_CONFIG` e `CLAUDE_CONFIG_DIR`, duas vezes seguidas.
- **Pronto:** nada some, nada se repete e nenhum arquivo antigo muda.
- **Escolhas (31/12/2026):** um aviso no Início, até ser visto, e uma linha em Ajustes › Geral levam à página; skills e plugins chegam desligados; um botão apaga as chaves dos outros provedores e dos servidores, com confirmação.
- **Situação:** construída em 31/12/2026. Conferida duas vezes seguidas com dados fictícios nos formatos da 0.1.0 e da 1.1.0, com os arquivos antigos iguais byte a byte, porque neste computador não havia dados da 1.x. Um plugin da biblioteca vai para `~/.claude/skills`, que o Claude Code lê sem loja; ligar e desligar assim foi conferido com o de verdade. **Limites:** um servidor copiado vale em todas as pastas; copiar um servidor só foi testado com um Claude Code de mentira.

## Etapa 11 — Primeiro uso, voz e avisos

- **O quê:** tela Primeiro uso, Ajustes › Conta, avisos do Windows, e revisão da voz com os cartões novos.
- **Atende:** F2, F18, F20.
- **Depende de:** etapas 4 e 10.
- **Conferir:** simular cada falta: sem Claude Code, versão antiga, sem login e sem rede. Uma permissão durante a conversa por voz só aceita clique.
- **Pronto:** alguém que nunca usou o app envia a primeira mensagem sem ajuda.
- **Escolhas (31/12/2026):** uma página no lugar do Início, só enquanto falta algo. O app roda o instalador oficial, depois de mostrar o comando. "Entrar" usa a assinatura, e um menu tem as outras formas. O aviso do Windows só diz o nome da conversa e o que houve, sem botões. A voz lê a pergunta e as opções, mas de uma permissão diz só o tipo da ação.
- **Situação:** construída em 31/12/2026. As quatro faltas foram conferidas na janela, com instalação e contas fictícias, até a primeira mensagem. **Limites:** o instalador oficial não foi rodado, para não mexer no Claude Code deste computador; o erro dele foi conferido com o PowerShell de verdade. O login pela tela só foi feito com um Claude Code de mentira. Os avisos estão desligados no Windows deste computador: falta ver um na tela e clicar nele. As frases novas da voz foram conferidas só como texto, porque os modelos de voz não estão neste computador. A falta do Node só é resolvida na etapa 12.

## Etapa 12 — Publicar a 2.0.0

- **O quê:** Node no pacote, testes de instalação, pacote da loja, atualização da 1.1.0 para a 2.0.0, README e imagens novas.
- **Atende:** F22.
- **Depende de:** todas, e da pergunta 1 de `1-requisitos.md` sobre as regras da Anthropic.
- **Conferir:** as duas máquinas limpas do GitHub Actions, sem Node. Atualização com dados reais copiados.
- **Pronto:** versão publicada, com o seu sim.

## Ordem

```mermaid
flowchart LR
    E0[0] --> E1[1] --> E2[2] --> E3[3]
    E3 --> E4[4] --> E6[6] --> E7[7]
    E3 --> E5[5] --> E6B[6B]
    E6 --> E6B --> E12
    E3 --> E8[8] --> E9[9]
    E4 --> E9
    E8 --> E10[10] --> E11[11]
    E4 --> E11
    E5 --> E12[12]
    E7 --> E12
    E9 --> E12
    E11 --> E12
```

As funções de prioridade 3 (F16 e F20) podem sair da 2.0 sem afetar as outras.
