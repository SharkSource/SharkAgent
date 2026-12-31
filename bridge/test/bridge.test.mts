// `node --test` na pasta `bridge`. Usa o SDK de mentira ao lado.

import assert from 'node:assert/strict';
import { spawn } from 'node:child_process';
import { copyFileSync, mkdtempSync, rmSync } from 'node:fs';
import { tmpdir } from 'node:os';
import { join } from 'node:path';
import { after, test } from 'node:test';
import { fileURLToPath } from 'node:url';

const path = (name: string) => fileURLToPath(new URL(name, import.meta.url));

// Copiado, porque ele guarda as conversas ao lado dele.
const folder = mkdtempSync(join(tmpdir(), 'sharkagent-ponte-'));
const sdk = join(folder, 'sdk.mjs');
copyFileSync(path('fake-sdk.mjs'), sdk);
after(() => rmSync(folder, { recursive: true }));

/** A ponte aberta, com o que ela já disse. */
class Bridge {
  child = spawn(process.execPath, [path('../main.mts'), sdk], {
    stdio: ['pipe', 'pipe', 'inherit'],
    timeout: 9000, // Um teste que falha não deixa a ponte aberta.
  });
  exit = new Promise<number | null>((done) => this.child.on('exit', done));
  #said: any[] = [];
  #waiting: (() => void)[] = [];
  #count = 0;

