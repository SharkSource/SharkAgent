//! Lê as skills e os plugins da biblioteca do SharkAgent (`collection`) e as skills da
//! pasta de trabalho, e os entrega aos agentes. Ao Claude, como plugins carregados só
//! naquele processo (`delivery`). Aos demais, "@nome" envia as instruções da skill
//! (`expand`), e os agentes e servidores dos plugins viram ferramentas (`kit`).

use super::collection::Choices;
use super::config::Paths;
use super::kit::Helper;
use super::log::log;
use super::mcp::Spec;
use super::servers;
use crate::protocol::{Plugin, ProjectSkills, Server, Skill, SkillSource};
use serde_json::{Value, json};
use std::collections::{BTreeMap, HashMap};
use std::ops::Range;
use std::path::{Path, PathBuf};

/// Nome com que o Claude Code vê as skills soltas da biblioteca, que para ele são um plugin.
pub const OWN: &str = "shark";

/// De onde vêm as skills de uma conversa.
pub struct Shelf {
    /// Pasta da biblioteca.
    pub library: PathBuf,
    /// Pasta do Claude Code.
    pub claude: PathBuf,
    /// Servidores MCP do usuário.
    pub servers: PathBuf,
    pub work_dir: PathBuf,
}

pub struct Found {
    pub skill: Skill,
    pub folder: PathBuf,
    body: String,
}

impl Found {
    fn new(skill: Skill, folder: PathBuf, body: String) -> Self {
        let size = body.len();
        Self {
            skill: Skill { size, ..skill },
            folder,
            body,
        }
    }

    /// Nome da pasta, que identifica a skill em disco.
    pub fn folder_name(&self) -> String {
        let name = self.folder.file_name().unwrap_or_default();
        name.to_string_lossy().into_owned()
    }

    /// Nome no Claude Code.
    fn claude_name(&self) -> String {
        match self.skill.source {
            SkillSource::User => format!("{OWN}:{}", self.skill.name),
            SkillSource::Project | SkillSource::Plugin => self.skill.name.clone(),
        }
    }

    fn instructions(&self, request: &str) -> String {
        self.body.replace("$ARGUMENTS", request)
    }
}

fn read_json(path: &Path) -> Value {
    let text = std::fs::read_to_string(path).unwrap_or_default();
    serde_json::from_str(&text).unwrap_or_default()
}

/// Lê só o necessário do cabeçalho YAML: campos de texto, inclusive em bloco.
fn parse(text: &str) -> (HashMap<String, String>, String) {
    let text = text.trim_start_matches('\u{FEFF}').replace("\r\n", "\n");
    let header = text.strip_prefix("---\n").and_then(|rest| {
        rest.split_once("\n---\n")
            .or_else(|| Some((rest.strip_suffix("\n---")?, "")))
    });
    let Some((header, body)) = header else {
        return (HashMap::new(), text);
    };
    let mut fields: HashMap<String, String> = HashMap::new();
    let mut key = String::new();
    let is_name =
        |name: &str| !name.is_empty() && name.chars().all(|c| c.is_alphanumeric() || "_-".contains(c));
    for line in header.lines() {
        if let Some((name, value)) = line.split_once(':').filter(|(name, _)| is_name(name)) {
            let value = value.trim();
            let block = matches!(value, ">" | "|" | ">-" | "|-" | ">+" | "|+");
            key = name.to_owned();
            fields.insert(
                key.clone(),
                if block {
                    String::new()
                } else {
                    unquote(value).to_owned()
                },
            );
        } else if line.starts_with([' ', '\t'])
            && let Some(field) = fields.get_mut(&key)
        {
            *field = format!("{field} {}", line.trim()).trim().to_owned();
        }
    }
    (fields, body.to_owned())
}

/// O cabeçalho de um arquivo de skill, comando ou agente.
pub fn header(text: &str) -> HashMap<String, String> {
    parse(text).0
}

fn unquote(value: &str) -> &str {
    ['"', '\'']
        .iter()
        .find_map(|quote| value.strip_prefix(*quote)?.strip_suffix(*quote))
        .unwrap_or(value)
}

