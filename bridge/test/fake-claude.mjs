// Os comandos `claude plugin …`, `claude mcp …`, `claude auth …` e `claude update` de mentira, com as respostas do Claude Code 2.1.358.
// O primeiro argumento é a pasta de configuração, que faz o papel da `~/.claude`.

import { existsSync, mkdirSync, readdirSync, readFileSync, writeFileSync } from 'node:fs';
import { dirname, join } from 'node:path';

const [home, ...rest] = process.argv.slice(2);
if (!home) process.exit(); // O `node --test` abre tudo o que está nesta pasta.
const options = {};
const words = [];
for (let at = 0; at < rest.length; at += 1) {
  const word = rest[at];
  if (word === '--') {
    words.push(...rest.slice(at + 1));
    break;
  }
  if (word === '-s') options.scope = rest[(at += 1)];
  else if (word.startsWith('--')) options[word.slice(2)] = true;
  else words.push(word);
}

const read = (file, otherwise = {}) => (existsSync(file) ? JSON.parse(readFileSync(file, 'utf8')) : otherwise);
function change(file, act) {
  const content = read(file);
  act(content);
  mkdirSync(dirname(file), { recursive: true });
  writeFileSync(file, JSON.stringify(content, null, 2));
}
const state = join(home, '.claude.json');
const fake = join(home, 'fake.json');
const folder = process.cwd();
const key = folder.replaceAll('\\', '/');

function fail(message) {
  console.error(`✘ ${message}`);
  process.exit(1);
}

const settings = (scope) => (scope === 'user' ? join(home, 'settings.json') : join(folder, '.claude/settings.json'));
const { installed = {}, stores = {} } = read(fake);
const offers = () =>
  Object.entries(stores).flatMap(([store, path]) =>
    read(join(path, '.claude-plugin/marketplace.json')).plugins.map((plugin) => ({ ...plugin, store, path })),
  );
// Uma pasta de skills com um manifesto é um plugin, ligado se nada disser o contrário.
const loose = () => {
  const skills = join(home, 'skills');
  const folders = existsSync(skills) ? readdirSync(skills).map((name) => join(skills, name)) : [];
  const manifest = (path) => read(join(path, '.claude-plugin/plugin.json')).name;
  return folders.filter(manifest).map((path) => ({ id: `${manifest(path)}@skills-dir`, path }));
};
const version = (path) => read(join(path, '.claude-plugin/plugin.json')).version ?? 'unknown';

function plugin([act, id], { scope = 'user' }) {
  const answer = (fields) => console.log(JSON.stringify({ command: act, outcome: 'ok', plugin: id, scope, ...fields }));
  const refuse = (message, fields) => {
    answer({ outcome: 'failed', message, ...fields });
    fail(message);
  };
  if (act === 'list') {
    const enabled = { ...read(settings('user')).enabledPlugins, ...read(settings('project')).enabledPlugins };
    const own = Object.entries(installed).map(([id, one]) => ({
      id,
      version: one.version,
      scope: one.scope,
      enabled: enabled[id] === true,
      installPath: one.path,
    }));
    const inside = { id: 'cc-plugin-verbs@builtin', version: 'unknown', scope: 'user', enabled: true };
    const free = loose().map(({ id, path }) => ({
      id,
      version: version(path),
      scope: 'user',
      enabled: enabled[id] !== false,
      installPath: path,
    }));
    const all = [...own, ...free, { ...inside, displayName: 'Verbos', summary: 'O que aparece durante a espera' }];
    const others = offers().filter((one) => !installed[`${one.name}@${one.store}`]);
    const available = others.map(({ name, description, store }) => ({
      pluginId: `${name}@${store}`,
      name,
      description,
      marketplaceName: store,
    }));
    console.log(JSON.stringify(options.available ? { installed: all, available } : all));
    return;
  }
  const offered = offers().find((one) => `${one.name}@${one.store}` === id);
  if (act === 'install') {
    if (!offered) refuse(`Plugin "${id}" not found in any configured marketplace`);
    const path = join(offered.path, offered.source);
    change(fake, (all) => ((all.installed ??= {})[id] = { scope, path, version: version(path) }));
    change(settings(scope), (all) => ((all.enabledPlugins ??= {})[id] = true));
    return answer();
  }
  if (id.endsWith('@skills-dir')) {
    if (!loose().some((one) => one.id === id)) refuse(`Plugin "${id}" not found`);
    if (act === 'uninstall') refuse(`it cannot be uninstalled. Delete the directory to remove it`);
  }
  if (act === 'enable' || act === 'disable') {
    const on = act === 'enable';
    if (read(settings(scope)).enabledPlugins?.[id] === on) refuse(`already ${act}d`, { alreadyInGoalState: true });
    change(settings(scope), (all) => ((all.enabledPlugins ??= {})[id] = on));
    return answer();
  }
  if (!installed[id]) refuse(`Plugin "${id}" is not installed`);
  if (act === 'uninstall') {
    change(fake, (all) => delete all.installed[id]);
    change(settings(scope), (all) => delete all.enabledPlugins?.[id]);
    return answer();
  }
  const [oldVersion, newVersion] = [installed[id].version, version(installed[id].path)];
  change(fake, (all) => (all.installed[id].version = newVersion));
  answer({ oldVersion, newVersion });
}

