//! Uma conversa aberta: mensagens, ações do agente e pedidos de permissão.

use super::decision::{Kind, Permission};
use super::draft::clean;
use super::{Commands, Dictation, Draft, Link, State};
use crate::action::{self, Action, Icon, Stage};
use crate::agent::paths::is_remote;
use crate::protocol::{
    Answers, Command, ConversationItem, ItemChange, PLAN, QUESTIONS, Status, Terms, keep_answers, step_of,
};
use serde_json::Value;
use std::collections::VecDeque;
use std::path::Path;
use std::rc::Rc;
use std::time::Instant;

#[derive(Debug, Clone, PartialEq)]
pub enum Entry {
    User { text: String, files: Vec<String> },
    Agent(String),
    Tool(Step),
    Notice(String),
    Error(String),
}

/// Uma ação do agente, descrita uma vez só: comparar os textos a cada redesenho pesaria.
#[derive(Debug, Clone, PartialEq)]
pub struct Step {
    name: String,
    input: Value,
    pub action: Rc<Action>,
    pub stage: Stage,
    /// Aparece na conversa como uma fala, e não na lista de ações.
    pub said: Option<Said>,
}

#[derive(Debug, Clone, PartialEq)]
pub enum Said {
    /// O plano, em Markdown.
    Plan(String),
    /// Cada pergunta e a resposta, vazia enquanto não houver.
    Questions(Vec<(String, String)>),
}

pub(super) fn plan_of<'a>(tool: &str, input: &'a Value) -> Option<&'a str> {
    let plan = input["plan"].as_str().filter(|_| tool == PLAN)?;
    (!plan.trim().is_empty()).then_some(plan)
}

fn said(tool: &str, input: &Value) -> Option<Said> {
    if let Some(plan) = plan_of(tool, input) {
        return Some(Said::Plan(plan.to_owned()));
    }
    let questions = input["questions"].as_array().filter(|_| tool == QUESTIONS)?;
    let questions = questions.iter().filter_map(|question| {
        let question = question["question"].as_str()?;
        let answer = input["answers"][question].as_str().unwrap_or_default();
        Some((question.to_owned(), answer.to_owned()))
    });
    Some(questions.collect())
        .filter(|questions: &Vec<_>| !questions.is_empty())
        .map(Said::Questions)
}

impl Step {
    pub(super) fn new(name: String, input: Value, work_dir: &str, stage: Stage) -> Self {
        let action = Rc::new(action::describe(&name, &input, work_dir));
        Self {
            said: said(&name, &input),
            name,
            input,
            action,
            stage,
        }
    }
}

#[derive(Debug, Clone, PartialEq)]
pub struct Conversation {
    pub item: ConversationItem,
    /// Modelo informado pelo Claude Code, ex.: o que está por trás de "opus".
    pub active_model: String,
    pub status: Status,
    pub entries: Vec<Entry>,
    pub permissions: VecDeque<Permission>,
    /// Desde quando o pedido da frente é ele.
    pub(super) front_since: Instant,
    pub busy: bool,
    pub draft: Draft,
    /// Mudou fora daqui, no terminal; precisa ser lida de novo.
    pub outdated: bool,
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Signal {
    None,
    Working,
    /// Espera uma decisão do usuário.
    Waiting,
    /// Aberta em um terminal.
    Outside,
}

impl Conversation {
    pub fn can_write(&self) -> bool {
        !self.item.old && !self.item.outside
    }

    /// A resposta final de um pedido, e não uma fala no meio do trabalho.
    pub fn ends_turn(&self, entry: usize) -> bool {
        let is_answer = matches!(self.entries.get(entry), Some(Entry::Agent(_)));
        is_answer
            && match self.entries.get(entry + 1) {
                None => !self.busy,
                Some(next) => matches!(next, Entry::User { .. }),
            }
    }

