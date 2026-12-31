//! Uma conversa aberta: mensagens, ações do agente e pedidos de permissão.

use super::changes::Changed;
use super::decision::{Kind, Permission};
use super::draft::clean;
use super::{Commands, Dictation, Draft, Link, State};
use crate::action::{self, Action, Icon, Stage};
use crate::agent::paths::is_remote;
use crate::agent::{now, uuid};
use crate::content;
use crate::protocol::{
    Answers, Call, Command, Context as Usage, ConversationItem, Display, HistoryEntry, ItemChange, PLAN,
    QUESTIONS, RETRYING, Status, Task, TaskStage, Terms, edits_files, keep_answers, opens_helper,
};
use serde_json::Value;
use std::collections::VecDeque;
use std::path::Path;
use std::rc::Rc;
use std::time::Instant;

pub const INTERRUPTED: &str = "Resposta interrompida";
/// Quantas partes da conversa aparecem de uma vez. As anteriores vêm a pedido: desenhar uma
/// conversa longa inteira, a cada tecla, travaria a tela.
const SHOWN: usize = 60;

#[derive(Debug, Clone, PartialEq)]
pub enum Entry {
    User {
        /// O UUID da mensagem; vazio se o Claude Code não o informou.
        id: String,
        text: String,
        files: Vec<String>,
    },
    Agent(String),
    Thinking {
        text: String,
        /// Quanto levou, em segundos; nas conversas relidas, não se sabe.
        seconds: Option<u64>,
    },
    Tool(Step),
    Helper(Rc<Helper>),
    Notice(String),
    Error(String),
}

/// Uma ação do agente, descrita uma vez só: comparar os textos a cada redesenho pesaria.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Step {
    /// `Call::id`.
    pub id: String,
    pub(super) name: String,
    input: Value,
    pub action: Rc<Action>,
    pub stage: Stage,
    /// Aparece na conversa como uma fala, e não na lista de ações.
    pub said: Option<Said>,
    /// O que ela devolveu.
    pub output: Rc<str>,
}

/// Um subagente, com o que ele fez.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Helper {
    /// A ação que o abriu.
    pub step: Step,
    pub inside: Vec<Step>,
    /// A última coisa que ele disse.
    said: String,
    /// Quem perguntar para saber o que ele fez, em `Command::ReadHelper`; vazio quando já se sabe.
    unread: String,
    /// Já foi perguntado.
    pub loading: bool,
}

#[derive(Debug, Clone, PartialEq, Eq)]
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
    fn new(call: Call, work_dir: &str) -> Self {
        Self {
            said: said(&call.name, &call.input),
            action: Rc::new(action::describe(&call.name, &call.input, work_dir)),
            stage: match call {
                Call { denied: true, .. } => Stage::Denied,
                Call { failed: true, .. } => Stage::Failed,
                Call { undone: true, .. } => Stage::Undone,
                _ => Stage::Done,
            },
            id: call.id,
            name: call.name,
            input: call.input,
            output: call.output.into(),
        }
    }
}

impl Helper {
    fn new(mut call: Call, work_dir: &str) -> Self {
        let inside = std::mem::take(&mut call.inside);
        let mut helper = Self {
            unread: std::mem::take(&mut call.helper),
            step: Step::new(call, work_dir),
            inside: Vec::new(),
            said: String::new(),
            loading: false,
        };
        for entry in inside {
            helper.take(entry, work_dir, true);
        }
        helper
    }

    /// A ação é a que o abriu ou uma das que ele fez.
    fn has(&self, id: &str) -> bool {
        self.step.id == id || self.inside.iter().any(|step| step.id == id)
    }

    /// Guarda o que ele disse ou fez. O que fez um subagente dele entra na mesma lista.
    fn take(&mut self, entry: HistoryEntry, work_dir: &str, own: bool) {
        match entry {
            HistoryEntry::Agent { text } if own => self.said = text,
            HistoryEntry::Tool(mut call) => {
                let inside = std::mem::take(&mut call.inside);
                // Desfeito com o subagente, mesmo que só seja lido agora.
                call.undone |= self.step.stage == Stage::Undone && edits_files(&call.name);
                self.inside.push(Step::new(call, work_dir));
                for entry in inside {
                    self.take(entry, work_dir, false);
                }
            }
            _ => {}
        }
    }

