# SharkAgent na Microsoft Store

O texto da página do app, para copiar no Partner Center (produto `9NDD6KG4HNXJ`).

- **Categoria:** Ferramentas para desenvolvedores
- **Preço:** grátis, sem compras no app
- **Política de privacidade:** https://www.sharkapps.workers.dev/privacidade
- **Site:** https://www.sharkapps.workers.dev/sharkagent
- **Suporte:** https://github.com/SharkSource/SharkAgent/issues
- **Palavras-chave:** agente de programação, ia para código, programação, assistente de código, desenvolvedor, mcp, modelo local

## Descrição curta

Agente de programação com IA que lê, edita e testa o seu projeto. Você escolhe o provedor e aprova cada mudança.

## Descrição

O SharkAgent precisa de um provedor de IA, que não vem com ele: uma chave de API da OpenAI, do Gemini ou de um serviço compatível, um modelo que rode no seu PC, ou o programa Claude Code instalado e com a sua conta. O uso desses serviços pode ser cobrado por eles.

A IA mexe no código, você decide. Escolha a pasta do projeto, peça uma mudança e acompanhe: o agente lê os arquivos, propõe a edição, mostra o que muda e pede permissão antes de gravar ou de rodar um comando.

As respostas são geradas por inteligência artificial e podem estar erradas. Confira antes de usar. Para denunciar uma resposta imprópria, use o botão Relatar resposta, embaixo dela.

O que você escreve e os arquivos usados na conversa vão para o provedor escolhido. Com um modelo local, tudo fica no PC. As chaves ficam cifradas pelo Windows.

Você pode instalar skills e plugins, que são instruções e ferramentas feitas por outras pessoas. Eles só entram quando você os escolhe, e o app mostra de onde vêm. Instale só os de quem confia.

## Recursos

- Lê, edita e testa o projeto da pasta que você escolher
- Pede permissão antes de gravar ou rodar comandos
- Mostra a diferença de cada arquivo alterado
- Vários provedores de IA, inclusive modelos no seu PC
- Skills, plugins e servidores MCP escolhidos por você
- Chaves cifradas pelo Windows
- Botão para relatar respostas impróprias

## Por que runFullTrust

O app é um programa de desktop Win32 com interface WinUI 3. Precisa de runFullTrust para ler e editar o projeto na pasta que o usuário escolher e rodar, com a permissão dele, comandos como compilar e testar.

## Notas para a certificação

O app usa IA generativa, fornecida pelo serviço que o usuário configurar. Não há servidor nosso nem compra no app.

1. Abra Ajustes, Provedores, e ponha a chave de API de um dos provedores. Sem chave, o app abre normalmente e diz o que falta. Também serve um modelo local em um servidor compatível com a API da OpenAI, sem chave.
2. Escolha uma pasta e escreva um pedido, como "crie um arquivo ola.txt". O app mostra a mudança e pede permissão antes de gravar.
3. Relatar uma resposta: o ícone de bandeira embaixo de cada resposta abre um formulário no GitHub do projeto. Nada é enviado sem o usuário.
4. Skills e plugins são instalados só a pedido do usuário. São arquivos de texto e servidores MCP, que rodam fora do app. Não mudam o app nem o que esta página descreve.
5. As chaves são cifradas com a proteção de dados do Windows (DPAPI).
