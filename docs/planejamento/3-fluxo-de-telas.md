# 3. Fluxo de telas

## Telas

| Tela | Tipo | Funções | Situação |
|---|---|---|---|
| **Primeiro uso** | Página | F2, F21, F22 | Nova |
| **Início** | Página | F6, F7, F16, F17, F23 | Muda |
| **Conversa** | Página | F1, F3, F4, F5, F6, F7, F10, F17, F18, F19 | Muda |
| **Alterações** | Aba do painel à direita da Conversa | F9 | Nova |
| **Tarefas** | Lista que se abre do botão no alto da Conversa | F12 | Nova |
| **Contexto** | Dentro de **Limites**, na Conversa; o `/context` o abre em uma janela | F11 | Nova |
| **Visor** | Painel à direita da Conversa, com botão de ocupar a janela | F24 | Nova |
| **Procurar** | Página | F8 | Muda |
| **Projetos** | Página | F8 | Igual |
| **Ajustes › Geral** | Seção | F18, F20 | Muda |
| **Ajustes › Conta** | Seção | F2 | Substitui Provedores |
| **Ajustes › Skills** | Seção | F13 | Muda |
| **Ajustes › Plugins** | Seção | F13 | Muda |
| **Adicionar plugin** | Página, aberta por Ajustes › Plugins: busca nas lojas e as lojas | F13 | Nova |
| **Ajustes › Agentes** | Seção | F13 | Nova |
| **Ajustes › MCP** | Seção | F14 | Muda |
| **Ajustes › Permissões** | Seção | F4, F15 | Nova, com regras, pastas extras e hooks. Regra e pasta são criadas em um diálogo |
| **Dados da versão 1.x** | Página, aberta por Ajustes › Geral e pelo aviso do Início | F21 | Nova. Marca o que copiar para o Claude Code e apaga as chaves antigas |
| **Ajustes › Memória** | Seção | F15 | Nova, com os `CLAUDE.md` e as anotações do Claude |
| **Editor de texto** | Página, aberta por Ajustes › Memória | F15 | Nova |

Só um painel à direita fica aberto por vez.

## Navegação

```mermaid
flowchart TD
    A[Abrir o app] --> B{Claude Code pronto?}
    B -->|não| C[Primeiro uso]
    B -->|sim| D[Início]
    C --> D
    D -->|pasta nova| E{Confiar na pasta?}
    E --> F[Conversa]
    D -->|enviar| F
    F --> G[Alterações]
    F --> H[Tarefas]
    F --> I[Contexto]
    F --> N[Visor]
    F --> J[Terminal]
    J -->|voltar| F
    D --> K[Procurar]
    D --> L[Projetos]
    K --> F
    L --> F
    D --> M[Ajustes]
```

A lateral dá acesso a Início, Procurar, Projetos, Ajustes e conversas a partir de qualquer tela.

## Primeiro uso

Uma página no lugar do Início, só enquanto falta algo. A lateral continua, e as conversas podem ser lidas. Uma linha por item, com o botão que o resolve:

1. **Claude Code instalado.** Se faltar: "Instalar", que mostra o comando do instalador oficial antes de rodá-lo, e "Ver página".
2. **Versão aceita.** Se for antiga: botão "Atualizar", que roda `claude update`.
3. **Conta conectada.** Se não: "Entrar", que roda o login do Claude Code no navegador, com a assinatura. "Outra forma" tem a conta do Console, o login da empresa e a chave de API. Enquanto espera: "Termine no navegador" e "Cancelar".
4. **Componente de ligação.** O app baixa o SDK sozinho. Sem rede: o motivo e "Tentar de novo".

Os dados da versão antiga não entram na lista: um aviso no Início, que some quando é visto ou fechado, leva à página deles.

## Avisos do Windows

Só com a janela fora de foco. Mostram o nome da conversa e "O Claude terminou", "O Claude espera a sua decisão" ou "O Claude parou por causa de um erro". Um clique abre a conversa. Não têm botões nem nada da resposta. A chave fica em Ajustes › Geral, que também diz quando é o Windows que não os mostra.

## Início

