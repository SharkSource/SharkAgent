//! Leitura em voz alta, ditado e conversa por voz.

use super::decision::{Kind, Permission, Question};
use super::draft::append;
use super::{Commands, Entry, Page, State};
use crate::action::Icon;
use crate::voice::script::{self, Part};

/// Resposta sendo lida em voz alta.
#[derive(Debug, Clone, PartialEq)]
pub struct Reading {
    pub session_id: String,
    /// Primeira resposta a ler, pela posição em `Conversation::entries`.
    pub first: usize,
    /// Acompanha o trabalho do agente: lê tudo a partir de `first`, conforme é escrito.
    pub live: bool,
    /// O som já começou; antes disso, a voz está sendo preparada.
    pub sounding: bool,
    /// Resposta em que a leitura está e quantas partes dela já foram entregues.
    at: (usize, usize),
    /// Último pedido avisado em voz alta, e quantas perguntas dele.
    warned: Option<(String, usize)>,
}

#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub enum Dictation {
    #[default]
    Off,
    Listening,
    Transcribing,
}

/// Conversa por voz: o microfone fica aberto e cada fala vira uma mensagem.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Talk {
    /// Abrindo o microfone.
    Starting,
    Listening,
    /// A pessoa está falando.
    Hearing,
    /// Transcrevendo o que ela disse.
    Understanding,
}

/// O que a voz diz de um pedido. De uma ação, só o tipo: o comando e o caminho estão no cartão, que é
/// onde se responde.
fn spoken(permission: &Permission, first: bool) -> String {
    let form = match &permission.kind {
        Kind::Plan => return "O plano está pronto. Responda na tela.".to_owned(),
        Kind::Action { .. } => {
            let what = match permission.action.icon {
                Icon::Read => "para ler um arquivo",
                Icon::Edit => "para alterar um arquivo",
                Icon::Create => "para gravar um arquivo",
                Icon::Run => "para rodar um comando",
                Icon::Search | Icon::List => "para procurar nos arquivos",
                Icon::Web => "para buscar na internet",
                Icon::Page => "para usar o navegador",
                Icon::Other => "para usar uma ferramenta",
            };
            return format!("Preciso da sua permissão {what}. Responda na tela.");
        }
        Kind::Questions(form) => form,
    };
    let start = match form.questions.len() {
        _ if !first => String::new(),
        1 => "Tenho uma pergunta.\n\n".to_owned(),
        _ => "Tenho algumas perguntas.\n\n".to_owned(),
    };
    format!("{start}{}\n\nResponda na tela.", asked(form.current()))
}

/// A pergunta e as opções, em uma frase só: um nome curto sozinho sairia mal.
fn asked(question: &Question) -> String {
    let options = question.options.iter();
    let options: Vec<_> = options
        .map(|option| option.label.replace(['\r', '\n'], " "))
        .collect();
    let options = match &options[..] {
        [] => return question.text.clone(),
        [only] => only.clone(),
        [first @ .., last] => format!("{}, ou {last}", first.join(", ")),
    };
    format!("{}\n\nAs opções são: {options}", question.text)
}

impl State {
    /// Passa a ler em voz alta o que o agente escrever a partir de agora na tela.
    pub(super) fn read_along(&mut self) {
        let wanted = (self.read_aloud || self.talk.is_some()) && self.has_voice;
        self.reading = self.current().filter(|_| wanted).map(|current| Reading {
            session_id: current.item.session_id.clone(),
            first: current.entries.len(),
            live: true,
            sounding: false,
            at: (current.entries.len(), 0),
            warned: None,
        });
    }

    /// A leitura em andamento, se incluir esta resposta da conversa na tela.
    pub fn reading_of(&self, entry: usize) -> Option<&Reading> {
        let reading = self.reading.as_ref()?;
        (entry == reading.first || (reading.live && entry > reading.first)).then_some(reading)
    }

    /// Lê a resposta em voz alta ou, se já estiver sendo lida, para.
    pub fn toggle_reading(&mut self, entry: usize) {
        self.reading = match (self.reading_of(entry), &self.page) {
            (None, Page::Conversation(session_id)) => Some(Reading {
                session_id: session_id.clone(),
                first: entry,
                live: false,
                sounding: false,
                at: (entry, 0),
                warned: None,
            }),
            _ => None,
        };
    }