    /// O que ele respondeu; vazio enquanto trabalha.
    pub fn report(&self, running: bool) -> &str {
        match &*self.step.output {
            "" if running => "",
            "" => &self.said,
            output => output,
        }
    }

    pub fn is_unread(&self) -> bool {
        !self.unread.is_empty()
    }

    pub fn name(&self) -> &str {
        match self.step.action.target.as_str() {
            "" => "Subagente",
            name => name,
        }
    }
}

/// Uma entrada do histórico, como a tela a mostra.
pub(super) fn shown(entry: HistoryEntry, work_dir: &str) -> Entry {
    match entry {
        HistoryEntry::User { id, text, files } => Entry::User { id, text, files },
        HistoryEntry::Agent { text } => Entry::Agent(text),
        HistoryEntry::Thinking { text, seconds } => Entry::Thinking { text, seconds },
        HistoryEntry::Error { text } => Entry::Error(text),
        HistoryEntry::Notice { text } => Entry::Notice(text),
        HistoryEntry::Tool(call) if opens_helper(&call.name) => {
            Entry::Helper(Rc::new(Helper::new(call, work_dir)))
        }
        HistoryEntry::Tool(call) => Entry::Tool(Step::new(call, work_dir)),
    }
}

/// Uma mensagem que o Claude ainda não leu.
#[derive(Debug, Clone, PartialEq)]
pub struct Queued {
    pub id: String,
    pub message: Draft,
}

#[derive(Debug, Clone, PartialEq)]
pub struct Conversation {
    pub item: ConversationItem,
    /// Modelo informado pelo Claude Code, ex.: o que está por trás de "opus".
    pub active_model: String,
    pub status: Status,
    pub entries: Vec<Entry>,
    /// Quantas vezes o usuário pediu para ver mais do começo.
    pub(super) earlier: usize,
    pub queue: Vec<Queued>,
    pub tasks: Vec<Task>,
    /// Desde quando mostrar as tarefas que já acabaram.
    pub(super) tasks_since: u64,
    pub permissions: VecDeque<Permission>,
    /// Desde quando o pedido da frente é ele.
    pub(super) front_since: Instant,
    pub busy: bool,
    pub draft: Draft,
    /// O Claude espera esta conversa voltar à tela para usar a página dele.
    pub(super) wanted: bool,
    /// Mudou fora daqui, no terminal; precisa ser lida de novo.
    pub outdated: bool,
    /// Os arquivos que o Claude mudou nela, pelo nome.
    pub changes: Vec<Changed>,
    /// O que ocupa a memória do modelo; nada, enquanto não se sabe.
    pub context: Option<Result<Usage, String>>,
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
    pub(super) fn new(item: ConversationItem, status: Status, entries: Vec<Entry>) -> Self {
        let mut conversation = Self {
            active_model: item.model.clone(),
            item,
            status,
            entries,
            earlier: 0,
            queue: Vec::new(),
            tasks: Vec::new(),
            tasks_since: 0,
            permissions: VecDeque::new(),
            front_since: Instant::now(),
            busy: false,
            draft: Draft::default(),
            wanted: false,
            outdated: false,
            changes: Vec::new(),
            context: None,
        };
        conversation.count_changes();
        conversation
    }

    /// As tarefas em andamento e as que acabaram desde a última mensagem.
    pub fn shown_tasks(&self) -> impl Iterator<Item = &Task> {
        let since = self.tasks_since;
        let ended = move |task: &&Task| task.ended.is_none_or(|ended| ended >= since);
        self.tasks.iter().filter(ended)
    }

    pub fn task_of(&self, step: &Step) -> Option<&Task> {
        let mut tasks = self.tasks.iter().rev();
        tasks.find(|task| !step.id.is_empty() && task.call == step.id)
    }

