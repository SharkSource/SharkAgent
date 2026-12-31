//! As skills e os agentes que o Claude Code lê em pastas: os do usuário, os do projeto e os dos
//! plugins. Ligar e desligar é do `settings.json` dele, no campo `skillOverrides`, que não tem um
//! comando: por isso o app grava esse campo, e só ele.

use super::config::Paths;
use super::fields::{Fields, files};
use super::paths::key;
use super::source::Place;
use super::{disk, trust};
use crate::protocol::{AgentFile, Plugin, Scope, Skill, SkillSource, SkillUse};
use anyhow::{Context, Result, bail, ensure};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::collections::{BTreeMap, HashMap};
use std::io::ErrorKind;
use std::path::{Path, PathBuf};

const OVERRIDES: &str = "skillOverrides";

/// O cabeçalho YAML, só o necessário: campos de texto, inclusive em bloco.
pub fn header(text: &str) -> HashMap<String, String> {
    let text = text.trim_start_matches('\u{FEFF}').replace("\r\n", "\n");
    let header = text.strip_prefix("---\n").and_then(|rest| {
        rest.split_once("\n---\n")
            .map(|(header, _)| header)
            .or_else(|| rest.strip_suffix("\n---"))
    });
    let mut fields: HashMap<String, String> = HashMap::new();
    let mut key = String::new();
    let is_name =
        |name: &str| !name.is_empty() && name.chars().all(|c| c.is_alphanumeric() || "_-".contains(c));
    for line in header.unwrap_or_default().lines() {
        if let Some((name, value)) = line.split_once(':').filter(|(name, _)| is_name(name)) {
            let value = value.trim();
            let block = matches!(value, ">" | "|" | ">-" | "|-" | ">+" | "|+");
            key = name.to_owned();
            let value = if block { "" } else { unquote(value) };
            fields.insert(key.clone(), value.to_owned());
        } else if line.starts_with([' ', '\t'])
            && let Some(field) = fields.get_mut(&key)
        {
            *field = format!("{field} {}", line.trim()).trim().to_owned();
        }
    }
    fields
}

