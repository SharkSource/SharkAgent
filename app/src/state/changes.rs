//! O que mudou nos arquivos, por esta conversa ou na pasta toda, e o que ocupa a memória do modelo.

use super::back::relative;
use super::conversation::{Conversation, Entry, Step};
use super::places::folder_key;
use super::{Commands, Dialog, Draft, Link, State, same_folder};
use crate::action::{Action, Stage};
use crate::protocol::{Command, FileChange, edits_files};
use crate::viewer::Shown;
use std::rc::Rc;

/// Um arquivo que o Claude mudou nesta conversa.
#[derive(Debug, Clone, PartialEq)]
pub struct Changed {
    /// O caminho completo.
    pub file: String,
    /// Dentro da pasta, com "/".
    pub path: String,
    pub is_new: bool,
    pub added: usize,
    pub removed: usize,
    /// As edições, na ordem.
    pub actions: Vec<Rc<Action>>,
}

/// As alterações da pasta, segundo o git; nada, enquanto ele não responde.
#[derive(Debug, Clone, PartialEq)]
pub struct FolderChanges {
    pub(super) folder: String,
    pub files: Option<Result<Vec<FileChange>, String>>,
}

impl Step {
    /// Uma alteração feita, e não desfeita.
    fn is_change(&self) -> bool {
        edits_files(&self.name) && self.stage == Stage::Done && !self.output.is_empty()
    }

    /// O arquivo não existia antes dela.
    pub(super) fn is_new_file(&self) -> bool {
        self.output.starts_with("File created successfully")
    }
}

impl Entry {
    /// As ações que ela tem, também as de um subagente.
    pub(super) fn steps(&self) -> Box<dyn Iterator<Item = &Step> + '_> {
        match self {
            Self::Tool(step) => Box::new(std::iter::once(step)),
            Self::Helper(helper) => Box::new(helper.inside.iter()),
            _ => Box::new(std::iter::empty()),
        }
    }
}

impl Conversation {
    /// Refaz a lista do que mudou. A tela é redesenhada a cada tecla; isto, só quando algo muda.
    pub(super) fn count_changes(&mut self) {
        let mut files: Vec<Changed> = Vec::new();
        let steps = self.entries.iter().flat_map(Entry::steps);
        for step in steps.filter(|step| step.is_change()) {
            let Some(file) = &step.action.file else { continue };
            let known = files.iter().position(|other| same_folder(&other.file, file));
            let at = known.unwrap_or_else(|| {
                files.push(Changed {
                    file: file.clone(),
                    path: relative(file, &self.item.work_dir),
                    is_new: step.is_new_file(),
                    added: 0,
                    removed: 0,
                    actions: Vec::new(),
                });
                files.len() - 1
            });
            let changed = &mut files[at];
            changed.added += step.action.added();
            changed.removed += step.action.removed();
            changed.actions.push(Rc::clone(&step.action));
        }
        files.sort_by(|a, b| a.path.cmp(&b.path));
        self.changes = files;
    }
}

impl State {
    /// O git serve para a pasta da tela: ela está em um repositório e o usuário confia nela.
    pub fn has_git(&self) -> bool {
        let folder = self.trusts.get(&folder_key(self.folder_here()));
        folder.is_some_and(|folder| folder.git && folder.trusted == Some(true))
    }

    /// Mostra a aba das alterações.
    pub fn view_changes(&mut self) -> Commands {
        if self.current().is_none() {
            self.whole_folder = true;
        }
        self.show_in_viewer(Shown::Changes);
        self.ask_changes()
    }

    /// Só o que esta conversa mudou, ou tudo o que mudou na pasta.
    pub fn choose_changes(&mut self, whole_folder: bool) -> Commands {
        self.whole_folder = whole_folder;
        self.ask_changes()
    }

    /// Pergunta o que falta para a aba, se ela estiver à vista.
    pub fn ask_changes(&mut self) -> Commands {
        let seen = self.viewer().is_some_and(|viewer| viewer.shown == Shown::Changes);
        if !seen {
            return Vec::new();
        }
        if !self.whole_folder {
            // Nas conversas relidas, o que um subagente fez só é lido a pedido.
            let entries = self.current().into_iter().flat_map(|current| &current.entries);
            let unread = entries.filter_map(|entry| match entry {
                Entry::Helper(helper) if helper.is_unread() => Some(helper.step.id.clone()),
                _ => None,
            });
            let unread: Vec<_> = unread.collect();
            return unread.iter().flat_map(|call| self.open_helper(call)).collect();
        }
        if !self.has_git() {
            return Vec::new();
        }
        let work_dir = self.folder_here().to_owned();
        let known = self.folder_changes.as_ref();
        if !known.is_some_and(|known| same_folder(&known.folder, &work_dir)) {
            self.folder_changes = Some(FolderChanges {
                folder: work_dir.clone(),
                files: None,
            });
        }
        vec![Command::ListChanges { work_dir }]
    }

    pub(super) fn set_folder_changes(&mut self, work_dir: &str, files: Result<Vec<FileChange>, String>) {
        if let Some(changes) = &mut self.folder_changes
            && same_folder(&changes.folder, work_dir)
        {
            changes.files = Some(files);
        }
    }

    /// As da pasta da tela.
    pub fn folder_changes(&self) -> Option<&Result<Vec<FileChange>, String>> {
        let changes = self.folder_changes.as_ref()?;
        same_folder(&changes.folder, self.folder_here())
            .then_some(changes.files.as_ref())
            .flatten()
    }

    /// Abre ou fecha as linhas de um arquivo.
    pub fn unfold(&mut self, path: String) {
        if !self.unfolded.remove(&path) {
            self.unfolded.insert(path);
        }
    }

    /// Pergunta o que ocupa o contexto da conversa na tela.
    pub(super) fn check_context(&self) -> Commands {
        let current = self.current().filter(|current| {
            let begun = current
                .entries
                .iter()
                .any(|entry| matches!(entry, Entry::User { .. }));
            current.can_write() && begun
        });
        let check = current.map(|current| Command::CheckContext {
            session_id: current.item.session_id.clone(),
        });
        check.into_iter().collect()
    }

    /// O `/context`: o mesmo painel dos limites, em uma janela.
    pub(super) fn show_context(&mut self) -> Commands {
        self.dialog = Some(Dialog::Context);
        self.view_limits()
    }

    pub fn compact(&mut self) -> Commands {
        if self.link != Link::Ready {
            return Vec::new();
        }
        let Some(current) = self.current_mut().filter(|current| current.can_write()) else {
            return Vec::new();
        };
        current.context = None;
        vec![current.say(Draft {
            text: "/compact".to_owned(),
            files: Vec::new(),
        })]
    }

    /// O usuário pediu uma cópia separada, e dá para fazê-la.
    pub fn starts_apart(&self) -> bool {
        self.apart && self.can_start_apart()
    }

    /// Uma cópia de uma cópia só confundiria.
    pub fn can_start_apart(&self) -> bool {
        self.current().is_none() && self.has_git() && self.copy_at(&self.work_dir).is_none()
    }
}
