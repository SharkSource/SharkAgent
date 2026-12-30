// As conversas que o Claude Code guarda, de todas as pastas. Só o SDK lê e muda os arquivos dele.

/** O que o app pode chamar. São as funções soltas do SDK, com os mesmos nomes. */
const FUNCTIONS = new Set([
  'listSessions',
  'getSessionMessages',
  'getSubagentMessages',
  'listSubagents',
  'renameSession',
  'forkSession',
  'archiveSession',
  'unarchiveSession',
  'deleteSession',
]);

export function sessions(sdk: object, name: string, args: unknown[]): unknown {
  const call = FUNCTIONS.has(name) ? (sdk as Record<string, unknown>)[name] : undefined;
  if (typeof call !== 'function') throw new Error(`o SDK não tem "${name}"`);
  return call(...args);
}
