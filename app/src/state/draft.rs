//! A mensagem que está sendo escrita, com os anexos e as skills chamadas por "@".

use super::{Commands, Page, State, folder_name, same_folder};
use crate::protocol::Skill;
use std::ops::Range;

/// Mensagem sendo escrita.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Draft {
    pub text: String,
    /// Caminhos dos anexos.
    pub files: Vec<String>,
}

impl Draft {
    pub fn is_empty(&self) -> bool {
        self.text.trim().is_empty() && self.files.is_empty()
    }
}

/// Nome de skill sendo digitado depois de um "@".
#[derive(Debug, Clone, PartialEq)]
pub struct Mention {
    /// Onde estão o "@" e o que já foi digitado do nome, em bytes.
    range: Range<usize>,
    /// Skill destacada, pela posição em `State::matches`.
    pub selected: usize,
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
    let file = message.files.first().map(|file| folder_name(file));
    text.lines()
        .next()
        .map(str::to_owned)
        .or(file)
        .unwrap_or_default()
}

/// O "@" que está sendo digitado quando o texto muda de `old` para `new`. A posição do
/// cursor vem da própria mudança: o campo do WinUI não a informa.
fn mention_at(old: &str, new: &str) -> Option<Range<usize>> {
    let same = |pairs: &mut dyn Iterator<Item = (char, char)>| -> usize {
        pairs.take_while(|(a, b)| a == b).map(|(a, _)| a.len_utf8()).sum()
    };
    let start = same(&mut old.chars().zip(new.chars()));
    let end = same(&mut old[start..].chars().rev().zip(new[start..].chars().rev()));
    let caret = new.len() - end;
    let word = new[..caret]
        .rfind(char::is_whitespace)
        .map_or(0, |at| at + new[at..].chars().next().map_or(0, char::len_utf8));
    new[word..caret].starts_with('@').then_some(word..caret)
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
        self.draft.text = format!("@{name} {}", self.draft.text);
        self.show(Page::New)
    }

    /// Texto vindo do campo. É por aqui que a lista de skills abre e fecha.
    pub fn set_draft(&mut self, text: String) {
        // O campo também avisa quando foi o app que trocou o texto.
        if self.composing().text == text {
            return;
        }
        let old = std::mem::replace(&mut self.composing_mut().text, text);
        let range = mention_at(&old, &self.composing().text);
        self.mention = range.map(|range| Mention { range, selected: 0 });
        if self.matches().is_empty() {
            self.mention = None;
        }
    }

    /// Skills que combinam com o "@" sendo digitado; antes, as que começam por ele.
    pub fn matches(&self) -> Vec<&Skill> {
        let typed = self.mention.as_ref().and_then(|mention| {
            self.composing()
                .text
                .get(mention.range.start + 1..mention.range.end)
        });
        let Some(typed) = typed.map(str::to_lowercase) else {
            return Vec::new();
        };
        let mut found: Vec<_> = self
            .skills
            .iter()
            .filter(|skill| !skill.off && skill.name.to_lowercase().contains(&typed))
            .collect();
        found.sort_by_key(|skill| !skill.name.to_lowercase().starts_with(&typed));
        found
    }

    /// Move o destaque na lista, dando a volta nas pontas.
    pub fn move_mention(&mut self, down: bool) {
        let count = self.matches().len();
        if let Some(mention) = self.mention.as_mut().filter(|_| count > 0) {
            mention.selected = (mention.selected + if down { 1 } else { count - 1 }) % count;
        }
    }

    /// Completa o nome com a skill indicada.
    pub fn complete_mention(&mut self, index: usize) {
        let name = self.matches().get(index).map(|skill| skill.name.clone());
        if let (Some(name), Some(mention)) = (name, self.mention.take()) {
            let text = &mut self.composing_mut().text;
            let spaced = text[mention.range.end..].starts_with(char::is_whitespace);
            let space = if spaced { "" } else { " " };
            text.replace_range(mention.range, &format!("@{name}{space}"));
        }
    }

    pub fn attach(&mut self, files: Vec<String>) {
        let draft = self.composing_mut();
        for file in files {
            if !draft.files.iter().any(|other| same_folder(other, &file)) {
                draft.files.push(file);
            }
        }
    }

    pub fn detach(&mut self, file: &str) {
        self.composing_mut().files.retain(|other| other != file);
    }
}
