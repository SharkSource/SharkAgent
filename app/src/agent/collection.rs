//! A biblioteca do SharkAgent em disco: a pasta `library`, ao lado do providers.json, com
//! cópias das skills (`skills`) e dos plugins (`plugins`) e, em `library.json`, o que o
//! usuário escolheu para eles. Nada aqui altera o Claude Code, de onde só se copia.

use super::config::Paths;
use super::library::{claude_plugins, own_plugins, own_skills, read_skills};
use super::paths;
use crate::protocol::{LibraryChange, Plugin, Skill, SkillSource};
use anyhow::{Context, Result, ensure};
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, BTreeSet};
use std::io::ErrorKind;
use std::path::{Path, PathBuf};

/// Pastas que não fazem parte do que é copiado.
const SKIPPED: [&str; 2] = [".git", ".in_use"];

#[derive(Debug, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct Choices {
    /// Plugins ligados, pela pasta.
    pub plugins: BTreeSet<String>,
    /// Skills que o agente usa sem perguntar.
    pub auto: BTreeSet<String>,
    /// Por pasta de trabalho, na forma de `paths::key`.
    projects: BTreeMap<String, ProjectChoices>,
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

    fn save(&self, library: &Path) -> Result<()> {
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
        LibraryChange::Auto { skill, on } => set(&mut choices.auto, &skill, on),
        LibraryChange::Always { skill, on } => set(&mut choices.project_mut(work_dir)?.always, &skill, on),
        LibraryChange::Trust(on) => choices.project_mut(work_dir)?.trusted = Some(on),
        LibraryChange::Import { skills, plugins } => {
            for name in skills {
                if let Err(error) = import_skill(paths, &name) {
                    problems.push(format!("{name}: {error:#}"));
                }
            }
            for id in plugins {
                match import_plugin(paths, &id) {
                    Ok((name, on)) => set(&mut choices.plugins, &name, on),
                    Err(error) => problems.push(format!("{id}: {error:#}")),
                }
            }
        }
        LibraryChange::RemoveSkill(name) => {
            let mut skills = own_skills(library).into_iter();
            let found = skills.find(|found| found.skill.name == name);
            let found = found.context("esta skill não está mais na biblioteca")?;
            std::fs::remove_dir_all(&found.folder).context("não foi possível remover a skill")?;
            choices.forget(|other| other == name);
        }
        LibraryChange::RemovePlugin(id) => {
            let mut plugins = own_plugins(library, &choices).into_iter();
            let found = plugins.find(|plugin| plugin.id == id);
            let found = found.context("este plugin não está mais na biblioteca")?;
            std::fs::remove_dir_all(&found.folder).context("não foi possível remover o plugin")?;
            choices.plugins.remove(&id);
            let prefix = format!("{}:", found.name());
            choices.forget(|other| other.starts_with(&prefix));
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
    let own = own_skills(&paths.library);
    let has = |name: &str| {
        own.iter()
            .any(|found| found.skill.name.eq_ignore_ascii_case(name))
    };
    let skills = claude_skills(paths).into_iter().map(|found| found.skill);
    let mut skills: Vec<_> = skills.filter(|skill| !has(&skill.name)).collect();
    skills.sort_by_key(|skill| skill.name.to_lowercase());
    let plugins = claude_plugins(&paths.claude).into_iter();
    let plugins = plugins.filter(|plugin| !plugin_folder(paths, plugin.name()).exists());
    (skills, plugins.map(|plugin| plugin.describe()).collect())
}

fn claude_skills(paths: &Paths) -> Vec<super::library::Found> {
    read_skills(&paths.claude.join("skills"), SkillSource::User, None)
}

fn plugin_folder(paths: &Paths, name: &str) -> PathBuf {
    paths.library.join("plugins").join(name)
}

fn import_skill(paths: &Paths, name: &str) -> Result<()> {
    let mut skills = claude_skills(paths).into_iter();
    let found = skills.find(|found| found.skill.name == name);
    let found = found.context("não está mais no Claude Code")?;
    let folder = found.folder.file_name().context("pasta inválida")?;
    copy_new(
        &found.folder,
        &paths.library.join("skills").join(folder),
        &paths.library,
    )
}

/// Devolve o nome do plugin e se ele estava ligado no Claude Code.
fn import_plugin(paths: &Paths, id: &str) -> Result<(String, bool)> {
    let mut plugins = claude_plugins(&paths.claude).into_iter();
    let found = plugins.find(|plugin| plugin.id == id);
    let found = found.context("não está mais no Claude Code")?;
    let name = found.name();
    // Vira nome de pasta: não pode levar a outro lugar.
    let valid = |c: char| c.is_alphanumeric() || "-_.".contains(c);
    ensure!(
        !name.is_empty() && !name.starts_with('.') && name.chars().all(valid),
        "o plugin tem um nome inválido"
    );
    copy_new(&found.folder, &plugin_folder(paths, name), &paths.library)?;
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