  constructor() {
    let text = '';
    this.child.stdout.setEncoding('utf8').on('data', (part) => {
      const lines = (text += part).split('\n');
      text = lines.pop()!;
      this.#said.push(...lines.map((line) => JSON.parse(line)));
      for (const wake of this.#waiting.splice(0)) wake();
    });
  }

  tell(message: object) {
    this.child.stdin.write(JSON.stringify(message) + '\n');
  }

  /** A próxima mensagem que atende à condição; as outras ficam para depois. */
  async next(wanted: (message: any) => boolean): Promise<any> {
    while (true) {
      const at = this.#said.findIndex(wanted);
      if (at >= 0) return this.#said.splice(at, 1)[0];
      await new Promise<void>((wake) => this.#waiting.push(wake));
    }
  }

  async request(message: object): Promise<any> {
    const id = ++this.#count;
    this.tell({ ...message, id });
    return this.next((reply) => reply.type === 'reply' && reply.id === id);
  }

  start(chat: string, options = {}) {
    return this.request({ type: 'start', chat, options: { sessionId: chat, ...options } });
  }

  async text(chat: string): Promise<string> {
    const said = (m: any) => m.type === 'message' && m.chat === chat && m.message.type === 'stream_event';
    return (await this.next(said)).message.event.delta.text;
  }

  async leave() {
    this.child.stdin.end();
    assert.equal(await this.exit, 0);
  }
}

const limit = { timeout: 10_000 };

test('duas conversas não se misturam', limit, async () => {
  const bridge = new Bridge();
  await bridge.next((m) => m.type === 'ready');
  await bridge.start('velha');
  bridge.tell({ type: 'send', chat: 'velha', content: 'eco oi' });
  await bridge.text('velha');
  const [a] = await Promise.all([bridge.start('a'), bridge.start('b', { resume: 'velha' })]);
  assert.equal(a.result.models.length, 3);
  bridge.tell({ type: 'send', chat: 'b', content: 'quem' });
  bridge.tell({ type: 'send', chat: 'a', content: 'quem' });
  assert.deepEqual([await bridge.text('a'), await bridge.text('b')], ['nova', 'retomada']);
  await bridge.leave();
});

test('separadores de linha do Unicode não cortam a mensagem', limit, async () => {
  const bridge = new Bridge();
  await bridge.start('a');
  const text = 'um\u2028dois\u2029três\nquatro ção';
  bridge.tell({ type: 'send', chat: 'a', content: `eco ${text}` });
  assert.equal(await bridge.text('a'), text);
  await bridge.leave();
});

test('a permissão vai ao app e volta', limit, async () => {
  const bridge = new Bridge();
  await bridge.start('a');
  bridge.tell({ type: 'send', chat: 'a', content: 'grava' });
  const { ask, tool, input, details } = await bridge.next((m) => m.type === 'ask');
  assert.deepEqual([tool, input], ['Write', { file_path: 'a.txt' }]);
  assert.equal(typeof details.toolUseID, 'string');
  bridge.tell({ type: 'answer', chat: 'a', ask, result: { behavior: 'allow' } });
  assert.equal(await bridge.text('a'), 'permitido');

  bridge.tell({ type: 'send', chat: 'a', content: 'desiste' });
  const second = await bridge.next((m) => m.type === 'ask');
  const closed = await bridge.next((m) => m.type === 'ask_closed');
  assert.equal(closed.ask, second.ask);
  await bridge.leave();
});

test('só chama o que está na lista', limit, async () => {
  const bridge = new Bridge();
  await bridge.start('a');
  const call = (method: string, ...args: unknown[]) => bridge.request({ type: 'call', chat: 'a', method, args });
  await call('applySettings', { effortLevel: 'high' });
  assert.equal((await call('setMode', 'plan')).result.mode, 'plan');
  assert.equal((await call('settings')).result.applied.effort, 'high');
  for (const name of ['close', 'constructor', 'toString']) assert.match((await call(name)).error, /não tem/);
  assert.match((await bridge.request({ type: 'call', chat: 'x', method: 'settings' })).error, /terminou/);
  await bridge.leave();
});

test('lista e muda as conversas guardadas', limit, async () => {
  const bridge = new Bridge();
  const call = async (method: string, ...args: unknown[]) => bridge.request({ type: 'sessions', method, args });
  await bridge.start('guardada', { cwd: 'C:/projeto' });
  bridge.tell({ type: 'send', chat: 'guardada', content: 'eco oi' });
  assert.equal(await bridge.text('guardada'), 'oi');
  await call('renameSession', 'guardada', 'nome');
  const { result } = await call('listSessions', { includeProgrammatic: true });
  const found = result.find((info: any) => info.sessionId === 'guardada');
  assert.deepEqual([found.summary, found.cwd], ['nome', 'C:/projeto']);
  assert.equal((await call('getSessionMessages', 'guardada')).result.length, 2);
  for (const name of ['query', 'constructor', 'default']) assert.match((await call(name)).error, /não tem/);
  await bridge.leave();
});

test('avisa quando o Claude Code sai e diz o motivo', limit, async () => {
  const bridge = new Bridge();
  await bridge.start('a');
  bridge.tell({ type: 'send', chat: 'a', content: 'sai' });
  assert.match((await bridge.next((m) => m.type === 'closed')).error, /code 3/);
  await bridge.start('b');
  bridge.tell({ type: 'close', chat: 'b' });
  assert.equal((await bridge.next((m) => m.type === 'closed')).error, null);
  await bridge.leave();
});

test('sai junto com o app, mesmo no meio de uma resposta', limit, async () => {
  const bridge = new Bridge();
  await bridge.start('a');
  bridge.tell({ type: 'send', chat: 'a', content: 'demora' });
  assert.equal(await bridge.text('a'), 'começou');
  await bridge.leave();
});

test('a mensagem espera na fila e pode ser retirada', limit, async () => {
  const bridge = new Bridge();
  await bridge.start('a', { perTaskStopAffordance: true });
  const state = (uuid: string, state: string) =>
    bridge.next((m) => m.message?.type === 'command_lifecycle' && m.message.command_uuid === uuid && m.message.state === state);
  bridge.tell({ type: 'send', chat: 'a', content: 'demora', uuid: 'um' });
  await state('um', 'started');
  bridge.tell({ type: 'send', chat: 'a', content: 'eco dois', uuid: 'dois' });
  await state('dois', 'queued');
  const call = (method: string, ...args: unknown[]) => bridge.request({ type: 'call', chat: 'a', method, args });
  assert.equal((await call('withdraw', 'dois')).result, true);
  assert.equal((await call('withdraw', 'dois')).result, false);
  await call('interrupt', { cancelQueued: true });
  await state('um', 'cancelled');
  await bridge.leave();
});

test('as ferramentas do app são feitas pelo app', limit, async () => {
  const bridge = new Bridge();
  const tools = { name: 'sharkagent', instructions: 'x', tools: [{ name: 'browser_read', inputSchema: {} }] };
  await bridge.request({ type: 'start', chat: 'a', options: { sessionId: 'a' }, tools });
  bridge.tell({ type: 'send', chat: 'a', content: 'usa browser_read {"part":2}' });
  const ask = await bridge.next((m) => m.type === 'ask');
  bridge.tell({ type: 'answer', chat: 'a', ask: ask.ask, result: { behavior: 'allow', updatedInput: ask.input } });
  const use = await bridge.next((m) => m.type === 'use');
  assert.deepEqual([use.name, use.input, use.action], ['browser_read', { part: 2 }, ask.details.toolUseID]);
  bridge.tell({ type: 'finish', chat: 'a', use: use.use, result: { content: [{ type: 'text', text: 'lido' }] } });
  assert.equal(await bridge.text('a'), 'lido');

  // Interrompida, a ferramenta não precisa mais ser feita.
  bridge.tell({ type: 'send', chat: 'a', content: 'usa browser_read' });
  const again = await bridge.next((m) => m.type === 'ask');
  bridge.tell({ type: 'answer', chat: 'a', ask: again.ask, result: { behavior: 'allow', updatedInput: {} } });
  const second = await bridge.next((m) => m.type === 'use');
  await bridge.request({ type: 'call', chat: 'a', method: 'interrupt', args: [] });
  assert.equal((await bridge.next((m) => m.type === 'use_closed')).use, second.use);
  await bridge.leave();
});
