//! As conversas salvas e os projetos: procurar, organizar e apagar.

use super::{Commands, Dialog, State};
use crate::protocol::{Command, ConversationItem, ItemChange};
use crate::settings::ProjectMark;
use std::collections::HashMap;
use std::path::Path;

/// O que está sendo organizado na lateral.
#[derive(Debug, Clone, PartialEq)]
pub enum Target {
    /// `session_id`
    Conversation(String),
    /// A pasta.
    Project(String),
}

#[derive(Debug, Clone, PartialEq)]
pub enum ProjectChange {
    Pin(bool),
    /// Só no app; a pasta não é renomeada.
    Rename(String),
    /// Vazio tira o projeto da seção em que está.
    Section(String),
    /// Vale também para as conversas dele.
    Archive(bool),
}

/// Para onde dá para mover conversas e projetos. Calculado uma vez por redesenho: cada linha
/// da lateral e da busca tem um menu com isto.
pub struct Places {
    pub projects: Vec<Project>,
    pub sections: Vec<String>,
    /// Os projetos usados há menos tempo: a pasta e o nome a mostrar.
    pub folders: Vec<(String, String)>,
}

/// Projetos oferecidos em um menu.
pub const MAX_FOLDERS: usize = 10;
/// Nome do projeto ou, se houver outro igual, a pasta.
pub fn project_label<'a>(projects: &[Project], project: &'a Project) -> &'a str {
    let same = projects.iter().filter(|other| other.name == project.name);
    if same.count() > 1 {
        &project.work_dir
    } else {
        &project.name
    }
}

#[derive(Debug, PartialEq)]
pub struct Project {
    pub work_dir: String,
    pub name: String,
    /// Sem contar as arquivadas.
    pub conversations: usize,
    pub section: String,
    pub pinned: bool,
    /// Foi arquivado e, desde então, nenhuma conversa dele voltou.
    pub archived: bool,
}

/// O caminho com o meio omitido quando passa de `max` letras: o disco e as últimas pastas.
pub fn short_path(path: &str, max: usize) -> String {
    let parts: Vec<&str> = path.split('\\').collect();
    if path.chars().count() <= max || parts.len() < 3 {
        return path.to_owned();
    }
    let mut end = parts[parts.len() - 1].to_owned();
    for part in parts[1..parts.len() - 1].iter().rev() {
        let longer = format!("{part}\\{end}");
        if parts[0].chars().count() + longer.chars().count() + 3 > max {
            break;
        }
        end = longer;
    }
    format!("{}\\…\\{end}", parts[0])
}

/// Nome curto de uma pasta; a raiz de um disco fica como está.
pub fn folder_name(path: &str) -> String {
    let trimmed = path.trim().trim_end_matches(['\\', '/']);
    Path::new(trimmed).file_name().map_or_else(
        || path.trim().to_owned(),
        |name| name.to_string_lossy().into_owned(),
    )
}

/// No Windows, `C:\Proj` e `c:\proj\` são a mesma pasta.
pub fn same_folder(a: &str, b: &str) -> bool {
    folder_key(a) == folder_key(b)
}

pub(super) fn folder_key(path: &str) -> String {
    let path = path.trim().replace('/', "\\");
    path.trim_end_matches('\\').to_lowercase()
}

impl State {
    fn mark(&self, folder: &str) -> Option<&ProjectMark> {
        self.marks.iter().find(|mark| same_folder(&mark.folder, folder))
    }

    /// O nome que o usuário deu ao projeto ou, sem um, o da pasta.
    pub fn project_name(&self, folder: &str) -> String {
        let name = self.mark(folder).map(|mark| mark.name.clone());
        name.filter(|name| !name.is_empty())
            .unwrap_or_else(|| folder_name(folder))
    }

    /// A cópia separada de um projeto, se a pasta for uma. Devolve o projeto.
    pub(super) fn copy_at(&self, folder: &str) -> Option<&str> {
        let open = self.open.values().map(|conversation| &conversation.item);
        let mut copies = open.chain(&self.list).filter(|item| !item.copy_of.is_empty());
        let item = copies.find(|item| same_folder(&item.work_dir, folder))?;
        Some(&item.copy_of)
    }

    /// O nome da pasta para um lugar só; nas listas, com `ConversationItem::project`.
    pub fn folder_label(&self, folder: &str) -> String {
        match self.copy_at(folder) {
            Some(project) => format!("{}, cópia separada", self.project_name(project)),
            None => self.project_name(folder),
        }
    }

    /// Marca ou desmarca que a próxima conversa trabalhe em uma cópia separada.
    pub fn set_apart(&mut self, apart: bool) {
        self.apart = apart;
    }

    /// Pastas com conversas, da usada mais recentemente para a mais antiga. A pasta atual
    /// e as que o usuário organizou entram mesmo sem conversas.
    pub fn projects(&self) -> Vec<Project> {
        let mut projects = self.all_projects();
        projects.retain(|project| !project.archived);
        projects
    }