fn unquote(value: &str) -> &str {
    ['"', '\'']
        .iter()
        .find_map(|quote| value.strip_prefix(*quote)?.strip_suffix(*quote))
        .unwrap_or(value)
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

fn entries(folder: &Path) -> Vec<PathBuf> {
    let entries = std::fs::read_dir(folder).into_iter().flatten().flatten();
    let mut entries: Vec<_> = entries.map(|entry| entry.path()).collect();
    entries.sort();
    entries
}

fn name_of(path: &Path) -> String {
    let name = path.file_name().unwrap_or_default();
    name.to_string_lossy().into_owned()
}

/// As skills de uma pasta. `plugin` é o nome do plugin que as traz.
fn read_skills(root: &Path, source: SkillSource, plugin: Option<&str>) -> Vec<Skill> {
    let skill = |folder: PathBuf| {
        let file = SkillFile::read(&folder)?;
        let id = name_of(&folder);
        let name = file.name.unwrap_or_else(|| id.clone());
        Some(Skill {
            name: plugin.map_or_else(|| name.clone(), |plugin| format!("{plugin}:{name}")),
            description: file.description,
            source,
            plugin: plugin.map(str::to_owned),
            file: folder.join("SKILL.md").display().to_string(),
            id,
            ..Skill::default()
        })
    };
    entries(root).into_iter().filter_map(skill).collect()
}

/// Os arquivos `.md` de uma pasta, também nas de dentro.
pub fn texts(folder: &Path) -> Vec<PathBuf> {
    let mut found = Vec::new();
    for path in entries(folder) {
        if path.is_dir() {
            found.extend(texts(&path));
        } else if path.extension().is_some_and(|end| end.eq_ignore_ascii_case("md")) {
            found.push(path);
        }
    }
    found
}

fn read_agents(root: &Path, source: SkillSource, plugin: Option<&str>) -> Vec<AgentFile> {
    let agent = |file: PathBuf| {
        let mut fields = header(&std::fs::read_to_string(&file).ok()?);
        // Sem nome, o Claude Code não o carrega; em um plugin, vale o do arquivo.
        let stem = || Some(file.file_stem()?.to_string_lossy().into_owned());
        let name = fields.remove("name").filter(|name| !name.is_empty());
        let name = name.or_else(|| plugin.and_then(|_| stem()))?;
        Some(AgentFile {
            name: plugin.map_or_else(|| name.clone(), |plugin| format!("{plugin}:{name}")),
            description: fields.remove("description").unwrap_or_default(),
            model: fields.remove("model").filter(|model| model != "inherit"),
            source,
            plugin: plugin.map(str::to_owned),
            file: file.display().to_string(),
        })
    };
    texts(root).into_iter().filter_map(agent).collect()
}

/// As pastas de configuração que valem em uma pasta de trabalho: a do usuário e, se ele confia
/// nela, a do projeto.
fn homes(paths: &Paths, work_dir: &Path) -> Vec<(PathBuf, SkillSource)> {
    let mut homes = vec![(paths.claude.clone(), SkillSource::User)];
    let here = work_dir.join(".claude");
    // Na pasta pessoal, as duas são a mesma.
    if key(&here) != key(&paths.claude) && trust::is_trusted(paths, work_dir) {
        homes.push((here, SkillSource::Project));
    }
    homes
}

fn by_name<T>(mut items: Vec<T>, name: impl Fn(&T) -> String) -> Vec<T> {
    items.sort_by_cached_key(|item| name(item).to_lowercase());
    items
}

/// As skills que valem em uma pasta, inclusive as desligadas. As de um plugin desligado ficam de
/// fora, porque ligá-las é ligar o plugin.
pub fn skills(paths: &Paths, work_dir: &Path, plugins: &[Plugin]) -> Vec<Skill> {
    let uses = uses(paths, work_dir);
    let origins = Origins::read(paths).unwrap_or_default();
    let mut all = Vec::new();
    for (home, source) in homes(paths, work_dir) {
        let mut found = read_skills(&home.join("skills"), source, None);
        for skill in &mut found {
            skill.usage = uses.get(&skill.id).copied().unwrap_or_default();
            if source == SkillSource::User {
                skill.origin = origins.label(&skill.id);
            }
        }
        all.extend(by_name(found, |skill| skill.name.clone()));
    }
    for plugin in plugins
        .iter()
        .filter(|plugin| plugin.on && !plugin.folder.is_empty())
    {
        let folder = Path::new(&plugin.folder).join("skills");
        all.extend(read_skills(&folder, SkillSource::Plugin, Some(&plugin.name)));
    }
    all
}

pub fn agents(paths: &Paths, work_dir: &Path, plugins: &[Plugin]) -> Vec<AgentFile> {
    let mut all = Vec::new();
    for (home, source) in homes(paths, work_dir) {
        let found = read_agents(&home.join("agents"), source, None);
        all.extend(by_name(found, |agent| agent.name.clone()));
    }
    for plugin in plugins
        .iter()
        .filter(|plugin| plugin.on && !plugin.folder.is_empty())
    {
        let folder = Path::new(&plugin.folder).join("agents");
        all.extend(read_agents(&folder, SkillSource::Plugin, Some(&plugin.name)));
    }
    all
}

// Ligar e desligar

fn overrides(file: &Path) -> Result<(Fields, BTreeMap<String, Value>)> {
    let fields = Fields::read(file)?;
    let overrides = fields.get(OVERRIDES).unwrap_or_default();
    Ok((fields, overrides))
}

fn save(file: &Path, mut fields: Fields, overrides: &BTreeMap<String, Value>) -> Result<()> {
    let value = serde_json::to_value(overrides)?;
    fields.set(OVERRIDES, (!overrides.is_empty()).then_some(&value), 0)?;
    fields.write(file)
}

fn read_use(value: &Value) -> SkillUse {
    match value.as_str() {
        Some("off") => SkillUse::Off,
        Some("user-invocable-only") => SkillUse::Asked,
        _ => SkillUse::On,
    }
}

/// Como cada skill está, pela pasta dela.
fn uses(paths: &Paths, work_dir: &Path) -> HashMap<String, SkillUse> {
    let mut uses = HashMap::new();
    for (_, file) in files(paths, work_dir) {
        // Um arquivo ilegível também não vale para o Claude Code.
        let found = overrides(&file)
            .map(|(_, found)| found)
            .unwrap_or_default()
            .into_iter();
        uses.extend(found.map(|(id, value)| (id, read_use(&value))));
    }
    uses
}

/// Muda como uma skill é usada. A do usuário muda em todo lugar; a do projeto, só para ele e só ali.
pub fn set_use(paths: &Paths, work_dir: &Path, id: &str, source: SkillSource, usage: SkillUse) -> Result<()> {
    let files = files(paths, work_dir);
    let place = |scope| {
        files
            .iter()
            .find(|(place, _)| *place == scope)
            .map(|(_, file)| file)
    };
    let here = place(Scope::Local);
    // Onde já se escolheu algo só para esta pasta, é o que vale.
    let chosen = here.filter(|file| overrides(file).is_ok_and(|(_, found)| found.contains_key(id)));
    let file = match source {
        SkillSource::Plugin => bail!("esta skill liga e desliga com o plugin dela"),
        SkillSource::User => chosen.unwrap_or(&files[0].1),
        SkillSource::Project => here.context("você ainda não confia nesta pasta")?,
    };
    let (fields, mut found) = overrides(file)?;
    let word = match usage {
        SkillUse::On => "on",
        SkillUse::Asked => "user-invocable-only",
        SkillUse::Off => "off",
    };
    if usage == SkillUse::On {
        found.remove(id);
        save(file, fields, &found)?;
        // Ainda desligada: é outro arquivo que diz isso, e só um "ligada" ganha dele.
        let now = uses(paths, work_dir);
        if now.get(id).is_none_or(|usage| *usage == SkillUse::On) {
            return Ok(());
        }
    }
    let (fields, mut found) = overrides(file)?;
    found.insert(id.to_owned(), word.into());
    save(file, fields, &found)
}

// Apagar e instalar

/// Onde ficam as skills do usuário.
pub fn folder(paths: &Paths, id: &str) -> PathBuf {
    paths.claude.join("skills").join(id)
}

pub fn remove_skill(paths: &Paths, id: &str) -> Result<()> {
    check_name(id)?;
    let folder = folder(paths, id);
    ensure!(folder.join("SKILL.md").is_file(), "esta skill não existe mais");
    remove_folder(&folder).context("não foi possível apagar a skill")?;
    forget(paths, id)
}

/// De um atalho sai só ele: a pasta de verdade é de outro lugar.
pub fn remove_folder(folder: &Path) -> std::io::Result<()> {
    if folder.is_symlink() {
        std::fs::remove_dir(folder)
    } else {
        std::fs::remove_dir_all(folder)
    }
}

/// Outra skill de mesmo nome que chegar depois não herda nada desta.
fn forget(paths: &Paths, id: &str) -> Result<()> {
    let file = paths.claude.join("settings.json");
    let (fields, mut found) = overrides(&file)?;
    if found.remove(id).is_some() {
        save(&file, fields, &found)?;
    }
    let mut origins = Origins::read(paths)?;
    if origins.0.remove(id).is_some() {
        origins.save(paths)?;
    }
    Ok(())
}

/// Só o arquivo de um agente do usuário ou do projeto.
pub fn remove_agent(paths: &Paths, work_dir: &Path, file: &str) -> Result<()> {
    let all = agents(paths, work_dir, &[]);
    ensure!(
        all.iter().any(|agent| agent.file == file),
        "este agente não existe mais"
    );
    std::fs::remove_file(file).context("não foi possível apagar o agente")
}

/// O nome vira uma pasta: não pode levar a outro lugar.
pub fn check_name(name: &str) -> Result<()> {
    let valid = |c: char| c.is_alphanumeric() || "-_. ".contains(c);
    let edges = [' ', '.'];
    ensure!(
        !name.is_empty() && !name.starts_with(edges) && !name.ends_with(edges) && name.chars().all(valid),
        "\"{name}\" não serve como nome de pasta"
    );
    Ok(())
}

/// Onde buscar uma versão nova.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Origin {
    #[serde(rename = "github")]
    GitHub {
        owner: String,
        repo: String,
        reference: String,
        path: String,
    },
    Folder(PathBuf),
}

