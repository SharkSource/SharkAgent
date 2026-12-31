//! O que as versões 1.x deixaram ao lado do providers.json. Antes de a 2.0 gravar qualquer coisa,
//! `keep` guarda uma cópia. As skills, os plugins e os servidores da biblioteca antiga são copiados
//! para o Claude Code só quando o usuário pede (`bring`). Nada antigo muda nem é apagado.

use super::cli::Cli;
use super::config::{self, Paths, servers_file};
use super::events::uuid;
use super::log::log;
use super::runs::{self, read_json};
use super::servers;
use super::skills::{self, Origin, Origins, SkillFile, check_name};
use super::{disk, incoming, plugins};
use crate::protocol::{OldId, OldItem, OldKind, Scope, SkillSource, SkillUse};
use anyhow::{Context, Result, bail, ensure};
use serde_json::{Value, json};
use std::collections::BTreeMap;
use std::io::ErrorKind;
use std::path::{Path, PathBuf};

const SETTINGS: &str = "settings.json";
/// Os servidores ligados e os desligados, no mcp.json.
const SERVERS: [(&str, bool); 2] = [("mcpServers", true), ("disabledMcpServers", false)];

/// A biblioteca das versões 1.x.
fn library(paths: &Paths) -> PathBuf {
    paths.providers.with_file_name("library")
}

/// Onde fica a cópia do que elas gravaram.
pub fn backup(providers: &Path) -> PathBuf {
    providers.with_file_name("backup-1.x")
}

// A cópia

/// Guarda, uma vez, o que a 2.0 pode regravar: as preferências, as conversas e o providers.json. A
/// biblioteca e o mcp.json ela só lê, e por isso as chaves deste não ganham uma cópia.
pub fn keep(paths: &Paths) {
    let to = backup(&paths.providers);
    if to.exists() || !is_old(paths) {
        return;
    }
    // Uma chave que ainda estava à vista é cifrada antes de ser copiada.
    _ = config::load(&paths.providers);
    // Só ganha o nome quando está inteira; se algo falhar, tenta-se de novo na próxima vez.
    let beside = to.with_file_name(format!(".backup-{}", uuid()));
    let copied = copy_all(paths, &beside).and_then(|()| Ok(std::fs::rename(&beside, &to)?));
    if let Err(error) = copied {
        _ = std::fs::remove_dir_all(&beside);
        log(format!("dados da versão 1.x não copiados: {error:#}"));
    }
}

/// O que só as versões 1.x gravavam.
fn is_old(paths: &Paths) -> bool {
    let has_files = |folder: &Path| std::fs::read_dir(folder).is_ok_and(|mut files| files.next().is_some());
    has_files(&paths.conversations)
        || library(paths).is_dir()
        || servers_file(&paths.providers).is_file()
        || !read_json(&paths.providers.with_file_name(SETTINGS))["provider"].is_null()
}

fn copy_all(paths: &Paths, to: &Path) -> Result<()> {
    std::fs::create_dir_all(to.join("conversations"))?;
    for file in [paths.providers.clone(), paths.providers.with_file_name(SETTINGS)] {
        copy_file(&file, to)?;
    }
    let conversations = match std::fs::read_dir(&paths.conversations) {
        Err(error) if error.kind() == ErrorKind::NotFound => return Ok(()),
        conversations => conversations?,
    };
    for entry in conversations {
        let entry = entry?;
        if entry.file_type()?.is_file() {
            copy_file(&entry.path(), &to.join("conversations"))?;
        }
    }
    Ok(())
}

fn copy_file(file: &Path, folder: &Path) -> Result<()> {
    let to = folder.join(file.file_name().unwrap_or_default());
    match std::fs::copy(file, &to) {
        Err(error) if error.kind() == ErrorKind::NotFound => Ok(()),
        copied => copied
            .map(|_| ())
            .with_context(|| format!("não foi possível copiar {}", file.display())),
    }
}

// O que pode ser levado

/// Tudo o que há, inclusive o que já está no Claude Code.
pub fn list(paths: &Paths) -> Vec<OldItem> {
    let library = library(paths);
    let choices = read_json(&library.join("library.json"));
    let mut items = Vec::new();
    for (kind, name) in [(OldKind::Skill, "skills"), (OldKind::Plugin, "plugins")] {
        let folders = std::fs::read_dir(library.join(name)).into_iter().flatten();
        let folders = folders
            .flatten()
            .filter(|entry| entry.file_type().is_ok_and(|kind| kind.is_dir()));
        let mut found: Vec<_> = folders
            .filter_map(|entry| read(paths, kind, &entry.path(), &choices))
            .collect();
        found.sort_by_key(|item| item.name.to_lowercase());
        items.extend(found);
    }
    items.extend(servers(paths).into_iter().map(|(item, _)| item));
    items
}