- Caixa no centro, sem sugestões de tarefas.
- Embaixo dela: pasta, modelo com esforço, modo de permissão e Limites.
- Em projeto git, a pasta tem a opção "Trabalhar em uma cópia separada".
- Pasta nova: antes do primeiro envio, um cartão lista tudo o que ela traz: hooks, comandos, servidores, plugins, variáveis, permissões, skills e agentes. O mesmo cartão aparece em uma conversa aberta e em Ajustes › Skills. **Confiar** ou **Abrir sem isto**.

## Conversa

| Ação | Resultado |
|---|---|
| `Enter` | Envia. Durante uma resposta, a mensagem entra na fila e aparece acima da caixa; o Claude a lê entre uma ação e outra |
| X em uma mensagem da fila | Retira a mensagem, que volta para a caixa |
| `Esc` ou Parar | Interrompe a resposta. As tarefas em segundo plano continuam, e o que estava na fila volta para a caixa |
| **Parar** em um subagente ou em uma tarefa | Encerra só aquele |
| `/` no início | Abre o menu de comandos |
| `@` | Abre a lista de arquivos e agentes |
| `Shift+Tab` | Passa ao próximo modo de permissão |
| `Ctrl+O` | Passa ao próximo modo de exibição |
| Clique em uma ação | Abre os detalhes: comando, saída, linhas alteradas |
| **Voltar até aqui**, embaixo de uma mensagem sua | Abre a janela da volta. Só aparece com a conversa parada |
| Botão das alterações, no alto da conversa | Abre a aba **Alterações** |
| Menu da conversa | Renomear, fixar, seção, projeto, **Ramificar**, **Abrir no terminal**, exportar, arquivar, apagar |

### Pedido de permissão

Um cartão acima da caixa, com o que será feito e o motivo. As respostas são linhas: **Permitir uma vez**, **Permitir sempre** e **Negar**. A linha "Permitir sempre" já mostra a regra e onde vale, e **Mudar onde vale** troca o lugar: esta pasta, todas as pastas ou só esta conversa. Em alterações de arquivos, ela é **Aceitar todas as edições desta conversa**. Negar aceita um texto, que o Claude recebe. As setas escolhem e `Enter` confirma; nada vem escolhido.

O arquivo que vai junto com o projeto (`.claude/settings.json`) não é oferecido: mudá-lo faria a pasta pedir confiança de novo.

### Pergunta do Claude

Um cartão com até quatro perguntas, uma por vez, com as opções e um campo livre. As abas mostram as já respondidas. `Esc` recusa responder. As respostas ficam na conversa.

### Plano

O plano formatado fica na conversa. No lugar da caixa, um cartão pergunta se é para segui-lo: **Aprovar e aceitar edições**, **Aprovar e pedir cada uma**, **Pedir mudanças**.

### Conteúdo

| Conteúdo | Na conversa | Ao clicar |
|---|---|---|
| Texto | Títulos, listas, tarefas, citações, negrito, itálico e riscado | Seleciona |
| Código | Cartão com a linguagem e **Copiar**; longo, começa recolhido | Visor, com cores e números de linha |
| Tabela | Tabela, com rolagem para o lado se for larga | Seleciona |
| Imagem anexada, lida ou criada | A própria imagem, com botão de expandir | Tela inteira, com zoom |
| Vídeo e áudio | O tocador, com o nome, o tamanho e botão de expandir | Tela inteira, de onde está |
| PDF e página HTML | Cartão com nome e tamanho | Visor |
| Diagrama e fórmula | O código, com **Ver desenho** | Visor |
| Link | Texto do link e o site de destino | Visor, com **Abrir no navegador** |
| Imagem da internet | Cartão com o site e **Carregar imagem**, que a mostra ali mesmo | Tela inteira, com zoom |
| Arquivo de texto do projeto | Nome clicável | Visor, só leitura |
| Word, Excel, PowerPoint, compactado | Cartão com nome e tamanho | **Abrir no Windows** ou **Mostrar na pasta** |
| Programa ou script | Cartão com nome e tamanho | O script abre como texto; o programa só tem **Mostrar na pasta** |

### Abas do Visor

Cada conversa tem as suas. Em cima, as abas, **Nova aba**, **Ocupar a janela** e **Esconder o painel**; embaixo, voltar, recarregar, o endereço editável e **Abrir no navegador**. O globo no alto da conversa mostra ou esconde o painel. Se o Claude espera a página dele, o globo vira **Voltar à página do Claude**.