    /// Os passos de um subagente, se a tarefa for um.
    pub fn helper_of(&self, task: &Task) -> Option<&Helper> {
        self.entries.iter().rev().find_map(|entry| match entry {
            Entry::Helper(helper) if helper.step.id == task.call => Some(&**helper),
            _ => None,
        })
    }

    /// Junta as ações seguidas e deixa de fora o começo de uma conversa longa. Devolve a posição
    /// da primeira entrada de cada parte e quantas partes ficaram de fora.
    pub fn parts(&self) -> (Vec<(usize, &[Entry])>, usize) {
        let is_tool = |entry: &Entry| matches!(entry, Entry::Tool(step) if step.said.is_none());
        let mut index = 0;
        let parts = self.entries.chunk_by(|a, b| is_tool(a) && is_tool(b));
        let mut parts: Vec<_> = parts
            .map(|part| {
                let at = index;
                index += part.len();
                (at, part)
            })
            .collect();
        let hidden = parts.len().saturating_sub(SHOWN * (self.earlier + 1));
        (parts.split_off(hidden), hidden)
    }

    /// Os arquivos que o Claude gravou e as imagens que leu para chegar à resposta da posição
    /// informada, menos os de texto, que já aparecem nas ações.
    pub fn made(&self, index: usize) -> Vec<String> {
        let before = self.entries[..index].iter().rev();
        let turn = before.take_while(|entry| !matches!(entry, Entry::User { .. }));
        let mut made: Vec<String> = Vec::new();
        for entry in turn {
            let Entry::Tool(step) = entry else { continue };
            let Some(file) = step.action.file.as_ref().filter(|_| step.stage == Stage::Done) else {
                continue;
            };
            let kind = content::kind_of(Path::new(file));
            let counts = match step.action.icon {
                Icon::Read => kind == content::Kind::Image,
                _ => kind != content::Kind::Unknown,
            };
            if counts && !made.contains(file) {
                made.push(file.clone());
            }
        }
        made.reverse();
        made
    }

    fn step_mut(&mut self, id: &str) -> Option<&mut Step> {
        if id.is_empty() {
            return None;
        }
        self.entries.iter_mut().rev().find_map(|entry| match entry {
            Entry::Tool(step) => Some(step).filter(|step| step.id == id),
            Entry::Helper(helper) if helper.has(id) => {
                let helper = Rc::make_mut(helper);
                let inside = helper.inside.iter_mut().rev();
                inside.chain([&mut helper.step]).find(|step| step.id == id)
            }
            _ => None,
        })
    }

    pub(super) fn act(&mut self, call: Call) {
        // Um plano ou uma pergunta pode ter vindo antes, com o pedido.
        if self.step_mut(&call.id).is_none() {
            let entry = shown(HistoryEntry::Tool(call), &self.item.work_dir);
            self.entries.push(entry);
            self.mark_waiting();
        }
    }

    /// O pedido de uma ação pode chegar antes dela.
    fn mark_waiting(&mut self) {
        let calls: Vec<_> = self.permissions.iter().map(|asked| asked.call.clone()).collect();
        for call in calls {
            if let Some(step) = self.step_mut(&call) {
                step.stage = Stage::Waiting;
            }
        }
    }

    pub(super) fn finish(&mut self, id: &str, output: String, failed: bool) {
        if let Some(step) = self.step_mut(id) {
            step.output = output.into();
            if failed {
                step.stage = Stage::Failed;
            }
            if edits_files(&step.name) {
                self.count_changes();
            }
        }
    }

    /// Algo que um subagente disse ou fez, pela ação que o abriu.
    pub(super) fn act_inside(&mut self, call: &str, entry: HistoryEntry) {
        let work_dir = &self.item.work_dir;
        for helper in self.entries.iter_mut().rev() {
            let Entry::Helper(helper) = helper else {
                continue;
            };
            if helper.has(call) {
                let own = helper.step.id == call;
                Rc::make_mut(helper).take(entry, work_dir, own);
                self.count_changes();
                return self.mark_waiting();
            }
        }
    }