    /// O que já dá para falar e ainda não foi entregue, e se é o fim da leitura.
    pub fn next_parts(&mut self) -> (Vec<Part>, bool) {
        let (mut found, done) = self.written_parts();
        // Quem conversa por voz pode não estar olhando para a tela.
        if let (Some(_), Some(reading)) = (self.talk, &mut self.reading)
            && let Some(conversation) = self.open.get(&reading.session_id)
            && let Some(permission) = conversation.permissions.front()
        {
            let (id, at) = permission.step();
            let told = match &reading.warned {
                Some((warned, told)) if warned == id => *told,
                _ => 0,
            };
            if at >= told {
                reading.warned = Some((id.to_owned(), at + 1));
                found.extend(script::parts(&spoken(permission, told == 0)));
            }
        }
        (found, done)
    }

    fn written_parts(&mut self) -> (Vec<Part>, bool) {
        let mut found = Vec::new();
        let Some(reading) = &mut self.reading else {
            return (found, true);
        };
        let Some(conversation) = self.open.get(&reading.session_id) else {
            return (found, true);
        };
        let count = conversation.entries.len();
        let end = if reading.live {
            count
        } else {
            count.min(reading.first + 1)
        };
        let working = reading.live && conversation.busy;
        while reading.at.0 < end {
            let (entry, given) = reading.at;
            if let Entry::Agent(text) = &conversation.entries[entry] {
                let parts = script::parts(text);
                if working && entry + 1 == count {
                    // Ainda está sendo escrita: só as frases completas.
                    let ready = script::settled(&parts).max(given);
                    found.extend(parts.into_iter().take(ready).skip(given));
                    reading.at.1 = ready;
                    return (found, false);
                }
                found.extend(parts.into_iter().skip(given));
            }
            reading.at = (entry + 1, 0);
        }
        (found, !working)
    }

    /// Começa a ouvir o microfone ou, se já estiver ouvindo, passa a transcrever.
    pub fn toggle_dictation(&mut self) {
        self.dictation = match self.dictation {
            Dictation::Off => {
                // O microfone ouviria a voz do app.
                self.reading = None;
                self.error = None;
                self.dictating_on = self.page.clone();
                Dictation::Listening
            }
            _ => Dictation::Transcribing,
        };
    }

    /// Descarta o que está sendo gravado. O que já está sendo transcrito continua.
    pub fn cancel_dictation(&mut self) {
        if self.dictation == Dictation::Listening {
            self.dictation = Dictation::Off;
        }
    }

    /// Acrescenta o que foi ditado à mensagem em que o ditado começou.
    pub fn dictated(&mut self, text: &str) {
        self.dictation = Dictation::Off;
        let draft = match &self.dictating_on {
            Page::Conversation(id) => self.open.get_mut(id).map(|conversation| &mut conversation.draft),
            _ => Some(&mut self.draft),
        };
        if let Some(draft) = draft {
            append(&mut draft.text, text);
        }
    }

    /// Começa ou encerra a conversa por voz nesta tela.
    pub fn toggle_talk(&mut self) {
        self.reading = None;
        self.cut = None;
        let possible =
            self.has_voice && self.has_dictation && self.has_box() && self.dictation == Dictation::Off;
        self.talk = match self.talk {
            None if possible => {
                self.error = None;
                Some(Talk::Starting)
            }
            _ => None,
        };
    }

    /// Em que pé está a conversa por voz, para quem olha a tela.
    pub fn talk_status(&self) -> Option<&'static str> {
        let current = self.current();
        let status = match self.talk? {
            Talk::Starting => "Abrindo o microfone",
            _ if current.is_some_and(|current| !current.permissions.is_empty()) => "Responda no cartão acima",
            Talk::Hearing => "Ouvindo você",
            Talk::Understanding => "Entendendo",
            Talk::Listening if self.reading.as_ref().is_some_and(|reading| reading.sounding) => {
                "Fale para interromper"
            }
            Talk::Listening if self.starting.is_some() || current.is_some_and(|current| current.busy) => {
                "Pensando"
            }
            Talk::Listening => "Pode falar",
        };
        Some(status)
    }

    /// Envia o que foi dito na conversa por voz, interrompendo o que estiver em andamento.
    pub fn said(&mut self, text: &str) -> Commands {
        if self.talk.is_none() {
            return Vec::new();
        }
        self.talk = Some(Talk::Listening);
        // Uma permissão só vale com clique: o microfone também ouve outras pessoas.
        if self
            .current()
            .is_some_and(|current| !current.permissions.is_empty())
        {
            return Vec::new();
        }
        self.reading = None;
        if let Some(starting) = &mut self.starting {
            append(&mut starting.text, text);
            return Vec::new();
        }
        append(&mut self.composing_mut().text, text);
        let busy = self.current().filter(|current| current.busy);
        let Some(session_id) = busy.map(|current| current.item.session_id.clone()) else {
            return self.send();
        };
        if self.cut.as_ref() == Some(&session_id) {
            return Vec::new();
        }
        self.cut = Some(session_id);
        self.stop()
    }
}
