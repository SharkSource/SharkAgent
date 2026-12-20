//! A biblioteca do SharkAgent em disco: a pasta `library`, ao lado do providers.json, com
//! cópias das skills (`skills`) e dos plugins (`plugins`) e, em `library.json`, o que o
//! usuário escolheu para eles. Nada aqui altera o Claude Code, de onde só se copia.

use super::config::Paths;
use super::library::{Found, OWN, claude_plugins, own_plugins, own_skills, read_skills};
use super::paths;
use super::source::Place;
use crate::protocol::{LibraryChange, Plugin, Skill, SkillSource};
use anyhow::{Context, Result, ensure};
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, BTreeSet};
use std::io::ErrorKind;
use std::path::{Path, PathBuf};

/// Para o Claude Code, a pasta das skills soltas é um plugin, e nele estes nomes têm outro
/// sentido: uma skill chamada "hooks" teria as automações carregadas mesmo desligada.
const RESERVED: [&str; 9] = [
    "skills",
    "commands",
    "agents",
    "hooks",
    "bin",
    "monitors",
    "output-styles",
    "workflows",
    "mods",
];

/// Pastas que não fazem parte do que é copiado.
pub const SKIPPED: [&str; 2] = [".git", ".in_use"];

#[derive(Debug, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct Choices {
    /// Plugins ligados, pela pasta.
    pub plugins: BTreeSet<String>,
    /// Skills soltas desligadas, pela pasta.
    pub off: BTreeSet<String>,
    /// Skills que o agente usa sem perguntar.
    pub auto: BTreeSet<String>,
    /// Por pasta de trabalho, na forma de `paths::key`.
    projects: BTreeMap<String, ProjectChoices>,
    /// De onde veio cada item, pela pasta.
    skill_origins: BTreeMap<String, Origin>,
    plugin_origins: BTreeMap<String, Origin>,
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
    /// Nome da skill ou id do plugin no Claude Code.
    Claude(String),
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

impl Origin {
    pub fn place(&self, paths: &Paths, plugin: bool) -> Result<Place> {
        let folder = match self.clone() {
            Self::GitHub {
                owner,
                repo,
                reference,
                path,
            } => {
                return Ok(Place::GitHub {
                    owner,
                    repo,
                    reference,
                    path,
                });
            }
            Self::Folder(folder) => Some(folder),
            Self::Claude(id) if plugin => {
                let mut plugins = claude_plugins(&paths.claude).into_iter();
                plugins.find(|plugin| plugin.id == id).map(|plugin| plugin.folder)
            }
            Self::Claude(name) => {
                let mut skills = claude_skills(paths).into_iter();
                let found = skills.find(|found| found.skill.name == name);
                found.map(|found| found.folder)
            }
        };
        folder.map(Place::Folder).context("não está mais no Claude Code")
    }
}

#[derive(Debug, Default, Clone, Serialize, Deserialize)]
#[serde(default)]
pub struct ProjectChoices {
    /// Se as skills que vêm na pasta podem ser usadas; sem resposta, não podem.
    pub trusted: Option<bool>,
    /// Skills usadas em toda conversa do projeto.
    pub always: BTreeSet<String>,
}

fn file(library: &Path) -> PathBuf {
    library.join("library.json")
}

impl Choices {
    pub fn read(library: &Path) -> Result<Self> {
        match std::fs::read(file(library)) {
            Ok(text) => serde_json::from_slice(&text).context("library.json não é um arquivo válido"),
            Err(error) if error.kind() == ErrorKind::NotFound => Ok(Self::default()),
            Err(error) => Err(error).context("não foi possível ler library.json"),
        }
    }

    pub fn save(&self, library: &Path) -> Result<()> {
        let text = serde_json::to_vec_pretty(self)?;
        // Grava ao lado e renomeia, para uma queda no meio não perder as escolhas.
        let temporary = library.join("library.json.tmp");
        std::fs::create_dir_all(library)
            .and_then(|()| std::fs::write(&temporary, text))
            .and_then(|()| std::fs::rename(&temporary, file(library)))
            .context("não foi possível salvar library.json")
    }

    pub fn project(&self, work_dir: &Path) -> ProjectChoices {
        let choices = self.projects.get(&paths::key(work_dir));
        choices.cloned().unwrap_or_default()
    }

    fn project_mut(&mut self, work_dir: &Path) -> Result<&mut ProjectChoices> {
        ensure!(!work_dir.as_os_str().is_empty(), "escolha antes uma pasta");
        Ok(self.projects.entry(paths::key(work_dir)).or_default())
    }

    fn origins(&self, plugin: bool) -> &BTreeMap<String, Origin> {
        if plugin {
            &self.plugin_origins
        } else {
            &self.skill_origins
        }
    }

