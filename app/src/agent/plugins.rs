//! Os plugins e as lojas do Claude Code, pelos comandos dele. O app não guarda nada: lê a lista que
//! ele dá e, para dizer o que cada um traz, a pasta em que ele o pôs.

use super::cli::Cli;
use super::config::Paths;
use super::runs::{self, read_json};
use super::skills::{SkillFile, remove_folder, texts};
use crate::protocol::{Brought, Plugin, Scope, Store, StoreItem};
use anyhow::{Context, Result, ensure};
use serde_json::Value;
use std::collections::{BTreeMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, PoisonError};

/// Quantos resultados de uma busca vão para a tela.
pub const SHOWN: usize = 60;
/// A loja que já vem com o Claude Code e tem quase tudo: sem uma busca, as outras vêm antes.
const GENERAL: &str = "anthropic-plugin-directory";
/// O fim do id de um plugin que é só uma pasta em `~/.claude/skills`, sem loja.
pub const LOOSE: &str = "@skills-dir";

fn text(value: &Value) -> String {
    value.as_str().unwrap_or_default().to_owned()
}

pub async fn list(cli: &Cli) -> Result<Vec<Plugin>> {
    let answer = cli.ask(&["plugin", "list", "--json"]).await?;
    let found = answer
        .as_array()
        .context("o Claude Code respondeu algo inesperado")?;
    let found = found.clone();
    // Lê as pastas deles.
    let read = move || found.iter().filter_map(read_plugin).collect::<Vec<_>>();
    let mut plugins = tokio::task::spawn_blocking(read).await?;
    plugins.sort_by_cached_key(|plugin| (plugin.builtin, plugin.name.to_lowercase()));
    Ok(plugins)
}

fn read_plugin(found: &Value) -> Option<Plugin> {
    let id = found["id"].as_str()?;
    let (name, store) = id.rsplit_once('@').unwrap_or((id, ""));
    let builtin = store == "builtin";
    // O de uma loja que é uma pasta deste computador é lido direto dela.
    let folder = found["readFromFolder"].as_str().or(found["installPath"].as_str());
    let folder = folder.map(PathBuf::from).unwrap_or_default();
    let manifest = read_json(&folder.join(".claude-plugin").join("plugin.json"));
    let shown = found["displayName"].as_str();
    let mut files = BTreeMap::new();
    if !folder.as_os_str().is_empty() {
        _ = runs::list(&folder, "", &mut files);
    }
    Some(Plugin {
        id: id.to_owned(),
        name: shown.unwrap_or(name).to_owned(),
        description: match found["summary"].as_str() {
            Some(summary) => summary.to_owned(),
            None => text(&manifest["description"]),
        },
        version: text(&found["version"]),
        on: found["enabled"] == true,
        scope: if builtin {
            Scope::User
        } else {
            serde_json::from_value(found["scope"].clone()).unwrap_or(Scope::Other)
        },
        builtin,
        forced: found["noteDetails"]
            .as_array()
            .is_some_and(|notes| notes.iter().any(|note| note["type"] == "ineffective-disable")),
        brings: if folder.as_os_str().is_empty() {
            Vec::new()
        } else {
            brings(&folder, &manifest)
        },
        runs: runs::runs(true, &folder, &files),
        folder: folder.display().to_string(),
    })
}

/// O que o plugin oferece, para mostrar.
fn brings(folder: &Path, manifest: &Value) -> Vec<Brought> {
    let stems = |inner: &str| {
        let files = texts(&folder.join(inner)).into_iter();
        let names = files.filter_map(|file| Some(file.file_stem()?.to_string_lossy().into_owned()));
        names.collect::<Vec<_>>()
    };
    let skills = std::fs::read_dir(folder.join("skills"))
        .into_iter()
        .flatten()
        .flatten();
    let skills = skills.filter_map(|entry| {
        let name = SkillFile::read(&entry.path())?.name;
        Some(name.unwrap_or_else(|| entry.file_name().to_string_lossy().into_owned()))
    });
    let mut skills: Vec<_> = skills.collect();
    skills.sort();
    // O campo do manifesto é o próprio conteúdo ou o caminho de um arquivo com ele.
    let declared = |field: &str, usual: &str| {
        let value = &manifest[field];
        let config = if value.is_object() {
            value.clone()
        } else {
            read_json(&folder.join(value.as_str().unwrap_or(usual)))
        };
        let config = config.get(field).cloned().unwrap_or(config);
        let names = config
            .as_object()
            .into_iter()
            .flatten()
            .map(|(name, _)| name.clone());
        names.collect::<Vec<_>>()
    };
    let all = [
        ("Skills", skills),
        ("Comandos", stems("commands")),
        ("Agentes", stems("agents")),
        ("Hooks", declared("hooks", "hooks/hooks.json")),
        ("Servidores MCP", declared("mcpServers", ".mcp.json")),
        ("Suporte a linguagens", declared("lspServers", ".lsp.json")),
    ];
    let some = all.into_iter().filter(|(_, names)| !names.is_empty());
    some.map(|(kind, names)| Brought {
        kind: kind.to_owned(),
        names,
    })
    .collect()
}