impl From<Place> for Origin {
    fn from(place: Place) -> Self {
        match place {
            Place::GitHub {
                owner,
                repo,
                reference,
                path,
            } => Self::GitHub {
                owner,
                repo,
                reference,
                path,
            },
            Place::Folder(folder) => Self::Folder(folder),
        }
    }
}

impl From<Origin> for Place {
    fn from(origin: Origin) -> Self {
        match origin {
            Origin::GitHub {
                owner,
                repo,
                reference,
                path,
            } => Self::GitHub {
                owner,
                repo,
                reference,
                path,
            },
            Origin::Folder(folder) => Self::Folder(folder),
        }
    }
}

/// De onde veio cada skill instalada pelo app, pela pasta. Fica no `skills.json`: o Claude Code não
/// guarda isso.
#[derive(Debug, Default, Serialize, Deserialize)]
pub struct Origins(pub BTreeMap<String, Origin>);

impl Origins {
    pub fn read(paths: &Paths) -> Result<Self> {
        match std::fs::read(&paths.skills) {
            Ok(text) => serde_json::from_slice(&text).context("skills.json não é um arquivo válido"),
            Err(error) if error.kind() == ErrorKind::NotFound => Ok(Self::default()),
            Err(error) => Err(error).context("não foi possível ler skills.json"),
        }
    }

