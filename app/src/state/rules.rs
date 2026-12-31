//! As regras de permissão, as pastas extras, os hooks e os textos que o Claude lê: o que os Ajustes
//! mostram e o editor desses textos.

use super::{Commands, Dialog, Page, State};
use crate::agent::memory::{Saved, Text};
use crate::agent::rules::RuleForm;
use crate::diff::{Block, diff};
use crate::protocol::{Effect, Extension, ExtraFolder, Memory, MemoryFile, MemoryKind, Rule, Scope};
use std::path::PathBuf;

/// Um texto aberto para editar.
#[derive(Debug, Clone, PartialEq)]
pub struct Writing {
    pub file: String,
    pub name: String,
    /// Como o campo o guarda: o WinUI separa as linhas com `\r`.
    pub text: String,
    /// O que havia no disco quando foi aberto; nada, se o arquivo é novo.
    before: Option<Text>,
    pub clash: Option<Clash>,
    pub saving: bool,
}

/// O arquivo mudou no disco enquanto era editado.
#[derive(Debug, Clone, PartialEq)]
pub struct Clash {
    now: Option<Text>,
    /// Do que está no disco para o que o usuário escreveu.
    pub blocks: Vec<Block>,
}

impl Clash {
    pub fn is_gone(&self) -> bool {
        self.now.is_none()
    }
}

/// Um texto pronto para gravar: o arquivo, o que havia nele e o que o usuário escreveu.
pub type Unsaved = (PathBuf, Option<Text>, String);

fn in_field(text: &str) -> String {
    text.replace('\n', "\r")
}

fn content(text: Option<&Text>) -> &str {
    text.map_or("", |text| &text.content)
}

impl Writing {
    fn content(&self) -> String {
        self.text.replace("\r\n", "\n").replace('\r', "\n")
    }

    pub fn is_changed(&self) -> bool {
        self.content() != content(self.before.as_ref())
    }

    pub fn is_new(&self) -> bool {
        self.before.is_none()
    }
}

impl State {
    /// As regras, na ordem em que o Claude Code as confere.
    pub fn rule_groups(&self) -> Vec<(Effect, Vec<&Rule>)> {
        let rules = &self.extensions.book.rules;
        let group = |effect| -> Vec<&Rule> { rules.iter().filter(|rule| rule.effect == effect).collect() };
        let groups = Effect::ALL.map(|effect| (effect, group(effect)));
        groups
            .into_iter()
            .filter(|(_, rules)| !rules.is_empty())
            .collect()
    }

    /// Onde guardar algo novo, se o usuário não disser outra coisa.
    fn place(&self) -> Scope {
        if self.trusts_work_dir() {
            Scope::Local
        } else {
            Scope::User
        }
    }

    pub fn new_rule(&mut self) {
        self.dialog = Some(Dialog::Rule(RuleForm::new(self.place())));
    }

    pub fn new_folder(&mut self, folder: String) {
        let scope = self.place();
        self.dialog = Some(Dialog::Folder(ExtraFolder { folder, scope }));
    }

