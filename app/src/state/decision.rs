//! O que o Claude espera do usuário: uma permissão, respostas a perguntas ou a aprovação de um
//! plano; e o modo, que diz o que ele faz sem perguntar.

use super::draft::clean;
use super::{Commands, Conversation, State};
use crate::action::{Action, reveal};
use crate::protocol::{Always, Answer, Answers, Command, Mode, Place, QUESTIONS, Terms};
use serde_json::Value;
use std::rc::Rc;
use std::time::{Duration, Instant};

/// Os modos, na ordem do menu, com o nome e o que cada um faz.
pub const MODES: [(Mode, &str, &str); 5] = [
    (
        Mode::Manual,
        "Manual",
        "Pergunta antes de alterar arquivos e rodar comandos",
    ),
    (
        Mode::AcceptEdits,
        "Aceitar edições",
        "Altera arquivos da pasta sem perguntar",
    ),
    (Mode::Plan, "Planejar", "Só lê e propõe um plano"),
    (
        Mode::Auto,
        "Automático",
        "O Claude Code avalia cada ação e só pergunta na dúvida",
    ),
    (
        Mode::Unasked,
        "Sem perguntas",
        "Altera arquivos e roda qualquer comando sem avisar",
    ),
];

/// Onde uma regra vale, para o menu do cartão.
pub fn place_name(place: Place) -> &'static str {
    match place {
        Place::Folder => "Nesta pasta",
        Place::User => "Em todas as pastas",
        Place::Session => "Só nesta conversa",
    }
}

/// Um cartão recém-aparecido não concede nada: o clique podia ser para o que estava ali antes.
const SETTLING: Duration = Duration::from_millis(400);

#[derive(Debug, Clone, PartialEq)]
pub struct Permission {
    pub id: String,
    pub action: Rc<Action>,
    /// Um arquivo que já existe será trocado por inteiro.
    pub replaces: bool,
    pub reason: String,
    pub kind: Kind,
    /// Linha destacada pelas setas. Começa sem nenhuma: um Enter já em digitação não decide nada.
    pub choice: Option<usize>,
    /// O que fazer em vez da ação, ou o que mudar no plano.
    pub note: String,
    /// `Call::id` da ação.
    pub(super) call: String,
}

#[derive(Debug, Clone, PartialEq)]
pub enum Kind {
    Action {
        always: Option<Always>,
        /// Onde gravar as regras de `always`.
        place: Place,
    },
    Plan,
    Questions(Form),
}

/// As perguntas do Claude, respondidas uma por vez.
#[derive(Debug, Clone, PartialEq)]
pub struct Form {
    pub questions: Vec<Question>,
    /// A que está na tela.
    pub at: usize,
}

#[derive(Debug, Clone, PartialEq)]
pub struct Question {
    pub text: String,
    /// Nome curto, para a aba.
    pub header: String,
    pub options: Vec<Choice>,
    pub multiple: bool,
    /// Resposta que não está entre as opções.
    pub other: String,
}