/// `plugin` é o id e o nome do plugin que tem as skills, se for o caso.
pub fn read_skills(root: &Path, source: SkillSource, plugin: Option<(&str, &str)>) -> Vec<Found> {
    let prefix = plugin.map_or_else(String::new, |(_, name)| format!("{name}:"));
    let folders = std::fs::read_dir(root).into_iter().flatten().flatten();
    let skill = |folder: PathBuf| {
        let text = std::fs::read_to_string(folder.join("SKILL.md")).ok()?;
        let (mut fields, body) = parse(&text);
        let name = fields.remove("name").filter(|name| !name.is_empty());
        let name = name.or_else(|| Some(folder.file_name()?.to_string_lossy().into_owned()))?;
        let skill = Skill {
            name: format!("{prefix}{name}"),
            description: fields.remove("description").unwrap_or_default(),
            source,
            plugin: plugin.map(|(id, _)| id.to_owned()),
            ..Skill::default()
        };
        Some(Found::new(skill, folder, body))
    };
    folders.filter_map(|entry| skill(entry.path())).collect()
}

/// Arquivos .md de uma pasta do plugin: nome, cabeçalho e texto.
fn read_texts(plugin: &Path, folder: &str) -> Vec<(String, HashMap<String, String>, String)> {
    let files = std::fs::read_dir(plugin.join(folder))
        .into_iter()
        .flatten()
        .flatten();
    let files = files.map(|entry| entry.path());
    let files = files.filter(|file| file.extension().is_some_and(|end| end.eq_ignore_ascii_case("md")));
    let read = |file: PathBuf| {
        let (fields, body) = parse(&std::fs::read_to_string(&file).ok()?);
        let name = file.file_stem()?.to_string_lossy().into_owned();
        Some((name, fields, locate(&body, plugin)))
    };
    files.filter_map(read).collect()
}

/// Os textos dos plugins citam a própria pasta por uma variável do Claude Code.
fn locate(body: &str, plugin: &Path) -> String {
    body.replace("${CLAUDE_PLUGIN_ROOT}", &plugin.display().to_string())
}

/// O que o arquivo de uma skill diz dela.
pub struct SkillFile {
    pub name: Option<String>,
    pub description: String,
}

impl SkillFile {
    pub fn parse(text: &str) -> Self {
        let mut fields = header(text);
        Self {
            name: fields.remove("name").filter(|name| !name.is_empty()),
            description: fields.remove("description").unwrap_or_default(),
        }
    }

    pub fn read(folder: &Path) -> Option<Self> {
        let text = std::fs::read_to_string(folder.join("SKILL.md")).ok()?;
        Some(Self::parse(&text))
    }
}

/// Um plugin, da biblioteca ou do Claude Code.
pub struct Package {
    /// Nome da pasta na biblioteca; no Claude Code, "nome@loja".
    pub id: String,
    pub folder: PathBuf,
    manifest: Value,
    version: String,
    pub on: bool,
    origin: String,
}

impl Package {
    pub fn read(folder: &Path, id: String) -> Self {
        let manifest = read_json(&folder.join(".claude-plugin").join("plugin.json"));
        Self {
            version: manifest["version"].as_str().unwrap_or_default().to_owned(),
            manifest,
            folder: folder.to_owned(),
            on: false,
            origin: String::new(),
            id,
        }
    }

    pub fn name(&self) -> &str {
        let name = self.manifest["name"].as_str().filter(|name| !name.is_empty());
        name.or_else(|| self.id.split('@').next()).unwrap_or(&self.id)
    }

    pub fn describe(&self) -> Plugin {
        let description = self.manifest["description"].as_str();
        Plugin {
            id: self.id.clone(),
            name: self.name().to_owned(),
            description: description.unwrap_or_default().to_owned(),
            version: self.version.clone(),
            on: self.on,
            skills: self.skills().len(),
            agents: self.helpers().len(),
            servers: self.servers().len(),
            origin: self.origin.clone(),
        }
    }

    /// Skills e comandos, que funcionam do mesmo jeito.
    fn skills(&self) -> Vec<Found> {
        let commands = read_texts(&self.folder, "commands");
        let commands = commands.into_iter().map(|(name, mut fields, body)| {
            let skill = Skill {
                name: format!("{}:{name}", self.name()),
                description: fields.remove("description").unwrap_or_default(),
                source: SkillSource::Plugin,
                plugin: Some(self.id.clone()),
                ..Skill::default()
            };
            Found::new(skill, self.folder.clone(), body)
        });
        let plugin = Some((self.id.as_str(), self.name()));
        let mut skills = read_skills(&self.folder.join("skills"), SkillSource::Plugin, plugin);
        for found in &mut skills {
            found.body = locate(&found.body, &self.folder);
        }
        skills.extend(commands);
        skills
    }