    /// Por que as regras do formulário não podem ser gravadas.
    pub fn rule_problem(&self, form: &RuleForm) -> Option<&'static str> {
        let rules = match form.rules() {
            Ok(rules) => rules,
            Err(problem) => return Some(problem),
        };
        let known =
            |rule: &Rule| form.old.as_ref() != Some(rule) && self.extensions.book.rules.contains(rule);
        rules.iter().all(known).then_some("Esta regra já existe")
    }

    pub fn save_rule(&mut self, form: &RuleForm) -> Commands {
        let old = form.old.clone();
        match form.rules() {
            Ok(rules) if old.as_ref().is_none_or(|old| rules != [old.clone()]) => {
                self.extend(Extension::SaveRules { rules, old })
            }
            _ => Vec::new(),
        }
    }

    // Textos

    pub fn memory(&self) -> &Memory {
        &self.extensions.memory
    }

    pub fn memory_files(&self, kinds: &[MemoryKind]) -> Vec<&MemoryFile> {
        let files = self.memory().files.iter();
        files.filter(|file| kinds.contains(&file.kind)).collect()
    }

    /// O botão também avisa quando foi o app que mudou o valor dele.
    pub fn set_notes(&mut self, on: bool) -> Commands {
        let notes = &mut self.extensions.memory.notes;
        if notes.on == on {
            return Vec::new();
        }
        notes.on = on;
        self.extend(Extension::Notes(on))
    }

    /// Há algo escrito que ainda não foi salvo.
    pub fn unsaved(&self) -> Option<&Writing> {
        self.writing.as_ref().filter(|writing| writing.is_changed())
    }

    /// Diz se o arquivo pode ser lido agora. Um texto não salvo não se perde: volta-se a ele ou
    /// pergunta-se antes de trocar.
    pub fn can_write(&mut self, file: &str, name: &str) -> bool {
        match self.unsaved() {
            Some(writing) if writing.file == file => {
                self.show(Page::Write);
                false
            }
            Some(_) => {
                self.dialog = Some(Dialog::Discard {
                    file: file.to_owned(),
                    name: name.to_owned(),
                });
                false
            }
            None => true,
        }
    }

    pub fn open_text(&mut self, file: String, name: String, read: Result<Option<Text>, String>) {
        match read {
            Ok(before) => {
                self.show(Page::Write);
                self.writing = Some(Writing {
                    text: in_field(content(before.as_ref())),
                    file,
                    name,
                    before,
                    clash: None,
                    saving: false,
                });
            }
            Err(problem) => self.error = Some(problem),
        }
    }

    pub fn write(&mut self, text: String) {
        if let Some(writing) = &mut self.writing {
            writing.text = text;
        }
    }

    pub fn discard_text(&mut self) -> Commands {
        self.writing = None;
        if self.page == Page::Write {
            self.show(Page::Memory)
        } else {
            Vec::new()
        }
    }

    /// O que gravar agora, se há algo.
    pub fn save_text(&mut self) -> Option<Unsaved> {
        let writing = self.writing.as_mut()?;
        let ready = !writing.saving && writing.clash.is_none();
        if !ready || !writing.is_changed() {
            return None;
        }
        writing.saving = true;
        self.error = None;
        Some((
            PathBuf::from(&writing.file),
            writing.before.clone(),
            writing.content(),
        ))
    }

    /// O resultado de gravar. Se o arquivo já era outro, o usuário escolhe qual fica.
    pub fn text_saved(&mut self, file: &str, result: Result<Saved, String>) -> Commands {
        let Some(writing) = self.writing.as_mut().filter(|writing| writing.file == file) else {
            return Vec::new();
        };
        writing.saving = false;
        match result {
            Ok(Saved::Done(text)) => {
                writing.before = Some(text);
                let name = writing.name.clone();
                let commands = self.extend(Extension::MemorySaved(file.to_owned()));
                self.done = Some(format!("{name} foi salvo e vale a partir da próxima mensagem"));
                commands
            }
            Ok(Saved::Changed(now)) => {
                let mine = writing.content();
                if content(now.as_ref()) == mine && now.is_some() {
                    // Os dois escreveram o mesmo.
                    writing.before = now;
                    return Vec::new();
                }
                writing.clash = Some(Clash {
                    blocks: diff(content(now.as_ref()), &mine),
                    now,
                });
                Vec::new()
            }
            Err(problem) => {
                self.error = Some(problem);
                Vec::new()
            }
        }
    }

    /// Fica com o que o usuário escreveu, por cima do que está no disco.
    pub fn keep_mine(&mut self) -> Option<Unsaved> {
        let writing = self.writing.as_mut()?;
        writing.before = writing.clash.take()?.now;
        self.save_text()
    }

    /// Fica com o que está no disco; um arquivo apagado continua assim.
    pub fn keep_theirs(&mut self) -> Commands {
        let Some(writing) = &mut self.writing else {
            return Vec::new();
        };
        let Some(clash) = writing.clash.take() else {
            return Vec::new();
        };
        if clash.is_gone() {
            return self.discard_text();
        }
        writing.text = in_field(content(clash.now.as_ref()));
        writing.before = clash.now;
        Vec::new()
    }

    /// Volta ao texto, sem escolher. Ao salvar, a pergunta volta.
    pub fn keep_writing(&mut self) {
        if let Some(writing) = &mut self.writing {
            writing.clash = None;
        }
    }
}