#[derive(Debug, Clone, PartialEq)]
pub struct Choice {
    pub label: String,
    pub description: String,
    /// Um exemplo do que a opção significa, como um trecho de código.
    pub preview: String,
    pub chosen: bool,
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Reply {
    Allow,
    Always,
    Deny,
    ApproveEdits,
    ApproveAsking,
    Change,
}

/// Uma linha do cartão.
#[derive(Debug, Clone, PartialEq)]
pub struct Row {
    pub reply: Reply,
    pub title: &'static str,
    /// O que passa a valer, por inteiro: as regras e as pastas.
    pub grants: Vec<String>,
    pub legend: String,
}

impl Kind {
    pub(super) fn new(tool: &str, input: &Value, terms: &Terms) -> Self {
        if super::conversation::plan_of(tool, input).is_some() {
            return Self::Plan;
        }
        if tool == QUESTIONS
            && let Some(form) = Form::new(input)
        {
            return Self::Questions(form);
        }
        let always = terms.always.clone();
        let place = always.as_ref().and_then(|always| always.places.first().copied());
        Self::Action {
            always,
            place: place.unwrap_or(Place::Session),
        }
    }
}

impl Form {
    /// Nada, se não houver o que responder: aí o pedido aparece como outro qualquer.
    fn new(input: &Value) -> Option<Self> {
        let text = |value: &Value| value.as_str().unwrap_or_default().to_owned();
        let questions = input["questions"]
            .as_array()?
            .iter()
            .enumerate()
            .map(|(index, asked)| {
                let options = asked["options"].as_array().into_iter().flatten();
                let options = options.map(|option| Choice {
                    label: text(&option["label"]),
                    description: text(&option["description"]),
                    preview: text(&option["preview"]),
                    chosen: false,
                });
                let header = text(&asked["header"]);
                Question {
                    text: text(&asked["question"]),
                    header: if header.trim().is_empty() {
                        format!("Pergunta {}", index + 1)
                    } else {
                        header
                    },
                    options: options.collect(),
                    multiple: asked["multiSelect"] == true,
                    other: String::new(),
                }
            });
        let questions: Vec<_> = questions.collect();
        let askable = !questions.is_empty() && questions.iter().all(|question| !question.text.is_empty());
        askable.then_some(Self { questions, at: 0 })
    }

    pub fn current(&self) -> &Question {
        &self.questions[self.at]
    }

    fn current_mut(&mut self) -> &mut Question {
        &mut self.questions[self.at]
    }

    /// A próxima sem resposta, dando a volta.
    fn unanswered(&self) -> Option<usize> {
        let count = self.questions.len();
        let mut after = (1..=count).map(|step| (self.at + step) % count);
        after.find(|index| !self.questions[*index].is_answered())
    }
}

impl Question {
    pub fn is_answered(&self) -> bool {
        self.options.iter().any(|option| option.chosen) || !self.other.trim().is_empty()
    }

    /// Como o Claude Code as espera: os nomes das opções, separados por vírgulas.
    fn answer(&self) -> String {
        let chosen = self.options.iter().filter(|option| option.chosen);
        let chosen = chosen.map(|option| option.label.clone());
        let other = Some(clean(&self.other)).filter(|other| !other.is_empty());
        chosen.chain(other).collect::<Vec<_>>().join(", ")
    }

    fn pick(&mut self, index: usize) {
        if self.multiple {
            if let Some(option) = self.options.get_mut(index) {
                option.chosen = !option.chosen;
            }
            return;
        }
        self.other.clear();
        for (at, option) in self.options.iter_mut().enumerate() {
            option.chosen = at == index;
        }
    }
}

impl Permission {
    /// As respostas possíveis; as perguntas têm as delas em `Form`.
    pub fn rows(&self) -> Vec<Row> {
        let row = |reply, title, legend: &str| Row {
            reply,
            title,
            grants: Vec::new(),
            legend: legend.to_owned(),
        };
        match &self.kind {
            Kind::Questions(_) => Vec::new(),
            Kind::Plan => vec![
                row(
                    Reply::ApproveEdits,
                    "Aprovar e aceitar edições",
                    "O Claude altera os arquivos sem perguntar. Comandos ainda pedem permissão",
                ),
                row(
                    Reply::ApproveAsking,
                    "Aprovar e pedir cada uma",
                    "Você vê cada alteração antes",
                ),
                row(
                    Reply::Change,
                    "Pedir mudanças",
                    "Escreva o que mudar; o Claude refaz o plano",
                ),
            ],
            Kind::Action { always, place } => {
                let always = always.as_ref().map(|always| always_row(always, *place));
                [row(Reply::Allow, "Permitir uma vez", "")]
                    .into_iter()
                    .chain(always)
                    .chain([row(Reply::Deny, "Negar", "")])
                    .collect()
            }
        }
    }