    pub fn save(&self, paths: &Paths) -> Result<()> {
        let text = serde_json::to_vec_pretty(self)?;
        disk::replace(&paths.skills, text).context("não foi possível salvar skills.json")
    }

    /// Vazio, se não foi o app que a instalou.
    fn label(&self, id: &str) -> String {
        match self.0.get(id) {
            None => String::new(),
            Some(Origin::Folder(folder)) => folder.display().to_string(),
            Some(Origin::GitHub { owner, repo, .. }) => format!("github.com/{owner}/{repo}"),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::super::events::uuid;
    use super::*;

    fn root() -> (PathBuf, Paths) {
        let root = std::env::temp_dir().join(format!("sharkagent-{}", uuid()));
        let paths = Paths::new(root.join("providers.json"), root.join("claude"));
        std::fs::create_dir_all(&paths.claude).unwrap();
        (root, paths)
    }

    #[test]
    fn only_one_field_of_the_settings_changes() {
        let (root, paths) = root();
        let file = paths.claude.join("settings.json");
        let before =
            "{\n  \"zebra\": {\n    \"b\": 1.0,\n    \"a\": [1,  2]\n  },\n  \"model\": \"opus\"\n}\n";
        std::fs::write(&file, before).unwrap();
        let set = |usage| set_use(&paths, &root, "medir", SkillSource::User, usage).unwrap();
        set(SkillUse::Off);
        let text = std::fs::read_to_string(&file).unwrap();
        let expected = before.replace(
            "\"opus\"\n",
            "\"opus\",\n  \"skillOverrides\": {\n    \"medir\": \"off\"\n  }\n",
        );
        assert_eq!(text, expected);
        assert_eq!(uses(&paths, &root)["medir"], SkillUse::Off);
        set(SkillUse::Asked);
        assert_eq!(uses(&paths, &root)["medir"], SkillUse::Asked);
        set(SkillUse::On);
        assert_eq!(
            std::fs::read_to_string(&file).unwrap(),
            before,
            "volta ao que era"
        );

        std::fs::write(&file, "{ segredo").unwrap();
        let refused = set_use(&paths, &root, "medir", SkillSource::User, SkillUse::Off);
        let refused = refused.unwrap_err().to_string();
        assert!(!refused.contains("segredo"), "{refused}");
        assert_eq!(std::fs::read_to_string(&file).unwrap(), "{ segredo");
        std::fs::remove_dir_all(&root).unwrap();
    }

    #[test]
    fn what_was_chosen_for_a_folder_wins() {
        let (root, paths) = root();
        let work_dir = root.join("projeto");
        let team = work_dir.join(".claude/settings.json");
        std::fs::create_dir_all(team.parent().unwrap()).unwrap();
        std::fs::write(&team, r#"{"skillOverrides":{"medir":"off"}}"#).unwrap();
        let usage = || uses(&paths, &work_dir).get("medir").copied();
        assert_eq!(usage(), Some(SkillUse::Off));
        set_use(&paths, &work_dir, "medir", SkillSource::Project, SkillUse::On).unwrap();
        assert_eq!(usage(), Some(SkillUse::On));
        let shared = std::fs::read_to_string(&team).unwrap();
        assert!(shared.contains("off"), "o arquivo do time não muda");
        set_use(&paths, &work_dir, "medir", SkillSource::User, SkillUse::Asked).unwrap();
        assert_eq!(usage(), Some(SkillUse::Asked));
        std::fs::remove_dir_all(&root).unwrap();
    }

    #[test]
    fn a_name_never_leaves_the_folder() {
        for name in ["../fora", "..", "a/b", "a\\b", "C:x", "", ".oculta", "fim."] {
            assert!(check_name(name).is_err(), "{name}");
        }
        check_name("minha skill-2.0").unwrap();
    }

    #[test]
    fn removing_a_link_keeps_what_it_points_to() {
        let (root, paths) = root();
        let real = root.join("real");
        std::fs::create_dir_all(&real).unwrap();
        std::fs::write(real.join("SKILL.md"), "Faça.").unwrap();
        let link = folder(&paths, "medir");
        std::fs::create_dir_all(link.parent().unwrap()).unwrap();
        let made = std::process::Command::new("cmd")
            .args(["/c", "mklink", "/J"])
            .args([&link, &real])
            .output();
        assert!(made.unwrap().status.success());
        remove_skill(&paths, "medir").unwrap();
        assert!(!link.exists() && real.join("SKILL.md").is_file());
        std::fs::remove_dir_all(&root).unwrap();
    }
}
