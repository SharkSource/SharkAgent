//! Skills e plugins instalados no Claude Code. As skills do usuário e do projeto valem
//! em todo provedor; as de plugins, só onde o plugin está ligado. O Claude carrega tudo
//! sozinho. Para os demais provedores, "@nome" envia as instruções da skill (`expand`)
//! e os agentes e servidores dos plugins viram ferramentas (`kit`).

use super::config::ProviderConfig;
use super::kit::Helper;
use super::mcp::Spec;
use crate::protocol::{Plugin, Skill, SkillSource};
use serde_json::Value;
use std::collections::{BTreeMap, HashMap};
use std::ops::Range;
use std::path::{Path, PathBuf};

/// De onde vêm as skills de uma conversa.
pub struct Shelf {
    /// Pasta do Claude Code.
    pub claude: PathBuf,
    pub work_dir: PathBuf,
    pub provider: ProviderConfig,
}

struct Found {
    skill: Skill,
    folder: PathBuf,
    body: String,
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

fn unquote(value: &str) -> &str {
    ['"', '\'']
        .iter()
        .find_map(|quote| value.strip_prefix(*quote)?.strip_suffix(*quote))
        .unwrap_or(value)
}

/// `plugin` é o id e o nome do plugin que tem as skills, se for o caso.
fn read_skills(root: &Path, source: SkillSource, plugin: Option<(&str, &str)>) -> Vec<Found> {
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
        };
        Some(Found { skill, folder, body })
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

struct Installed {
    id: String,
    folder: PathBuf,
    version: String,
    manifest: Value,
    /// Ligado no Claude Code.
    enabled: bool,
}

impl Installed {
    fn name(&self) -> &str {
        self.id.split('@').next().unwrap_or(&self.id)
    }

    /// Sem uma escolha do usuário, todo provedor segue o Claude Code.
    fn is_on(&self, provider: &ProviderConfig) -> bool {
        provider.plugins.get(&self.id).copied().unwrap_or(self.enabled)
    }

    /// Skills e comandos, que funcionam do mesmo jeito.
    fn skills(&self) -> Vec<Found> {
        let commands = read_texts(&self.folder, "commands");
        let commands = commands.into_iter().map(|(name, mut fields, body)| Found {
            skill: Skill {
                name: format!("{}:{name}", self.name()),
                description: fields.remove("description").unwrap_or_default(),
                source: SkillSource::Plugin,
                plugin: Some(self.id.clone()),
            },
            folder: self.folder.clone(),
            body,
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

fn installed(claude: &Path) -> Vec<Installed> {
    let installed = read_json(&claude.join("plugins").join("installed_plugins.json"));
    let settings = read_json(&claude.join("settings.json"));
    let plugins = installed["plugins"].as_object().into_iter().flatten();
    let plugins = plugins.filter_map(|(id, installs)| {
        let folder = PathBuf::from(installs[0]["installPath"].as_str()?);
        Some(Installed {
            id: id.clone(),
            version: installs[0]["version"].as_str().unwrap_or_default().to_owned(),
            manifest: read_json(&folder.join(".claude-plugin").join("plugin.json")),
            enabled: settings["enabledPlugins"][id] == true,
            folder,
        })
    });
    let mut plugins: Vec<_> = plugins.collect();
    plugins.sort_by_key(|plugin| plugin.name().to_lowercase());
    plugins
}

fn read_plugins(claude: &Path, providers: &[ProviderConfig]) -> (Vec<Plugin>, Vec<Found>) {
    let mut all = Vec::new();
    let plugins = installed(claude).into_iter().map(|plugin| {
        let skills = plugin.skills();
        let on = providers.iter().filter(|provider| plugin.is_on(provider));
        let description = plugin.manifest["description"].as_str();
        let item = Plugin {
            name: plugin.name().to_owned(),
            description: description.unwrap_or_default().to_owned(),
            version: plugin.version.clone(),
            providers: on.map(|provider| provider.id.clone()).collect(),
            skills: skills.len(),
            agents: plugin.helpers().len(),
            servers: plugin.servers().len(),
            id: plugin.id,
        };
        all.extend(skills);
        item
    });
    (plugins.collect(), all)
}

/// Agentes e servidores dos plugins ligados no provedor da conversa.
pub fn kit(shelf: &Shelf) -> (Vec<Helper>, Vec<Spec>) {
    let (mut helpers, mut servers): (Vec<_>, Vec<Spec>) = (Vec::new(), Vec::new());
    for plugin in installed(&shelf.claude) {
        if !plugin.is_on(&shelf.provider) {
            continue;
        }
        helpers.extend(plugin.helpers());
        for mut spec in plugin.servers() {
            if servers.iter().any(|other| other.name == spec.name) {
                spec.name = format!("{}-{}", plugin.name(), spec.name);
            }
            servers.push(spec);
        }
    }
    helpers.sort_by(|a, b| a.name.cmp(&b.name));
    (helpers, servers)
}

fn read_all(claude: &Path, work_dir: &Path, providers: &[ProviderConfig]) -> (Vec<Found>, Vec<Plugin>) {
    let (plugins, from_plugins) = read_plugins(claude, providers);
    let user = read_skills(&claude.join("skills"), SkillSource::User, None);
    let project = if work_dir.as_os_str().is_empty() {
        Vec::new()
    } else {
        read_skills(
            &work_dir.join(".claude").join("skills"),
            SkillSource::Project,
            None,
        )
    };
    // A skill do projeto tem prioridade sobre a do usuário com o mesmo nome.
    let skills: BTreeMap<_, _> = from_plugins
        .into_iter()
        .chain(user)
        .chain(project)
        .map(|found| ((found.skill.name.to_lowercase(), found.skill.name.clone()), found))
        .collect();
    (skills.into_values().collect(), plugins)
}

/// Tudo o que está instalado; `Plugin::providers` diz onde cada plugin vale.
pub fn list(claude: &Path, work_dir: &Path, providers: &[ProviderConfig]) -> (Vec<Skill>, Vec<Plugin>) {
    let (skills, plugins) = read_all(claude, work_dir, providers);
    (skills.into_iter().map(|found| found.skill).collect(), plugins)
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
    let provider = std::slice::from_ref(&shelf.provider);
    let (mut skills, plugins) = read_all(&shelf.claude, &shelf.work_dir, provider);
    let on = |id: &String| {
        plugins
            .iter()
            .any(|plugin| plugin.id == *id && !plugin.providers.is_empty())
    };
    skills.retain(|found| found.skill.plugin.as_ref().is_none_or(on));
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
/// mensagem; as demais skills são pedidas por escrito.
pub fn command(text: &str, shelf: &Shelf) -> String {
    let (skills, request) = called(text, shelf);
    let Some((first, others)) = skills.split_first() else {
        return text.to_owned();
    };
    let mut command = format!("/{} {request}", first.skill.name).trim_end().to_owned();
    if !others.is_empty() {
        let names: Vec<_> = others.iter().map(|found| found.skill.name.as_str()).collect();
        command.push_str(&format!("\n\nUse também estas skills: {}", names.join(", ")));
    }
    command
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
            found.body.replace("$ARGUMENTS", &request)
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
                description: String::new(),
                source: SkillSource::User,
                plugin: None,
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
