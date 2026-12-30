//! Modo console: exercita o agente inteiro sem interface gráfica.

use crate::action::{self, Action};
use crate::diff::Kind;
use crate::protocol::{Command, Event, Provider};
use serde_json::Value;
use std::collections::VecDeque;
use std::io::{BufRead, Write};
use tokio::sync::mpsc;

const HELP: &str = "\
Comandos:
  /provedores            lista provedores e modelos
  /usar <id> [modelo]    inicia uma sessão com outro provedor ou modelo
  /parar                 interrompe a resposta atual
  /sair                  encerra
Qualquer outro texto é enviado ao agente.";

pub struct Options {
    pub work_dir: String,
    pub provider: Option<String>,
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
    providers: Vec<Provider>,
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
        providers: Vec::new(),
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
                print!("Permitir? (s/n) ");
                State::Permission
            }
            None => State::Waiting,
        };
    }

    fn start(&mut self, provider: String, model: String) {
        self.send(Command::StartSession {
            provider,
            model,
            work_dir: self.options.work_dir.clone(),
            effort: None,
        });
        self.state = State::Waiting;
    }

    /// Trata uma linha digitada. Retorna `false` para encerrar.
    fn line(&mut self, line: String) -> bool {
        let line = line.trim();
        if self.state == State::Permission {
            let allow = matches!(line.to_lowercase().as_str(), "s" | "sim");
            if let Some((id, ..)) = self.permissions.pop_front() {
                let session_id = self.session_id.clone();
                self.send(Command::PermissionResponse {
                    session_id,
                    id,
                    allow,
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
            Some("/provedores") => {
                self.send(Command::ListProviders);
                self.state = State::Waiting;
            }
            Some("/usar") => match words.next() {
                Some(id) => self.choose(Some(id.to_owned()), words.next().map(str::to_owned)),
                None => {
                    println!("Uso: /usar <id> [modelo]");
                    self.idle();
                }
            },
            Some(command) if command.starts_with('/') => {
                println!("Comando desconhecido: {command}\n{HELP}");
                self.idle();
            }
            Some(_) => {
                if self.session_id.is_empty() {
                    println!("Nenhuma sessão ativa. Use /usar <id> [modelo].");
                    self.idle();
                    return true;
                }
                let (session_id, text) = (self.session_id.clone(), line.to_owned());
                self.send(Command::UserMessage {
                    session_id,
                    text,
                    files: Vec::new(),
                });
                self.state = State::Waiting;
                self.in_turn = true;
            }
        }
        true
    }

    /// Sem id, usa o primeiro provedor com modelos; sem modelo, o primeiro dele.
    fn choose(&mut self, id: Option<String>, model: Option<String>) {
        let provider = match &id {
            Some(id) => self.providers.iter().find(|p| p.id == *id),
            None => self.providers.iter().find(|p| !p.models.is_empty()),
        };
        let model = model.or_else(|| Some(provider?.models.first()?.id.clone()));
        match (provider, model) {
            (Some(provider), Some(model)) => self.start(provider.id.clone(), model),
            (None, _) if id.is_some() => {
                println!("Provedor não encontrado. Veja /provedores.");
                self.idle();
            }
            _ => {
                println!("Nenhum modelo disponível; confira providers.json.");
                self.idle();
            }
        }
    }

    fn event(&mut self, event: Event) {
        match event {
            Event::Ready => self.send(Command::ListProviders),
            Event::Providers { items } => {
                for provider in &items {
                    let models = if provider.models.is_empty() {
                        "(nenhum modelo disponível)".to_owned()
                    } else {
                        let ids = provider.models.iter().map(|model| model.id.as_str());
                        ids.collect::<Vec<_>>().join(", ")
                    };
                    println!("  {} [{}]: {models}", provider.name, provider.id);
                }
                let first = self.providers.is_empty();
                self.providers = items;
                if first {
                    let (provider, model) = (self.options.provider.take(), self.options.model.take());
                    self.choose(provider, model);
                } else {
                    self.idle();
                }
            }
            Event::Session {
                session_id,
                provider,
                model,
            } => {
                println!("[sessão {session_id}: {provider} / {model}]");
                self.session_id = session_id;
                // O Claude reenvia `session` no primeiro turno, já ocupado: nesse
                // caso quem devolve o prompt é o turn_end.
                if !self.in_turn {
                    self.idle();
                }
            }
            Event::TextDelta { text, .. } => print!("{text}"),
            Event::ToolUse { name, input, .. } => {
                let action = action::describe(&name, &input, &self.options.work_dir);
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
            | Event::Library { .. }
            | Event::ServerChecked { .. }
            | Event::Imports { .. }
            | Event::Offers { .. }
            | Event::Review { .. }
            | Event::AddFailed { .. }
            | Event::Installed { .. }
            | Event::History { .. }
            | Event::Status { .. }
            | Event::Limits { .. }
            | Event::Exited => {}
        }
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
