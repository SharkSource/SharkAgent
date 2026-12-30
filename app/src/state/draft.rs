//! A mensagem que está sendo escrita, com os anexos, os comandos ("/") e as citações ("@").

use super::commands::Own;
use super::{Commands, Page, State, folder_name, same_folder};
use crate::protocol::{Command, Skill, SkillSource};
use std::ops::Range;

/// Quantos arquivos e agentes a lista do "@" mostra; digitar mais uma letra acha os outros.
const MOST_CITED: usize = 40;

/// Mensagem sendo escrita.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Draft {
    pub text: String,
    pub files: Vec<File>,
}

impl Draft {
    pub fn is_empty(&self) -> bool {
        self.text.trim().is_empty() && self.files.is_empty()
    }
}

/// Um anexo.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct File {
    pub path: String,
    /// Em bytes.
    pub size: u64,
    /// Uma imagem que o Claude consegue ver.
    pub image: bool,
}

/// A lista aberta por uma "/" ou um "@" que está sendo digitado.
#[derive(Debug, Clone, PartialEq)]
pub struct Mention {
    /// O que a escolha substitui no texto, em bytes.
    range: Range<usize>,
    pub choices: Vec<Choice>,
    /// A destacada.
    pub selected: usize,
}

/// Uma linha da lista.
#[derive(Debug, Clone, PartialEq)]
pub struct Choice {
    pub kind: Kind,
    pub title: String,
    /// De onde veio, ex.: "Pessoal".
    pub origin: String,
    pub detail: String,
    pub(super) act: Act,
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Kind {
    Command,
    /// Uma das escolhas de um comando, ex.: um modelo.
    Option,
    File,
    Folder,
    Agent,
}

/// O que acontece ao escolher.
#[derive(Debug, Clone, PartialEq)]
pub(super) enum Act {
    /// Completa o texto.
    Insert(String),
    Run(Own),
    Apply(Own, String),
}

/// Um arquivo ou uma pasta da pasta de trabalho.
#[derive(Debug, Clone, PartialEq)]
pub(super) struct Cited {
    path: String,
    folder: bool,
}

/// Os arquivos e as pastas em que estão, dos mais rasos para os mais fundos.
pub(super) fn cited(files: Vec<String>) -> Vec<Cited> {
    let mut folders = std::collections::BTreeSet::new();
    for file in &files {
        for (at, _) in file.match_indices('/') {
            folders.insert(file[..at].to_owned());
        }
    }
    let folders = folders.into_iter().map(|path| Cited { path, folder: true });
    let files = files.into_iter().map(|path| Cited { path, folder: false });
    let mut all: Vec<_> = folders.chain(files).collect();
    all.sort_by_cached_key(|item| {
        (
            item.path.matches('/').count(),
            !item.folder,
            item.path.to_lowercase(),
        )
    });
    all
}

/// Como citar um caminho: com espaços, ele precisa de aspas.
fn quoted(path: &str) -> String {
    if path.contains(char::is_whitespace) {
        format!("@\"{path}\"")
    } else {
        format!("@{path}")
    }
}

/// Acrescenta um texto falado ao que já estava escrito.
pub(super) fn append(written: &mut String, spoken: &str) {
    if !written.is_empty() && !written.ends_with(char::is_whitespace) {
        written.push(' ');
    }
    written.push_str(spoken);
}

/// Título até o agente mandar o definitivo.
pub(super) fn title(message: &Draft) -> String {
    let text = clean(&message.text);
    let file = message.files.first().map(|file| folder_name(&file.path));
    text.lines()
        .next()
        .map(str::to_owned)
        .or(file)
        .unwrap_or_default()
}

/// Onde o cursor ficou quando o texto mudou de `old` para `new`. Vem da própria mudança: o
/// campo do WinUI não o informa.
fn caret(old: &str, new: &str) -> usize {
    let same = |pairs: &mut dyn Iterator<Item = (char, char)>| -> usize {
        pairs.take_while(|(a, b)| a == b).map(|(a, _)| a.len_utf8()).sum()
    };
    let start = same(&mut old.chars().zip(new.chars()));
    let end = same(&mut old[start..].chars().rev().zip(new[start..].chars().rev()));
    new.len() - end
}

/// O começo da palavra que termina em `caret`.
fn word(text: &str, caret: usize) -> usize {
    let space = text[..caret].rfind(char::is_whitespace);
    space.map_or(0, |at| at + text[at..].chars().next().map_or(0, char::len_utf8))
}

/// O TextBox do WinUI separa linhas com `\r`.
pub(super) fn clean(text: &str) -> String {
    text.replace("\r\n", "\n").replace('\r', "\n").trim().to_owned()
}

impl State {
    /// Mensagem sendo escrita na tela atual.
    pub fn composing(&self) -> &Draft {
        self.current()
            .map_or(&self.draft, |conversation| &conversation.draft)
    }