fn read(paths: &Paths, kind: OldKind, folder: &Path, choices: &Value) -> Option<OldItem> {
    let id = folder.file_name()?.to_str()?.to_owned();
    let listed = |field: &str| {
        let names = choices[field].as_array().into_iter().flatten();
        names.filter_map(Value::as_str).any(|name| name == id)
    };
    let plugin = kind == OldKind::Plugin;
    let (name, description, on) = if plugin {
        let manifest = manifest(folder);
        let text = |field: &str| manifest[field].as_str().unwrap_or_default().to_owned();
        (text("name"), text("description"), listed("plugins"))
    } else {
        let skill = SkillFile::read(folder)?;
        let name = skill.name.unwrap_or_else(|| id.clone());
        (name, skill.description, !listed("off"))
    };
    let mut files = BTreeMap::new();
    _ = runs::list(folder, "", &mut files);
    let to = skills::folder(paths, &id);
    let problem = match check_name(&id) {
        Err(error) => Some(error.to_string()),
        Ok(()) if plugin && name.is_empty() => Some("falta o plugin.json, que diz o nome dele".to_owned()),
        Ok(()) => None,
    };
    Some(OldItem {
        present: to.exists() || plugin && has_plugin(paths, &name),
        id: OldId { kind, id: id.clone() },
        name: if name.is_empty() { id } else { name },
        description,
        on,
        has_key: false,
        runs: runs::runs(plugin, folder, &files),
        problem,
    })
}

fn manifest(folder: &Path) -> Value {
    read_json(&folder.join(".claude-plugin").join("plugin.json"))
}

/// Um plugin com este nome, de qualquer loja: a biblioteca também guardava cópias dos do Claude Code.
fn has_plugin(paths: &Paths, name: &str) -> bool {
    let installed = read_json(&paths.claude.join("plugins").join("installed_plugins.json"));
    let mut ids = installed["plugins"].as_object().into_iter().flatten();
    ids.any(|(id, _)| id.rsplit_once('@').is_some_and(|(plugin, _)| plugin == name))
}

/// Os servidores do mcp.json, com a configuração, que tem as chaves e não sai do agente.
fn servers(paths: &Paths) -> Vec<(OldItem, Value)> {
    let file = read_servers(paths).unwrap_or_default();
    let taken = read_json(&paths.state)["mcpServers"].take();
    let is_taken = |name: &str| {
        let mut taken = taken.as_object().into_iter().flatten();
        taken.any(|(taken, _)| taken.eq_ignore_ascii_case(name))
    };
    let mut found = Vec::new();
    for (field, on) in SERVERS {
        for (name, config) in file[field].as_object().into_iter().flatten() {
            servers::hide_secrets(config);
            let problem = if !servers::is_name(name) {
                Some("o Claude Code não aceita este nome".to_owned())
            } else if !config["url"].is_string() && !config["command"].is_string() {
                Some("falta o endereço ou o comando".to_owned())
            } else {
                servers::missing(config).map(|name| format!("falta o valor de {name}"))
            };
            let item = OldItem {
                id: OldId {
                    kind: OldKind::Server,
                    id: name.clone(),
                },
                name: name.clone(),
                description: servers::address(config),
                on,
                has_key: servers::strip_secrets(&mut config.clone()),
                runs: Vec::new(),
                present: is_taken(name),
                problem,
            };
            found.push((item, config.clone()));
        }
    }
    found.sort_by_key(|(item, _)| item.name.to_lowercase());
    found
}

fn read_servers(paths: &Paths) -> Result<Value> {
    let text = match std::fs::read_to_string(servers_file(&paths.providers)) {
        Err(error) if error.kind() == ErrorKind::NotFound => return Ok(Value::Null),
        text => text.context("não foi possível ler o mcp.json")?,
    };
    // O motivo exato poderia citar o conteúdo, que tem chaves.
    let file = serde_json::from_str(text.trim_start_matches('\u{FEFF}')).ok();
    file.context("o mcp.json não é um JSON válido")
}

// As chaves

/// De quem são as chaves que só as versões 1.x usavam: outros provedores e servidores.
pub fn keys(paths: &Paths) -> Vec<String> {
    let servers = servers(paths).into_iter().map(|(item, _)| item);
    let servers = servers.filter(|item| item.has_key).map(|item| item.name);
    let mut names = config::other_keys(&paths.providers);
    names.extend(servers);
    names
}

/// Apaga essas chaves, também da cópia. O resto de cada arquivo fica.
pub fn erase_keys(paths: &Paths) -> Result<()> {
    config::erase_other_keys(&paths.providers)?;
    let copy = paths.providers.file_name().unwrap_or_default();
    config::erase_other_keys(&backup(&paths.providers).join(copy))?;
    let mut file = read_servers(paths)?;
    let mut found = false;
    for (field, _) in SERVERS {
        for (_, config) in file
            .get_mut(field)
            .and_then(Value::as_object_mut)
            .into_iter()
            .flatten()
        {
            found |= servers::strip_secrets(config);
        }
    }
    if found {
        disk::replace(&servers_file(&paths.providers), format!("{file:#}\n"))
            .context("não foi possível gravar o mcp.json")?;
    }
    Ok(())
}