### Navegador do Claude

No Visor, uma faixa sob o endereço: "O Claude está usando esta página" e **Assumir**, ou "Você assumiu a página" e **Devolver ao Claude**. Sem a faixa, a página é do usuário. Um site novo abre o cartão de decisão com **Permitir uma vez**, **Permitir este site nesta conversa** e **Negar**; comprar, enviar, publicar e apagar têm só a primeira e a última. Com outra tela aberta, o Claude espera, e a conversa mostra o sinal de quem espera o usuário.

### Voltar até aqui

Uma janela com o número de arquivos e linhas afetados e o nome de cada um. Opções, sem nenhuma escolhida: **Arquivos e conversa**, **Só os arquivos**, **Só a conversa**. Ao voltar a conversa, a mensagem vai para a caixa, e uma cópia de como ela estava fica entre as arquivadas. Se os arquivos mudarem com a janela aberta, nada volta, e ela mostra os números novos. Alterações feitas por comandos do terminal não são desfeitas, e a janela diz isso.

## Estados

| Tela | Vazio | Carregando | Erro | Sem permissão |
|---|---|---|---|---|
| **Primeiro uso** | Não se aplica | Item com progresso | Motivo e "Tentar de novo" | Conta sem acesso ao Claude Code: a mensagem da Anthropic |
| **Início** | É o estado normal | Pasta e modelos aparecem quando chegam; já dá para digitar | Pasta que não existe mais: pede outra | Pasta sem confiança: cartão |
| **Conversa** | Não se aplica | Histórico em blocos vazios | Faixa com o motivo e "Tentar de novo"; o texto digitado fica | Limite atingido: hora em que renova |
| **Alterações** | "Nada mudou nesta conversa" | Barra fina no topo | Pasta sem git: mostra só as edições da conversa | Arquivo ilegível: diz qual |
| **Tarefas** | "Nenhuma tarefa em segundo plano" | Situação de cada uma | Tarefa com falha fica na lista, com o motivo | Não se aplica |
| **Contexto** | Antes da primeira resposta: "Ainda sem dados" | Barra fina | "Não foi possível medir" | Não se aplica |
| **Visor** | Não se aplica | Barra fina no topo | Arquivo apagado ou formato desconhecido: diz qual e oferece "Mostrar na pasta" | Fora da rede: "Sem conexão" |
| **Procurar** | "Nenhuma conversa encontrada" | Lista cresce enquanto chega | Sessão ilegível: aparece, sem abrir | Não se aplica |
| **Projetos** | "Nenhum projeto ainda" | Igual a Procurar | Pasta ausente: marcada | Não se aplica |
| **Ajustes › Conta** | "Nenhuma conta conectada" e "Entrar" | Situação "verificando" | Motivo do Claude Code | Não se aplica |
| **Ajustes › Skills, Plugins, Agentes** | O que são e "Adicionar" | Item com progresso | Motivo no próprio item | Item definido pela empresa: só leitura |
| **Ajustes › MCP** | O que é e "Adicionar" | "Conectando" | Motivo no item e "Religar" | "Precisa de login" e "Entrar" |
| **Ajustes › Permissões** | "Nenhuma regra" | "Procurando" | Arquivo inválido: diz qual e não o altera. Regra que o Claude Code ignoraria: motivo em vermelho | Regra da empresa: só leitura |
| **Dados da versão 1.x** | "Não há dados da versão 1.x neste computador" | "Copiando" no botão | Diz quantos foram copiados e o motivo de cada um que não foi | Item que o Claude Code já tem, ou incompleto: não pode ser marcado |
| **Ajustes › Memória** | Cada arquivo que falta, com "Criar" | "Procurando" | Arquivo mudou no disco: mostra a diferença e pergunta qual versão fica | O da empresa: só leitura |

## Conversa aberta no terminal

1. O app encerra o processo dele e abre `claude --resume <id>` na pasta da conversa.
2. A caixa dá lugar a "Esta conversa está aberta no terminal", com o botão "Continuar aqui".
3. Quando o terminal fecha, o app lê o histórico de novo e a caixa volta sozinha. O aviso pede para fechar lá antes de "Continuar aqui".