fn scope(scope: Scope) -> Result<&'static str> {
    scope
        .word()
        .context("este plugin é da sua empresa, e só ela pode mudá-lo")
}

pub async fn switch(cli: &Cli, id: &str, at: Scope, on: bool) -> Result<()> {
    let act = if on { "enable" } else { "disable" };
    cli.ask(&["plugin", act, "--json", "-s", scope(at)?, "--", id])
        .await?;
    Ok(())
}

/// Instala para o usuário e desliga em seguida: ele liga depois de ver o que veio.
pub async fn install(cli: &Cli, id: &str) -> Result<()> {
    let args = ["plugin", "install", "--json", "-s", "user", "--", id];
    let answer = cli.ask(&args).await;
    answer.map_err(|error| {
        if error.to_string().contains("--accept-command") {
            error.context("este plugin se instala rodando um comando; instale-o pelo terminal, com /plugin")
        } else {
            error
        }
    })?;
    switch(cli, id, Scope::User, false)
        .await
        .context("o plugin foi instalado e ficou ligado")
}

pub async fn remove(cli: &Cli, id: &str, at: Scope) -> Result<()> {
    let args = ["plugin", "uninstall", "--json", "-s", scope(at)?, "--", id];
    cli.ask(&args).await?;
    Ok(())
}

/// Um sem loja sai com a pasta dele: o Claude Code não o remove.
pub fn remove_loose(paths: &Paths, id: &str) -> Result<()> {
    let folders = std::fs::read_dir(paths.claude.join("skills"));
    let mut folders = folders.into_iter().flatten().flatten().map(|entry| entry.path());
    let folder = folders.find(|folder| {
        let manifest = read_json(&folder.join(".claude-plugin").join("plugin.json"));
        let name = manifest["name"].as_str().unwrap_or_default();
        !name.is_empty() && id.strip_suffix(LOOSE) == Some(name)
    });
    let folder = folder.context("este plugin não está mais no Claude Code")?;
    remove_folder(&folder).context("não foi possível apagar o plugin")
}

/// Devolve a versão nova, se havia uma.
pub async fn update(cli: &Cli, id: &str, at: Scope) -> Result<Option<String>> {
    let store = id.rsplit_once('@').map(|(_, store)| store);
    if let Some(store) = store {
        // Senão, ele compararia com a lista que já tem.
        update_store(cli, store).await?;
    }
    let args = ["plugin", "update", "--json", "-s", scope(at)?, "--", id];
    let answer = cli.ask(&args).await?;
    let (old, new) = (answer["oldVersion"].as_str(), answer["newVersion"].as_str());
    Ok(new.filter(|new| old != Some(new)).map(str::to_owned))
}

pub async fn add_store(cli: &Cli, source: &str) -> Result<()> {
    let source = source.trim();
    ensure!(!source.is_empty(), "falta o endereço da loja");
    cli.ask(&["plugin", "marketplace", "add", "--json", "--", source])
        .await?;
    Ok(())
}

pub async fn update_store(cli: &Cli, name: &str) -> Result<()> {
    cli.run(&["plugin", "marketplace", "update", "--", name], None)
        .await?;
    Ok(())
}

pub async fn remove_store(cli: &Cli, name: &str) -> Result<()> {
    cli.run(&["plugin", "marketplace", "remove", "--", name], None)
        .await?;
    Ok(())
}

/// O que as lojas oferecem. São milhares de plugins: a lista fica aqui, e a tela recebe só o que
/// procura.
#[derive(Default, Clone)]
pub struct Shelves {
    items: Vec<StoreItem>,
    stores: Vec<Store>,
}

/// A última lista; nada, se algo mudou desde então.
#[derive(Clone, Default)]
pub struct Cache(Arc<Mutex<Option<Arc<Shelves>>>>);

impl Cache {
    fn kept(&self) -> Option<Arc<Shelves>> {
        self.0.lock().unwrap_or_else(PoisonError::into_inner).clone()
    }

    pub fn forget(&self) {
        *self.0.lock().unwrap_or_else(PoisonError::into_inner) = None;
    }

