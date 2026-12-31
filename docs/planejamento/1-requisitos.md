# 1. Requisitos

Escrito em 2026-12-30, com o Claude Code 2.1.358 e o Agent SDK 0.3.358.

## Resumo

O SharkAgent deixa de ser um cliente de vários provedores e passa a ser uma **interface gráfica para o Claude Code**, no Windows. Ele usa o Claude Code instalado no computador, por uma ponte em Node com o SDK oficial. Todo o resto continua em Rust e WinUI 3.

## Problema

- O Claude Code tem muitas funções, mas elas ficam em comandos de texto no terminal.
- O app atual cobre só parte delas: não responde perguntas do Claude, não mostra planos, não tem modos de permissão, não volta a um ponto anterior e não mostra tarefas em segundo plano.
- O app atual ignora de propósito a configuração pessoal do Claude Code (skills, plugins, MCP, hooks e `CLAUDE.md` global). Uma conversa nele não se comporta como no terminal.
- Os outros provedores ocupam código e telas que não servem a esse objetivo.

## Usuários

- **Principal:** o autor do app, que usa o Claude Code todos os dias.
- **Público:** quem baixa o app no GitHub, já tem ou vai instalar o Claude Code, e entra com a própria conta.

## O que "todas as funções" quer dizer

Cada comando da [lista oficial](https://code.claude.com/docs/en/commands) cai em um destes grupos. Nenhum fica sem classificação.

| Grupo | Como funciona no app | Exemplos |
|---|---|---|
| **A. Tela própria** | Botão, painel ou página | `/resume`, `/clear`, `/rename`, `/branch`, `/rewind`, `/diff`, `/plan`, `/model`, `/effort`, `/fast`, `/output-style`, `/context`, `/usage`, `/tasks`, `/permissions`, `/hooks`, `/memory`, `/mcp`, `/plugin`, `/skills`, `/agents`, `/add-dir`, `/status`, `/login`, `/logout`, `/config`, `/copy`, `/export`, `/focus` |
| **B. Pelo menu `/`** | O app envia o comando e mostra o resultado na conversa | `/compact`, `/goal`, `/loop`, `/init`, `/code-review`, `/security-review`, `/simplify`, `/batch`, `/doctor`, `/insights`, `/recap`, `/schedule`, e toda skill ou comando do usuário |
| **C. No terminal** | O botão "Abrir no terminal" continua a mesma conversa no Claude Code | `/btw`, `/background`, `/fork`, `/subtask`, `/workflows`, `/remote-control`, `/teleport`, `/chrome`, `/ide`, `/desktop`, `/install-github-app`, `/artifacts`, `/feedback` |
| **D. Só existe no terminal** | Não se aplica a uma janela | `/tui`, `/scroll-speed`, `/terminal-setup`, `/statusline`, `/keybindings`, `/exit`, `/heapdump` |

Regra para o que mudar: o próprio Claude Code informa os comandos aceitos sem terminal. O que ele informar aparece no menu `/` sem versão nova do app. O que não informar e não tiver tela vai para o grupo C.

## Funções

Prioridade: **1** = sem isso não publica; **2** = entra na 2.0; **3** = pode ficar para depois da 2.0.

| Nº | Função | Pri. | Critério de aceite |
|---|---|---|---|
| F1 | **Ponte com o Claude Code** | 1 | Enviar uma mensagem mostra a resposta enquanto é escrita. Interromper encerra a resposta e a conversa continua utilizável. Se a ponte cair, o app avisa, religa e a conversa é retomada na próxima mensagem. |
| F2 | **Conta e instalação** | 1 | Sem o Claude Code, sem login ou com versão antiga, o app diz qual é o caso e oferece um botão que resolve. O login acontece na tela da Anthropic. O app nunca lê nem guarda a credencial. |
| F3 | **Conversa completa** | 1 | Texto, raciocínio, ações, ações de subagentes, novas tentativas, compactação e erros aparecem na ordem em que ocorreram. Três modos de exibição: Resumido, Raciocínio e Completo. |
| F4 | **Permissões** | 1 | Cada pedido mostra o que será feito e aceita: permitir uma vez, permitir sempre (com a regra visível antes de gravar) ou negar com um motivo. O modo muda no meio da conversa: Manual, Aceitar edições, Planejar, Automático e Sem perguntas. |
| F5 | **Perguntas e planos** | 1 | Uma pergunta do Claude vira um cartão com opções, escolha múltipla e campo livre. Um plano aparece formatado, com aprovar ou pedir mudanças. |
| F6 | **Menu `/` e citações `@`** | 1 | `/` no início lista comandos e skills, com descrição e filtro. `@` cita arquivos da pasta e agentes. As setas, `Enter`, `Tab` e `Esc` funcionam. |
| F7 | **Modelo e estilo** | 1 | Modelo, esforço, modo rápido e estilo de resposta mudam sem abrir outra conversa e valem na mensagem seguinte. |
| F8 | **Sessões** | 1 | A lateral mostra as sessões do Claude Code, inclusive as criadas no terminal: todas as deste computador, em qualquer pasta. As feitas por programas aparecem só em Procurar. Dá para retomar, renomear, ramificar, exportar, arquivar, apagar, fixar e agrupar. Várias trabalham ao mesmo tempo, em abas. |
| F9 | **Alterações** | 1 | Uma aba do Visor mostra os arquivos alterados e as linhas, por conversa ou por pasta (git). Dá para ver o arquivo e, dali, abri-lo no Windows. |
| F10 | **Voltar a um ponto** | 2 | Em qualquer mensagem do usuário, dá para restaurar os arquivos, a conversa ou os dois. Antes, o app mostra quantos arquivos e linhas mudam. |
| F11 | **Contexto e uso** | 2 | "Limites" mostra o que ocupa a memória do modelo e os limites de 5 horas e semanal. Compactar está a um clique dentro dele. `/context` abre o mesmo em uma janela. |
| F12 | **Tarefas em segundo plano** | 2 | Subagentes e comandos em segundo plano aparecem em um painel, com situação e botão de parar. Interromper a resposta não os encerra. |
| F13 | **Skills, plugins e agentes** | 2 | O app lista os do Claude Code, liga, desliga, instala, atualiza e remove, inclusive de lojas. O resultado aparece igual em `claude plugin list`. |
| F14 | **Servidores MCP** | 2 | O app lista os do Claude Code com a situação de cada um. Dá para adicionar, testar, entrar com login, religar, desligar e remover. |
| F15 | **Regras, hooks, memória e configurações** | 2 | O app mostra e edita regras de permissão e arquivos `CLAUDE.md`, por origem (pessoal, projeto, local). Hooks são mostrados, com um atalho para editar o arquivo. |
| F16 | **Pasta de trabalho separada (worktree)** | 3 | Ao criar uma conversa em um projeto git, uma opção faz o Claude trabalhar em uma cópia isolada do projeto. |
| F17 | **Anexos** | 1 | Imagens e arquivos entram pelo `+`, por arrastar e por colar. |
| F18 | **Voz, ditado e conversa por voz** | 2 | O que existe hoje continua igual. A voz nunca concede permissões nem responde perguntas. |
| F19 | **Abrir no terminal** | 1 | Um clique abre a mesma conversa no Claude Code, em um terminal. Enquanto estiver lá, o app a mostra como "aberta no terminal" e não escreve nela. |
| F20 | **Avisos do Windows** | 3 | Com a janela fora de foco, o app avisa quando uma resposta termina ou espera uma decisão. Dá para desligar. |
| F21 | **Levar os dados antigos** | 1 | Conversas do Claude aparecem uma só vez, com nome, seção e fixação. As de outros provedores ficam legíveis. Skills, plugins e servidores da biblioteca antiga podem ser copiados para o Claude Code. Nada antigo é apagado. |
| F22 | **Instalador e atualização** | 1 | Em um Windows 10 ou 11 limpo, o app instala sem administrador e sem Node instalado, e atualiza a partir da 1.1.0. |
| F23 | **Confiança na pasta** | 1 | Na primeira vez em uma pasta, o app mostra o que ela pode executar (hooks, servidores, skills) e pergunta. Sem o sim, nada disso é carregado. |
| F24 | **Ver tudo no app** | 1 | Imagem, vídeo e áudio aparecem na conversa e se expandem para a tela inteira. Texto, código, PDF, página HTML, diagrama e link abrem no **Visor**, ao lado dela, que é um navegador com abas. Só o que ele não sabe mostrar (Word, Excel, PowerPoint, arquivo compactado) abre no programa do Windows, por um botão. Um programa ou script nunca é executado por um clique: o app só mostra onde ele está. |
| F25 | **Navegador para o Claude** | 2 | O Claude usa uma página dentro do Visor, à vista do usuário, que pode assumir a qualquer momento. Cada site novo pede permissão, e o perfil não tem as contas do usuário. |

## Fora do escopo

- **Outros provedores** (OpenAI, Gemini, modelos locais). Saem agora e podem voltar depois; o código fica guardado em uma marca do git.
- Terminal e editor de código dentro da janela. O Visor mostra arquivos e páginas, mas não os edita e não substitui o navegador: não tem favoritos, senhas nem as contas do usuário.
- Sessões na nuvem e controle pelo celular dentro da janela. Continuam pelo grupo C.
- Mac, Linux e celular.
- Conta, servidor ou telemetria próprios.

## Decisões confirmadas em 2026-12-30

- **S1.** O app usa a configuração real do Claude Code (`~/.claude`): skills, plugins, servidores, hooks e `CLAUDE.md`. Isso substitui a biblioteca própria, decidida em 2026-12-19.
- **F24.** Tudo o que aparece em uma conversa pode ser visto dentro do app; só arquivos específicos abrem fora.
- **S5.** O trabalho que estava sem commit é salvo e juntado à 1.1.0 publicada, antes da reforma.

## Suposições

Não foram confirmadas. Corrija o que estiver errado.

- **S2.** O nome SharkAgent, o ícone, o visual e as decisões da barra do chat continuam.
- **S3.** Voz, ditado e conversa por voz continuam.
- **S4.** O app continua público, em português e gratuito.
- **S6.** A versão reformulada será a 2.0.0.
- **S8.** "Arquivos específicos" são os que o app não sabe mostrar, listados em F24. Links também abrem no Visor, com um botão para o navegador.
- **S7.** "Sem perguntas" (`bypassPermissions`) fica escondido até ser ligado nos Ajustes, com um aviso.

## Perguntas abertas

1. **Regras da Anthropic para a versão pública.** A [página legal](https://code.claude.com/docs/en/legal-and-compliance) permite que cada pessoa entre com a própria assinatura no Claude Code sem modificações. Mas diz que quem cria produtos com o Agent SDK deve usar chave de API, e que não se pode oferecer o login do Claude.ai dentro de outro app. O nosso caso (SDK de um lado, Claude Code instalado do outro) não está descrito. Convém perguntar à Anthropic antes de publicar a 2.0. Para uso próprio, o plano segue sem isso.
2. O que fazer com o cadastro de provedores antigo, que guarda chaves (cifradas pelo Windows desde a 1.0.0)? **Resolvida em 31/12/2026:** o arquivo fica, e um botão em Dados da versão 1.x apaga as chaves, com confirmação.
3. **Microsoft Store.** A 1.0.0 trouxe um pacote para a loja. A ponte baixa o SDK no primeiro uso, e ainda falta conferir se as regras da loja aceitam isso. A 2.0 sai também pela loja?
