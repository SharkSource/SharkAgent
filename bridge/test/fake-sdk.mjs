// Um Agent SDK de mentira, para testar a ponte e o app sem Claude Code nem cota. Cada mensagem do
// usuário começa com uma palavra que diz o que fazer. As conversas ficam na pasta `sessions`, ao lado
// deste arquivo: uma por arquivo, com o que a lista mostra (`info`) e as mensagens.

import { randomUUID } from 'node:crypto';
import { existsSync, mkdirSync, readdirSync, readFileSync, rmSync, writeFileSync } from 'node:fs';
import { join } from 'node:path';

const wait = (time) => new Promise((done) => setTimeout(done, time));

const folder = new URL('./sessions/', import.meta.url);
/** A pasta de configuração do `fake-claude.mjs`. */
const claudePath = (name) => new URL(`../../claude/${name}`, import.meta.url);
const jsonAt = (file) => (existsSync(file) ? JSON.parse(readFileSync(file, 'utf8')) : {});
const claudeFile = (name) => jsonAt(claudePath(name));
const place = (folder) => folder.replaceAll('\\', '/');

const file = (id) => new URL(`${id}.json`, folder);

function read(id) {
  try {
    return JSON.parse(readFileSync(file(id), 'utf8'));
  } catch {
    throw new Error(`Session ${id} not found`);
  }
}

function write(id, session) {
  mkdirSync(folder, { recursive: true });
  writeFileSync(file(id), JSON.stringify(session));
}

function change(id, act) {
  const session = read(id);
  act(session);
  write(id, session);
}

export async function listSessions({ includeProgrammatic = true } = {}) {
  mkdirSync(folder, { recursive: true });
  const ids = readdirSync(folder).map((name) => name.replace('.json', ''));
  const sessions = ids.map((id) => read(id).info);
  const shown = sessions.filter((info) => includeProgrammatic || !info.programmatic);
  return shown.map(({ programmatic, ...info }) => ({ ...info, summary: info.customTitle ?? info.firstPrompt }));
}

export const getSessionMessages = async (id) => read(id).messages;
export const listSubagents = async (id) => Object.keys(read(id).helpers ?? {});
export const getSubagentMessages = async (id, helper) => read(id).helpers?.[helper] ?? [];
export const renameSession = async (id, title) => change(id, ({ info }) => (info.customTitle = title));
export const archiveSession = async (id) => change(id, ({ info }) => (info.archived = true));
export const unarchiveSession = async (id) => change(id, ({ info }) => (info.archived = false));
export async function deleteSession(id) {
  read(id);
  rmSync(file(id));
}
export async function forkSession(id, { title, upToMessageId } = {}) {
  const { info, messages: all } = read(id);
  const end = all.findIndex((message) => message.uuid === upToMessageId);
  const messages = end < 0 ? all : all.slice(0, end + 1);
  const sessionId = randomUUID();
  write(sessionId, { info: { ...info, sessionId, customTitle: title }, messages });
  return { sessionId };
}

/** Só o que a empresa definiu, em um arquivo de mentira: o resto, o app lê sozinho. */
export async function resolveSettings() {
  const company = new URL('../../claude/empresa.json', import.meta.url);
  const sources = existsSync(company)
    ? [{ source: 'managed', settings: JSON.parse(readFileSync(company, 'utf8')) }]
    : [];
  return { effective: {}, provenance: {}, sources };
}

