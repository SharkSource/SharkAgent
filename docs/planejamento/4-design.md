# 4. Design

## Direção

Fluent Design do Windows 11, com o layout que o app já tem: lateral recolhível, navegador com abas ao lado da conversa e a caixa de mensagem no centro da atenção. A reforma muda o que as telas fazem. O visual aprovado continua.

- Referência de peças: FinLauncher e os apps do Windows 11.
- Identidade própria. A Anthropic [não permite](https://code.claude.com/docs/en/agent-sdk/overview) usar o nome "Claude Code" como marca do produto nem imitar o visual dele. O texto "usa o Claude Code" é permitido.
- Tela nova com mais de uma solução possível: **mostrar os modelos primeiro** e aplicar só depois da escolha.

## Decisões que continuam

- Sem botão de enviar. O de parar aparece durante a resposta.
- Modelo e esforço em um só controle, com o nome verdadeiro do modelo.
- "Limites" só abre no clique, sem porcentagem no botão.
- O uso do contexto não aparece na faixa. Só dentro de **Limites**, quando pedido.
- Conversa nova sem sugestões de tarefas.
- Menus da faixa abrem para baixo, sem cobrir o campo.
- Botão da lateral à direita do campo de busca.

## Cores

Valores atuais de `app/src/ui/theme.rs`. A primeira dupla de dígitos é a transparência, quando há oito.

| Uso | Escuro | Claro |
|---|---|---|
| Página | `#4C3A3A3A` | `#80FFFFFF` |
| Item escolhido | `#0FFFFFFF` | `#09000000` |
| Caixa de mensagem | `#343434` | `#FDFDFD` |
| Caixa com foco | `#212121` | `#FFFFFF` |
| Menus e cartões | `#2C2C2C` | `#FCFCFC` |
| Divisória | `#15FFFFFF` | `#0F000000` |
| Texto | `#FFFFFF` | `#E4000000` |
| Texto secundário | `#C5FFFFFF` | `#9E000000` |
| Linha adicionada | `#6CCB5F` sobre `#1F3D26` | `#0F7B0F` sobre `#DFF6DD` |
| Linha removida | `#FF99A4` sobre `#442726` | `#C42B1C` sobre `#FDE7E9` |
| Atenção | `#FCE100` | `#9D5D00` |

A cor de destaque é a do Windows do usuário. Nenhuma cor nova.

Verde, amarelo e vermelho só dizem situação. O que apenas separa partes, como o contexto da conversa, usa o destaque na maior e cinzas no resto.

## Letras

| Uso | Letra | Tamanho |
|---|---|---|
| Legenda | Segoe UI Variable | 12 |
| Corpo | Segoe UI Variable | 14 |
| Subtítulo | Segoe UI Variable | 20 |
| Título | Segoe UI Variable | 28 |
| Código e linhas alteradas | Cascadia Mono | 12 ou 14 |
| Ícones | Segoe Fluent Icons | 16 |

O usuário ainda pode trocar a letra do texto e a do código.

## Medidas

- Cantos: 4 px nos controles, 8 px no que flutua.
- Margem da página: 24 px. Espaços em múltiplos de 4.
- Coluna de leitura: 768 px. Páginas de lista: 1.000 px.
- Painel à direita: 400 px, ajustável de 320 a 640. Com a janela abaixo de 1.100 px, ele cobre a conversa em vez de espremê-la.

## Componentes novos

| Componente | Base | Regras |
|---|---|---|
| **Cartão de decisão** | `Border` com cor de menu | Serve à permissão, à pergunta, ao plano e à confiança. Fica acima da caixa. A ação principal é o único botão com destaque |
| **Seletor de modo** | Botão com menu, na faixa | Ícone e nome. "Sem perguntas" usa a cor de atenção |
| **Linha de ação** | A atual, de `ui/answer.rs` | Verbo, alvo e resultado em uma linha |
| **Cartão de subagente** | `Border` com cor de cartão | Situação, nome, tempo e o que faz agora; **Parar** enquanto trabalha. Aberto, as ações dele em grupos e o relatório |
| **Fila** | Linhas acima da caixa | "Na fila", o texto em uma linha e um X |
| **Tarefas** | Botão ao lado do `…`, com `Flyout` | Só aparece quando há alguma. Subagentes e comandos, com situação, tempo e **Parar** |
| **Raciocínio** | Linha com seta, como a das ações | "Pensou por 12 segundos". Fechado no modo Resumido e aberto nos outros, em texto secundário |
| **Menu de comandos** | `Border` com cor de menu | Nome com a origem ao lado, em texto pequeno, e a descrição embaixo. Arquivos, pastas e agentes ficam em uma linha, com ícone |
| **Painel lateral** | Coluna à direita | Título, botão de fechar e conteúdo com rolagem própria |
| **Visor** | `WebView2` no painel lateral | Em cima: abas como as do Bloco de Notas, com o endereço ou o nome embaixo. `Esc` fecha um arquivo, nunca um site. Imagem, vídeo e áudio ficam na conversa (até 480 px de largura) e vão para a tela inteira |
| **Cartão de arquivo** | `Border` com cor de cartão | Ícone do tipo, ou miniatura; nome e tamanho em uma linha |
| **Lista de arquivos alterados** | `ListView` | Nome, pasta em texto secundário, linhas a mais e a menos |
| **Item de verificação** | Linha do Primeiro uso | Ícone de situação, frase e um botão |
| **Linha de extensão** | A linha atual das listas dos Ajustes | Nome, origem (pessoal, projeto, plugin), botão de ligar e menu `…` |

## Modos de exibição

| Modo | O que mostra |
|---|---|
| **Resumido** (padrão) | Respostas inteiras; ações juntas em uma linha por grupo |
| **Raciocínio** | O mesmo, com o raciocínio do modelo aberto |
| **Completo** | Cada ação, com entrada e saída |

## Textos

- Português simples, com frases curtas. Verbo no botão: "Permitir", "Entrar", "Voltar até aqui".
- Nomes de comandos e arquivos ficam como são: `/compact`, `CLAUDE.md`.
- O erro diz o que houve e o que fazer.
- Quem age é sempre "o Claude", não "o agente". Uma frase sozinha não leva ponto final; duas ou mais, sim, menos a última.

| No Claude Code | No app |
|---|---|
| Manual, Accept edits, Plan, Auto, Bypass permissions | Manual, Aceitar edições, Planejar, Automático, Sem perguntas |
| Rewind, Branch | Voltar até aqui, Ramificar |
| Low, Medium, High, Xhigh, Max | Baixo, Médio, Alto, Muito alto, Máximo |

## Janela pequena

O app é só para computador, então não há versão de celular. Largura mínima de 480 px: a lateral recolhe, os painéis cobrem a página e a faixa mostra só os ícones.

## Acessibilidade

- Tudo funciona pelo teclado. O cartão de decisão recebe o foco ao aparecer, mas nenhum botão que permite algo fica pré-escolhido: um `Enter` já em digitação não pode conceder permissão.
- Contraste mínimo de 4,5:1 no texto.
- Situação nunca só por cor: há também ícone ou texto.
- Botões só com ícone têm nome para o leitor de tela e dica.
- Ícone acompanha o texto nos itens de menu, nas conversas da lateral, nos cartões dos Ajustes e nos botões que fazem algo; nunca o substitui ali. Ficam sem ícone as escolhas com marca (✓) e os botões das janelas de confirmação. Com pouco espaço, a faixa da caixa perde primeiro os do modelo e dos limites.
- Respeita o alto contraste e a redução de animações do Windows.