    /// Muda quando o que está no cartão passa a ser outra coisa.
    pub fn step(&self) -> (&str, usize) {
        let at = match &self.kind {
            Kind::Questions(form) => form.at,
            _ => 0,
        };
        (&self.id, at)
    }
}

fn always_row(always: &Always, place: Place) -> Row {
    let (title, legend) = if !always.sites.is_empty() {
        let legend = "O Claude o abre, lê, clica e escreve nele. Comprar, enviar, publicar e apagar ainda pedem permissão";
        ("Permitir este site nesta conversa", legend.to_owned())
    } else if always.edits {
        let legend = "Passa para o modo Aceitar edições. Comandos ainda pedem permissão";
        ("Aceitar todas as edições desta conversa", legend.to_owned())
    } else if always.rules.is_empty() {
        ("Permitir esta pasta nesta conversa", String::new())
    } else {
        // Assim o Claude Code escreve "começa por".
        let open = |rule: &String| rule.ends_with(" *)") || rule.ends_with(":*)");
        let what = if always.rules.iter().all(open) {
            "Todo comando que começa assim, "
        } else {
            ""
        };
        let place = match place {
            Place::Folder => "nesta pasta, também no terminal",
            Place::User => "em todas as pastas, também no terminal",
            Place::Session => "só nesta conversa",
        };
        ("Permitir sempre", capital(&format!("{what}{place}")))
    };
    // De um comando, basta o que ele diz; das outras ferramentas, a regra inteira.
    let rules = always.rules.iter().map(|rule| {
        let command = ["Bash(", "PowerShell("]
            .iter()
            .find_map(|tool| rule.strip_prefix(tool));
        command
            .and_then(|rule| rule.strip_suffix(')'))
            .unwrap_or(rule)
            .to_owned()
    });
    Row {
        reply: Reply::Always,
        title,
        grants: rules
            .chain(always.folders.iter().chain(&always.sites).cloned())
            .map(|grant| reveal(&grant))
            .collect(),
        legend,
    }
}

fn capital(text: &str) -> String {
    let mut chars = text.chars();
    let first = chars.next().map(|c| c.to_uppercase().to_string());
    first.unwrap_or_default() + chars.as_str()
}

impl Conversation {
    pub fn deciding(&self) -> Option<&Permission> {
        self.permissions.front()
    }

    /// O pedido da frente, se ainda for este.
    fn asked(&mut self, id: &str) -> Option<&mut Permission> {
        self.permissions
            .front_mut()
            .filter(|permission| permission.id == id)
    }
}

impl State {
    /// O cartão recebe as teclas: há um pedido e nada escrito na mensagem.
    pub fn card_has_keys(&self) -> bool {
        self.current().is_some_and(|current| current.deciding().is_some()) && self.composing().text.is_empty()
    }

    fn front(&mut self) -> Option<&mut Permission> {
        self.current_mut()?.permissions.front_mut()
    }

    fn asked(&mut self, id: &str) -> Option<&mut Permission> {
        self.current_mut()?.asked(id)
    }

    pub fn decide(&mut self, id: &str, reply: Reply) -> Commands {
        let Some(conversation) = self.current_mut() else {
            return Vec::new();
        };
        let settled = conversation.front_since.elapsed() >= SETTLING;
        let Some(permission) = conversation.asked(id) else {
            return Vec::new();
        };
        let answer = match (reply, &permission.kind) {
            (Reply::Deny | Reply::Change, _) => Answer::Deny(clean(&permission.note)),
            _ if !settled => return Vec::new(),
            (Reply::Allow, _) => Answer::Allow,
            (Reply::Always, Kind::Action { place, .. }) => Answer::Always(*place),
            (Reply::ApproveEdits, _) => Answer::Approve(Mode::AcceptEdits),
            (Reply::ApproveAsking, _) => Answer::Approve(Mode::Manual),
            (Reply::Always, _) => return Vec::new(),
        };
        self.answer(answer)
    }