    fn helpers(&self) -> Vec<Helper> {
        let agents = read_texts(&self.folder, "agents").into_iter();
        let helpers = agents.map(|(file, mut fields, prompt)| {
            let name = fields.remove("name").filter(|name| !name.is_empty());
            Helper {
                name: format!("{}:{}", self.name(), name.unwrap_or(file)),
                prompt,
                tools: fields.remove("tools"),
            }
        });
        helpers.collect()
    }

    /// Servidores MCP: no manifesto, em um arquivo citado por ele ou em .mcp.json.
    fn servers(&self) -> Vec<Spec> {
        let declared = &self.manifest["mcpServers"];
        let servers = if declared.is_object() {
            declared.clone()
        } else {
            read_json(&self.folder.join(declared.as_str().unwrap_or(".mcp.json")))
        };
        let servers = servers.get("mcpServers").unwrap_or(&servers);
        let servers = servers.as_object().into_iter().flatten();
        let servers = servers.map(|(name, config)| Spec {
            name: name.clone(),
            config: config.clone(),
            root: self.folder.clone(),
        });
        servers.collect()
    }
}

fn by_name(mut plugins: Vec<Package>) -> Vec<Package> {
    plugins.sort_by_key(|plugin| plugin.name().to_lowercase());
    plugins
}

/// Plugins instalados no Claude Code; `on` é como estão nele.
pub fn claude_plugins(claude: &Path) -> Vec<Package> {
    let installed = read_json(&claude.join("plugins").join("installed_plugins.json"));
    let settings = read_json(&claude.join("settings.json"));
    let plugins = installed["plugins"].as_object().into_iter().flatten();
    let plugins = plugins.filter_map(|(id, installs)| {
        let folder = PathBuf::from(installs[0]["installPath"].as_str()?);
        Some(Package {
            version: installs[0]["version"].as_str().unwrap_or_default().to_owned(),
            on: settings["enabledPlugins"][id] == true,
            ..Package::read(&folder, id.clone())
        })
    });
    by_name(plugins.collect())
}

pub fn own_plugins(library: &Path, choices: &Choices) -> Vec<Package> {
    let folders = std::fs::read_dir(library.join("plugins")).into_iter().flatten();
    let folders = folders.flatten().filter(|entry| entry.path().is_dir());
    let plugins = folders.map(|entry| {
        let id = entry.file_name().to_string_lossy().into_owned();
        Package {
            on: choices.plugins.contains(&id),
            origin: choices.origin_label(true, &id),
            ..Package::read(&entry.path(), id)
        }
    });
    by_name(plugins.collect())
}

/// As skills soltas, inclusive as desligadas.
pub fn own_skills(library: &Path, choices: &Choices) -> Vec<Found> {
    let mut skills = read_skills(&library.join("skills"), SkillSource::User, None);
    for found in &mut skills {
        let folder = found.folder_name();
        found.skill.off = choices.off.contains(&folder);
        found.skill.origin = choices.origin_label(false, &folder);
    }
    skills
}

/// O que vale em uma pasta de trabalho.
struct Contents {
    /// Só as que podem ser usadas: ficam de fora as desligadas, as de plugins desligados
    /// e as de uma pasta que o usuário não liberou.
    skills: Vec<Found>,
    /// Skills soltas desligadas.
    off: Vec<Found>,
    plugins: Vec<Package>,
    /// Skills da pasta, se ela não foi liberada.
    held: Vec<Found>,
    trusted: Option<bool>,
}

fn read_all(library: &Path, work_dir: &Path) -> Contents {
    // Ilegível vale como nada escolhido; quem tenta mudar algo recebe o erro.
    let choices = Choices::read(library).unwrap_or_else(|error| {
        log(format!("{error:#}"));
        Choices::default()
    });
    let here = choices.project(work_dir);
    let plugins = own_plugins(library, &choices);
    let project = if work_dir.as_os_str().is_empty() {
        Vec::new()
    } else {
        let folder = work_dir.join(".claude").join("skills");
        read_skills(&folder, SkillSource::Project, None)
    };
    let (free, held) = if here.trusted == Some(true) {
        (project, Vec::new())
    } else {
        (Vec::new(), project)
    };
    let (off, own): (Vec<_>, Vec<_>) = own_skills(library, &choices)
        .into_iter()
        .partition(|found| found.skill.off);
    let from_plugins = plugins.iter().filter(|plugin| plugin.on);
    // A skill do projeto tem prioridade sobre a da biblioteca com o mesmo nome.
    let skills: BTreeMap<_, _> = from_plugins
        .flat_map(Package::skills)
        .chain(own)
        .chain(free)
        .map(|mut found| {
            let skill = &mut found.skill;
            skill.auto = choices.auto.contains(&skill.name);
            skill.always = here.always.contains(&skill.name);
            (skill.name.to_lowercase(), found)
        })
        .collect();
    Contents {
        skills: skills.into_values().collect(),
        off,
        plugins,
        held,
        trusted: here.trusted,
    }
}

