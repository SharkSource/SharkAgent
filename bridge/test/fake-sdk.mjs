// Um Agent SDK de mentira, para testar a ponte e o app sem Claude Code nem cota. Cada mensagem do
// usuário começa com uma palavra que diz o que fazer.

const wait = (time) => new Promise((done) => setTimeout(done, time));

export function query({ prompt, options }) {
  const session_id = options.resume ?? options.sessionId;
  const state = { model: options.model ?? 'fake-a', effort: options.effort ?? 'medium' };
  let stop = () => {};
  let closed = false;
  const closing = new Promise((done) => (stop = done)).then(() => (closed = true));
  let interrupt = () => {};

  async function* text(...parts) {
    for (const text of parts) {
      const event = { type: 'content_block_delta', delta: { type: 'text_delta', text } };
      yield { type: 'stream_event', event, parent_tool_use_id: null, session_id };
    }
  }

  async function* tool(name, input) {
    yield { type: 'assistant', message: { content: [{ type: 'tool_use', name, input }] }, session_id };
    const abort = new AbortController();
    const asked = options.canUseTool(name, input, { signal: abort.signal, toolUseID: 't1' });
    if (input.withdrawn) abort.abort(); // Logo em seguida, que é o caso mais difícil.
    const answer = await asked;
    yield* text(answer.behavior === 'allow' ? 'permitido' : `negado: ${answer.message}`);
  }

  async function* turn(content) {
    const message = typeof content === 'string' ? content : content.at(-1).text;
    const [, word, said] = message.match(/^(\S*)\s?([^]*)$/);
    let result = { subtype: 'success', is_error: false, result: '' };
    yield { type: 'system', subtype: 'init', model: state.model, session_id };
    let stopped = false;
    const interrupted = new Promise((done) => (interrupt = done)).then(() => (stopped = true));
    if (/^[/@]/.test(word)) yield* text(message); // Uma skill: mostra o que chegou.
    else if (word === 'eco') yield* text(said);
    else if (word === 'conteudo') yield* text(JSON.stringify(content));
    else if (word === 'skill') yield* tool('Skill', { skill: said });
    else if (word === 'quem') yield* text(options.resume ? 'retomada' : 'nova');
    else if (word === 'opcoes') yield* text(JSON.stringify(options, (k, v) => (k === 'env' ? undefined : v)));
    else if (word === 'chave') yield* text(options.env.ANTHROPIC_API_KEY ?? 'nenhuma');
    else if (word === 'grava') yield* tool('Write', { file_path: 'a.txt' });
    else if (word === 'desiste') yield* tool('Write', { withdrawn: true });
    else if (word === 'sem-conta') {
      yield { type: 'assistant', error: 'authentication_failed', message: { content: [] }, session_id };
      result = { subtype: 'success', is_error: true, result: 'Not logged in · Please run /login' };
    } else if (word === 'cai') {
      yield* text('metade');
      process.kill(process.pid, 'SIGKILL');
      await wait(5000);
    } else if (word === 'sai') {
      options.stderr('falta memória\n');
      throw new Error('Claude Code process exited with code 3');
    } else if (word === 'demora') {
      yield* text('começou');
      await Promise.race([interrupted, closing]);
      stopped = true;
    }
    if (stopped) result = { subtype: 'error_during_execution', is_error: true, errors: [] };
    yield { type: 'result', ...result, session_id };
  }

  async function* run() {
    const messages = prompt[Symbol.asyncIterator]();
    while (!closed) {
      const next = await Promise.race([messages.next(), closing.then(() => ({ done: true }))]);
      if (next.done) return;
      yield* turn(next.value.message.content);
    }
  }

  const models = [
    { value: 'default', resolvedModel: 'fake-a', displayName: 'Default', description: 'Falso A · x', supportsEffort: true },
    { value: 'fake-a', resolvedModel: 'fake-a', displayName: 'Falso A', description: '', supportsEffort: true },
    { value: 'fake-b', resolvedModel: 'fake-b', displayName: 'Falso B', description: '' },
  ];
  // O nome do "programa" escolhe os problemas de instalação.
  const program = options.pathToClaudeCodeExecutable ?? '';
  const account = program.endsWith('sem-conta') ? { tokenSource: 'none' } : { email: 'x' };
  const claude_code_version = program.endsWith('antigo') ? '2.0.0' : '9.0.0';
  return Object.assign(run(), {
    initializationResult: async () => ({ models, account, claude_code_version }),
    interrupt: async () => interrupt(),
    setModel: async (model) => void (state.model = model),
    applyFlagSettings: async ({ effortLevel }) => void (state.effort = effortLevel),
    getSettings: async () => ({ applied: { ...state } }),
    usage_EXPERIMENTAL_MAY_CHANGE_DO_NOT_RELY_ON_THIS_API_YET: async () => ({
      rate_limits: { five_hour: { utilization: 12.4, resets_at: null } },
    }),
    close: () => stop(),
  });
}