    /// Responde ao pedido da frente.
    fn answer(&mut self, answer: Answer) -> Commands {
        let Some(conversation) = self.current_mut() else {
            return Vec::new();
        };
        let Some(permission) = conversation.permissions.pop_front() else {
            return Vec::new();
        };
        conversation.front_since = Instant::now();
        let answers = match &answer {
            Answer::Answers(answers) => answers.clone(),
            _ => Answers::new(),
        };
        conversation.settle(&permission.call, answer.is_denied(), &answers);
        let response = Command::PermissionResponse {
            session_id: conversation.item.session_id.clone(),
            id: permission.id,
            answer,
        };
        if self.talk.is_some() {
            // O resto da pergunta não interessa mais.
            self.read_along();
        }
        vec![response]
    }

    /// Move o destaque do cartão. Em uma pergunta de escolha única, já escolhe.
    pub fn move_choice(&mut self, down: bool) {
        let Some(permission) = self.front() else {
            return;
        };
        let count = match &permission.kind {
            Kind::Questions(form) => form.current().options.len(),
            _ => permission.rows().len(),
        };
        if count == 0 {
            return;
        }
        let from = match &permission.kind {
            Kind::Questions(form) if !form.current().multiple => {
                form.current().options.iter().position(|option| option.chosen)
            }
            _ => permission.choice,
        };
        let to = match (from, down) {
            (None, true) => 0,
            (None, false) => count - 1,
            (Some(from), true) => (from + 1) % count,
            (Some(from), false) => (from + count - 1) % count,
        };
        match &mut permission.kind {
            Kind::Questions(form) if !form.current().multiple => form.current_mut().pick(to),
            _ => permission.choice = Some(to),
        }
    }

    /// Enter no cartão: vale a linha destacada e, sem nenhuma, não acontece nada.
    pub fn confirm(&mut self) -> Commands {
        let Some(permission) = self.front() else {
            return Vec::new();
        };
        let id = permission.id.clone();
        if matches!(permission.kind, Kind::Questions(_)) {
            return self.respond(&id);
        }
        let row = permission
            .choice
            .and_then(|choice| permission.rows().get(choice).cloned());
        row.map_or_else(Vec::new, |row| self.decide(&id, row.reply))
    }

    /// Espaço em uma pergunta de várias escolhas: marca ou desmarca a destacada.
    pub fn toggle_choice(&mut self) {
        if let Some(permission) = self.front()
            && let Some(choice) = permission.choice
            && let Kind::Questions(form) = &mut permission.kind
        {
            form.current_mut().pick(choice);
        }
    }

    pub fn pick(&mut self, id: &str, option: usize) {
        if let Some(permission) = self.asked(id)
            && let Kind::Questions(form) = &mut permission.kind
        {
            form.current_mut().pick(option);
        }
    }

    pub fn show_question(&mut self, id: &str, index: usize) {
        if let Some(permission) = self.asked(id)
            && let Kind::Questions(form) = &mut permission.kind
            && index < form.questions.len()
        {
            form.at = index;
            permission.choice = None;
        }
    }

    /// Passa à próxima pergunta sem resposta ou, com todas respondidas, entrega as respostas.
    pub fn respond(&mut self, id: &str) -> Commands {
        let Some(permission) = self.asked(id) else {
            return Vec::new();
        };
        let Kind::Questions(form) = &permission.kind else {
            return Vec::new();
        };
        if !form.current().is_answered() {
            return Vec::new();
        }
        if let Some(next) = form.unanswered() {
            self.show_question(id, next);
            return Vec::new();
        }
        let answers = form.questions.iter();
        let answers = answers.map(|question| (question.text.clone(), question.answer()));
        let answers = Answer::Answers(answers.collect());
        self.answer(answers)
    }