    pub(super) fn fill_helper(&mut self, call: &str, entries: Vec<HistoryEntry>) {
        let work_dir = &self.item.work_dir;
        let helper = self.entries.iter_mut().find_map(|entry| match entry {
            Entry::Helper(helper) if helper.step.id == call => Some(helper),
            _ => None,
        });
        if let Some(helper) = helper.map(Rc::make_mut) {
            helper.loading = false;
            helper.inside.clear();
            for entry in entries {
                helper.take(entry, work_dir, true);
            }
        }
        self.count_changes();
    }

    pub(super) fn think(&mut self, text: &str, seconds: Option<u64>) {
        match self.entries.last_mut() {
            Some(Entry::Thinking {
                text: last,
                seconds: time @ None,
            }) => {
                last.push_str(text);
                *time = seconds;
            }
            _ if text.is_empty() => {}
            _ => self.entries.push(Entry::Thinking {
                text: text.to_owned(),
                seconds,
            }),
        }
    }

    /// O Claude começou a ler uma mensagem da fila ou, sem nenhuma, a responder sozinho.
    pub(super) fn read(&mut self, id: Option<&str>) {
        if id.is_some() && !self.busy {
            self.tasks_since = now();
        }
        self.busy = true;
        if let Some(Queued { message, .. }) = id.and_then(|id| self.leave_queue(id)) {
            self.show_message(id.unwrap_or_default(), &message);
        }
    }

    fn leave_queue(&mut self, id: &str) -> Option<Queued> {
        let at = self.queue.iter().position(|queued| queued.id == id)?;
        Some(self.queue.remove(at))
    }

    /// A mensagem volta para a caixa, depois do que já estiver escrito nela.
    pub(super) fn withdraw(&mut self, id: &str) {
        if let Some(Queued { message, .. }) = self.leave_queue(id) {
            let text = &mut self.draft.text;
            if !text.trim().is_empty() && !message.text.is_empty() {
                text.push_str("\n\n");
            }
            text.push_str(&message.text);
            self.draft.files.extend(message.files);
        }
    }

    fn show_message(&mut self, id: &str, message: &Draft) {
        self.entries.push(Entry::User {
            id: id.to_owned(),
            text: message.text.clone(),
            files: message.files.iter().map(|file| file.path.clone()).collect(),
        });
    }

    /// Nada mais está sendo feito: o agente terminou.
    pub(super) fn abandon(&mut self) {
        self.busy = false;
        while let Some(queued) = self.queue.first() {
            let id = queued.id.clone();
            self.withdraw(&id);
        }
        for permission in std::mem::take(&mut self.permissions) {
            self.settle(&permission.call, true, &Answers::new());
        }
        for task in self.tasks.iter_mut().filter(|task| task.is_running()) {
            (task.stage, task.ended) = (TaskStage::Stopped, Some(now()));
        }
    }

    pub fn can_write(&self) -> bool {
        !self.item.old && !self.item.outside
    }

    /// A resposta final de um pedido, e não uma fala no meio do trabalho.
    pub fn ends_turn(&self, entry: usize) -> bool {
        let is_answer = matches!(self.entries.get(entry), Some(Entry::Agent(_)));
        is_answer
            && match self.entries.get(entry + 1) {
                None => !self.busy,
                Some(Entry::Notice(text)) => text != INTERRUPTED && !text.starts_with(RETRYING),
                Some(next) => matches!(next, Entry::User { .. }),
            }
    }