    pub(super) fn composing_mut(&mut self) -> &mut Draft {
        // Duas buscas porque o verificador de empréstimos não aceita o retorno condicional.
        if self.current().is_none() {
            return &mut self.draft;
        }
        &mut self.current_mut().expect("conferido acima").draft
    }

    /// Começa uma conversa com a skill, mantendo o que já estava escrito.
    pub fn use_skill(&mut self, name: &str) -> Commands {
        let mine = |skill: &&Skill| skill.name == name && skill.source == SkillSource::User;
        // As soltas da biblioteca chegam ao Claude Code como um plugin.
        let owner = if self.skills.iter().any(|skill| mine(&skill)) {
            "shark:"
        } else {
            ""
        };
        self.draft.text = format!("/{owner}{name} {}", self.draft.text);
        self.show(Page::New)
    }

    /// Texto vindo do campo. É por aqui que a lista abre e fecha.
    pub fn set_draft(&mut self, text: String) -> Commands {
        // O campo também avisa quando foi o app que trocou o texto.
        if self.composing().text == text {
            return Vec::new();
        }
        let old = std::mem::replace(&mut self.composing_mut().text, text);
        let text = &self.composing().text;
        let caret = caret(&old, text);
        let typed = &text[word(text, caret)..caret];
        let citing = typed.starts_with('@');
        // Ao começar a citar: os arquivos podem ter mudado desde a última vez.
        let list = typed == "@" || citing && self.files_here().is_empty();
        self.look(caret);
        let mut commands = Vec::new();
        if list {
            commands.push(Command::ListFiles {
                work_dir: self.folder_here().to_owned(),
            });
        }
        if citing || self.composing().text.starts_with('/') {
            commands.extend(self.check_catalog());
        }
        commands
    }

    /// Procura de novo, com o que acabou de chegar do agente.
    pub(super) fn look_again(&mut self) {
        let end = self.mention.as_ref().map(|mention| mention.range.end);
        let selected = self.mention.as_ref().map_or(0, |mention| mention.selected);
        // A lista pode não ter aberto por falta do que mostrar.
        let end = end.or_else(|| {
            let text = &self.composing().text;
            let last = word(text, text.len());
            let open = text[last..].starts_with('@') || last == 0 && text.starts_with('/');
            (open && !self.dismissed).then_some(text.len())
        });
        if let Some(end) = end {
            self.look(end);
            if let Some(mention) = &mut self.mention {
                mention.selected = selected.min(mention.choices.len() - 1);
            }
        }
    }

    pub(super) fn look_at_end(&mut self) {
        self.look(self.composing().text.len());
    }

    /// Abre a lista do que está sendo digitado antes de `caret`, se houver o que mostrar.
    fn look(&mut self, caret: usize) {
        self.dismissed = false;
        let text = &self.composing().text;
        let typed = &text[..caret];
        let start = word(text, caret);
        let command = typed.strip_prefix('/').map(|rest| {
            let end = rest.find(char::is_whitespace);
            end.map_or((rest, None), |end| (&rest[..end], Some(&rest[end..])))
        });
        let (range, choices) = match command {
            Some((name, None)) => (0..caret, self.find_commands(name)),
            Some((name, Some(args))) if !args.contains(['\r', '\n', '@']) => {
                (0..text.len(), self.find_options(name, args))
            }
            _ => match typed[start..].strip_prefix('@') {
                Some(name) => (start..caret, self.find_cited(name)),
                None => (start..caret, Vec::new()),
            },
        };
        self.mention = (!choices.is_empty()).then_some(Mention {
            range,
            choices,
            selected: 0,
        });
    }