    pub fn origin_label(&self, plugin: bool, folder: &str) -> String {
        match self.origins(plugin).get(folder) {
            None => String::new(),
            Some(Origin::Claude(_)) => "Claude Code".to_owned(),
            Some(Origin::Folder(folder)) => folder.display().to_string(),
            Some(Origin::GitHub { owner, repo, .. }) => format!("github.com/{owner}/{repo}"),
        }
    }

    fn set_origin(&mut self, plugin: bool, folder: &str, origin: Origin) {
        let origins = if plugin {
            &mut self.plugin_origins
        } else {
            &mut self.skill_origins
        };
        origins.insert(folder.to_owned(), origin);
    }

    /// Anota o que acabou de entrar. O que é novo chega desligado e sem permissões, mesmo
    /// que já tenha havido outro com o mesmo nome; uma atualização mantém as escolhas.
    pub fn installed(&mut self, plugin: bool, folder: &str, name: &str, origin: Origin, update: bool) {
        self.set_origin(plugin, folder, origin);
        if update {
            return;
        }
        if plugin {
            self.plugins.remove(folder);
            self.forget_plugin(name);
        } else {
            self.off.insert(folder.to_owned());
            self.forget(|other| other == name);
        }
    }

    fn forget_plugin(&mut self, name: &str) {
        let prefix = format!("{name}:");
        self.forget(|other| other.starts_with(&prefix));
    }

    /// Uma skill de mesmo nome que chegar depois não herda as permissões da removida.
    fn forget(&mut self, removed: impl Fn(&str) -> bool) {
        self.auto.retain(|name| !removed(name));
        for project in self.projects.values_mut() {
            project.always.retain(|name| !removed(name));
        }
    }
}

fn set(names: &mut BTreeSet<String>, name: &str, on: bool) {
    if on {
        names.insert(name.to_owned());
    } else {
        names.remove(name);
    }
}

pub fn change(paths: &Paths, work_dir: &Path, change: LibraryChange) -> Result<()> {
    let library = &paths.library;
    // Um arquivo ilegível recusa a mudança, em vez de ser trocado por um vazio.
    let mut choices = Choices::read(library)?;
    let mut problems = Vec::new();
    match change {
        LibraryChange::Plugin { id, on } => set(&mut choices.plugins, &id, on),
        LibraryChange::Skill { skill, on } => {
            let found = own_skill(library, &choices, &skill)?;
            set(&mut choices.off, &found.folder_name(), !on);
        }
        LibraryChange::Auto { skill, on } => set(&mut choices.auto, &skill, on),
        LibraryChange::Always { skill, on } => set(&mut choices.project_mut(work_dir)?.always, &skill, on),
        LibraryChange::Trust(on) => choices.project_mut(work_dir)?.trusted = Some(on),
        LibraryChange::Import { skills, plugins } => {
            for name in skills {
                match import_skill(paths, &choices, &name) {
                    Ok(folder) => {
                        choices.off.remove(&folder);
                        choices.set_origin(false, &folder, Origin::Claude(name));
                    }
                    Err(error) => problems.push(format!("{name}: {error:#}")),
                }
            }
            for id in plugins {
                match import_plugin(paths, &id) {
                    Ok((name, on)) => {
                        set(&mut choices.plugins, &name, on);
                        choices.set_origin(true, &name, Origin::Claude(id));
                    }
                    Err(error) => problems.push(format!("{id}: {error:#}")),
                }
            }
        }
        LibraryChange::RemoveSkill(name) => {
            let found = own_skill(library, &choices, &name)?;
            std::fs::remove_dir_all(&found.folder).context("não foi possível remover a skill")?;
            choices.off.remove(&found.folder_name());
            choices.skill_origins.remove(&found.folder_name());
            choices.forget(|other| other == name);
        }
        LibraryChange::RemovePlugin(id) => {
            let mut plugins = own_plugins(library, &choices).into_iter();
            let found = plugins.find(|plugin| plugin.id == id);
            let found = found.context("este plugin não está mais na biblioteca")?;
            std::fs::remove_dir_all(&found.folder).context("não foi possível remover o plugin")?;
            choices.plugins.remove(&id);
            choices.plugin_origins.remove(&id);
            choices.forget_plugin(found.name());
        }
    }
    choices.save(library)?;
    ensure!(
        problems.is_empty(),
        "nem tudo foi importado: {}",
        problems.join("; ")
    );
    Ok(())
}

/// O que existe no Claude Code e ainda não está na biblioteca.
pub fn importable(paths: &Paths) -> (Vec<Skill>, Vec<Plugin>) {
    let own = own_skills(&paths.library, &Choices::default());
    let has = |name: &str| {
        own.iter()
            .any(|found| found.skill.name.eq_ignore_ascii_case(name))
    };
    let skills = claude_skills(paths).into_iter().map(|found| found.skill);
    let mut skills: Vec<_> = skills.filter(|skill| !has(&skill.name)).collect();
    skills.sort_by_key(|skill| skill.name.to_lowercase());
    let plugins = claude_plugins(&paths.claude).into_iter();
    let plugins = plugins.filter(|plugin| !folder(paths, true, plugin.name()).exists());
    (skills, plugins.map(|plugin| plugin.describe()).collect())
}