    pub(super) fn ask(&mut self, id: String, call: String, tool: &str, input: &Value, terms: &Terms) {
        if said(tool, input).is_some() {
            // O plano só é mostrado na conversa: ali ele não pode faltar.
            self.act(Call {
                id: call.clone(),
                name: tool.to_owned(),
                input: input.clone(),
                ..Call::default()
            });
        }
        let work_dir = &self.item.work_dir;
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
            call,
        });
        self.mark_waiting();
    }

    pub(super) fn settle(&mut self, call: &str, denied: bool, answers: &Answers) {
        let Some(step) = self.step_mut(call) else {
            return;
        };
        step.stage = if denied { Stage::Denied } else { Stage::Done };
        if !answers.is_empty() {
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
            self.settle(&permission.call, denied, &Answers::new());
        }
    }

    /// Durante uma resposta, a mensagem fica na fila até o Claude a ler.
    pub(super) fn say(&mut self, mut message: Draft) -> Command {
        message.text = clean(&message.text);
        let id = uuid();
        let command = Command::UserMessage {
            session_id: self.item.session_id.clone(),
            id: id.clone(),
            text: message.text.clone(),
            files: message.files.iter().map(|file| file.path.clone()).collect(),
        };
        if self.busy {
            self.queue.push(Queued { id, message });
        } else {
            self.show_message(&id, &message);
            self.read(Some(&id));
        }
        command
    }
}

impl State {
    pub fn signal(&self, session_id: &str) -> Signal {
        match self.open.get(session_id) {
            Some(conversation) if conversation.wanted || !conversation.permissions.is_empty() => {
                Signal::Waiting
            }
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
        if let Some(conversation) = self.current_mut() {
            let message = std::mem::take(&mut conversation.draft);
            let queued = conversation.busy;
            let say = conversation.say(message);
            let archived = conversation.item.archived;
            let session_id = conversation.item.session_id.clone();
            // Na fila, a leitura da resposta atual continua.
            if !queued {
                self.read_along();
            }
            // Quem escreve ao Claude já acabou o que foi fazer na página.
            let mut commands = if queued {
                Vec::new()
            } else {
                self.return_page(&session_id)
            };
            commands.push(say);
            if archived {
                commands.extend(self.change(session_id, ItemChange::Archive(false)));
            }
            return commands;
        }
        self.reading = None;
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
            apart: self.starts_apart(),
        };
        self.error = None;
        self.starting = Some(std::mem::take(&mut self.draft));
        vec![start]
    }

    /// Mostra mais do começo da conversa.
    pub fn show_earlier(&mut self) {
        if let Some(conversation) = self.current_mut() {
            conversation.earlier += 1;
        }
    }

    /// Um subagente de uma conversa relida: o que ele fez só é lido quando o usuário quer ver.
    pub fn open_helper(&mut self, call: &str) -> Commands {
        let Some(conversation) = self.current_mut() else {
            return Vec::new();
        };
        let session_id = conversation.item.session_id.clone();
        let unread = conversation.entries.iter_mut().find_map(|entry| match entry {
            Entry::Helper(helper) if helper.step.id == call && helper.is_unread() => {
                let helper = Rc::make_mut(helper);
                helper.loading = true;
                Some(std::mem::take(&mut helper.unread))
            }
            _ => None,
        });
        let read = unread.map(|helper| Command::ReadHelper {
            session_id,
            call: call.to_owned(),
            helper,
        });
        read.into_iter().collect()
    }

    pub fn stop_task(&self, id: String) -> Commands {
        let session_id = self.current().map(|current| current.item.session_id.clone());
        let stop = session_id.map(|session_id| Command::StopTask { session_id, id });
        stop.into_iter().collect()
    }

    pub fn withdraw(&self, id: String) -> Commands {
        let session_id = self.current().map(|current| current.item.session_id.clone());
        let withdraw = session_id.map(|session_id| Command::Withdraw { session_id, id });
        withdraw.into_iter().collect()
    }

    /// Ctrl+O: passa ao modo de exibição seguinte.
    pub fn next_display(&mut self) -> Commands {
        let Some(current) = self.current().filter(|current| !current.item.old) else {
            return Vec::new();
        };
        let at = Display::ALL
            .iter()
            .position(|(display, _)| *display == current.item.display);
        let (next, _) = Display::ALL[(at.unwrap_or_default() + 1) % Display::ALL.len()];
        self.change(current.item.session_id.clone(), ItemChange::Display(next))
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