    /// Esc: recusa responder às perguntas. Uma ação ou um plano só são recusados pela linha deles.
    pub fn decline(&mut self) -> Commands {
        match self.front() {
            Some(permission) if matches!(permission.kind, Kind::Questions(_)) => {
                self.answer(Answer::Deny(String::new()))
            }
            _ => Vec::new(),
        }
    }

    /// O que foi escrito no cartão. Escrever o que fazer em vez da ação já destaca a recusa.
    pub fn write_note(&mut self, id: &str, text: String) {
        let Some(permission) = self.asked(id) else {
            return;
        };
        if let Kind::Questions(form) = &mut permission.kind {
            let question = form.current_mut();
            if question.other == text {
                return;
            }
            question.other = text;
            if !question.multiple && !question.other.trim().is_empty() {
                question
                    .options
                    .iter_mut()
                    .for_each(|option| option.chosen = false);
            }
            return;
        }
        if permission.note == text {
            return;
        }
        permission.note = text;
        let refusal = permission.rows().len() - 1;
        if !permission.note.trim().is_empty() {
            permission.choice = Some(refusal);
        } else if permission.choice == Some(refusal) {
            permission.choice = None;
        }
    }

    pub fn set_place(&mut self, id: &str, chosen: Place) {
        if let Some(permission) = self.asked(id)
            && let Kind::Action {
                always: Some(always),
                place,
            } = &mut permission.kind
            && always.places.contains(&chosen)
        {
            *place = chosen;
        }
    }

    // Modo

    /// O da conversa na tela ou o da próxima.
    pub fn shown_mode(&self) -> Mode {
        self.current().map_or(self.mode, |current| current.status.mode)
    }

    /// Os que o menu oferece. "Sem perguntas" também aparece se já estiver valendo.
    pub fn modes(&self) -> impl Iterator<Item = (Mode, &'static str, &'static str)> {
        let unasked = self.can_unask || self.shown_mode() == Mode::Unasked;
        MODES
            .into_iter()
            .filter(move |(mode, ..)| *mode != Mode::Unasked || unasked)
    }

    pub fn set_mode(&mut self, mode: Mode) -> Commands {
        if mode == Mode::Unasked && !self.can_unask {
            return Vec::new();
        }
        self.error = None;
        let Some(conversation) = self.current_mut() else {
            self.mode = mode;
            return Vec::new();
        };
        if conversation.status.mode == mode {
            return Vec::new();
        }
        conversation.status.mode = mode;
        let session_id = conversation.item.session_id.clone();
        if mode != Mode::Unasked {
            self.mode = mode;
        }
        vec![Command::SetMode { session_id, mode }]
    }

    /// Shift+Tab. Nunca chega a "Sem perguntas", que só vale com um clique no menu.
    pub fn next_mode(&mut self) -> Commands {
        let modes = [Mode::Manual, Mode::AcceptEdits, Mode::Plan, Mode::Auto];
        let shown = self.shown_mode();
        let at = modes.iter().position(|mode| *mode == shown);
        self.set_mode(at.map_or(Mode::Manual, |at| modes[(at + 1) % modes.len()]))
    }

    /// Mostra ou esconde "Sem perguntas". Ao esconder, quem estava nele volta a perguntar.
    pub fn allow_unasked(&mut self, allowed: bool) -> Commands {
        self.can_unask = allowed;
        if allowed {
            return Vec::new();
        }
        if self.mode == Mode::Unasked {
            self.mode = Mode::Manual;
        }
        let open = self.open.values_mut();
        let unasked = open.filter(|conversation| conversation.status.mode == Mode::Unasked);
        let back = unasked.map(|conversation| {
            conversation.status.mode = Mode::Manual;
            Command::SetMode {
                session_id: conversation.item.session_id.clone(),
                mode: Mode::Manual,
            }
        });
        back.collect()
    }
}
