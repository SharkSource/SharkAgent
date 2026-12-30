//! Skills, plugins e servidores MCP.

use super::places::folder_key;
use super::{Commands, Page, State, same_folder};
use crate::protocol::{Command, FolderTrust, LibraryChange, Plugin, ServerChange, Skill, SkillSource};

/// O que importar do Claude Code: cada item e se está marcado.
#[derive(Debug, Clone, PartialEq)]
pub struct ImportForm {
    pub skills: Vec<(Skill, bool)>,
    pub plugins: Vec<(Plugin, bool)>,
}

impl ImportForm {
    pub fn is_empty(&self) -> bool {
        self.skills.is_empty() && self.plugins.is_empty()
    }

    pub fn change(&self) -> LibraryChange {
        let skills = self.skills.iter().filter(|(_, chosen)| *chosen);
        let plugins = self.plugins.iter().filter(|(_, chosen)| *chosen);
        LibraryChange::Import {
            skills: skills.map(|(skill, _)| skill.name.clone()).collect(),
            plugins: plugins.map(|(plugin, _)| plugin.id.clone()).collect(),
        }
    }

    pub fn has_choice(&self) -> bool {
        self.skills.iter().any(|(_, chosen)| *chosen) || self.plugins.iter().any(|(_, chosen)| *chosen)
    }
}

/// Teste de um servidor MCP.
#[derive(Debug, Clone, PartialEq)]
pub enum Check {
    Running,
    /// Ligou e tem estas ferramentas.
    Works(usize),
    Failed(String),
}

/// Custo aproximado de manter as instruções na conversa, a quatro bytes por token.
pub fn size_label(bytes: usize) -> String {
    match (bytes / 4 + 500) / 1000 {
        0 => "menos de mil tokens".to_owned(),
        1 => "cerca de mil tokens".to_owned(),
        thousands => format!("cerca de {thousands} mil tokens"),
    }
}

impl State {
    /// As skills, por origem: as do usuário, as do projeto e as de cada
    /// plugin, com o nome dele.
    pub fn skill_groups(&self) -> Vec<(&str, Vec<&Skill>)> {
        let mut groups: Vec<(&str, Vec<&Skill>)> = vec![("Suas", Vec::new()), ("Do projeto", Vec::new())];
        for skill in &self.skills {
            let plugin = skill.plugin.as_ref();
            let plugin = plugin.and_then(|id| self.plugins.iter().find(|plugin| plugin.id == *id));
            let index = match (plugin, skill.source) {
                (Some(plugin), _) => {
                    let found = groups[2..].iter().position(|(name, _)| *name == plugin.name);
                    found.map_or(groups.len(), |index| index + 2)
                }
                (None, SkillSource::Project) => 1,
                (None, _) => 0,
            };
            if index == groups.len() {
                groups.push((plugin.map_or("", |plugin| plugin.name.as_str()), Vec::new()));
            }
            groups[index].1.push(skill);
        }
        groups.retain(|(_, skills)| !skills.is_empty());
        groups
    }

    pub fn change_library(&self, change: LibraryChange) -> Commands {
        vec![Command::ChangeLibrary {
            change,
            work_dir: self.work_dir.clone(),
        }]
    }

    pub fn set_plugin(&mut self, id: String, on: bool) -> Commands {
        let plugin = self.plugins.iter_mut().find(|plugin| plugin.id == id);
        // O botão também avisa quando foi o app que mudou o valor dele.
        let Some(plugin) = plugin.filter(|plugin| plugin.on != on) else {
            return Vec::new();
        };
        plugin.on = on;
        self.change_library(LibraryChange::Plugin { id, on })
    }

    pub fn change_servers(&mut self, change: ServerChange) -> Commands {
        if let ServerChange::Remove(name) = &change {
            self.checks.remove(name);
        }
        vec![Command::ChangeServers {
            change,
            work_dir: self.work_dir.clone(),
        }]
    }

    pub fn set_server(&mut self, name: String, on: bool) -> Commands {
        let server = self.servers.iter_mut().find(|server| server.name == name);
        // Como em `set_plugin`, o botão avisa também das mudanças do app.
        let Some(server) = server.filter(|server| server.on != on) else {
            return Vec::new();
        };
        server.on = on;
        self.change_servers(ServerChange::Switch { name, on })
    }

    pub fn check_server(&mut self, name: String) -> Commands {
        self.checks.insert(name.clone(), Check::Running);
        vec![Command::CheckServer {
            name,
            work_dir: self.work_dir.clone(),
        }]
    }

    /// Depois de gravar um servidor: atualiza a lista e mostra se ele funciona.
    pub fn server_saved(&mut self, old: Option<String>, name: String) -> Commands {
        if let Some(old) = old {
            self.checks.remove(&old);
        }
        let mut commands = self.change_servers(ServerChange::Saved);
        commands.extend(self.check_server(name));
        commands
    }

    /// A pasta da tela atual: a da conversa aberta ou a das próximas.
    pub fn folder(&self) -> Option<&FolderTrust> {
        let folder = match &self.page {
            Page::Conversation(_) => {
                let item = &self.current()?.item;
                (!item.old && !item.outside).then_some(&item.work_dir)?
            }
            Page::New | Page::Skills => &self.work_dir,
            _ => return None,
        };
        self.trusts.get(&folder_key(folder))
    }

    /// A pasta, se o usuário ainda não disse se confia nela.
    pub fn unanswered_folder(&self) -> Option<&FolderTrust> {
        self.folder().filter(|folder| folder.trusted.is_none())
    }

    pub(super) fn set_trust(&mut self, trust: FolderTrust) -> Commands {
        let key = folder_key(&trust.folder);
        let before = self.trusts.insert(key, trust.clone());
        let changed = before.is_some_and(|before| before.trusted != trust.trusted);
        if changed && same_folder(&trust.folder, &self.work_dir) {
            // As skills que vêm nela aparecem ou somem.
            let work_dir = self.work_dir.clone();
            return vec![Command::ListLibrary { work_dir }];
        }
        Vec::new()
    }

    pub fn trust(&mut self, trusted: bool) -> Commands {
        let Some(work_dir) = self.folder().map(|folder| folder.folder.clone()) else {
            return Vec::new();
        };
        vec![Command::TrustFolder { work_dir, trusted }]
    }
}