    /// Como `projects`, com os arquivados no fim.
    pub fn all_projects(&self) -> Vec<Project> {
        let mut projects: Vec<Project> = Vec::new();
        // Posição de cada pasta em `projects`.
        let mut known: HashMap<String, usize> = HashMap::new();
        let mut find = |projects: &mut Vec<Project>, folder: &str| {
            *known.entry(folder_key(folder)).or_insert_with(|| {
                projects.push(self.describe(folder));
                projects.len() - 1
            })
        };
        // O que um programa fez não é um projeto do usuário, e há conversas sem pasta.
        let own = self.list.iter();
        let own = own.filter(|item| !item.automatic && !item.work_dir.is_empty());
        for item in own {
            let at = find(&mut projects, item.project());
            projects[at].conversations += usize::from(!item.archived);
        }
        for mark in &self.marks {
            if mark.pinned || !mark.section.is_empty() {
                find(&mut projects, &mark.folder);
            }
        }
        if !self.work_dir.trim().is_empty() {
            let count = projects.len();
            if find(&mut projects, &self.work_dir) == count {
                projects.rotate_right(1);
            }
        }
        for project in &mut projects {
            project.archived &= project.conversations == 0;
        }
        projects.sort_by_key(|project| project.archived);
        projects
    }

    fn describe(&self, folder: &str) -> Project {
        let mark = self.mark(folder).cloned().unwrap_or_default();
        Project {
            work_dir: folder.to_owned(),
            name: self.project_name(folder),
            conversations: 0,
            section: mark.section,
            pinned: mark.pinned,
            archived: mark.archived,
        }
    }

    /// Conversas cujo título ou pasta contém o texto procurado. As arquivadas vêm depois das
    /// outras e, por último, as feitas por programas.
    pub fn search(&self) -> impl Iterator<Item = &ConversationItem> {
        let query = self.query.trim().to_lowercase();
        let found = self.list.iter().filter(|item| {
            format!("{}\n{}", item.title, item.work_dir)
                .to_lowercase()
                .contains(&query)
        });
        let (automatic, own): (Vec<_>, Vec<_>) = found.partition(|item| item.automatic);
        let (archived, active): (Vec<_>, Vec<_>) = own.into_iter().partition(|item| item.archived);
        active.into_iter().chain(archived).chain(automatic)
    }

    pub fn places(&self) -> Places {
        let projects = self.projects();
        // Um a mais: a pasta em que o item já está não é oferecida.
        let folders = projects.iter().take(MAX_FOLDERS + 1).map(|project| {
            let label = project_label(&projects, project).to_owned();
            (project.work_dir.clone(), label)
        });
        Places {
            folders: folders.collect(),
            sections: self.sections(&projects),
            projects,
        }
    }

    /// Seções criadas pelo usuário, em ordem alfabética. Uma seção existe enquanto tem
    /// conversas ou projetos.
    fn sections(&self, projects: &[Project]) -> Vec<String> {
        let active = self.list.iter().filter(|item| !item.archived);
        let projects = projects.iter().map(|project| project.section.clone());
        let names = active.map(|item| item.section.clone()).chain(projects);
        let mut names: Vec<_> = names.filter(|name| !name.is_empty()).collect();
        names.sort_by_key(|name| name.to_lowercase());
        names.dedup();
        names
    }

    pub fn title(&self, session_id: &str) -> &str {
        self.find(session_id).map_or("Conversa", |item| &item.title)
    }

    /// Troca a pasta da próxima conversa; as skills do projeto dependem dela.
    pub fn set_folder(&mut self, work_dir: String) -> Commands {
        self.work_dir.clone_from(&work_dir);
        self.apart = false;
        self.error = None;
        let check = Command::CheckFolder {
            work_dir: work_dir.clone(),
        };
        vec![Command::ListLibrary { work_dir }, check]
    }

    pub(super) fn find(&self, session_id: &str) -> Option<&ConversationItem> {
        let open = self.open.get(session_id).map(|conversation| &conversation.item);
        open.or_else(|| self.list.iter().find(|item| item.session_id == session_id))
    }

    /// Muda a conversa na tela já, sem esperar a lista voltar do agente.
    fn change_item(&mut self, session_id: &str, change: impl Fn(&mut ConversationItem)) {
        if let Some(conversation) = self.open.get_mut(session_id) {
            change(&mut conversation.item);
        }
        if let Some(item) = self.list.iter_mut().find(|item| item.session_id == session_id) {
            change(item);
        }
    }

