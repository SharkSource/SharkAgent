//! "Voltar até aqui": o que muda ao voltar para antes de uma mensagem, e a volta.

use super::conversation::{Conversation, Entry};
use super::{Commands, Dialog, File, Page, State};
use crate::agent::paths::is_remote;
use crate::content;
use crate::protocol::{BackFiles, Command, edits_files};
use std::path::Path;

/// Quanto da mensagem cabe no título da janela.
const EXCERPT: usize = 60;

/// A janela em que o usuário escolhe o que volta. Nada vem escolhido.
#[derive(Debug, Clone, PartialEq)]
pub struct Back {
    session_id: String,
    /// O UUID da mensagem.
    id: String,
    /// O começo dela.
    pub said: String,
    /// O que mudaria nos arquivos, ou por que não dá; nada, enquanto não se sabe.
    pub files: Option<Result<BackFiles, String>>,
    /// Os arquivos que o Claude criou depois dela: voltar os apaga.
    created: Vec<String>,
    work_dir: String,
    /// Quantas mensagens saem da conversa.
    pub leaving: usize,
    pub choice: Option<Part>,
    /// Os arquivos mudaram enquanto a janela estava aberta.
    pub changed: bool,
}

/// O que volta.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Part {
    Both,
    Files,
    Talk,
}

impl Back {
    /// Cada escolha, o que ela faz e se dá para fazê-la agora.
    pub fn rows(&self) -> [(Part, &'static str, String, bool); 3] {
        let messages = match self.leaving {
            1 => "1 mensagem sai".to_owned(),
            count => format!("{count} mensagens saem"),
        };
        let (files, can) = match &self.files {
            None => ("Vendo o que muda nos arquivos".to_owned(), false),
            Some(Err(reason)) => (capitalized(reason), false),
            Some(Ok(files)) => match files.files.len() {
                0 => ("Nenhum arquivo mudou desde então".to_owned(), false),
                count => {
                    let name = if count == 1 {
                        "arquivo muda"
                    } else {
                        "arquivos mudam"
                    };
                    let (added, removed) = (files.added, files.removed);
                    (format!("{count} {name} (+{added} \u{2212}{removed})"), true)
                }
            },
        };
        let both = if can {
            format!("{files}, e {messages}")
        } else {
            files.clone()
        };
        [
            (Part::Both, "Arquivos e conversa", both, can),
            (Part::Files, "Só os arquivos", files, can),
            (Part::Talk, "Só a conversa", messages, true),
        ]
    }

    /// Os arquivos que mudam, com o caminho dentro da pasta, e se cada um será apagado.
    pub fn names(&self) -> Vec<(String, bool)> {
        let files = self.files.iter().flatten().flat_map(|files| &files.files);
        let names = files.map(|file| {
            let created = self.created.iter().any(|other| same(other, file));
            (relative(file, &self.work_dir), created)
        });
        names.collect()
    }

    /// Quantos arquivos ficam como estão, por falta de cópia.
    pub fn left(&self) -> usize {
        self.files.iter().flatten().map(|files| files.left).sum()
    }

    pub fn can_go(&self) -> bool {
        self.rows()
            .iter()
            .any(|(part, .., can)| *can && self.choice == Some(*part))
    }

    /// O pedido ao agente, com o que esta janela mostrou.
    pub fn go(self) -> Commands {
        let files = self.files.and_then(Result::ok);
        let go = Command::GoBack {
            session_id: self.session_id,
            id: self.id,
            files: files.filter(|_| self.choice != Some(Part::Talk)),
            talk: self.choice != Some(Part::Files),
        };
        vec![go]
    }
}

fn capitalized(text: &str) -> String {
    let mut chars = text.chars();
    let first = chars.next().map(|first| first.to_uppercase().to_string());
    first.unwrap_or_default() + chars.as_str()
}

fn same(a: &str, b: &str) -> bool {
    a.replace('\\', "/").eq_ignore_ascii_case(&b.replace('\\', "/"))
}

/// O caminho dentro da pasta, com "/"; por inteiro, se o arquivo estiver fora dela.
pub(super) fn relative(file: &str, work_dir: &str) -> String {
    let (file, folder) = (file.replace('\\', "/"), work_dir.replace('\\', "/"));
    let folder = format!("{}/", folder.trim_end_matches('/'));
    match file.get(..folder.len()) {
        Some(start) if start.eq_ignore_ascii_case(&folder) => file[folder.len()..].to_owned(),
        _ => file,
    }
}

/// O começo do texto, em uma linha.
fn excerpt(text: &str) -> String {
    let text = text.split_whitespace().collect::<Vec<_>>().join(" ");
    if text.chars().count() <= EXCERPT {
        return text;
    }
    let start: String = text.chars().take(EXCERPT).collect();
    format!("{}…", start.trim_end())
}

impl Conversation {
    fn message_at(&self, id: &str) -> Option<usize> {
        let is_it = |entry: &Entry| matches!(entry, Entry::User { id: other, .. } if other == id);
        self.entries.iter().position(is_it).filter(|_| !id.is_empty())
    }