fn own_skill(library: &Path, choices: &Choices, name: &str) -> Result<Found> {
    let mut skills = own_skills(library, choices).into_iter();
    let found = skills.find(|found| found.skill.name == name);
    found.context("esta skill não está mais na biblioteca")
}

fn claude_skills(paths: &Paths) -> Vec<Found> {
    read_skills(&paths.claude.join("skills"), SkillSource::User, None)
}

/// Lugar de um item na biblioteca.
pub fn folder(paths: &Paths, plugin: bool, name: &str) -> PathBuf {
    let kind = if plugin { "plugins" } else { "skills" };
    paths.library.join(kind).join(name)
}

/// A pasta e a origem de um item: `id` é o nome da skill ou o id do plugin.
pub fn origin_of(paths: &Paths, choices: &Choices, plugin: bool, id: &str) -> Result<(String, Origin)> {
    let folder = if plugin {
        id.to_owned()
    } else {
        own_skill(&paths.library, choices, id)?.folder_name()
    };
    let origin = choices.origins(plugin).get(&folder).cloned();
    Ok((folder, origin.context("não se sabe de onde este item veio")?))
}

/// O nome vira uma pasta: não pode levar a outro lugar.
pub fn check_name(plugin: bool, name: &str) -> Result<()> {
    let valid = |c: char| c.is_alphanumeric() || "-_.".contains(c) || (c == ' ' && !plugin);
    let edges = [' ', '.'];
    ensure!(
        !name.is_empty() && !name.starts_with(edges) && !name.ends_with(edges) && name.chars().all(valid),
        "\"{name}\" não serve como nome de pasta na biblioteca"
    );
    ensure!(
        plugin || !RESERVED.contains(&name.to_lowercase().as_str()),
        "uma skill não pode ficar em uma pasta chamada \"{name}\""
    );
    // As skills dele teriam os mesmos nomes das soltas, e com eles as permissões delas.
    ensure!(
        !plugin || !name.eq_ignore_ascii_case(OWN),
        "um plugin não pode se chamar \"{name}\""
    );
    Ok(())
}

/// Devolve a pasta da skill na biblioteca.
fn import_skill(paths: &Paths, choices: &Choices, name: &str) -> Result<String> {
    ensure!(
        own_skill(&paths.library, choices, name).is_err(),
        "já existe na biblioteca"
    );
    let mut skills = claude_skills(paths).into_iter();
    let found = skills.find(|found| found.skill.name == name);
    let found = found.context("não está mais no Claude Code")?;
    let target = found.folder_name();
    check_name(false, &target)?;
    copy_new(&found.folder, &folder(paths, false, &target), &paths.library)?;
    Ok(target)
}

/// Devolve o nome do plugin e se ele estava ligado no Claude Code.
fn import_plugin(paths: &Paths, id: &str) -> Result<(String, bool)> {
    let mut plugins = claude_plugins(&paths.claude).into_iter();
    let found = plugins.find(|plugin| plugin.id == id);
    let found = found.context("não está mais no Claude Code")?;
    let name = found.name();
    check_name(true, name)?;
    copy_new(&found.folder, &folder(paths, true, name), &paths.library)?;
    Ok((name.to_owned(), found.on))
}

/// Copia para uma pasta provisória e renomeia, para nunca sobrar meia cópia.
fn copy_new(from: &Path, to: &Path, library: &Path) -> Result<()> {
    ensure!(!to.exists(), "já existe na biblioteca");
    // Fora das pastas lidas: um resto de cópia interrompida não aparece como item.
    let temporary = library.join("incoming");
    let clean = || match std::fs::remove_dir_all(&temporary) {
        Err(error) if error.kind() != ErrorKind::NotFound => Err(error),
        _ => Ok(()),
    };
    let work = || -> std::io::Result<()> {
        clean()?;
        copy(from, &temporary)?;
        std::fs::create_dir_all(to.parent().unwrap_or(library))?;
        std::fs::rename(&temporary, to)
    };
    work()
        .inspect_err(|_| _ = clean())
        .context("não foi possível copiar")
}

/// Atalhos dentro da pasta ficam de fora: poderiam trazer arquivos de qualquer lugar.
fn copy(from: &Path, to: &Path) -> std::io::Result<()> {
    std::fs::create_dir_all(to)?;
    for entry in std::fs::read_dir(from)? {
        let entry = entry?;
        let (kind, name) = (entry.file_type()?, entry.file_name());
        if SKIPPED.iter().any(|skipped| name == *skipped) {
            continue;
        }
        if kind.is_dir() {
            copy(&entry.path(), &to.join(name))?;
        } else if kind.is_file() {
            std::fs::copy(entry.path(), to.join(name))?;
        }
    }
    Ok(())
}