    /// Arquivos, pastas e agentes que combinam com o que foi digitado depois do "@".
    fn find_cited(&self, typed: &str) -> Vec<Choice> {
        let typed = typed.trim_start_matches('"').replace('\\', "/").to_lowercase();
        let rank = |path: &str| {
            let path = path.to_lowercase();
            let name = path.rsplit('/').next().unwrap_or_default();
            [
                name.starts_with(&typed),
                path.starts_with(&typed),
                name.contains(&typed),
            ]
            .iter()
            .position(|matches| *matches)
            .or_else(|| path.contains(&typed).then_some(3))
        };
        // Sem nada digitado, só o que está na própria pasta: os agentes também precisam aparecer.
        let near = |item: &&Cited| !typed.is_empty() || !item.path.contains('/');
        let files = self.files_here().iter().filter(near).filter_map(|item| {
            let (folder, name) = item.path.rsplit_once('/').unwrap_or(("", &item.path));
            let choice = Choice {
                kind: if item.folder { Kind::Folder } else { Kind::File },
                title: name.to_owned(),
                origin: if item.folder { "Pasta" } else { "Arquivo" }.to_owned(),
                detail: folder.to_owned(),
                act: Act::Insert(quoted(&item.path)),
            };
            Some((rank(&item.path)?, choice))
        });
        let agents = self.catalog().into_iter().flat_map(|catalog| &catalog.agents);
        let agents = agents.filter_map(|agent| {
            let choice = Choice {
                kind: Kind::Agent,
                title: agent.name.clone(),
                origin: "Agente".to_owned(),
                detail: agent.description.clone(),
                act: Act::Insert(format!("@agent-{}", agent.name)),
            };
            // Também pelo nome inteiro, como fica no texto.
            let name = typed.strip_prefix("agent-").unwrap_or(&typed);
            let name_rank = agent.name.to_lowercase().find(name).map(|at| at.min(2));
            Some((name_rank?, choice))
        });
        let mut found: Vec<_> = files.chain(agents).collect();
        found.sort_by_key(|(rank, _)| *rank);
        let found = found.into_iter().map(|(_, choice)| choice);
        found.take(MOST_CITED).collect()
    }

    /// Move o destaque na lista, dando a volta nas pontas.
    pub fn move_mention(&mut self, down: bool) {
        if let Some(mention) = &mut self.mention {
            let count = mention.choices.len();
            mention.selected = (mention.selected + if down { 1 } else { count - 1 }) % count;
        }
    }

    /// Fecha a lista até a próxima letra.
    pub fn close_mention(&mut self) {
        self.mention = None;
        self.dismissed = true;
    }

    /// Completa o texto com a escolha indicada, ou faz o que ela diz.
    pub fn choose(&mut self, index: usize) -> Commands {
        let Some(mut mention) = self.mention.take() else {
            return Vec::new();
        };
        if index >= mention.choices.len() {
            return Vec::new();
        }
        let choice = mention.choices.swap_remove(index);
        match choice.act {
            Act::Run(own) => self.run(own),
            Act::Apply(own, id) => self.apply(own, &id),
            Act::Insert(name) => {
                let text = &mut self.composing_mut().text;
                if *text == name {
                    // Já estava inteiro: o Enter é para enviar.
                    return self.send();
                }
                let end = mention.range.start + name.len();
                let spaced = text[mention.range.end..].starts_with(char::is_whitespace);
                let space = if spaced { "" } else { " " };
                text.replace_range(mention.range, &format!("{name}{space}"));
                if choice.kind == Kind::Command {
                    // Alguns têm o que escolher em seguida, como os modelos.
                    self.look(end + 1);
                }
                Vec::new()
            }
        }
    }

    pub fn attach(&mut self, files: Vec<File>) {
        let draft = self.composing_mut();
        for file in files {
            if !draft
                .files
                .iter()
                .any(|other| same_folder(&other.path, &file.path))
            {
                draft.files.push(file);
            }
        }
    }

    pub fn detach(&mut self, file: &str) {
        self.composing_mut().files.retain(|other| other.path != file);
    }
}