    /// Dá para voltar para antes desta mensagem agora.
    pub fn can_go_back(&self, id: &str) -> bool {
        let working = self.tasks.iter().any(|task| task.is_running());
        !id.is_empty() && self.can_write() && !self.busy && self.queue.is_empty() && !working
    }

    fn back(&self, id: &str) -> Option<Back> {
        let at = self.message_at(id)?;
        let Entry::User { text, files, .. } = &self.entries[at] else {
            return None;
        };
        let after = &self.entries[at..];
        let said = after
            .iter()
            .filter(|entry| matches!(entry, Entry::User { .. } | Entry::Agent(_)));
        let mut seen: Vec<&str> = Vec::new();
        let mut created = Vec::new();
        for step in after.iter().flat_map(Entry::steps) {
            let Some(file) = step.action.file.as_deref().filter(|_| edits_files(&step.name)) else {
                continue;
            };
            // Só conta a primeira ação sobre ele: antes dela é o que volta.
            if !seen.iter().any(|other| same(other, file)) {
                seen.push(file);
                if step.is_new_file() {
                    created.push(file.to_owned());
                }
            }
        }
        Some(Back {
            session_id: self.item.session_id.clone(),
            id: id.to_owned(),
            said: match excerpt(text) {
                empty if empty.is_empty() => files.first().cloned().unwrap_or_default(),
                text => text,
            },
            files: None,
            created,
            work_dir: self.item.work_dir.clone(),
            leaving: said.count(),
            choice: None,
            changed: false,
        })
    }
}

impl State {
    /// Abre a janela e pergunta o que mudaria.
    pub fn ask_back(&mut self, id: &str) -> Commands {
        let Some(current) = self.current() else {
            return Vec::new();
        };
        if !current.can_go_back(id) {
            self.error = Some("Espere a resposta e as tarefas terminarem para voltar".to_owned());
            return Vec::new();
        }
        let Some(back) = current.back(id) else {
            return Vec::new();
        };
        let look = Command::LookBack {
            session_id: back.session_id.clone(),
            id: back.id.clone(),
        };
        self.dialog = Some(Dialog::Back(back));
        vec![look]
    }

    /// O `/rewind`: a partir da última mensagem.
    pub(super) fn ask_last_back(&mut self) -> Commands {
        let entries = self.current().into_iter().flat_map(|current| &current.entries);
        let last = entries.rev().find_map(|entry| match entry {
            Entry::User { id, .. } if !id.is_empty() => Some(id.clone()),
            _ => None,
        });
        match last {
            Some(id) => self.ask_back(&id),
            None => {
                self.error = Some("Não há uma mensagem para antes da qual voltar".to_owned());
                Vec::new()
            }
        }
    }