impl Shelf {
    pub fn new(paths: &Paths, work_dir: &Path) -> Self {
        Self {
            library: paths.library.clone(),
            claude: paths.claude.clone(),
            servers: paths.servers.clone(),
            work_dir: work_dir.to_owned(),
        }
    }

    fn read(&self) -> Contents {
        read_all(&self.library, &self.work_dir)
    }
}

/// Os servidores MCP do usuário e, depois, os dos plugins ligados. Cada nome é único.
fn all_servers(shelf: &Shelf, plugins: &[Package]) -> Vec<(Spec, Server)> {
    let own = servers::read(&shelf.servers).unwrap_or_else(|error| {
        log(format!("{error:#}"));
        Vec::new()
    });
    let own = own.into_iter().map(|entry| {
        let spec = Spec {
            name: entry.name,
            config: entry.config,
            root: PathBuf::new(),
        };
        (None, entry.on, spec)
    });
    let on = plugins.iter().filter(|plugin| plugin.on);
    let others = on.flat_map(|plugin| {
        let servers = plugin.servers().into_iter();
        servers.map(|spec| (Some(plugin.name().to_owned()), true, spec))
    });
    let mut servers: Vec<(Spec, Server)> = Vec::new();
    for (plugin, on, mut spec) in own.chain(others) {
        if let Some(plugin) = &plugin
            && servers.iter().any(|(other, _)| other.name == spec.name)
        {
            spec.name = format!("{plugin}-{}", spec.name);
        }
        let server = Server {
            name: spec.name.clone(),
            address: servers::address(&spec.config),
            plugin,
            on,
        };
        servers.push((spec, server));
    }
    servers
}

/// Um servidor pelo nome, mesmo desligado.
pub fn server(shelf: &Shelf, name: &str) -> Option<Spec> {
    let servers = all_servers(shelf, &shelf.read().plugins).into_iter();
    let mut specs = servers.map(|(spec, _)| spec);
    specs.find(|spec| spec.name == name)
}

/// O que a tela mostra, do ponto de vista de uma pasta de trabalho.
pub struct Listing {
    pub skills: Vec<Skill>,
    pub plugins: Vec<Plugin>,
    pub servers: Vec<Server>,
    pub project: ProjectSkills,
}

pub fn list(shelf: &Shelf) -> Listing {
    let contents = shelf.read();
    let skills = contents.skills.into_iter().chain(contents.off);
    let skills: Vec<_> = skills.map(|found| found.skill).collect();
    let held = contents.held.iter().map(|found| &found.skill);
    let free = skills.iter().filter(|skill| skill.source == SkillSource::Project);
    let mut names: Vec<_> = held.chain(free).map(|skill| skill.name.clone()).collect();
    names.sort();
    let project = ProjectSkills {
        names,
        allowed: contents.trusted,
    };
    let servers = all_servers(shelf, &contents.plugins).into_iter();
    Listing {
        skills,
        plugins: contents.plugins.iter().map(Package::describe).collect(),
        servers: servers.map(|(_, server)| server).collect(),
        project,
    }
}

/// Agentes dos plugins ligados e todos os servidores ligados.
pub fn kit(shelf: &Shelf) -> (Vec<Helper>, Vec<Spec>) {
    let plugins = shelf.read().plugins;
    let on = plugins.iter().filter(|plugin| plugin.on);
    let mut helpers: Vec<_> = on.flat_map(Package::helpers).collect();
    helpers.sort_by(|a, b| a.name.cmp(&b.name));
    let servers = all_servers(shelf, &plugins).into_iter();
    let servers = servers.filter(|(_, server)| server.on);
    (helpers, servers.map(|(spec, _)| spec).collect())
}

/// Skills que o agente pode escolher sozinho ou sugerir. As ativadas no projeto já estão
/// nas instruções dele.
pub fn offered(shelf: &Shelf) -> Vec<Skill> {
    let skills = shelf.read().skills.into_iter().map(|found| found.skill);
    skills.filter(|skill| !skill.always).collect()
}