// Levar

/// Copia um item para o Claude Code. Uma skill e um plugin chegam desligados, como os que vêm de
/// fora: lá eles valem também no terminal.
pub async fn bring(paths: &Paths, cli: &Cli, wanted: &OldId) -> Result<()> {
    let (listed, id) = (paths.clone(), wanted.clone());
    let find = move || list(&listed).into_iter().find(|item| item.id == id);
    let item = tokio::task::spawn_blocking(find).await?;
    let item = item.context("não está mais nos dados da versão 1.x")?;
    if let Some(problem) = &item.problem {
        bail!(problem.clone());
    }
    ensure!(!item.present, "o Claude Code já tem um com este nome");
    let paths = paths.clone();
    match wanted.kind {
        OldKind::Skill => tokio::task::spawn_blocking(move || bring_skill(&paths, &item.id.id)).await?,
        OldKind::Plugin => {
            let (from, to) = places(&paths, "plugins", &item.id.id);
            tokio::task::spawn_blocking(move || copy_folder(&from, &to)).await??;
            let id = format!("{}{}", item.name, plugins::LOOSE);
            let off = plugins::switch(cli, &id, Scope::User, false).await;
            if off.is_err() {
                // Ligado sem o usuário querer, ele não fica.
                _ = std::fs::remove_dir_all(skills::folder(&paths, &item.id.id));
            }
            off
        }
        OldKind::Server => {
            let mut all = servers(&paths).into_iter();
            let (_, mut config) = all
                .find(|(server, _)| server.id == item.id)
                .context("não está mais no mcp.json")?;
            // As versões 1.x não exigiam o tipo.
            if config["url"].is_string() && config["type"].is_null() {
                config["type"] = json!("http");
            }
            servers::add(cli, &item.name, Scope::User, &config).await
        }
    }
}

fn places(paths: &Paths, kind: &str, id: &str) -> (PathBuf, PathBuf) {
    (library(paths).join(kind).join(id), skills::folder(paths, id))
}

fn bring_skill(paths: &Paths, id: &str) -> Result<()> {
    let (from, to) = places(paths, "skills", id);
    let set = |usage| skills::set_use(paths, Path::new(""), id, SkillSource::User, usage);
    // Desligada antes de existir, como em `incoming::install`.
    set(SkillUse::Off)?;
    copy_folder(&from, &to).inspect_err(|_| _ = set(SkillUse::On))?;
    // Com a origem, "Procurar atualização" continua valendo.
    let choices = read_json(&library(paths).join("library.json"));
    let origin = serde_json::from_value::<Origin>(choices["skill_origins"][id].clone());
    if let Ok(origin) = origin {
        let mut origins = Origins::read(paths)?;
        origins.0.insert(id.to_owned(), origin);
        origins.save(paths)?;
    }
    Ok(())
}

/// Uma cópia pela metade nunca aparece com o nome certo.
fn copy_folder(from: &Path, to: &Path) -> Result<()> {
    ensure!(!to.exists(), "já existe uma pasta com este nome");
    incoming::copy_whole(from, to).context("não foi possível copiar")
}

#[cfg(test)]
mod tests {
    use super::*;

    fn write(file: PathBuf, text: &str) {
        std::fs::create_dir_all(file.parent().unwrap()).unwrap();
        std::fs::write(file, text).unwrap();
    }

    #[test]
    fn the_copy_is_made_once_and_only_of_old_data() {
        let root = std::env::temp_dir().join(format!("sharkagent-{}", uuid()));
        let paths = Paths::new(root.join("providers.json"), root.join("claude"));
        write(root.join(SETTINGS), r#"{"theme":"dark"}"#);
        keep(&paths);
        let copy = backup(&paths.providers);
        assert!(!copy.exists(), "não há nada da versão 1.x");

        write(root.join(SETTINGS), r#"{"theme":"dark","provider":"openai"}"#);
        write(root.join("conversations/a.json"), "conversa");
        write(root.join("mcp.json"), r#"{"mcpServers":{}}"#);
        write(
            root.join("providers.json"),
            r#"{"providers":[{"id":"openai","type":"openai","apiKey":"sk-a-vista-123456"}]}"#,
        );
        keep(&paths);
        let read = |name: &str| std::fs::read_to_string(copy.join(name)).unwrap();
        assert!(read(SETTINGS).contains("openai"));
        assert_eq!(read("conversations/a.json"), "conversa");
        assert!(!read("providers.json").contains("sk-a-vista"), "já cifrada");
        assert!(!copy.join("mcp.json").exists());

        write(root.join("conversations/a.json"), "mudou");
        keep(&paths);
        assert_eq!(
            read("conversations/a.json"),
            "conversa",
            "a primeira é a que vale"
        );
        assert_eq!(std::fs::read_dir(&root).unwrap().count(), 5, "nenhum resto");
        std::fs::remove_dir_all(root).unwrap();
    }
}