    pub fn choose_back(&mut self, part: Part) {
        if let Some(Dialog::Back(back)) = &mut self.dialog {
            back.choice = Some(part);
        }
    }

    pub(super) fn back_found(
        &mut self,
        session_id: &str,
        id: &str,
        files: Result<BackFiles, String>,
        changed: bool,
    ) {
        if changed && self.dialog.is_none() && self.page == Page::Conversation(session_id.to_owned()) {
            // Não foi feito: pergunta-se de novo, com o que muda agora.
            let back = self.current().and_then(|current| current.back(id));
            self.dialog = back.map(Dialog::Back);
        }
        if let Some(Dialog::Back(back)) = &mut self.dialog
            && back.id == id
        {
            back.files = Some(files);
            back.changed = changed;
        }
    }

    /// Já voltou: a mensagem vai para a caixa, e a conversa é lida de novo.
    pub(super) fn went_back(
        &mut self,
        session_id: String,
        id: &str,
        files: bool,
        talk: bool,
        whole: bool,
    ) -> Commands {
        let Some(conversation) = self.open.get_mut(&session_id) else {
            return Vec::new();
        };
        let at = conversation.message_at(id).filter(|_| talk);
        let message = at.and_then(|at| match &conversation.entries[at] {
            Entry::User { text, files, .. } => Some((text.clone(), files.clone())),
            _ => None,
        });
        conversation.outdated = true;
        conversation.context = None;
        let work_dir = conversation.item.work_dir.clone();
        let shown = self.page == Page::Conversation(session_id.clone());
        let mut commands = Vec::new();
        if whole {
            self.open.remove(&session_id);
            self.drop_tabs(&Page::Conversation(session_id.clone()));
            if shown {
                commands.extend(self.new_conversation(Some(work_dir)));
            }
        } else {
            commands.push(Command::OpenConversation {
                session_id: session_id.clone(),
            });
        }
        commands.extend(self.ask_changes());
        if let Some((text, files)) = message {
            let draft = match self.open.get_mut(&session_id) {
                Some(conversation) => &mut conversation.draft,
                None => &mut self.draft,
            };
            let written = std::mem::replace(&mut draft.text, text);
            if !written.trim().is_empty() {
                draft.text.push_str("\n\n");
                draft.text.push_str(&written);
            }
            // Do que veio do histórico, às vezes só há o nome.
            draft.files.extend(files.into_iter().filter_map(attached));
        }
        if shown {
            let kept = "Uma cópia de como a conversa estava ficou em Procurar, entre as arquivadas.";
            self.done = Some(match (files, talk) {
                (true, true) => format!("Os arquivos e a conversa voltaram. {kept}"),
                (false, _) => format!("A conversa voltou. {kept}"),
                (true, false) => "Os arquivos voltaram. A conversa continua inteira.".to_owned(),
            });
        }
        commands
    }
}

fn attached(path: String) -> Option<File> {
    let file = Path::new(&path);
    if is_remote(file) || !file.is_absolute() {
        return None;
    }
    let info = file.metadata().ok().filter(std::fs::Metadata::is_file)?;
    let image = content::kind_of(file) == content::Kind::Image;
    Some(File {
        size: info.len(),
        image,
        path,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn paths_are_shown_inside_the_folder() {
        assert_eq!(relative(r"C:\Loja\src\a.ts", "c:/loja/"), "src/a.ts");
        assert_eq!(relative(r"C:\Lojas\a.ts", "c:/loja"), "C:/Lojas/a.ts");
        assert_eq!(relative("C:/ação.txt", r"C:\açã"), "C:/ação.txt");
    }

    #[test]
    fn long_messages_are_shortened() {
        assert_eq!(excerpt("um\n  dois"), "um dois");
        assert!(excerpt(&"é".repeat(80)).ends_with("é…"));
    }
}
