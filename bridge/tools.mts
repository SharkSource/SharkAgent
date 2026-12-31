// As ferramentas do app, oferecidas ao Claude por um servidor MCP que vive aqui dentro, sem outro
// processo nem porta de rede. Quem as descreve e as faz é o app.

/** O que o app declara ao abrir a conversa. */
export type Tools = { name: string; instructions: string; tools: unknown[] };

/** Faz uma ferramenta. `use` é o identificador da ação na conversa. */
type Run = (name: string, input: unknown, use: string | undefined, signal: AbortSignal) => Promise<unknown>;

type Message = { id?: number | string; method?: string; params?: any };
type Transport = {
  start?: () => Promise<void>;
  send: (message: object) => Promise<void>;
  onmessage?: (message: Message) => void;
};

export function toolServer({ name, instructions, tools }: Tools, run: Run) {
  const running = new Map<number | string, AbortController>();

  async function reply({ id, method, params }: Message): Promise<object> {
    switch (method) {
      case 'initialize': {
        const { protocolVersion } = params;
        const serverInfo = { name, version: '1' };
        return { protocolVersion, capabilities: { tools: {} }, serverInfo, instructions };
      }
      case 'tools/list':
        return { tools };
      case 'tools/call': {
        const abort = new AbortController();
        running.set(id!, abort);
        try {
          const use = params._meta?.['claudecode/toolUseId'];
          return (await run(params.name, params.arguments ?? {}, use, abort.signal)) as object;
        } finally {
          running.delete(id!);
        }
      }
      default:
        return {};
    }
  }

  const instance = {
    async connect(transport: Transport) {
      transport.onmessage = async (message) => {
        const { id, method, params } = message;
        if (method === 'notifications/cancelled') running.get(params.requestId)?.abort();
        if (id === undefined || !method) return;
        await transport.send({ jsonrpc: '2.0', id, result: await reply(message) });
      };
      await transport.start?.();
    },
    async close() {
      for (const abort of running.values()) abort.abort();
    },
  };
  // Uma ação pode esperar a decisão do usuário.
  return { type: 'sdk', name, instance, timeout: 24 * 60 * 60 * 1000 };
}