/// Skill escolhida pelo agente, com as instruções prontas para ele.
pub fn load(shelf: &Shelf, name: &str, request: &str) -> Option<(Skill, String)> {
    let name = name.trim().trim_start_matches('@');
    let mut skills = shelf.read().skills.into_iter();
    let found = skills.find(|found| found.skill.name.eq_ignore_ascii_case(name))?;
    let text = format!(
        "Instruções da skill \"{}\" (pasta: {}):\n\n{}",
        found.skill.name,
        found.folder.display(),
        found.instructions(request)
    );
    Some((found.skill, text))
}

/// Instruções das skills ativadas no projeto, para toda conversa dele.
pub fn guide(shelf: &Shelf) -> String {
    let skills = shelf.read().skills.into_iter().filter(|found| found.skill.always);
    let texts = skills.map(|found| {
        format!(
            "O usuário ativou a skill \"{}\" (pasta: {}) para todas as conversas deste projeto. Ela já está carregada; siga estas instruções em todo pedido:\n\n{}",
            found.skill.name,
            found.folder.display(),
            found.instructions("(o pedido do usuário)")
        )
    });
    texts.collect::<Vec<_>>().join("\n\n")
}

/// O que passar ao processo do Claude Code para ele usar só a biblioteca.
pub struct Delivery {
    /// Pastas de plugins.
    pub folders: Vec<PathBuf>,
    /// O mcp.json, se há nele algum servidor ligado.
    pub servers: Option<PathBuf>,
    /// Configurações que valem só naquele processo.
    pub settings: Value,
    /// Skills que ele pode usar sem perguntar, pelo nome que têm nele.
    pub free: Vec<String>,
}

pub fn delivery(shelf: &Shelf) -> Delivery {
    let contents = shelf.read();
    let mut folders = Vec::new();
    let own = contents.skills.iter();
    let own = own.filter(|found| found.skill.source == SkillSource::User);
    let own: Vec<_> = own.map(|found| format!("./{}", found.folder_name())).collect();
    if !own.is_empty() {
        // O manifesto dá o nome e diz quais valem: as desligadas ficam fora da lista.
        let root = shelf.library.join("skills");
        let folder = root.join(".claude-plugin");
        let manifest = json!({ "name": OWN, "skills": own }).to_string();
        let written = std::fs::create_dir_all(&folder)
            .and_then(|()| std::fs::write(folder.join("plugin.json"), manifest));
        match written {
            Ok(()) => folders.push(root),
            Err(error) => log(format!("skills não entregues ao Claude: {error}")),
        }
    }
    let on = contents.plugins.iter().filter(|plugin| plugin.on);
    folders.extend(on.map(|plugin| plugin.folder.clone()));

    let others = claude_plugins(&shelf.claude).into_iter();
    let others: BTreeMap<_, _> = others.map(|plugin| (plugin.id, false)).collect();
    let held = contents.held.iter().flat_map(|found| {
        let folder = found.folder.file_name();
        let folder = folder.map(|name| name.to_string_lossy().into_owned());
        folder.into_iter().chain([found.skill.name.clone()])
    });
    let held: BTreeMap<_, _> = held.map(|name| (name, "off")).collect();
    // Em uma pasta dentro da do usuário, o CLAUDE.md pessoal passaria por ser do projeto.
    let personal = shelf.claude.join("CLAUDE.md").display().to_string();
    let free = contents.skills.iter();
    let free = free.filter(|found| found.skill.auto || found.skill.always);
    let own = servers::read(&shelf.servers).unwrap_or_default();
    let any = own.iter().any(|server| server.on);
    Delivery {
        folders,
        servers: any.then(|| shelf.servers.clone()),
        settings: json!({
            "enabledPlugins": others,
            "skillOverrides": held,
            "claudeMdExcludes": [personal.replace('\\', "/")],
            // Quem decide é o adaptador, que conhece as escolhas do usuário.
            "permissions": { "ask": ["Skill"] },
        }),
        free: free.map(Found::claude_name).collect(),
    }
}

