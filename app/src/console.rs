//! Modo console: exercita o agente inteiro sem interface gráfica.

use crate::action::{self, Action};
use crate::agent::uuid;
use crate::diff::Kind;
use crate::protocol::{Answer, Command, Event, Mode, PLAN, QUESTIONS};
use serde_json::Value;
use std::collections::VecDeque;
use std::io::{BufRead, Write};
use tokio::sync::mpsc;

const HELP: &str = "\
Comandos:
  /modelos          lista os modelos
  /usar <modelo>    inicia uma sessão com outro modelo
  /parar            interrompe a resposta atual
  /sair             encerra
Qualquer outro texto é enviado ao agente.";

pub struct Options {
    pub work_dir: String,
    pub model: Option<String>,
}

#[derive(PartialEq)]
enum State {
    /// Esperando o agente; as linhas digitadas ficam na fila.
    Waiting,
    Idle,
    /// Esperando o usuário responder ao primeiro pedido da fila.
    Permission,
}

struct Console {
    tx: mpsc::UnboundedSender<Command>,
    options: Options,
    models: Vec<String>,
    state: State,
    in_turn: bool,
    /// Conversa em uso; vazia até a primeira sessão.
    session_id: String,
    /// O agente pode abrir vários pedidos de uma vez.
    permissions: VecDeque<(String, String, Value)>,
}

pub async fn run(
    tx: mpsc::UnboundedSender<Command>,
    mut rx: mpsc::UnboundedReceiver<Event>,
    options: Options,
) {
    let mut lines = read_stdin();
    let mut queue = VecDeque::new();
    let mut stdin_open = true;
    let mut console = Console {
        tx,
        options,
        models: Vec::new(),
        state: State::Waiting,
        in_turn: false,
        session_id: String::new(),
        permissions: VecDeque::new(),
    };
    println!("SharkAgent, modo console. Digite /ajuda para ver os comandos.");

    loop {
        while console.state != State::Waiting {
            match queue.pop_front() {
                Some(line) => {
                    if !console.line(line) {
                        return;
                    }
                }
                None if stdin_open => break,
                None => return, // entrada redirecionada chegou ao fim
            }
        }
        _ = std::io::stdout().flush();

        tokio::select! {
            event = rx.recv() => match event {
                None | Some(Event::Exited) => {
                    eprintln!("\n[o agente encerrou]");
                    return;
                }
                Some(event) => console.event(event),
            },
            line = lines.recv(), if stdin_open => match line {
                None => stdin_open = false,
                // Estes dois valem mesmo no meio de uma resposta.
                Some(line) if line.trim() == "/parar" => console.send(Command::Interrupt { session_id: console.session_id.clone() }),
                Some(line) if line.trim() == "/sair" => return,
                Some(line) => queue.push_back(line),
            },
        }
    }
}

/// Lê em uma thread comum: a leitura de stdin do tokio impediria o app de sair.
fn read_stdin() -> mpsc::UnboundedReceiver<String> {
    let (tx, rx) = mpsc::unbounded_channel();
    std::thread::spawn(move || {
        for line in std::io::stdin().lock().lines() {
            let Ok(line) = line else { break };
            if tx.send(line).is_err() {
                break;
            }
        }
    });
    rx
}

impl Console {
    fn send(&self, message: Command) {
        _ = self.tx.send(message);
    }

    fn idle(&mut self) {
        self.state = State::Idle;
        print!("\nvocê> ");
    }

    fn ask_permission(&mut self) {
        self.state = match self.permissions.front() {
            Some((_, tool, input)) => {
                print_request(&action::describe(tool, input, &self.options.work_dir));
                match tool.as_str() {
                    QUESTIONS => print!("Respostas, separadas por \"|\" (vazio não responde): "),
                    _ => print!("Permitir? (s/n, ou o que fazer em vez disso) "),
                }
                State::Permission
            }
            None => State::Waiting,
        };
    }

    fn start(&mut self, model: String) {
        self.send(Command::StartSession {
            model,
            work_dir: self.options.work_dir.clone(),
            effort: None,
            mode: Mode::Manual,
            style: None,
            fast: false,
            apart: false,
        });
        self.state = State::Waiting;
    }

    /// Trata uma linha digitada. Retorna `false` para encerrar.
    fn line(&mut self, line: String) -> bool {
        let line = line.trim();
        if self.state == State::Permission {
            if let Some((id, tool, input)) = self.permissions.pop_front() {
                let answer = answer(line, &tool, &input);
                let session_id = self.session_id.clone();
                self.send(Command::PermissionResponse {
                    session_id,
                    id,
                    answer,
                });
            }
            self.ask_permission();
            return true;
        }
        let mut words = line.split_whitespace();
        match words.next() {
            None => self.idle(),
            Some("/sair") => return false,
            Some("/ajuda") => {
                println!("{HELP}");
                self.idle();
            }
            Some("/modelos") => {
                self.send(Command::CheckAccount);
                self.state = State::Waiting;
            }
            Some("/usar") => match words.next() {
                Some(model) => self.start(model.to_owned()),
                None => {
                    println!("Uso: /usar <modelo>");
                    self.idle();
                }
            },
            Some(command) if command.starts_with('/') => {
                println!("Comando desconhecido: {command}\n{HELP}");
                self.idle();
            }
            Some(_) => {
                if self.session_id.is_empty() {
                    println!("Nenhuma sessão ativa. Use /usar <modelo>.");
                    self.idle();
                    return true;
                }
                let (session_id, text) = (self.session_id.clone(), line.to_owned());
                self.send(Command::UserMessage {
                    session_id,
                    id: uuid(),
                    text,
                    files: Vec::new(),
                });
                self.state = State::Waiting;
                self.in_turn = true;
            }
        }
        true
    }