function marketplace([act, name]) {
  if (act === 'list') {
    const all = Object.entries(stores).map(([name, path]) => ({ name, source: 'directory', path }));
    return console.log(JSON.stringify(all));
  }
  if (act === 'add') {
    const file = join(name, '.claude-plugin/marketplace.json');
    if (!existsSync(file)) {
      const message = `Path does not exist: ${name}`;
      console.log(JSON.stringify({ command: 'marketplace-add', outcome: 'failed', message }));
      return fail(message);
    }
    change(fake, (all) => ((all.stores ??= {})[read(file).name] = name));
    return console.log(JSON.stringify({ command: 'marketplace-add', outcome: 'ok' }));
  }
  if (!stores[name]) return fail(`Marketplace "${name}" not found`);
  if (act === 'remove') change(fake, (all) => delete all.stores[name]);
  console.log('✔ feito');
}

function mcp([act, name], { scope = 'local' }) {
  const [file, at] =
    scope === 'project'
      ? [join(folder, '.mcp.json'), (all) => (all.mcpServers ??= {})]
      : [
          state,
          (all) => {
            const place = scope === 'user' ? all : ((all.projects ??= {})[key] ??= {});
            return (place.mcpServers ??= {});
          },
        ];
  if (act === 'login') {
    if (name.includes('parado')) return setInterval(() => {}, 1000);
    if (!name.includes('conta')) return fail(`No MCP server named "${name}".`);
    return change(fake, (all) => (all.logged ??= []).push(name));
  }
  const has = !!at(read(file))[name];
  if (act === 'remove') {
    if (!has) return fail(`No MCP server named "${name}" in ${scope} scope`);
    return change(file, (all) => delete at(all)[name]);
  }
  if (has) return fail(`MCP server ${name} already exists in ${scope} config`);
  // As chaves vêm pela entrada; na linha de comando, outros programas as veriam.
  if (words.at(-1) !== '-') return fail('expected the config on stdin');
  const config = JSON.parse(readFileSync(0, 'utf8'));
  if (JSON.stringify(config).includes('recusado')) return fail(`Invalid configuration: ${JSON.stringify(config)}`);
  change(file, (all) => (at(all)[name] = config));
}

// O que `fake.json` diz da instalação: `version`, e `out` se não há uma conta. O fake-sdk.mjs também o lê.
function auth([act], options) {
  const { out } = read(fake);
  if (act === 'status') {
    const account = { email: 'ana@exemplo.test', subscriptionType: 'pro' };
    console.log(JSON.stringify({ loggedIn: !out, apiProvider: 'firstParty', ...(out ? {} : account) }, null, 2));
    process.exitCode = out ? 1 : 0;
    return;
  }
  // Sem SSO, espera um navegador que não volta.
  if (options.sso) return setInterval(() => {}, 1000);
  if (options.console) return fail('Login failed: Request was denied');
  change(fake, (all) => (all.out = act === 'logout'));
}

const [group, ...args] = words;
if (options.version) console.log(`${read(fake).version ?? '9.0.0'} (Claude Code)`);
else if (group === 'auth') auth(args, options);
else if (group === 'update') change(fake, (all) => delete all.version);
else if (group === 'mcp') mcp(args, options);
else if (args[0] === 'marketplace') marketplace(args.slice(1));
else plugin(args, options);
