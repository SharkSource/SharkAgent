// Uma conversa: um `query()` do Agent SDK, que abre um processo do Claude Code.

import { randomUUID } from 'node:crypto';
import { toolServer } from './tools.mts';
import type { Tools } from './tools.mts';
import type { CanUseTool, Options, PermissionResult, Query, SDKUserMessage } from '@anthropic-ai/claude-agent-sdk';

export type Emit = (message: Record<string, unknown>) => void;
export type Sdk = { query: (request: { prompt: AsyncIterable<SDKUserMessage>; options: Options }) => Query };

/** O que o app pode chamar no SDK, pelo nome que usa. Alguns ainda não estão nos tipos dele. */
const METHODS: Record<string, string> = {
  interrupt: 'interrupt',
  withdraw: 'cancelAsyncMessage',
  stopTask: 'stopTask',
  setModel: 'setModel',
  setMode: 'setPermissionMode',
  applySettings: 'applyFlagSettings',
  rewind: 'rewindFiles',
  context: 'getContextUsage',
  settings: 'getSettings',
  servers: 'mcpServerStatus',
  toggleServer: 'toggleMcpServer',
  reconnectServer: 'reconnectMcpServer',
  usage: 'usage_EXPERIMENTAL_MAY_CHANGE_DO_NOT_RELY_ON_THIS_API_YET',
};

export class Chat {
  /** Termina quando o processo do Claude Code sai. */
  readonly ended: Promise<void>;
  #id: string;
  #emit: Emit;
  #query: Query;
  #outbox: SDKUserMessage[] = [];
  #wake: () => void = () => {};
  /** O SDK ainda não pegou tudo o que está em `#outbox`. */
  #handing = false;
  #asks = new Map<string, (result: PermissionResult) => void>();
  /** Ferramentas do app em andamento. */
  #uses = new Map<string, (result: unknown) => void>();
  /** Última linha de diagnóstico do Claude Code, para explicar uma saída inesperada. */
  #complaint = '';

  constructor(sdk: Sdk, id: string, options: Options, apiKey: string | undefined, tools: Tools | undefined, emit: Emit) {
    this.#id = id;
    this.#emit = emit;
    const key = apiKey ? { ANTHROPIC_API_KEY: apiKey } : {};
    const own = tools && toolServer(tools, (...use) => this.#use(...use));
    const servers = own && { mcpServers: { ...options.mcpServers, [own.name]: own as never } };
    this.#query = sdk.query({
      prompt: this.#messages(),
      options: {
        ...options,
        ...servers,
        env: { ...process.env, ...key },
        canUseTool: (tool, input, details) => this.#ask(tool, input, details),
        stderr: (text) => {
          this.#complaint = text.trim().split('\n').at(-1) || this.#complaint;
          console.error(`claude: ${text.trimEnd()}`);
        },
      },
    });
    this.ended = this.#read();
  }

  ready(): Promise<unknown> {
    return this.#query.initializationResult();
  }

  /** `uuid` identifica a mensagem nos avisos do Claude Code, enquanto ela espera a vez. */
  send(content: unknown, uuid?: string) {
    const message = { role: 'user', content } as SDKUserMessage['message'];
    this.#outbox.push({ type: 'user', message, parent_tool_use_id: null, uuid: uuid as SDKUserMessage['uuid'] });
    this.#handing = true;
    this.#wake();
  }

  answer(ask: string, result: unknown) {
    this.#asks.get(ask)?.(result as PermissionResult);
    this.#asks.delete(ask);
  }

  /** O app fez, ou não, o que uma ferramenta dele pediu. */
  finish(use: string, result: unknown) {
    this.#uses.get(use)?.(result);
    this.#uses.delete(use);
  }

  async call(name: string, args: unknown[]): Promise<unknown> {
    const query = this.#query as unknown as Record<string, unknown>;
    const method = Object.hasOwn(METHODS, name) ? query[METHODS[name]!] : undefined;
    if (typeof method !== 'function') throw new Error(`o SDK não tem "${name}"`);
    // As mensagens vão por outro caminho: sem esperar, "pare" passaria na frente do que parar.
    for (let turns = 0; this.#handing && turns < 20; turns++) await new Promise(setImmediate);
    return method.apply(query, args);
  }

  /** O SDK fecha a entrada do Claude Code, espera ele sair e só então o encerra. */
  close() {
    this.#query.close();
  }

  async *#messages(): AsyncGenerator<SDKUserMessage> {
    while (true) {
      yield* this.#outbox.splice(0);
      this.#handing = this.#outbox.length > 0;
      if (!this.#outbox.length) await new Promise<void>((wake) => (this.#wake = wake));
    }
  }

  /** `details` é o que o Claude Code diz do pedido: o motivo, a regra que sugere gravar. */
  #ask(
    tool: string,
    input: Record<string, unknown>,
    { signal, ...details }: Parameters<CanUseTool>[2],
  ): Promise<PermissionResult> {
    const ask = randomUUID();
    return new Promise((resolve) => {
      const withdraw = () => {
        if (this.#asks.delete(ask)) this.#emit({ type: 'ask_closed', chat: this.#id, ask });
        resolve({ behavior: 'deny', message: 'O pedido foi cancelado.' });
      };
      if (signal.aborted) return withdraw();
      this.#asks.set(ask, resolve);
      signal.addEventListener('abort', withdraw, { once: true });
      this.#emit({ type: 'ask', chat: this.#id, ask, tool, input, details });
    });
  }

  #use(name: string, input: unknown, action: string | undefined, signal: AbortSignal): Promise<unknown> {
    const use = randomUUID();
    return new Promise((resolve) => {
      this.#uses.set(use, resolve);
      const withdraw = () => {
        if (this.#uses.delete(use)) this.#emit({ type: 'use_closed', chat: this.#id, use });
        resolve({ content: [], isError: true });
      };
      signal.addEventListener('abort', withdraw, { once: true });
      this.#emit({ type: 'use', chat: this.#id, use, name, input, action });
    });
  }

  async #read() {
    let error: string | undefined;
    try {
      for await (const message of this.#query) this.#emit({ type: 'message', chat: this.#id, message });
    } catch (failure) {
      error = failure instanceof Error ? failure.message : String(failure);
    }
    this.#emit({ type: 'closed', chat: this.#id, error: error ?? (this.#complaint || null) });
  }
}