    pub(super) fn ask(&mut self, id: String, tool: &str, input: &Value, terms: &Terms) {
        let work_dir = &self.item.work_dir;
        let free = self.entries.iter().enumerate();
        let free = free.filter_map(|(index, entry)| match entry {
            Entry::Tool(step) if step.stage == Stage::Done => Some((index, step.name.as_str(), &step.input)),
            _ => None,
        });
        let mut entry = step_of(free, tool, input);
        if entry.is_none() && said(tool, input).is_some() {
            // O plano só é mostrado na conversa: ali ele não pode faltar.
            entry = Some(self.entries.len());
            let step = Step::new(tool.to_owned(), input.clone(), work_dir, Stage::Waiting);
            self.entries.push(Entry::Tool(step));
        }
        let mut action = action::describe(tool, input, work_dir);
        if tool == "Skill" {
            action.verb = "O agente sugere a skill".to_owned();
        }
        // Na rede não se olha: só a pergunta já identificaria o usuário ao servidor.
        let file = action::file(input).map(|file| Path::new(work_dir).join(file));
        let exists = file.is_some_and(|file| !is_remote(&file) && file.is_file());
        if self.permissions.is_empty() {
            self.front_since = Instant::now();
        }
        self.permissions.push_back(Permission {
            id,
            reason: terms.reason.clone(),
            kind: Kind::new(tool, input, terms),
            choice: None,
            note: String::new(),
            replaces: action.icon == Icon::Create && exists,
            action: Rc::new(action),
            entry,
        });
        self.mark(entry, Stage::Waiting);
    }

    fn mark(&mut self, entry: Option<usize>, stage: Stage) {
        let entry = entry.and_then(|entry| self.entries.get_mut(entry));
        if let Some(Entry::Tool(step)) = entry {
            step.stage = stage;
        }
    }

    pub(super) fn settle(&mut self, entry: Option<usize>, denied: bool, answers: &Answers) {
        self.mark(entry, if denied { Stage::Denied } else { Stage::Done });
        let entry = entry.and_then(|entry| self.entries.get_mut(entry));
        if let Some(Entry::Tool(step)) = entry.filter(|_| !answers.is_empty()) {
            keep_answers(&mut step.input, answers);
            step.said = said(&step.name, &step.input);
        }
    }

    /// Um pedido que acabou sem a resposta do usuário.
    pub(super) fn close_request(&mut self, id: &str, denied: bool) {
        let Some(at) = self.permissions.iter().position(|asked| asked.id == id) else {
            return;
        };
        if at == 0 {
            self.front_since = Instant::now();
        }
        if let Some(permission) = self.permissions.remove(at) {
            self.settle(permission.entry, denied, &Answers::new());
        }
    }

    /// O agente parou: o que esperava permissão não foi feito.
    pub(super) fn stop_waiting(&mut self) {
        self.busy = false;
        for permission in std::mem::take(&mut self.permissions) {
            self.settle(permission.entry, true, &Answers::new());
        }
    }

    pub(super) fn say(&mut self, message: Draft) -> Command {
        let (text, files) = (clean(&message.text), message.files);
        let files: Vec<_> = files.into_iter().map(|file| file.path).collect();
        self.entries.push(Entry::User {
            text: text.clone(),
            files: files.clone(),
        });
        self.busy = true;
        Command::UserMessage {
            session_id: self.item.session_id.clone(),
            text,
            files,
        }
    }
}

impl State {
    pub fn signal(&self, session_id: &str) -> Signal {
        match self.open.get(session_id) {
            Some(conversation) if !conversation.permissions.is_empty() => Signal::Waiting,
            Some(conversation) if conversation.busy => Signal::Working,
            _ if self.find(session_id).is_some_and(|item| item.outside) => Signal::Outside,
            _ => Signal::None,
        }
    }

    pub fn send(&mut self) -> Commands {
        if self.link == Link::Ready
            && self.dictation == Dictation::Off
            && let Some(commands) = self.run_typed()
        {
            return commands;
        }
        if !self.can_send() {
            return Vec::new();
        }
        self.reading = None;
        if let Some(conversation) = self.current_mut() {
            let message = std::mem::take(&mut conversation.draft);
            let say = conversation.say(message);
            let archived = conversation.item.archived;
            let session_id = conversation.item.session_id.clone();
            self.read_along();
            let mut commands = vec![say];
            if archived {
                commands.extend(self.change(session_id, ItemChange::Archive(false)));
            }
            return commands;
        }
        let Some(model) = self.selected_model() else {
            return Vec::new();
        };
        let start = Command::StartSession {
            model: model.id.clone(),
            work_dir: self.work_dir.trim().to_owned(),
            effort: self.effort.clone().filter(|_| model.effort.is_some()),
            mode: self.mode,
            style: self.style.clone(),
            fast: self.fast,
        };
        self.error = None;
        self.starting = Some(std::mem::take(&mut self.draft));
        vec![start]
    }

    pub fn stop(&self) -> Commands {
        let id = self
            .current()
            .filter(|c| c.busy)
            .map(|c| c.item.session_id.clone());
        id.map(|session_id| Command::Interrupt { session_id })
            .into_iter()
            .collect()
    }
}