    pub fn change(&mut self, session_id: String, change: ItemChange) -> Commands {
        // A pasta pode ser recusada; a tela só muda quando a lista voltar do agente.
        if !matches!(change, ItemChange::Move(_)) {
            self.change_item(&session_id, |item| change.apply(item));
        }
        let mut commands = match change {
            ItemChange::Archive(true) => self.drop_conversation(&session_id),
            _ => Vec::new(),
        };
        commands.push(Command::ChangeConversation { session_id, change });
        commands
    }

    /// Conversas da pasta, com as arquivadas.
    fn inside(&self, folder: &str) -> Vec<ConversationItem> {
        let items = self.list.iter();
        let items = items.filter(|item| !item.automatic && same_folder(item.project(), folder));
        items.cloned().collect()
    }

    pub fn change_project(&mut self, folder: String, change: ProjectChange) -> Commands {
        let at = self
            .marks
            .iter()
            .position(|mark| same_folder(&mark.folder, &folder));
        let at = at.unwrap_or_else(|| {
            self.marks.push(ProjectMark {
                folder: folder.clone(),
                ..ProjectMark::default()
            });
            self.marks.len() - 1
        });
        let mark = &mut self.marks[at];
        match change {
            ProjectChange::Pin(on) => mark.pinned = on,
            ProjectChange::Rename(name) => mark.name = name,
            ProjectChange::Section(name) => mark.section = name,
            ProjectChange::Archive(on) => {
                mark.archived = on;
                let mut commands = Vec::new();
                for item in self.inside(&folder) {
                    if item.archived != on {
                        commands.extend(self.change(item.session_id, ItemChange::Archive(on)));
                    }
                }
                if on {
                    commands.extend(self.leave(&folder));
                }
                return commands;
            }
        }
        Vec::new()
    }

    /// Apaga as conversas do projeto; os arquivos da pasta ficam como estão.
    pub fn delete_project(&mut self, folder: &str) -> Commands {
        let mut commands = Vec::new();
        for item in self.inside(folder) {
            commands.extend(self.delete(item.session_id));
        }
        self.list
            .retain(|item| item.automatic || !same_folder(item.project(), folder));
        self.marks.retain(|mark| !same_folder(&mark.folder, folder));
        commands.extend(self.leave(folder));
        commands
    }

    /// Se a próxima conversa começaria na pasta, passa para a de outro projeto.
    fn leave(&mut self, folder: &str) -> Commands {
        let mut others = self.projects().into_iter();
        let other = others.find(|project| !same_folder(&project.work_dir, folder));
        match other {
            Some(other) if same_folder(&self.work_dir, folder) => self.set_folder(other.work_dir),
            _ => Vec::new(),
        }
    }

    pub fn ask_rename(&mut self, target: Target) {
        let title = match &target {
            Target::Conversation(id) => self.find(id).map(|item| item.title.clone()),
            Target::Project(folder) => Some(self.project_name(folder)),
        };
        self.dialog = title.map(|title| Dialog::Rename { target, title });
    }

    pub fn ask_delete_project(&mut self, folder: String) {
        self.dialog = Some(Dialog::DeleteProject {
            name: self.project_name(&folder),
            conversations: self.inside(&folder).len(),
            folder,
        });
    }

    pub fn ask_delete(&mut self, session_id: String) {
        let item = self.find(&session_id);
        let item = item.map(|item| (item.title.clone(), !item.copy_of.is_empty()));
        self.dialog = item.map(|(title, copy)| Dialog::Delete {
            session_id,
            title,
            copy,
        });
    }

    /// Com o nome digitado em um diálogo; vazio, não muda nada.
    pub fn rename(&mut self, target: Target, name: &str) -> Commands {
        let name = name.trim().to_owned();
        match target {
            _ if name.is_empty() => Vec::new(),
            Target::Conversation(id) => self.change(id, ItemChange::Rename(name)),
            Target::Project(folder) => self.change_project(folder, ProjectChange::Rename(name)),
        }
    }

    pub fn add_section(&mut self, target: Target, name: &str) -> Commands {
        let name = name.trim().to_owned();
        match target {
            _ if name.is_empty() => Vec::new(),
            Target::Conversation(id) => self.change(id, ItemChange::Section(name)),
            Target::Project(folder) => self.change_project(folder, ProjectChange::Section(name)),
        }
    }

    /// Um nome de arquivo para a conversa, só com o que o Windows aceita.
    pub fn export_name(&self, session_id: &str) -> String {
        let name = self.title(session_id).chars();
        let name = name.map(|c| {
            if c.is_control() || r#"<>:"/\|?*"#.contains(c) {
                ' '
            } else {
                c
            }
        });
        let name: String = name.collect();
        let name = name.split_whitespace().collect::<Vec<_>>().join(" ");
        format!("{}.md", name.trim_end_matches(['.', ' ']))
    }

    pub fn delete(&mut self, session_id: String) -> Commands {
        let mut commands = self.drop_conversation(&session_id);
        self.open.remove(&session_id);
        commands.push(Command::DeleteConversation { session_id });
        commands
    }
}