    /// Um plugin entrou ou saiu.
    pub fn mark(&self, id: &str, installed: bool) {
        let mut kept = self.0.lock().unwrap_or_else(PoisonError::into_inner);
        if let Some(shelves) = kept.as_mut().map(Arc::make_mut) {
            let mut items = shelves.items.iter_mut();
            if let Some(item) = items.find(|item| item.id == id) {
                item.installed = installed;
            }
        }
    }

    pub async fn read(&self, cli: &Cli) -> Result<Arc<Shelves>> {
        if let Some(kept) = self.kept() {
            return Ok(kept);
        }
        let read = Arc::new(Shelves::read(cli).await?);
        *self.0.lock().unwrap_or_else(PoisonError::into_inner) = Some(Arc::clone(&read));
        Ok(read)
    }
}

impl Shelves {
    async fn read(cli: &Cli) -> Result<Self> {
        let all = cli.ask(&["plugin", "list", "--available", "--json"]).await?;
        let stores = cli.ask(&["plugin", "marketplace", "list", "--json"]).await?;
        // Os instalados saem da outra lista, e vêm sem a descrição.
        let installed = all["installed"].as_array().into_iter().flatten();
        let installed = installed.filter_map(|plugin| {
            let id = plugin["id"].as_str()?;
            let (name, store) = id.rsplit_once('@').filter(|(_, store)| *store != "builtin")?;
            Some(StoreItem {
                id: id.to_owned(),
                name: name.to_owned(),
                store: store.to_owned(),
                installed: true,
                ..StoreItem::default()
            })
        });
        let available = all["available"].as_array().into_iter().flatten();
        let available = available.map(|item| StoreItem {
            id: text(&item["pluginId"]),
            name: text(&item["name"]),
            description: text(&item["description"]),
            store: text(&item["marketplaceName"]),
            installed: false,
        });
        let mut seen = HashSet::new();
        let mut items: Vec<_> = installed
            .chain(available)
            .filter(|item| !item.id.is_empty() && seen.insert(item.id.clone()))
            .collect();
        // O Claude Code já põe os mais usados primeiro.
        items.sort_by_key(|item| (item.store == GENERAL, item.installed));
        let stores = stores.as_array().into_iter().flatten().map(|store| {
            let name = text(&store["name"]);
            let place = ["repo", "url", "path"]
                .iter()
                .find_map(|field| store[*field].as_str());
            Store {
                plugins: items.iter().filter(|item| item.store == name).count(),
                place: place.unwrap_or_default().to_owned(),
                name,
            }
        });
        let stores = stores.collect();
        Ok(Self { items, stores })
    }

    /// Os que combinam com a busca, os de nome mais parecido primeiro, e quantos são ao todo.
    pub fn find(&self, query: &str) -> (Vec<StoreItem>, usize) {
        let words = query.to_lowercase();
        let words: Vec<_> = words.split_whitespace().collect();
        let first = words.first().copied().unwrap_or_default();
        let rank = |item: &StoreItem| {
            let (name, about) = (item.name.to_lowercase(), item.description.to_lowercase());
            let all = words
                .iter()
                .all(|word| name.contains(word) || about.contains(word));
            let place = if name == words.join("-") {
                0
            } else if name.starts_with(first) {
                1
            } else if name.contains(first) {
                2
            } else {
                3
            };
            all.then_some(place)
        };
        let mut found: Vec<_> = self
            .items
            .iter()
            .filter_map(|item| Some((rank(item)?, item)))
            .collect();
        found.sort_by_key(|(rank, _)| *rank);
        let total = found.len();
        let shown = found.into_iter().take(SHOWN).map(|(_, item)| item.clone());
        (shown.collect(), total)
    }

    pub fn stores(&self) -> Vec<Store> {
        self.stores.clone()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_closest_names_come_first() {
        let item = |name: &str, description: &str| StoreItem {
            name: name.into(),
            description: description.into(),
            ..StoreItem::default()
        };
        let shelves = Shelves {
            items: vec![
                item("outro", "Fala com o GitHub"),
                item("meu-github", ""),
                item("github-tools", "Ferramentas"),
                item("github", ""),
                item("nada", ""),
            ],
            stores: Vec::new(),
        };
        let names = |query: &str| {
            let (found, total) = shelves.find(query);
            assert_eq!(found.len(), total);
            found.into_iter().map(|item| item.name).collect::<Vec<_>>()
        };
        assert_eq!(names("GitHub"), ["github", "github-tools", "meu-github", "outro"]);
        assert_eq!(names("github ferramentas"), ["github-tools"]);
        assert_eq!(names(" ").len(), 5, "sem busca, todos");
    }
}