/// Skills chamadas com "@nome", na ordem em que aparecem. O "@" vale no começo de uma
/// palavra e só com um nome conhecido: e-mails e caminhos ficam como estão.
fn mentions(text: &str, skills: &[Found]) -> Vec<(Range<usize>, usize)> {
    let is_word = |c: char| c.is_alphanumeric() || c == '_' || c == '-';
    let ends = |rest: &str| {
        let mut next = rest.chars();
        match next.next() {
            Some(c) if is_word(c) => false,
            Some(':' | '/' | '\\' | '.') => !next.next().is_some_and(is_word),
            _ => true,
        }
    };
    let mention = |at: usize| {
        let before = text[..at].chars().next_back();
        if before.is_some_and(|c| !c.is_whitespace() && c != '(') {
            return None;
        }
        let rest = &text[at + 1..];
        let called = skills.iter().enumerate().filter(|(_, found)| {
            let name = &found.skill.name;
            let start = rest.get(..name.len());
            start.is_some_and(|start| start.eq_ignore_ascii_case(name)) && ends(&rest[name.len()..])
        });
        let (index, found) = called.max_by_key(|(_, found)| found.skill.name.len())?;
        Some((at..at + 1 + found.skill.name.len(), index))
    };
    text.match_indices('@')
        .filter_map(|(at, _)| mention(at))
        .collect()
}

/// As skills chamadas, sem repetição, e o pedido sem os "@". Uma chamada no começo
/// sai do pedido; no meio da frase, o nome fica, para ela continuar fazendo sentido.
fn called(text: &str, shelf: &Shelf) -> (Vec<Found>, String) {
    if !text.contains('@') {
        return (Vec::new(), text.to_owned());
    }
    let skills = shelf.read().skills;
    let (mut order, mut request, mut last) = (Vec::new(), String::new(), 0);
    for (range, index) in mentions(text, &skills) {
        request.push_str(&text[last..range.start]);
        if !request.trim().is_empty() {
            request.push_str(&skills[index].skill.name);
        }
        last = range.end;
        if !order.contains(&index) {
            order.push(index);
        }
    }
    request.push_str(&text[last..]);
    let mut skills: Vec<_> = skills.into_iter().map(Some).collect();
    let found = order.into_iter().filter_map(|index| skills[index].take());
    (found.collect(), request.trim().to_owned())
}

/// Troca as chamadas pelo comando do Claude Code, "/nome pedido". Ele só aceita um por
/// mensagem; as demais skills são pedidas por escrito. Devolve também os nomes delas.
pub fn command(text: &str, shelf: &Shelf) -> (String, Vec<String>) {
    let (skills, request) = called(text, shelf);
    let names: Vec<_> = skills.iter().map(Found::claude_name).collect();
    let Some((first, others)) = names.split_first() else {
        return (text.to_owned(), names);
    };
    let mut command = format!("/{first} {request}").trim_end().to_owned();
    if !others.is_empty() {
        command.push_str(&format!("\n\nUse também estas skills: {}", others.join(", ")));
    }
    (command, names)
}

/// Troca as chamadas pelas instruções das skills; outros textos ficam como estão.
pub fn expand(text: &str, shelf: &Shelf) -> String {
    let (skills, request) = called(text, shelf);
    if skills.is_empty() {
        return text.to_owned();
    }
    let mut parts = Vec::new();
    for found in &skills {
        parts.push(format!(
            "O usuário acionou a skill \"{}\" (pasta: {}). Siga estas instruções:\n\n{}",
            found.skill.name,
            found.folder.display(),
            found.instructions(&request)
        ));
    }
    if skills.iter().any(|found| !found.body.contains("$ARGUMENTS")) {
        let request = if request.is_empty() {
            "(sem argumentos)"
        } else {
            &request
        };
        parts.push(format!("Pedido do usuário: {request}"));
    }
    parts.join("\n\n")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn finds_only_known_skills_at_word_starts() {
        let found = |name: &str| Found {
            skill: Skill {
                name: name.into(),
                ..Skill::default()
            },
            folder: PathBuf::new(),
            body: String::new(),
        };
        let skills = ["revisar", "revisar-tudo", "kit", "kit:medir"].map(found);
        let names = |text: &str| -> Vec<String> {
            let found = mentions(text, &skills);
            found
                .into_iter()
                .map(|(range, _)| text[range].to_owned())
                .collect()
        };
        assert_eq!(
            names("@revisar-tudo, depois (@kit:medir) e @Revisar."),
            ["@revisar-tudo", "@kit:medir", "@Revisar"]
        );
        assert_eq!(names("@kit: meça"), ["@kit"]);
        for text in ["a@kit", "@kit/node", "@kit.com", "@kits", "@nada", "@", "@é"] {
            assert!(names(text).is_empty(), "{text}");
        }
    }
}
