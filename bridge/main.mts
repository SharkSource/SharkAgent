// A ponte entre o SharkAgent e o Claude Code: recebe pedidos do app pela entrada padrão, chama o
// Agent SDK e devolve o que ele diz. Uma mensagem JSON por linha, nos dois sentidos. Não decide
// nada: permissões, textos e conversas são com o app, em `app/src/agent/bridge.rs`.
//
// O Node executa este arquivo como está. Uso: node main.mts CAMINHO_DO_SDK

import { pathToFileURL } from 'node:url';
import { Chat } from './chat.mts';
import { sessions } from './sessions.mts';
import type { Emit, Sdk } from './chat.mts';
import type { Tools } from './tools.mts';

/** O que o app pede. `id` pede resposta; `chat` diz de qual conversa se trata, menos em `sessions`. */
type Request = {
  type: 'start' | 'send' | 'answer' | 'finish' | 'call' | 'close' | 'sessions';
  chat: string;
  id?: number;
  options?: Record<string, unknown>;
  apiKey?: string;
  tools?: Tools;
  content?: unknown;
  uuid?: string;
  ask?: string;
  use?: string;
  result?: unknown;
  method?: string;
  args?: unknown[];
};

/** Quanto esperar as conversas fecharem depois que o app vai embora. */
const FAREWELL = 2000;

// A saída é só das mensagens: qualquer outro texto vai para o diagnóstico.
console.log = console.info = console.debug = console.error;

const emit: Emit = (message) => {
  process.stdout.write(JSON.stringify(message) + '\n');
};
const reason = (error: unknown) => (error instanceof Error ? error.message : String(error));

const chats = new Map<string, Chat>();
const sdk: Sdk = await import(pathToFileURL(process.argv[2]!).href);

function open(request: Request): Promise<unknown> {
  const { chat: id, options = {}, apiKey, tools } = request;
  const chat = new Chat(sdk, id, options, apiKey, tools, emit);
  chats.set(id, chat);
  void chat.ended.then(() => chats.delete(id));
  return chat.ready();
}

async function handle(request: Request): Promise<unknown> {
  if (request.type === 'start') return open(request);
  if (request.type === 'sessions') return sessions(sdk, request.method!, request.args ?? []);
  const chat = chats.get(request.chat);
  // Uma conversa que acabou de terminar não é um erro: o app já foi, ou vai ser, avisado.
  if (!chat) {
    if (request.id === undefined) return;
    throw new Error('a conversa já terminou');
  }
  switch (request.type) {
    case 'send':
      return chat.send(request.content, request.uuid);
    case 'answer':
      return chat.answer(request.ask!, request.result);
    case 'finish':
      return chat.finish(request.use!, request.result);
    case 'call':
      return chat.call(request.method!, request.args ?? []);
    case 'close':
      return chat.close();
  }
}

async function receive(line: string) {
  const request: Request = JSON.parse(line);
  const { id } = request;
  try {
    const result = await handle(request);
    if (id !== undefined) emit({ type: 'reply', id, result: result ?? null });
  } catch (error) {
    if (id !== undefined) emit({ type: 'reply', id, error: reason(error) });
    else console.error(`${request.type}: ${reason(error)}`);
  }
}

emit({ type: 'ready', node: process.version });

// Não usa `readline`, que também corta a linha em U+2028 e U+2029, comuns em texto colado.
let pending = '';
process.stdin.setEncoding('utf8');
for await (const part of process.stdin) {
  const lines = (pending + part).split('\n');
  pending = lines.pop()!;
  for (const line of lines) if (line.trim()) void receive(line);
}

const left = [...chats.values()];
for (const chat of left) chat.close();
const limit = new Promise((done) => setTimeout(done, FAREWELL));
await Promise.race([Promise.all(left.map((chat) => chat.ended)), limit]);
process.exit(0);