    fn event(&mut self, event: Event) {
        match event {
            Event::Ready => self.send(Command::CheckAccount),
            Event::Account { account } => {
                let ids = account.models.into_iter().map(|model| model.id);
                let first = self.models.is_empty();
                self.models = ids.collect();
                match &account.problem {
                    Some(problem) => println!("Claude indisponível: {problem}"),
                    None => println!("Modelos: {}", self.models.join(", ")),
                }
                let model = self.options.model.take().or(self.models.first().cloned());
                match model.filter(|_| first && account.problem.is_none()) {
                    Some(model) => self.start(model),
                    None => self.idle(),
                }
            }
            Event::Session { session_id, model } => {
                println!("[sessão {session_id}: {model}]");
                self.session_id = session_id;
                // O Claude reenvia `session` no primeiro turno, já ocupado: nesse
                // caso quem devolve o prompt é o turn_end.
                if !self.in_turn {
                    self.idle();
                }
            }
            Event::TextDelta { text, .. } => print!("{text}"),
            Event::Notice { text, .. } => println!("\n{text}"),
            Event::ToolUse { call, .. } => {
                let action = action::describe(&call.name, &call.input, &self.options.work_dir);
                println!("\n[{} {}]", action.verb, action.target);
            }
            Event::PermissionRequest { id, tool, input, .. } => {
                self.permissions.push_back((id, tool, input));
                if self.state != State::Permission {
                    self.ask_permission();
                }
            }
            Event::PermissionClosed { id, .. } => {
                let asked = self.permissions.front().is_some_and(|(asked, ..)| *asked == id);
                self.permissions.retain(|(waiting, ..)| *waiting != id);
                if asked {
                    println!("\n[o pedido não vale mais]");
                    self.ask_permission();
                }
            }
            Event::TurnEnd { ok, .. } => {
                if !ok {
                    print!("\n[turno não concluído]");
                }
                println!();
                self.in_turn = false;
                self.permissions.clear();
                self.idle();
            }
            Event::Error { message, .. } | Event::StartFailed { message } => {
                eprintln!("\n[erro] {message}");
                if !self.in_turn {
                    self.idle();
                }
            }
            Event::Conversations { .. }
            | Event::Extensions { .. }
            | Event::Servers { .. }
            | Event::Rules { .. }
            | Event::Memory { .. }
            | Event::Old { .. }
            | Event::Setup { .. }
            | Event::Store { .. }
            | Event::Extended { .. }
            | Event::Offers { .. }
            | Event::Review { .. }
            | Event::AddFailed { .. }
            | Event::Installed { .. }
            | Event::History { .. }
            | Event::Status { .. }
            | Event::Limits { .. }
            | Event::Catalog { .. }
            | Event::Files { .. }
            | Event::Folder { .. }
            | Event::Forked { .. }
            | Event::Exported { .. }
            | Event::Thinking { .. }
            | Event::ToolResult { .. }
            | Event::Inside { .. }
            | Event::Helper { .. }
            | Event::Task { .. }
            | Event::Reading { .. }
            | Event::Withdrawn { .. }
            | Event::Page { .. }
            | Event::Back { .. }
            | Event::WentBack { .. }
            | Event::Context { .. }
            | Event::Changes { .. }
            | Event::Copied { .. }
            | Event::CopyKept { .. }
            | Event::Exited => {}
        }
    }
}

/// O que a linha digitada responde ao pedido. Só um sim claro permite.
fn answer(line: &str, tool: &str, input: &Value) -> Answer {
    if tool == QUESTIONS {
        let asked = input["questions"].as_array().into_iter().flatten();
        let asked = asked.filter_map(|question| question["question"].as_str());
        let answers = asked.zip(line.split('|').map(str::trim));
        let answers = answers.map(|(question, answer)| (question.to_owned(), answer.to_owned()));
        return if line.is_empty() {
            Answer::Deny(String::new())
        } else {
            Answer::Answers(answers.collect())
        };
    }
    match line.to_lowercase().as_str() {
        "s" | "sim" if tool == PLAN => Answer::Approve(Mode::Manual),
        "s" | "sim" => Answer::Allow,
        "" | "n" | "não" | "nao" => Answer::Deny(String::new()),
        _ => Answer::Deny(line.to_owned()),
    }
}

fn print_request(action: &Action) {
    println!("\n--- {} {} ---", action.verb, action.target);
    if let Some(command) = &action.command {
        println!("{command}");
    }
    for block in &action.change {
        let mark = match block.kind {
            Kind::Same => ' ',
            Kind::Removed => '-',
            Kind::Added => '+',
        };
        for line in block.text.split('\n') {
            println!("{mark} {line}");
        }
    }
    if !action.details.is_empty() {
        println!("{}", action.details);
    }
}