export function query({ prompt, options }) {
  const session_id = options.resume ?? options.sessionId;
  const state = { model: options.model ?? 'fake-a', effort: options.effort ?? 'medium' };
  const { outputStyle = 'default', fastMode = false } = options.settings ?? {};
  const settings = { outputStyle, fastMode };
  // Só vale quando a próxima mensagem chega, como no Claude Code.
  let at = options.resumeSessionAt;
  let mode = options.permissionMode ?? 'default';
  let stop = () => {};
  let closed = false;
  const closing = new Promise((done) => (stop = done)).then(() => (closed = true));
  let interrupt = () => {};
  let interrupting = Promise.resolve();

  // O que sai: a resposta em andamento e, ao mesmo tempo, os avisos da fila e das tarefas.
  const out = [];
  let ring = () => {};
  const emit = (message) => {
    out.push({ session_id, ...message });
    ring();
  };
  // O que entra: as mensagens que ainda não foram lidas.
  const inbox = [];
  let arrived = () => {};
  const lifecycle = (command_uuid, state) => {
    if (command_uuid) emit({ type: 'command_lifecycle', command_uuid, state });
  };
  const cancel = (uuid) => {
    const at = inbox.findIndex((message) => message.uuid === uuid);
    if (at < 0) return false;
    inbox.splice(at, 1);
    lifecycle(uuid, 'cancelled');
    return true;
  };
  const tasks = new Map();
  let linked = false;

  function save(type, content, { helper, parent_tool_use_id = null, uuid = randomUUID() } = {}) {
    const message = { role: type, content, ...(type === 'assistant' && { model: state.model }) };
    change(session_id, (session) => {
      session.info.lastModified = Date.now();
      const saved = { type, uuid, session_id, message, parent_tool_use_id };
      if (helper) ((session.helpers ??= {})[helper] ??= []).push(saved);
      else session.messages.push(saved);
    });
  }

  async function* text(...parts) {
    for (const text of parts) {
      save('assistant', [{ type: 'text', text }]);
      const event = { type: 'content_block_delta', delta: { type: 'text_delta', text } };
      yield { type: 'stream_event', event, parent_tool_use_id: null, session_id };
    }
  }

  // O começo do que o Claude Code grava em cada resposta, que muda de uma para outra.
  const results = {
    AskUserQuestion: ({ answers = {} }) => {
      const said = Object.entries(answers).map(([question, answer]) => `"${question}"="${answer}"`);
      return `The user answered: ${said.join(', ')}. Read the answers carefully — they may change what you do.`;
    },
  };

  async function* tool(name, input, details) {
    const id = randomUUID();
    save('assistant', [{ type: 'tool_use', id, name, input }]);
    yield { type: 'assistant', message: { content: [{ type: 'tool_use', id, name, input }] }, parent_tool_use_id: null };
    const abort = new AbortController();
    const asked = options.canUseTool(name, input, { signal: abort.signal, toolUseID: id, ...details });
    if (input.withdrawn) abort.abort(); // Logo em seguida, que é o caso mais difícil.
    const answer = await asked;
    const denied = answer.behavior !== 'allow';
    const content = denied ? answer.message : (results[name]?.(answer.updatedInput) ?? 'feito');
    yield result(id, content, denied);
    for (const update of answer.updatedPermissions ?? []) {
      if (update.type !== 'setMode') continue;
      mode = update.mode;
      yield { type: 'system', subtype: 'status', status: null, permissionMode: mode, session_id };
    }
    yield* text(!denied ? 'permitido' : `negado: ${answer.message}`);
    if (answer.updatedPermissions) yield* text(` ${JSON.stringify(answer.updatedPermissions)}`);
  }

  /** Usa uma ferramenta do app, pelo servidor MCP que a ponte oferece. */
  async function* own(name, input, details) {
    const id = randomUUID();
    const full = `mcp__sharkagent__${name}`;
    const use = { type: 'tool_use', id, name: full, input };
    save('assistant', [use]);
    yield { type: 'assistant', message: { content: [use] }, parent_tool_use_id: null };
    const { signal } = new AbortController();
    const allowed = await options.canUseTool(full, input, { signal, toolUseID: id, ...details });
    if (allowed.behavior !== 'allow') return yield result(id, allowed.message, true);
    const { answer, cancel } = await call(name, input, id);
    const reply = await Promise.race([answer, interrupting]);
    if (!reply) return cancel();
    const { content, isError = false } = reply;
    yield result(id, content, isError);
    yield* text(content.map((part) => part.text ?? part.mimeType).join('\n'));
  }

  /** O lado do Claude Code no servidor da ponte. */
  let served;
  async function call(name, input, use) {
    served ??= (async () => {
      const answers = new Map();
      const transport = { send: async ({ id, result }) => answers.get(id)?.(result) };
      await options.mcpServers.sharkagent.instance.connect(transport);
      let count = 0;
      const request = (method, params) => {
        const id = ++count;
        const answer = new Promise((done) => answers.set(id, done));
        transport.onmessage({ jsonrpc: '2.0', id, method, params });
        const cancel = () => transport.onmessage({ method: 'notifications/cancelled', params: { requestId: id } });
        return { answer, cancel };
      };
      await request('initialize', { protocolVersion: '2025-06-18' }).answer;
      return request;
    })();
    const request = await served;
    return request('tools/call', { name, arguments: input, _meta: { 'claudecode/toolUseId': use } });
  }

  function result(id, content, is_error = false, tool_use_result = undefined) {
    const blocks = [{ type: 'tool_result', tool_use_id: id, content, is_error }];
    save('user', blocks);
    return { type: 'user', message: { role: 'user', content: blocks }, parent_tool_use_id: null, tool_use_result };
  }

  async function* think(...parts) {
    const shown = options.settings?.showThinkingSummaries;
    const thinking = shown ? parts.join('') : '';
    const event = (event) => ({ type: 'stream_event', event, parent_tool_use_id: null });
    save('assistant', [{ type: 'thinking', thinking, signature: 'x' }]);
    yield event({ type: 'content_block_start', content_block: { type: 'thinking', thinking: '' } });
    if (shown) for (const thinking of parts) yield event({ type: 'content_block_delta', delta: { type: 'thinking_delta', thinking } });
    yield event({ type: 'content_block_delta', delta: { type: 'signature_delta', signature: 'x' } });
    yield event({ type: 'content_block_stop' });
  }

  /** Abre um subagente, que lê um arquivo. Devolve o que o termina. */
  function helper(description, background, asks) {
    const id = randomUUID();
    const task_id = `a${id.slice(0, 8)}`;
    const input = { description, prompt: 'leia', subagent_type: 'general-purpose', run_in_background: background };
    save('assistant', [{ type: 'tool_use', id, name: 'Agent', input }]);
    emit({ type: 'assistant', message: { content: [{ type: 'tool_use', id, name: 'Agent', input }] }, parent_tool_use_id: null });
    const system = (subtype, fields) => emit({ type: 'system', subtype, task_id, tool_use_id: id, ...fields });
    system('task_started', { description, task_type: 'local_agent', is_backgrounded: background });
    const inside = (type, content) => {
      save(type, content, { helper: task_id, parent_tool_use_id: id });
      emit({ type, message: { role: type, content }, parent_tool_use_id: id });
    };
    inside('user', [{ type: 'text', text: 'leia' }]);
    inside('assistant', [{ type: 'text', text: 'vou ler' }]);
    const read = randomUUID();
    const path = { file_path: `${description}.csv` };
    inside('assistant', [{ type: 'tool_use', id: read, name: 'Read', input: path }]);
    system('task_progress', { description: 'Reading', usage: { tool_uses: 1 } });
    if (asks) {
      const { signal } = new AbortController();
      const asked = options.canUseTool('Read', path, { signal, toolUseID: read, agentID: task_id });
      asked.then((answer) => inside('user', [{ type: 'tool_result', tool_use_id: read, content: answer.behavior }]));
    } else inside('user', [{ type: 'tool_result', tool_use_id: read, content: 'conteúdo' }]);
    const report = `relatório de ${description}`;
    const end = (status) => {
      tasks.delete(task_id);
      if (status === 'completed') inside('assistant', [{ type: 'text', text: report }]);
      if (!background) return;
      system('task_notification', { status, summary: `Agent "${description}" ${status}`, usage: { tool_uses: 1 } });
    };
    tasks.set(task_id, { background, end });
    if (background) {
      const content = [{ type: 'text', text: `Async agent launched successfully.\nagentId: ${task_id} (internal ID)` }];
      emit(result(id, content, false, { isAsync: true, agentId: task_id }));
    }
    const framed = `[Subagent hand-back] The report follows:\n  ${report}\nagentId: ${task_id} (use SendMessage)`;
    return { task_id, end, finish: () => emit(result(id, [{ type: 'text', text: framed }])) };
  }

  /** Começa um comando em segundo plano. */
  function command(description) {
    const id = randomUUID();
    const task_id = `b${id.slice(0, 8)}`;
    const input = { command: description, run_in_background: true };
    save('assistant', [{ type: 'tool_use', id, name: 'Bash', input }]);
    emit({ type: 'assistant', message: { content: [{ type: 'tool_use', id, name: 'Bash', input }] }, parent_tool_use_id: null });
    const system = (subtype, fields) => emit({ type: 'system', subtype, task_id, tool_use_id: id, ...fields });
    system('task_started', { description, task_type: 'local_bash', is_backgrounded: true });
    const end = (status) => {
      tasks.delete(task_id);
      system('task_updated', { patch: { status: status === 'stopped' ? 'killed' : status } });
    };
    tasks.set(task_id, { background: true, end });
    emit(result(id, `Command running in background with ID: ${task_id}`));
  }

  async function* turn({ uuid, content, alone }) {
    const uuids = uuid ? [uuid] : undefined;
    const message = typeof content === 'string' ? content : content.at(-1).text;
    const [, word, said] = message.match(/^(\S*)\s?([^]*)$/);
    let outcome = { subtype: 'success', is_error: false, result: '' };
    try {
      read(session_id);
    } catch {
      const info = { sessionId: session_id, firstPrompt: message, cwd: options.cwd, programmatic: true };
      write(session_id, { info, messages: [] });
    }
    if (at) {
      const last = at;
      change(session_id, ({ messages }) => {
        messages.length = messages.findIndex((message) => message.uuid === last) + 1;
      });
      at = undefined;
    }
    // A resposta que ele começa sozinho não tem uma mensagem.
    if (!alone) save('user', content, { uuid });
    if (uuid && options.enableFileCheckpointing) {
      change(session_id, (session) => (session.points ??= []).push({ uuid, writes: [] }));
    }
    yield { type: 'system', subtype: 'init', model: state.model, permissionMode: mode, session_id };
    let stopped = false;
    const interrupted = new Promise((done) => (interrupt = done)).then(() => (stopped = true));
    interrupting = interrupted.then(() => undefined);
    if (word === '/compact') {
      yield { type: 'system', subtype: 'status', status: 'compacting', session_id };
      yield { type: 'system', subtype: 'compact_boundary', compact_metadata: { trigger: 'manual' }, session_id };
      yield { type: 'user', isSynthetic: true, message: { role: 'user', content: 'o resumo' }, session_id };
    } else if (word === '/context') {
      const content = [{ type: 'text', text: '## Contexto' }];
      yield { type: 'assistant', message: { model: '<synthetic>', content }, parent_tool_use_id: null, session_id };
    } else if (/^[/@]/.test(word)) yield* text(message); // Uma skill: mostra o que chegou.
    else if (word === 'eco') yield* text(said);
    else if (word === 'conteudo') yield* text(JSON.stringify(content));
    else if (word === 'usa') {
      // Uma por linha: `usa browser_open {"url":"…"}`.
      for (const line of said.split('\n')) {
        const [, name, input] = line.match(/^(\S+) ?(.*)$/);
        if (!stopped) yield* own(name, JSON.parse(input || '{}'));
      }
    } else if (word === 'skill') yield* tool('Skill', { skill: said });
    else if (word === 'renova') {
      yield { type: 'system', subtype: 'commands_changed', commands: [{ name: 'nova', description: 'x' }], session_id };
      yield* text('renovado');
    } else if (word === 'quem') yield* text(options.resume ? 'retomada' : 'nova');
    else if (word === 'opcoes') yield* text(JSON.stringify(options, (k, v) => (k === 'env' ? undefined : v)));
    else if (word === 'chave') yield* text(options.env.ANTHROPIC_API_KEY ?? 'nenhuma');
    else if (word === 'grava') yield* tool('Write', { file_path: 'a.txt' });
    else if (word === 'escreve') {
      // Um arquivo por linha, com o texto depois do nome: `escreve a.txt um`.
      for (const line of said.split('\n')) {
        const [, name, written] = line.match(/^(\S+) ?(.*)$/);
        const file_path = join(options.cwd, name);
        const before = existsSync(file_path) ? readFileSync(file_path, 'utf8') : null;
        change(session_id, ({ points }) => points.at(-1).writes.push({ path: file_path, before }));
        writeFileSync(file_path, `${written}\n`);
        const id = randomUUID();
        const use = { type: 'tool_use', id, name: 'Write', input: { file_path, content: `${written}\n` } };
        save('assistant', [use]);
        yield { type: 'assistant', message: { content: [use] }, parent_tool_use_id: null };
        const done = before === null ? 'File created successfully at:' : 'The file has been updated:';
        yield result(id, `${done} ${file_path}`);
      }
      yield* text('gravei');
    } else if (word === 'roda') {
      const rules = [{ toolName: 'Bash', ruleContent: `${said.split(' ')[0]} *` }];
      const suggestions = [{ type: 'addRules', rules, behavior: 'allow', destination: 'localSettings' }];
      yield* tool('Bash', { command: said }, { suggestions, decisionReason: 'This command requires approval' });
    } else if (word === 'edita') {
      const suggestions = [{ type: 'setMode', mode: 'acceptEdits', destination: 'session' }];
      yield* tool('Edit', { file_path: 'a.txt', old_string: 'x', new_string: 'y' }, { suggestions });
    } else if (word === 'pergunta') {
      const options = (...labels) => labels.map((label) => ({ label, description: `Usar ${label}` }));
      const questions = [
        { question: 'Qual cor?', header: 'Cor', options: options('Azul', 'Verde'), multiSelect: false },
        { question: 'Quais frutas?', header: 'Frutas', options: options('Uva', 'Pera'), multiSelect: true },
      ];
      yield* tool('AskUserQuestion', { questions }, { requiresUserInteraction: true });
    } else if (word === 'planeja') yield* tool('ExitPlanMode', { plan: '# Plano\n\n- Um passo' });
    else if (word === 'modo') yield* text(mode);
    else if (word === 'desiste') yield* tool('Write', { withdrawn: true });
    else if (word === 'sem-conta') {
      yield { type: 'assistant', error: 'authentication_failed', message: { content: [] }, session_id };
      outcome = { subtype: 'success', is_error: true, result: 'Not logged in · Please run /login' };
    } else if (word === 'cai') {
      yield* text('metade');
      await wait(20);
      process.kill(process.pid, 'SIGKILL');
      await wait(5000);
    } else if (word === 'sai') {
      options.stderr('falta memória\n');
      throw new Error('Claude Code process exited with code 3');
    } else if (word === 'insiste') {
      for (const attempt of [1, 2])
        yield { type: 'system', subtype: 'api_retry', attempt, max_retries: 10, retry_delay_ms: 5, error_status: 529 };
      yield* text('consegui');
    } else if (word === 'pensa') {
      yield* think('Primeiro ', 'uma coisa.');
      yield* text(said);
    } else if (word === 'delega') {
      // Um subagente que a resposta espera.
      const { task_id, end, finish } = helper(said, false);
      if (said === 'para') while (tasks.has(task_id) && !stopped) await wait(5);
      else {
        end('completed');
        finish();
      }
      yield* text('delegado');
    } else if (word === 'fundo') {
      for (const name of said.split(' ').filter((name) => name !== 'espera')) helper(name, true, name === 'pede');
      command('servidor');
      yield* text('lançados');
      if (said.endsWith('espera')) await Promise.race([interrupted, closing]);
    } else if (word === 'termina') {
      // Os subagentes terminam quando a resposta já acabou, e o Claude volta a falar sozinho.
      setTimeout(() => {
        for (const [id, { end }] of tasks) if (id.startsWith('a')) end('completed');
        inbox.push({ content: 'eco continuei', alone: true });
        arrived();
      }, 20);
      yield* text('vai terminar');
    } else if (word === 'passos') {
      // Entre uma ação e outra, lê o que chegou.
      const id = randomUUID();
      save('assistant', [{ type: 'tool_use', id, name: 'Bash', input: { command: 'um' } }]);
      yield { type: 'assistant', message: { content: [{ type: 'tool_use', id, name: 'Bash', input: { command: 'um' } }] }, parent_tool_use_id: null };
      while (!inbox.length && !stopped) await wait(5);
      yield result(id, 'saída de um');
      for (const { uuid, content } of stopped ? [] : inbox.splice(0)) {
        save('user', content, { uuid });
        uuids.push(uuid);
        lifecycle(uuid, 'started');
        yield* text(`li ${content}. `);
      }
    } else if (word === 'demora') {
      yield* text('começou');
      await Promise.race([interrupted, closing]);
      stopped = true;
    }
    if (stopped) outcome = { subtype: 'error_during_execution', is_error: true, errors: [] };
    yield { type: 'result', ...outcome, user_message_uuids: uuids, session_id };
    for (const uuid of uuids ?? []) lifecycle(uuid, stopped ? 'cancelled' : 'completed');
  }

  async function receive() {
    for await (const { uuid, message } of prompt) {
      inbox.push({ uuid, content: message.content });
      lifecycle(uuid, 'queued');
      arrived();
    }
  }

  async function work() {
    while (!closed) {
      const next = inbox.shift();
      if (!next) {
        await Promise.race([new Promise((done) => (arrived = done)), closing]);
        continue;
      }
      lifecycle(next.uuid, 'started');
      for await (const message of turn(next)) emit(message);
    }
  }

  async function* run() {
    let ended = false;
    let failure;
    receive();
    work()
      .catch((error) => (failure = error))
      .finally(() => {
        ended = true;
        ring();
      });
    while (true) {
      yield* out.splice(0);
      if (out.length) continue;
      if (failure) throw failure;
      if (ended) return;
      await new Promise((done) => (ring = done));
    }
  }

  if (options.resume) read(options.resume);
  const models = [
    { value: 'default', resolvedModel: 'fake-a', displayName: 'Default', description: 'Falso A · x', supportsEffort: true },
    { value: 'fake-a', resolvedModel: 'fake-a', displayName: 'Falso A', description: '', supportsEffort: true, supportsFastMode: true },
    { value: 'fake-b', resolvedModel: 'fake-b', displayName: 'Falso B', description: '' },
  ];
  const commands = [
    { name: 'compact', description: 'Free up context', argumentHint: '<instructions>', builtin: true },
    { name: 'context', description: 'Show context usage', argumentHint: '', builtin: true },
    { name: 'clear', description: 'Start over', argumentHint: '', aliases: ['reset', 'new'], builtin: true },
    { name: 'heapdump', description: 'Dump', argumentHint: '', builtin: true },
    { name: 'cotar', description: 'Compara preços de fornecedores. (user)', descriptionEnding: ' (user)', argumentHint: '[peça]', source: 'user' },
    { name: 'kit:medir', description: 'Mede o módulo', argumentHint: '', aliases: ['medir'] },
  ];
  const agents = [{ name: 'revisor', description: 'Revisa o que mudou' }];
  const available_output_styles = ['default', 'Concise', 'Explanatory'];
  const catalog = { commands, agents, available_output_styles, output_style: settings.outputStyle };
  // O nome do "programa" escolhe os problemas de instalação.
  const program = options.pathToClaudeCodeExecutable ?? '';
  const { out: left, version = '9.0.0' } = claudeFile('fake.json');
  const signedOut = left || program.endsWith('sem-conta');
  const account = signedOut ? { tokenSource: 'none' } : { email: 'ana@exemplo.test', subscriptionType: 'Claude Pro' };
  const claude_code_version = program.endsWith('antigo') ? '2.0.0' : version;
  return Object.assign(run(), {
    // Os servidores do `fake-claude.mjs`, que se ligam na segunda vez em que se pergunta.
    mcpServerStatus: async () => {
      const [{ mcpServers = {}, projects = {} }, { logged = [] }] = ['.claude.json', 'fake.json'].map(claudeFile);
      const here = projects[place(options.cwd)] ?? {};
      const shared = options.settingSources?.includes('project') ? jsonAt(join(options.cwd, '.mcp.json')) : {};
      const all = Object.entries({ user: mcpServers, local: here.mcpServers, project: shared.mcpServers });
      const servers = all.flatMap(([source, servers = {}]) =>
        Object.entries(servers).map(([name, config]) => {
          const off = here.disabledMcpServers?.includes(name);
          const broken = name.includes('quebrado') && { status: 'failed', error: 'Connection closed' };
          const closed = name.includes('conta') && !logged.includes(name) && { status: 'needs-auth' };
          const works = broken || closed || { status: 'connected', tools: [{ name: 'somar' }] };
          const now = off ? { status: 'disabled' } : linked ? works : { status: 'pending' };
          return { name, config, source, scope: source, ...now };
        }),
      );
      linked = true;
      return servers;
    },
    toggleMcpServer: async (name, on) => {
      const all = claudeFile('.claude.json');
      const here = ((all.projects ??= {})[place(options.cwd)] ??= {});
      const others = (here.disabledMcpServers ?? []).filter((other) => other !== name);
      here.disabledMcpServers = on ? others : [...others, name];
      writeFileSync(claudePath('.claude.json'), JSON.stringify(all));
    },
    reconnectMcpServer: async (name) => {
      if (name.includes('quebrado')) throw new Error('Connection closed');
    },
    initializationResult: async () => ({ models, account, claude_code_version, ...catalog }),
    interrupt: async ({ cancelQueued = false } = {}) => {
      const cancelled = cancelQueued ? inbox.map(({ uuid }) => uuid).filter(cancel) : [];
      // Sem a opção, ele também encerra o que está em segundo plano.
      for (const { background, end } of tasks.values()) {
        if (!background || !options.perTaskStopAffordance) end('stopped');
      }
      interrupt();
      return { still_queued: inbox.map(({ uuid }) => uuid), cancelled };
    },
    cancelAsyncMessage: async (uuid) => cancel(uuid),
    rewindFiles: async (uuid, { dryRun = false } = {}) => {
      const { points = [] } = read(session_id);
      const from = points.findIndex((point) => point.uuid === uuid);
      if (from < 0) return { canRewind: false, error: 'No file checkpoint found for this message.' };
      const first = new Map();
      for (const { path, before } of points.slice(from).flatMap(({ writes }) => writes)) {
        if (!first.has(path)) first.set(path, before);
      }
      const now = (path) => (existsSync(path) ? readFileSync(path, 'utf8') : null);
      const changed = [...first].filter(([path, before]) => now(path) !== before);
      const lines = (text) => (text ? text.trimEnd().split('\n').length : 0);
      const sum = (count) => changed.reduce((total, one) => total + count(...one), 0);
      if (!dryRun) {
        for (const [path, before] of changed) before === null ? rmSync(path) : writeFileSync(path, before);
        return { canRewind: true, skippedLinks: 0 };
      }
      return {
        canRewind: true,
        filesChanged: changed.map(([path]) => path),
        insertions: sum((path, before) => lines(before)),
        deletions: sum((path) => lines(now(path))),
      };
    },
    getContextUsage: async () => ({
      categories: [
        { id: 'system_tools', name: 'System tools', tokens: 15000, kind: 'used' },
        { id: 'messages', name: 'Messages', tokens: 62000, kind: 'used' },
        { id: 'skills', name: 'Skills', tokens: 0, kind: 'used' },
        { id: 'free_space', name: 'Free space', tokens: 290000, kind: 'free' },
        { id: 'novo', name: 'Something new', tokens: 10, kind: 'used' },
      ],
      totalTokens: 77010,
      maxTokens: 400000,
      autoCompactThreshold: 367000,
      isAutoCompactEnabled: true,
    }),
    stopTask: async (id) => tasks.get(id)?.end('stopped'),
    setModel: async (model) => void (state.model = model),
    setPermissionMode: async (asked) => {
      const allowed = asked !== 'bypassPermissions' || options.allowDangerouslySkipPermissions;
      if (!allowed) throw new Error('the session was not launched with --dangerously-skip-permissions');
      return { mode: (mode = asked) };
    },
    applyFlagSettings: async ({ effortLevel = state.effort, ...others }) => {
      state.effort = effortLevel;
      Object.assign(settings, others);
    },
    getSettings: async () => ({ applied: { ...state }, effective: { ...settings } }),
    usage_EXPERIMENTAL_MAY_CHANGE_DO_NOT_RELY_ON_THIS_API_YET: async () => ({
      rate_limits: { five_hour: { utilization: 12.4, resets_at: null } },
    }),
    close: () => stop(),
  });
}
