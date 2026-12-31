//! Claude pelo Claude Code instalado na máquina: ferramentas, sessões, permissões e
//! configurações são as dele, com o CLAUDE.md, os hooks, as skills, os plugins e os servidores
//! do usuário. O que vem na pasta de trabalho só é usado se o usuário confia nela; veja `trust`.
//!
//! Quem fala com ele é o Agent SDK, do outro lado da ponte; veja `bridge`. Aqui as
//! mensagens do SDK viram eventos.

use super::asks;
use super::attach::Attachments;
use super::bridge::{Chat, Incoming, Link};
use super::browser::{self, Act, Browser};
use super::config::{Account, Paths};
use super::events::{AgentEvent, Emit, PermissionGate, Request, now};
use super::log::log;
use super::sessions::{COMPACTED, is_interrupted, output};
use super::{servers, trust};
use crate::protocol::{
    self, AgentItem, Answer, BackFiles, Call, Catalog, CommandItem, Context as Usage, HistoryEntry, Limit,
    Mode, ModelItem, Origin, PageReply, Place, RETRYING, Server, ServerStage, Setup, Status, Step, Task,
    TaskStage, Tune,
};
use anyhow::{Context, Result, bail, ensure};
use serde_json::{Value, json};
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::time::{Duration, Instant};
use tokio::sync::{mpsc, watch};
use tokio::task::AbortHandle;

const START_TIMEOUT: Duration = Duration::from_secs(60);
/// O SDK dá uns dois segundos para o Claude Code sair sozinho, e depois o encerra.
const EXIT_TIMEOUT: Duration = Duration::from_secs(3);
/// Quanto esperar o fim de uma resposta interrompida, que costuma ser imediato.
const STOP_TIMEOUT: Duration = Duration::from_secs(5);
const CONSULT_TIMEOUT: Duration = Duration::from_secs(20);
/// Um servidor pode baixar um programa na primeira vez.
const SERVERS_TIMEOUT: Duration = Duration::from_secs(30);
const SERVERS_PAUSE: Duration = Duration::from_millis(400);
/// Como o Claude Code chama o modelo padrão da conta.
pub const DEFAULT_MODEL: &str = "default";
/// O "modelo" do que o próprio Claude Code escreve, e o que ele escreve quando não há resposta.
pub const MADE_UP: &str = "<synthetic>";
pub const NOTHING: &str = "No response requested.";
/// A mais antiga com que o app foi feito para funcionar.
const OLDEST: [u32; 3] = [2, 1, 261];
const MISSING: &str = "o Claude Code não foi encontrado; instale-o em Ajustes › Conta";
const SIGNED_OUT: &str = "o Claude Code está sem uma conta; entre nela em Ajustes › Conta, ou com \"claude auth login\" no terminal";

fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(PoisonError::into_inner)
}

pub struct SessionConfig {
    pub account: Account,
    /// Vazio: o que o Claude Code escolher.
    pub model: String,
    pub work_dir: PathBuf,
    pub session_id: String,
    /// O Claude Code já conhece a conversa.
    pub resume: bool,
    /// A última mensagem que vale, se o usuário voltou a conversa.
    pub at: Option<String>,
    /// O último conhecido; o esforço e o modo são os que a conversa deve usar.
    pub status: Status,
    pub paths: Paths,
}

/// Uma conversa com o Claude.
pub struct Claude {
    emit: Emit,
    permissions: PermissionGate,
    chat: Chat,
    browser: Browser,
    /// As ações do navegador em andamento, pelo pedido da ponte, e o subagente de cada uma.
    browsing: Mutex<HashMap<String, (AbortHandle, Option<String>)>>,
    /// De cada ação que um subagente pediu, qual é ele.
    helpers: Mutex<HashMap<String, String>>,
    ended: watch::Receiver<bool>,
    paths: Paths,
    work_dir: PathBuf,
    /// O usuário confiava na pasta quando a conversa abriu.
    trusted: bool,
    /// O processo foi aberto podendo passar para "Sem perguntas".
    can_unask: bool,
    state: Mutex<State>,
}

struct State {
    /// O Claude Code já conhece a conversa; antes disso, não há o que retomar.
    begun: bool,
    model: String,
    busy: bool,
    /// Quantas respostas já começaram.
    turn: u64,
    interrupted: bool,
    /// Mensagens entregues que o Claude ainda não leu.
    waiting: Vec<String>,
    /// A que começou esta resposta, até o Claude Code dizer que a leu.
    unconfirmed: Option<String>,
    /// Desde quando ele pensa, e se já disse algo do que pensou.
    thinking: Option<(Instant, bool)>,
    tasks: Vec<Task>,
    /// As que terminaram em segundo plano depois da última mensagem.
    finished: Vec<String>,
    /// O usuário fechou a conversa; o fim dela não é um erro.
    leaving: bool,
    status: Status,
    /// Nome de cada modelo e se aceita esforço, pelo identificador.
    models: HashMap<String, (String, bool)>,
    catalog: Catalog,
}

/// O instalador oficial não põe o `claude` no PATH de processos já abertos, então
/// a pasta dele também é conferida.
fn find_claude() -> Result<PathBuf> {
    let path = std::env::var_os("PATH").unwrap_or_default();
    let mut folders: Vec<PathBuf> = std::env::split_paths(&path).collect();
    if let Some(home) = std::env::var_os("USERPROFILE").or_else(|| std::env::var_os("HOME")) {
        folders.push(PathBuf::from(home).join(".local").join("bin"));
    }
    folders
        .iter()
        .find_map(|folder| program_in(folder))
        .context(MISSING)
}

/// O programa do Claude Code que o app usa.
pub fn program(paths: &Paths) -> Result<PathBuf> {
    let program = paths.program.clone().map_or_else(find_claude, Ok)?;
    // Nos testes, um nome solto escolhe o problema.
    ensure!(program.is_relative() || program.is_file(), MISSING);
    Ok(program)
}

/// O app usa funções que as versões mais antigas não têm.
pub fn is_outdated(version: &str) -> bool {
    let mut numbers = version.split('.').map_while(|number| number.parse::<u32>().ok());
    match (numbers.next(), numbers.next(), numbers.next()) {
        (Some(a), Some(b), Some(c)) => [a, b, c] < OLDEST,
        _ => false,
    }
}

/// O que falta, em uma frase; nada, se está tudo pronto.
pub fn missing(setup: &Setup) -> Option<String> {
    let Some(version) = &setup.version else {
        return Some(MISSING.to_owned());
    };
    if setup.outdated {
        return Some(outdated(version));
    }
    if let Step::Failed(reason) = &setup.bridge {
        return Some(reason.clone());
    }
    (!setup.has_account()).then(|| SIGNED_OUT.to_owned())
}

fn outdated(version: &str) -> String {
    format!(
        "o Claude Code {version} é antigo demais; atualize-o em Ajustes › Conta, ou com \"claude update\" no terminal"
    )
}

fn program_in(folder: &Path) -> Option<PathBuf> {
    let file = |name: &str| Some(folder.join(name)).filter(|file| file.is_file());
    if !cfg!(windows) {
        return file("claude");
    }
    // Instalado pelo npm, o `claude.cmd` só chama este outro, e o SDK não abre um .cmd.
    let behind = || {
        file("claude.cmd")?;
        file("node_modules/@anthropic-ai/claude-code/bin/claude.exe")
    };
    file("claude.exe").or_else(behind)
}

/// As opções comuns a tudo que se pede ao SDK.
fn options(program: Option<&PathBuf>, work_dir: &Path) -> Result<Value> {
    let program = program.map_or_else(find_claude, |program| Ok(program.clone()))?;
    Ok(json!({
        "pathToClaudeCodeExecutable": program,
        "cwd": work_dir,
        "settingSources": ["user"],
        // Pela entrada do processo: na linha de comando, tudo isto ficaria à vista de outros
        // programas e poderia não caber.
        "settingsDelivery": "initialize",
        "pluginDelivery": "initialize",
    }))
}

/// O mesmo, com o que a pasta traz, se o usuário confia nela.
fn folder_options(paths: &Paths, work_dir: &Path, trusted: bool) -> Result<Value> {
    let mut options = options(paths.program.as_ref(), work_dir)?;
    if trusted {
        options["settingSources"] = json!(["user", "project", "local"]);
    }
    // O usuário já viu os servidores da pasta ao dizer que confia nela.
    options["settings"] = json!({ "enableAllProjectMcpServers": trusted });
    Ok(options)
}

/// O que impede de usar este Claude Code, dito antes de o usuário mandar uma mensagem.
fn check(started: &Value, has_key: bool) -> Result<()> {
    let version = started["claude_code_version"].as_str().unwrap_or_default();
    ensure!(!is_outdated(version), outdated(version));
    ensure!(!is_signed_out(&started["account"]) || has_key, SIGNED_OUT);
    Ok(())
}

fn is_signed_out(account: &Value) -> bool {
    account["tokenSource"] == "none" && account["apiKeySource"].is_null()
}

impl Claude {
    /// Abre a conversa e emite `Session`.
    pub async fn start(config: SessionConfig, link: &Link, emit: Emit) -> Result<Arc<Self>> {
        let trusted = trust::is_trusted(&config.paths, &config.work_dir);
        let mut options = folder_options(&config.paths, &config.work_dir, trusted)?;
        options["includePartialMessages"] = true.into();
        // Sem isto, o raciocínio viria vazio; quem o desligou continua sem ele.
        options["settings"]["showThinkingSummaries"] = true.into();
        options["forwardSubagentText"] = true.into();
        // Dá para parar uma tarefa de cada vez: assim, interromper a resposta não as encerra.
        options["perTaskStopAffordance"] = true.into();
        // Explícito: sem isto, valeria o modo padrão do usuário (que pode ser "auto").
        options["permissionMode"] = json!(config.status.mode);
        let can_unask = config.status.mode == Mode::Unasked;
        if can_unask {
            options["allowDangerouslySkipPermissions"] = true.into();
        }
        options[if config.resume { "resume" } else { "sessionId" }] = config.session_id.as_str().into();
        if let Some(at) = &config.at {
            options["resumeSessionAt"] = at.as_str().into();
        }
        // Guarda os arquivos como estavam antes de cada mensagem, para dar para voltar.
        options["enableFileCheckpointing"] = true.into();
        options["systemPrompt"] = json!({ "type": "preset", "preset": "claude_code" });
        if !config.model.is_empty() && config.model != DEFAULT_MODEL {
            options["model"] = config.model.as_str().into();
        }
        if let Some(effort) = &config.status.effort {
            options["effort"] = effort.as_str().into();
        }
        if let Some(style) = &config.status.style {
            options["settings"]["outputStyle"] = style.as_str().into();
        }
        if config.status.fast {
            options["settings"]["fastMode"] = true.into();
        }

        let tools = config.paths.window.then(browser::tools);
        let opening = link.open(options, config.account.api_key.as_deref(), tools);
        let (chat, incoming, started) = tokio::time::timeout(START_TIMEOUT, opening)
            .await
            .context("o Claude Code não respondeu ao iniciar")?
            .context("o Claude Code não abriu")?;
        check(&started, config.account.api_key.is_some())?;
        let (end, ended) = watch::channel(false);
        let this = Arc::new(Self {
            permissions: PermissionGate::new(Arc::clone(&emit)),
            browser: Browser::new(Arc::clone(&emit)),
            browsing: Mutex::default(),
            helpers: Mutex::default(),
            emit,
            chat,
            ended,
            paths: config.paths,
            work_dir: config.work_dir,
            trusted,
            can_unask,
            state: Mutex::new(State {
                begun: config.resume,
                model: config.model,
                busy: false,
                turn: 0,
                interrupted: false,
                waiting: Vec::new(),
                unconfirmed: None,
                thinking: None,
                tasks: Vec::new(),
                finished: Vec::new(),
                leaving: false,
                status: config.status,
                models: names(&started),
                catalog: read_catalog(&started),
            }),
        });
        tokio::spawn(Arc::clone(&this).read(incoming, end));
        this.announce();
        let catalog = this.state().catalog.clone();
        (this.emit)(AgentEvent::Catalog(catalog));
        this.ask_status();
        this.ask_limits();
        Ok(this)
    }

    fn state(&self) -> MutexGuard<'_, State> {
        self.state.lock().unwrap_or_else(PoisonError::into_inner)
    }

    fn ask_status(self: &Arc<Self>) {
        let this = Arc::clone(self);
        tokio::spawn(async move { this.read_status().await });
    }

    /// Pergunta o que está valendo, do modelo ao estilo. Não usa o modelo.
    async fn read_status(&self) {
        let Ok(answer) = self.chat.call("settings", json!([])).await else {
            return;
        };
        let (applied, settings) = (&answer["applied"], &answer["effective"]);
        let model = applied["model"].as_str().unwrap_or_default();
        self.change_status(|state| {
            let (name, thinks) = state.models.get(model).cloned().unwrap_or((String::new(), true));
            state.status.model = name;
            // O Claude Code informa um esforço até para os modelos que o ignoram.
            let effort = applied["effort"].as_str().filter(|_| thinks);
            state.status.effort = effort.map(str::to_owned);
            state.status.style = settings["outputStyle"].as_str().map(str::to_owned);
            state.status.fast = settings["fastMode"] == true;
        });
    }

    fn ask_limits(self: &Arc<Self>) {
        let this = Arc::clone(self);
        tokio::spawn(async move {
            if let Ok(usage) = this.chat.call("usage", usage()).await {
                (this.emit)(AgentEvent::Limits(read_limits(&usage)));
            }
        });
    }

    fn change_status(&self, change: impl FnOnce(&mut State)) {
        let status = {
            let mut state = self.state();
            let before = state.status.clone();
            change(&mut state);
            (state.status != before).then(|| state.status.clone())
        };
        if let Some(status) = status {
            (self.emit)(AgentEvent::Status(status));
        }
    }

    /// A regra que vai ser gravada na pasta passa a ser algo que ela traz. Se o usuário já confia
    /// no que há ali agora, isso não é motivo para perguntar.
    fn keep_trust(&self) {
        let folder = &self.work_dir;
        if trust::is_trusted(&self.paths, folder)
            && let Err(error) = trust::answer(&self.paths, folder, true)
        {
            log(format!("{error:#}"));
        }
    }

    /// Guarda o modo que o Claude Code diz estar valendo; um que o app não conhece é ignorado.
    fn set_known_mode(&self, mode: &Value) {
        if let Ok(mode) = serde_json::from_value(mode.clone()) {
            self.change_status(|state| state.status.mode = mode);
        }
    }

    fn announce(&self) {
        let model = self.state().model.clone();
        (self.emit)(AgentEvent::Session { model });
    }

    fn fail(&self, message: String) {
        (self.emit)(AgentEvent::Error(message));
        self.end_turn(false);
    }

    fn end_turn(&self, ok: bool) {
        if !std::mem::take(&mut self.state().busy) {
            return;
        }
        // Um subagente que a resposta esperava não passa dela, mesmo que o fim dele não tenha vindo:
        // a conversa ficaria ocupada para sempre.
        let left: Vec<_> = {
            let state = self.state();
            let left = state
                .tasks
                .iter()
                .filter(|task| task.is_running() && !task.background);
            left.map(|task| task.id.clone()).collect()
        };
        for id in left {
            self.change_task(&id, |task| task.stage = TaskStage::Stopped);
        }
        (self.emit)(AgentEvent::TurnEnd { ok });
    }

    async fn read(
        self: Arc<Self>,
        mut incoming: mpsc::UnboundedReceiver<Incoming>,
        end: watch::Sender<bool>,
    ) {
        let mut reason = None;
        while let Some(message) = incoming.recv().await {
            match message {
                Incoming::Message(message) => self.handle(message),
                Incoming::Ask {
                    id,
                    tool,
                    input,
                    details,
                } => self.decide(id, tool, input, details),
                // O Claude desistiu do pedido, por exemplo porque um hook respondeu antes.
                Incoming::AskClosed(id) => self.permissions.withdraw(&id),
                Incoming::Use {
                    id,
                    name,
                    input,
                    action,
                } => self.browse(id, name, input, action),
                Incoming::UseClosed(id) => self.stop_browsing(|other, _| other == id),
                Incoming::Closed(why) => {
                    reason = why;
                    break;
                }
            }
        }
        end.send_replace(true);
        self.stop_browsing(|_, _| true);
        self.permissions.deny_all();
        let (busy, leaving, unread, tasks) = {
            let mut state = self.state();
            let unread = std::mem::take(&mut state.waiting);
            let tasks = state.tasks.iter().filter(|task| task.is_running());
            let tasks: Vec<_> = tasks.map(|task| task.id.clone()).collect();
            (state.busy, state.leaving, unread, tasks)
        };
        for id in unread {
            (self.emit)(AgentEvent::Withdrawn(id));
        }
        for id in tasks {
            self.change_task(&id, |task| task.stage = TaskStage::Stopped);
        }
        if busy && !leaving {
            let detail = reason.map(|reason| format!(" ({reason})")).unwrap_or_default();
            self.fail(format!(
                "o Claude Code encerrou no meio da resposta{detail}; envie outra mensagem para continuar"
            ));
        }
        self.end_turn(false);
    }

    fn handle(self: &Arc<Self>, mut message: Value) {
        match message["type"].as_str().unwrap_or_default() {
            "system" if message["subtype"] == "init" => {
                self.set_known_mode(&message["permissionMode"]);
                let model = message["model"].as_str().unwrap_or_default();
                // Ninguém pediu esta: algo em segundo plano terminou, e o Claude vai responder.
                if !self.state().busy {
                    self.answer_alone();
                }
                let mut state = self.state();
                state.begun = true;
                // Só aqui se sabe o modelo real por trás de "default", "opus" etc.
                if !model.is_empty() && state.model != model {
                    state.model = model.to_owned();
                    drop(state);
                    self.announce();
                    self.ask_status();
                }
            }
            // O próprio Claude também muda o modo, como ao entrar em um plano.
            "system" if message["subtype"] == "status" => self.set_known_mode(&message["permissionMode"]),
            "system" if message["subtype"] == "compact_boundary" => {
                (self.emit)(AgentEvent::Notice(COMPACTED.into()));
            }
            "system" if message["subtype"] == "api_retry" => {
                (self.emit)(AgentEvent::Notice(retrying(&message)));
            }
            "system" if message["subtype"] == "commands_changed" => {
                let commands = read_commands(&message["commands"]);
                let mut state = self.state();
                if state.catalog.commands != commands {
                    state.catalog.commands = commands;
                    let catalog = state.catalog.clone();
                    drop(state);
                    (self.emit)(AgentEvent::Catalog(catalog));
                }
            }
            "system" => self.follow_task(&message),
            "command_lifecycle" => {
                let id = message["command_uuid"].as_str().unwrap_or_default();
                match message["state"].as_str() {
                    Some("started") => self.start_reading(id),
                    Some("cancelled") if self.leave_queue(id) => {
                        (self.emit)(AgentEvent::Withdrawn(id.to_owned()));
                    }
                    // Parou antes de o Claude começar a ler: não haverá um "result".
                    Some("cancelled") if self.confirm(id) => self.end_turn(false),
                    _ => {}
                }
            }
            // O que um subagente escreve chega inteiro, em "assistant".
            "stream_event" if message["parent_tool_use_id"].is_null() => self.stream(&message["event"]),
            "user" => self.take_results(&message),
            "assistant" => {
                if message["error"] == "authentication_failed" {
                    return self.fail(SIGNED_OUT.into());
                }
                // O texto já chegou via stream_event, menos o que o próprio Claude Code escreve,
                // como a resposta de um comando.
                let parent = message["parent_tool_use_id"].as_str().map(str::to_owned);
                let printed =
                    message["message"]["model"] == MADE_UP && message["error"].is_null() && parent.is_none();
                for block in message["message"]["content"].as_array_mut().into_iter().flatten() {
                    if printed && let Some(text) = block["text"].as_str().filter(|text| *text != NOTHING) {
                        (self.emit)(AgentEvent::TextDelta(text.to_owned()));
                    }
                    let entry = match block["type"].as_str().unwrap_or_default() {
                        "tool_use" => HistoryEntry::Tool(Call {
                            id: text(&block["id"]),
                            name: text(&block["name"]),
                            input: block["input"].take(),
                            ..Call::default()
                        }),
                        "text" if parent.is_some() => HistoryEntry::Agent {
                            text: text(&block["text"]),
                        },
                        _ => continue,
                    };
                    match (&parent, entry) {
                        (Some(call), entry) => (self.emit)(AgentEvent::Inside {
                            call: call.clone(),
                            entry,
                        }),
                        (None, HistoryEntry::Tool(call)) => (self.emit)(AgentEvent::ToolUse(call)),
                        _ => {}
                    }
                }
            }
            "result" => {
                // Se o Claude Code não disse antes que as leu.
                for id in message["user_message_uuids"].as_array().into_iter().flatten() {
                    self.begin_queued(id.as_str().unwrap_or_default());
                }
                let ok = message["subtype"] == "success" && message["is_error"] != true;
                let (busy, interrupted) = {
                    let state = self.state();
                    (state.busy, state.interrupted)
                };
                if !ok && busy && !interrupted {
                    (self.emit)(AgentEvent::Error(result_error(&message)));
                }
                self.ask_limits();
                self.end_turn(ok);
            }
            _ => {}
        }
    }

    fn stream(&self, event: &Value) {
        let delta = &event["delta"];
        let kind = event["type"].as_str().unwrap_or_default();
        if delta["type"] == "text_delta"
            && let Some(text) = delta["text"].as_str()
        {
            (self.emit)(AgentEvent::TextDelta(text.to_owned()));
        } else if kind == "content_block_start" && event["content_block"]["type"] == "thinking" {
            self.state().thinking = Some((Instant::now(), false));
        } else if let Some(text) = delta["thinking"].as_str().filter(|text| !text.is_empty()) {
            if let Some((_, said)) = &mut self.state().thinking {
                *said = true;
            }
            (self.emit)(AgentEvent::Thinking {
                text: text.to_owned(),
                seconds: None,
            });
        } else if kind == "content_block_stop" {
            let thought = self.state().thinking.take();
            // Alguns modelos não contam o que pensaram.
            if let Some((since, true)) = thought {
                (self.emit)(AgentEvent::Thinking {
                    text: String::new(),
                    seconds: Some(since.elapsed().as_secs().max(1)),
                });
            }
        }
    }

    /// O que as ações devolveram.
    fn take_results(&self, message: &Value) {
        for block in message["message"]["content"].as_array().into_iter().flatten() {
            let Some(id) = block["tool_use_id"].as_str() else {
                continue;
            };
            let failed = block["is_error"] == true;
            // Um subagente que a resposta esperava; o que está em segundo plano só começou.
            if message["tool_use_result"]["isAsync"] != true {
                let task = self.state().tasks.iter().find(|task| task.call == id).cloned();
                if let Some(task) = task.filter(|task| !task.background) {
                    let stage = match failed {
                        true if is_interrupted(&block["content"]) => TaskStage::Stopped,
                        true => TaskStage::Failed,
                        false => TaskStage::Done,
                    };
                    self.change_task(&task.id, |task| task.stage = stage);
                }
            }
            (self.emit)(AgentEvent::ToolResult {
                id: id.to_owned(),
                output: output(&block["content"]),
                failed,
            });
        }
    }

    /// Mantém `State::tasks` em dia com os avisos do Claude Code.
    fn follow_task(&self, message: &Value) {
        let id = message["task_id"].as_str().unwrap_or_default();
        let ended = |status: &Value| match status.as_str()? {
            "completed" => Some(TaskStage::Done),
            "failed" => Some(TaskStage::Failed),
            "killed" | "stopped" => Some(TaskStage::Stopped),
            _ => None,
        };
        match message["subtype"].as_str().unwrap_or_default() {
            // As "ambient" são do próprio Claude Code, e não um trabalho pedido.
            "task_started" if message["ambient"] != true && message["skip_transcript"] != true => {
                let task = Task {
                    id: id.to_owned(),
                    call: text(&message["tool_use_id"]),
                    helper: message["task_type"] == "local_agent",
                    name: text(&message["description"]),
                    background: message["is_backgrounded"] == true,
                    started: now(),
                    ..Task::default()
                };
                task.clone().keep(&mut self.state().tasks);
                self.show_task(&task);
            }
            "task_progress" => self.change_task(id, |task| {
                task.actions = message["usage"]["tool_uses"].as_u64().unwrap_or(task.actions);
            }),
            "task_updated" => {
                let patch = &message["patch"];
                self.change_task(id, |task| {
                    task.background |= patch["is_backgrounded"] == true;
                    task.stage = ended(&patch["status"]).unwrap_or(task.stage);
                });
            }
            "task_notification" => self.change_task(id, |task| {
                task.actions = message["usage"]["tool_uses"].as_u64().unwrap_or(task.actions);
                task.stage = ended(&message["status"]).unwrap_or(task.stage);
            }),
            _ => {}
        }
    }

    fn change_task(&self, id: &str, change: impl FnOnce(&mut Task)) {
        let task = {
            let mut state = self.state();
            let state = &mut *state;
            let Some(task) = state.tasks.iter_mut().find(|task| task.id == id) else {
                return;
            };
            let before = task.clone();
            change(task);
            if *task == before {
                return;
            }
            if before.is_running() && !task.is_running() {
                task.ended = Some(now());
                if task.background && task.stage != TaskStage::Stopped {
                    state.finished.push(task.name.clone());
                }
            }
            task.clone()
        };
        self.show_task(&task);
    }

    /// Um comando que a resposta espera já aparece nela, como ação.
    fn show_task(&self, task: &Task) {
        if task.helper || task.background {
            (self.emit)(AgentEvent::Task(task.clone()));
        }
    }

    /// Começa uma resposta, se não houver uma em andamento, e avisa.
    fn begin(&self, message: Option<String>) {
        {
            let mut state = self.state();
            if !state.busy {
                state.busy = true;
                state.interrupted = false;
                state.turn += 1;
            }
            state.finished.clear();
        }
        (self.emit)(AgentEvent::Reading(message));
    }

    /// Falso se ela não estava lá.
    fn leave_queue(&self, id: &str) -> bool {
        let waiting = &mut self.state().waiting;
        let at = waiting.iter().position(|waiting| waiting == id);
        at.map(|at| waiting.remove(at)).is_some()
    }

    fn begin_queued(&self, id: &str) {
        if self.leave_queue(id) {
            self.begin(Some(id.to_owned()));
        }
    }

    /// Falso se não era a mensagem que começou esta resposta, ou se já se sabia.
    fn confirm(&self, id: &str) -> bool {
        self.state()
            .unconfirmed
            .take_if(|unconfirmed| *unconfirmed == id)
            .is_some()
    }

    fn start_reading(&self, id: &str) {
        self.begin_queued(id);
        self.confirm(id);
        // Foi enviada no fim de uma resposta que o Claude começou sozinho e que já acabou.
        if !self.state().busy {
            self.begin(None);
        }
    }

    fn answer_alone(&self) {
        let finished = std::mem::take(&mut self.state().finished);
        self.begin(None);
        // Também separa esta resposta da anterior.
        let notice = if finished.is_empty() {
            "O Claude continuou sozinho".to_owned()
        } else {
            format!("Terminou em segundo plano: {}", finished.join(", "))
        };
        (self.emit)(AgentEvent::Notice(notice));
    }

    /// Faz uma ação do navegador.
    fn browse(self: &Arc<Self>, id: String, name: String, input: Value, call: String) {
        let helper = lock(&self.helpers).remove(&call);
        let mut browsing = lock(&self.browsing);
        browsing.retain(|_, (task, _)| !task.is_finished());
        let (this, use_id, asker) = (Arc::clone(self), id.clone(), helper.clone());
        let task = tokio::spawn(async move {
            let act = Act {
                gate: &this.permissions,
                name: &name,
                input: &input,
                call: &call,
                helper: asker,
                planning: this.state().status.mode == Mode::Plan,
            };
            let result = this.browser.run(act).await;
            this.chat.finish(&use_id, result);
        });
        browsing.insert(id, (task.abort_handle(), helper));
    }

    /// Para na hora as ações do navegador que atendem à condição.
    fn stop_browsing(&self, which: impl Fn(&str, Option<&String>) -> bool) {
        lock(&self.browsing).retain(|id, (task, helper)| {
            let stops = which(id, helper.as_ref());
            if stops {
                task.abort();
            }
            !stops
        });
    }

    pub fn page_reply(&self, id: u64, reply: PageReply) {
        self.browser.reply(id, reply);
    }

    pub fn hold_page(&self, held: bool) {
        self.browser.hold(held);
    }

    /// Responde a um pedido do Claude, perguntando ao usuário quando for preciso.
    fn decide(self: &Arc<Self>, id: String, tool: String, input: Value, details: Value) {
        if browser::is_own(&tool) {
            // O navegador pergunta por conta própria, e só quando é preciso.
            if let Some(helper) = details["agentID"].as_str() {
                let call = text(&details["toolUseID"]);
                lock(&self.helpers).insert(call, helper.to_owned());
            }
            let allowed = json!({ "behavior": "allow", "updatedInput": input });
            return self.chat.answer(&id, allowed);
        }
        let this = Arc::clone(self);
        let terms = asks::terms(&details, self.trusted);
        // Registrado antes de a próxima mensagem, que pode ser a desistência, ser lida.
        let asked = {
            let request = Request {
                id: id.clone(),
                call: text(&details["toolUseID"]),
                tool: tool.clone(),
                input: input.clone(),
                terms: terms.clone(),
            };
            let helper = details["agentID"].as_str().map(str::to_owned);
            self.permissions.ask(request, helper)
        };
        tokio::spawn(async move {
            let answer = this.permissions.wait(id.clone(), asked).await;
            let saves = terms
                .always
                .as_ref()
                .is_some_and(|always| !always.rules.is_empty());
            if saves && answer == Answer::Always(Place::Folder) {
                this.keep_trust();
            }
            let decision = asks::decision(answer, &tool, input, &details, &terms);
            this.chat.answer(&id, decision);
        });
    }
}

/// O pedido de uso do plano, sem a análise das conversas gravadas, que é demorada.
fn usage() -> Value {
    json!([{ "skipBehaviors": true }])
}

/// Nome para mostrar de cada modelo e se aceita esforço. O "default" aponta para um dos outros.
fn names(started: &Value) -> HashMap<String, (String, bool)> {
    let models = started["models"].as_array().into_iter().flatten();
    let models = models
        .filter(|model| model["value"] != DEFAULT_MODEL)
        .filter_map(|model| {
            let name = model["displayName"].as_str()?.to_owned();
            let thinks = model["supportsEffort"] == true;
            Some((model["resolvedModel"].as_str()?.to_owned(), (name, thinks)))
        });
    models.collect()
}

/// O que o Claude Code informa ao abrir.
fn read_catalog(started: &Value) -> Catalog {
    let agents = started["agents"].as_array().into_iter().flatten();
    let agents = agents.map(|agent| AgentItem {
        name: text(&agent["name"]),
        description: text(&agent["description"]),
    });
    let styles = started["available_output_styles"]
        .as_array()
        .into_iter()
        .flatten();
    Catalog {
        commands: read_commands(&started["commands"]),
        agents: agents.filter(|agent| !agent.name.is_empty()).collect(),
        styles: styles.map(text).collect(),
        style: text(&started["output_style"]),
    }
}

/// O aviso de que um pedido ao servidor falhou e será repetido.
fn retrying(message: &Value) -> String {
    let reason = match message["error_status"].as_u64() {
        None => "sem resposta do servidor".to_owned(),
        Some(429) => "o servidor recebeu pedidos demais".to_owned(),
        Some(529) => "o servidor está sobrecarregado".to_owned(),
        Some(status) => format!("o servidor respondeu com o erro {status}"),
    };
    let (attempt, most) = (&message["attempt"], &message["max_retries"]);
    format!("{RETRYING} {attempt} de {most}: {reason}")
}

fn read_commands(commands: &Value) -> Vec<CommandItem> {
    let commands = commands.as_array().into_iter().flatten();
    let command = |command: &Value| {
        // De um plugin, o Claude Code só diz o nome dele, antes do da skill.
        let owner = command["name"].as_str().and_then(|name| name.split_once(':'));
        let owner = owner.filter(|_| command["builtin"] != true);
        let origin = match (owner, command["source"].as_str()) {
            (Some((plugin, _)), None) => Origin::Plugin(plugin.to_owned()),
            (_, Some("user")) => Origin::User,
            (_, Some("synced")) => Origin::Account,
            (_, Some("project" | "local")) => Origin::Project,
            _ => Origin::ClaudeCode,
        };
        // A do menu é mais curta, mas nem todos têm. O fim repete a origem.
        let described = command["description"].as_str().unwrap_or_default();
        let ending = command["descriptionEnding"].as_str().unwrap_or_default();
        let described = described.strip_suffix(ending).unwrap_or(described);
        let short = command["menuDescription"].as_str();
        let aliases = command["aliases"].as_array().into_iter().flatten();
        CommandItem {
            name: text(&command["name"]),
            aliases: aliases.map(text).collect(),
            description: short.unwrap_or(described).trim().to_owned(),
            hint: text(&command["argumentHint"]),
            origin,
        }
    };
    commands
        .map(command)
        .filter(|item| !item.name.is_empty())
        .collect()
}

fn text(value: &Value) -> String {
    value.as_str().unwrap_or_default().to_owned()
}

/// O que ocupa o contexto. Um nome novo aparece como o Claude Code o dá.
fn read_context(usage: &Value) -> Usage {
    let number = |value: &Value| value.as_f64().unwrap_or_default() as u64;
    let rows = usage["categories"].as_array().into_iter().flatten();
    let rows = rows.filter(|row| row["kind"] == "used" && number(&row["tokens"]) > 0);
    let mut parts: Vec<_> = rows
        .map(|row| {
            let name = match row["id"].as_str().unwrap_or_default() {
                "system_prompt" => "Instruções do Claude Code",
                "system_tools" => "Ferramentas",
                "mcp_tools" => "Ferramentas dos servidores MCP",
                "mcp_instructions" => "Instruções dos servidores MCP",
                "custom_agents" => "Agentes",
                "memory_files" => "Arquivos de memória",
                "skills" => "Skills",
                "messages" => "Mensagens",
                _ => row["name"].as_str().unwrap_or("Outros"),
            };
            (name.to_owned(), number(&row["tokens"]))
        })
        .collect();
    parts.sort_by_key(|(_, tokens)| std::cmp::Reverse(*tokens));
    let compacts = usage["isAutoCompactEnabled"] == true;
    Usage {
        parts,
        used: number(&usage["totalTokens"]),
        most: number(&usage["maxTokens"]),
        compacts_at: usage["autoCompactThreshold"]
            .as_f64()
            .filter(|_| compacts)
            .map(|at| at as u64),
    }
}

/// O que muda nos arquivos, ou por que não dá para voltar.
fn read_back(answer: &Value) -> Result<BackFiles> {
    if answer["canRewind"] != true {
        log(format!("voltar a um ponto: {}", answer["error"]));
        bail!("o Claude Code não tem os arquivos deste ponto guardados");
    }
    let number = |field: &str| answer[field].as_u64().unwrap_or_default() as usize;
    let files = answer["filesChanged"].as_array().into_iter().flatten();
    Ok(BackFiles {
        files: files.filter_map(|file| Some(file.as_str()?.to_owned())).collect(),
        added: number("insertions"),
        removed: number("deletions"),
        left: number("skippedForFailedBackup"),
    })
}

fn read_limits(usage: &Value) -> Vec<Limit> {
    let limits = [("five_hour", "5 horas"), ("seven_day", "Semanal")];
    let limits = limits.into_iter().filter_map(|(id, name)| {
        let limit = &usage["rate_limits"][id];
        Some(Limit {
            name: name.to_owned(),
            used: limit["utilization"].as_f64()?.round().clamp(0.0, 100.0) as u8,
            resets_at: limit["resets_at"].as_str().and_then(seconds),
        })
    });
    limits.collect()
}

/// Segundos desde 1970 de uma data como "2026-12-20T03:40:00+00:00", sempre em UTC.
fn seconds(date: &str) -> Option<u64> {
    let number = |start: usize, end: usize| date.get(start..end)?.parse::<u64>().ok();
    let (year, month, day) = (number(0, 4)?, number(5, 7)?, number(8, 10)?);
    let (hour, minute, second) = (number(11, 13)?, number(14, 16)?, number(17, 19)?);
    let utc = ["Z", "+00:00"].iter().any(|zone| date.ends_with(zone));
    if !utc || year < 1970 || !(1..=12).contains(&month) || !(1..=31).contains(&day) {
        return None;
    }
    // Contando de março, o dia bissexto fica no fim do ano.
    let (year, month) = if month > 2 {
        (year, month - 3)
    } else {
        (year - 1, month + 9)
    };
    let days = 365 * year + year / 4 - year / 100 + year / 400 + (153 * month + 2) / 5 + day - 1;
    let days = days - 719_468;
    Some(((days * 24 + hour) * 60 + minute) * 60 + second)
}

/// Um Claude Code aberto só para perguntar algo, sem conversa e sem gastar a cota. Fecha ao
/// fim da consulta, mesmo abandonada.
async fn consult<T>(
    account: &Account,
    mut options: Value,
    link: &Link,
    questions: impl AsyncFnOnce(&Chat, Value) -> Result<T>,
) -> Result<T> {
    // Para uma pergunta, os servidores do usuário não precisam rodar.
    options["strictMcpConfig"] = true.into();
    consult_for(CONSULT_TIMEOUT, account, options, link, questions).await
}

async fn consult_for<T>(
    limit: Duration,
    account: &Account,
    mut options: Value,
    link: &Link,
    questions: impl AsyncFnOnce(&Chat, Value) -> Result<T>,
) -> Result<T> {
    options["persistSession"] = false.into();
    // Nem os hooks.
    options["settings"]["disableAllHooks"] = true.into();
    let key = account.api_key.as_deref();
    let consulting = async {
        // Fica até o fim: sem quem as receba, as mensagens se perderiam com um aviso.
        let (chat, _incoming, started) = link.open(options, key, None).await?;
        check(&started, key.is_some())?;
        questions(&chat, started).await
    };
    let answer = tokio::time::timeout(limit, consulting).await;
    answer.context("o Claude Code não respondeu")?
}

/// O mesmo, com os servidores MCP que valem na pasta.
pub async fn with_servers<T>(
    account: &Account,
    paths: &Paths,
    work_dir: &Path,
    link: &Link,
    questions: impl AsyncFnOnce(&Chat) -> Result<T>,
) -> Result<T> {
    let options = folder_options(paths, work_dir, trust::is_trusted(paths, work_dir))?;
    let limit = CONSULT_TIMEOUT + SERVERS_TIMEOUT;
    consult_for(limit, account, options, link, async |chat: &Chat, _| {
        questions(chat).await
    })
    .await
}

/// Olha os servidores até todos terem se ligado ou falhado.
pub async fn watch_servers(chat: &Chat, mut show: impl FnMut(Vec<Server>)) -> Result<()> {
    let start = Instant::now();
    loop {
        let answer = chat.call("servers", json!([])).await?;
        let servers = answer.as_array().into_iter().flatten();
        let servers: Vec<_> = servers.filter_map(servers::describe).collect();
        let mut stages = servers.iter().map(|server| server.stage);
        let waiting = stages.any(|stage| stage == ServerStage::Connecting);
        show(servers);
        if !waiting || start.elapsed() > SERVERS_TIMEOUT {
            return Ok(());
        }
        tokio::time::sleep(SERVERS_PAUSE).await;
    }
}

/// Quanto do plano foi usado.
pub async fn limits(account: &Account, paths: &Paths, link: &Link) -> Result<Vec<Limit>> {
    let questions = async |chat: &Chat, _| Ok(read_limits(&chat.call("usage", usage()).await?));
    let options = options(paths.program.as_ref(), &std::env::temp_dir())?;
    consult(account, options, link, questions).await
}

/// O que há para usar em uma pasta, antes de haver uma conversa nela.
pub async fn catalog(account: &Account, paths: &Paths, work_dir: &Path, link: &Link) -> Result<Catalog> {
    ensure!(work_dir.is_dir(), "a pasta não existe");
    let options = folder_options(paths, work_dir, trust::is_trusted(paths, work_dir))?;
    let questions = async |_: &Chat, started: Value| Ok(read_catalog(&started));
    consult(account, options, link, questions).await
}

/// O que o Claude Code informa ao abrir, sem gastar cota.
pub async fn describe(account: &Account, paths: &Paths, link: &Link) -> Result<(protocol::Account, Setup)> {
    let (known, no_fast, setup) = models(account, paths, link).await?;
    ensure!(!known.is_empty(), "o Claude Code não informou nenhum modelo");
    let described = protocol::Account {
        models: choose(known, &account.models),
        has_key: account.api_key.is_some(),
        problem: None,
        no_fast,
    };
    Ok((described, setup))
}

/// Os modelos da conta, com o padrão dela em primeiro, e o esforço que cada um usa. Diz também
/// por que ela não pode usar o modo rápido, se não puder.
async fn models(
    account: &Account,
    paths: &Paths,
    link: &Link,
) -> Result<(Vec<ModelItem>, Option<String>, Setup)> {
    let has_key = account.api_key.is_some();
    let questions = async |chat: &Chat, started: Value| {
        let mut models = Vec::new();
        for (mut model, thinks) in offered(&started) {
            if thinks {
                chat.call("setModel", json!([model.id])).await?;
                let settings = chat.call("settings", json!([])).await?;
                model.effort = settings["applied"]["effort"].as_str().map(str::to_owned);
            }
            models.push(model);
        }
        let no_fast = started["fast_mode_disabled_reason"].as_str();
        let who = &started["account"];
        // Com uma chave, o que ele diz da conta pode ser dela.
        let signed_in = !is_signed_out(who) && (!has_key || who["email"].is_string());
        let version = started["claude_code_version"].as_str();
        let setup = Setup {
            version: Some(version.unwrap_or_default().to_owned()),
            outdated: false,
            login: signed_in.then(|| super::setup::login(who)),
            has_key,
            bridge: Step::Ready,
        };
        Ok((models, no_fast.map(str::to_owned), setup))
    };
    let mut options = options(paths.program.as_ref(), &std::env::temp_dir())?;
    // Só ligado o Claude Code diz se a conta pode usá-lo. Nada é enviado ao modelo.
    options["settings"] = json!({ "fastMode": true });
    consult(account, options, link, questions).await
}

/// Os que o providers.json pede, ou todos. O "default" dele vira o modelo que está por trás,
/// o primeiro de `known`.
pub fn choose(known: Vec<ModelItem>, ids: &[String]) -> Vec<ModelItem> {
    if ids.is_empty() {
        return known;
    }
    let mut chosen: Vec<ModelItem> = Vec::new();
    for id in ids {
        let usual = known.first().filter(|_| id == DEFAULT_MODEL);
        let item = known.iter().find(|model| model.id == *id).or(usual).cloned();
        let item = item.unwrap_or_else(|| ModelItem::plain(id.clone()));
        if !chosen.iter().any(|other| other.id == item.id) {
            chosen.push(item);
        }
    }
    chosen
}

/// Os modelos que o Claude Code oferece e se aceitam esforço. O "default" é só outro nome
/// para um deles, que então vem primeiro. Os antigos ficam de fora, como no menu dele.
fn offered(started: &Value) -> Vec<(ModelItem, bool)> {
    let models = started["models"].as_array().into_iter().flatten();
    let mut models: Vec<_> = models.filter(|model| model["overflow"] != true).collect();
    let is_default = |model: &Value| model["value"] == DEFAULT_MODEL;
    let usual = models.iter().find(|model| is_default(model));
    let usual = usual.map(|model| model["resolvedModel"].clone());
    let same = |model: &Value| Some(&model["resolvedModel"]) == usual.as_ref();
    if models.iter().any(|model| !is_default(model) && same(model)) {
        models.retain(|model| !is_default(model));
    }
    models.sort_by_key(|model| !same(model));
    let item = |model: &Value| {
        let id = model["value"].as_str()?;
        // O nome do padrão não diz qual é o modelo, mas a descrição começa por ele.
        let described = model["description"]
            .as_str()
            .and_then(|text| text.split_once(" · "));
        let name = match described {
            Some((name, _)) if is_default(model) => name,
            _ => model["displayName"].as_str().unwrap_or(id),
        };
        let item = ModelItem {
            id: id.to_owned(),
            name: name.to_owned(),
            effort: None,
            fast: model["supportsFastMode"] == true,
        };
        Some((item, model["supportsEffort"] == true))
    };
    models.into_iter().filter_map(item).collect()
}

fn result_error(message: &Value) -> String {
    let errors = message["errors"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(Value::as_str);
    let errors = errors.collect::<Vec<_>>().join("; ");
    let text = if errors.is_empty() {
        message["result"].as_str().unwrap_or_default()
    } else {
        &errors
    };
    if text.is_empty() {
        format!(
            "o Claude não concluiu a resposta ({})",
            message["subtype"].as_str().unwrap_or("sem motivo")
        )
    } else {
        text.to_owned()
    }
}

impl Claude {
    /// Entrega uma mensagem e retorna sem esperar a resposta. Se já houver uma em andamento, ela
    /// espera na fila do Claude Code, que pode lê-la entre uma ação e outra. Toda mensagem acaba em
    /// um `Reading` ou em um `Withdrawn`, e toda resposta, em exatamente um `TurnEnd`, inclusive em
    /// erro ou interrupção.
    pub fn send(self: &Arc<Self>, id: String, text: String, attachments: Attachments) {
        let text = [text, attachments.text].join("\n\n");
        let text = text.trim();
        let content = if attachments.images.is_empty() {
            json!(text)
        } else {
            let images = attachments.images.iter().map(|image| {
                let source = json!({ "type": "base64", "media_type": image.media_type, "data": image.data });
                json!({ "type": "image", "source": source })
            });
            // O texto por último: é nele que o Claude Code procura um comando.
            images.chain([json!({ "type": "text", "text": text })]).collect()
        };
        let queued = {
            let mut state = self.state();
            let queued = state.busy || !state.waiting.is_empty();
            if queued {
                state.waiting.push(id.clone());
            }
            queued
        };
        if !queued {
            self.begin(Some(id.clone()));
            self.state().unconfirmed = Some(id.clone());
        }
        if !self.chat.send(content, &id) {
            if self.leave_queue(&id) {
                (self.emit)(AgentEvent::Withdrawn(id));
            }
            self.fail("a conversa com o Claude Code fechou; envie outra mensagem para continuar".into());
        }
    }

    /// Se o Claude já a tiver lido, nada acontece.
    pub fn withdraw(&self, id: &str) {
        self.chat.tell("withdraw", json!([id]));
    }

    pub async fn context(&self) -> Result<Usage> {
        let asking = self.chat.call("context", json!([]));
        let answer = tokio::time::timeout(CONSULT_TIMEOUT, asking).await;
        Ok(read_context(&answer.context("o Claude Code não respondeu")??))
    }

    /// O que mudaria nos arquivos ao voltar para antes da mensagem.
    pub async fn look_back(&self, message: &str) -> Result<BackFiles> {
        read_back(&self.rewind(message, true).await?)
    }

    pub async fn go_back(&self, message: &str) -> Result<()> {
        read_back(&self.rewind(message, false).await?).map(|_| ())
    }

    async fn rewind(&self, message: &str, only_look: bool) -> Result<Value> {
        let asking = self
            .chat
            .call("rewind", json!([message, { "dryRun": only_look }]));
        let answer = tokio::time::timeout(CONSULT_TIMEOUT, asking).await;
        answer.context("o Claude Code não respondeu")?
    }

    pub fn stop_task(&self, id: &str) {
        self.chat.tell("stopTask", json!([id]));
    }

    /// Falso se o Claude Code caiu: a próxima mensagem precisa abrir outro.
    pub fn is_alive(&self) -> bool {
        !*self.ended.borrow()
    }

    pub fn respond_permission(&self, id: &str, answer: Answer) {
        self.permissions.respond(id, answer);
    }

    /// Falso se o modo só pode ser escolhido ao abrir a conversa.
    pub fn accepts_mode(&self, mode: Mode) -> bool {
        mode != Mode::Unasked || self.can_unask
    }

    /// Vale na hora, também no meio de uma resposta.
    pub fn set_mode(self: Arc<Self>, mode: Mode) {
        tokio::spawn(async move {
            match self.chat.call("setMode", json!([mode])).await {
                Ok(answer) => self.set_known_mode(&answer["mode"]),
                Err(error) => log(format!("modo não mudou: {error:#}")),
            }
            // Mesmo sem mudança: a tela já mostra o que o usuário pediu.
            let status = self.state().status.clone();
            (self.emit)(AgentEvent::Status(status));
        });
    }

    /// Vale a partir da próxima resposta. Soma-se às configurações dadas ao abrir, e some com
    /// o processo.
    pub fn tune(self: Arc<Self>, tune: Tune) {
        let (method, argument) = match tune {
            Tune::Model(model) => ("setModel", model.into()),
            Tune::Effort(effort) => ("applySettings", json!({ "effortLevel": effort })),
            Tune::Style(style) => ("applySettings", json!({ "outputStyle": style })),
            Tune::Fast(on) => ("applySettings", json!({ "fastMode": on })),
        };
        tokio::spawn(async move {
            if let Err(error) = self.chat.call(method, json!([argument])).await {
                log(format!("a conversa não mudou: {error:#}"));
            }
            self.read_status().await;
            // Mesmo sem mudança: a tela já mostra o que o usuário pediu.
            let status = self.state().status.clone();
            (self.emit)(AgentEvent::Status(status));
        });
    }

    /// O Claude Code já guarda a conversa, e ela pode ser retomada.
    pub fn has_begun(&self) -> bool {
        self.state().begun
    }

    /// Interrompe a resposta atual e esvazia a fila; a conversa continua utilizável.
    pub fn interrupt(self: &Arc<Self>) {
        let (turn, background) = {
            let mut state = self.state();
            if !state.busy && state.waiting.is_empty() {
                return;
            }
            state.interrupted = true;
            // O subagente tem o mesmo identificador que a tarefa dele.
            let background = state.tasks.iter().filter(|task| task.background);
            let background: Vec<_> = background.map(|task| task.id.clone()).collect();
            (state.turn, background)
        };
        self.stop_browsing(|_, helper| !helper.is_some_and(|helper| background.contains(helper)));
        self.permissions.deny_awaited(&background);
        self.chat.tell("interrupt", json!([{ "cancelQueued": true }]));
        let this = Arc::clone(self);
        tokio::spawn(async move {
            tokio::time::sleep(STOP_TIMEOUT).await;
            let stuck = {
                let state = this.state();
                state.busy && state.turn == turn
            };
            if stuck {
                log("a resposta interrompida não disse que acabou");
                this.end_turn(false);
            }
        });
    }

    /// Encerra a conversa e o processo dela.
    pub async fn dispose(self: &Arc<Self>) {
        self.interrupt();
        self.permissions.deny_all();
        self.state().leaving = true;
        self.chat.close();
        let mut ended = self.ended.clone();
        let end = ended.wait_for(|ended| *ended);
        _ = tokio::time::timeout(EXIT_TIMEOUT, end).await;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_configured_default_becomes_the_model_behind_it() {
        let known = ["opus", "sonnet", "haiku"].map(|id| ModelItem {
            name: id.to_uppercase(),
            ..ModelItem::plain(id.to_owned())
        });
        let chosen = |ids: &[&str]| -> Vec<_> {
            let ids: Vec<_> = ids.iter().map(|id| id.to_string()).collect();
            let chosen = choose(known.to_vec(), &ids).into_iter();
            chosen.map(|model| model.name).collect()
        };
        assert_eq!(chosen(&["default", "opus", "haiku"]), ["OPUS", "HAIKU"]);
        assert_eq!(chosen(&["claude-x"]), ["claude-x"]);
        assert_eq!(chosen(&[]).len(), 3);
    }

    #[test]
    fn the_default_model_goes_by_its_name() {
        let model = |value: &str, resolved: &str, name: &str| {
            json!({ "value": value, "resolvedModel": resolved, "displayName": name,
                "description": "Opus 5.5 · Para tudo", "supportsEffort": value != "haiku",
                "overflow": value == "velho" })
        };
        let offered = |models: &[&Value]| -> Vec<_> {
            let models = offered(&json!({ "models": models })).into_iter();
            models
                .map(|(model, thinks)| (model.id, model.name, thinks))
                .collect()
        };
        let usual = model("default", "o", "Default (recommended)");
        let (haiku, old) = (model("haiku", "h", "Haiku 5.5"), model("velho", "v", "Opus 4"));
        let opus = model("opus", "o", "Opus 5.5");
        let item = |id: &str, name: &str, thinks| (id.to_owned(), name.to_owned(), thinks);
        assert_eq!(
            offered(&[&usual, &haiku, &old, &opus]),
            [item("opus", "Opus 5.5", true), item("haiku", "Haiku 5.5", false)]
        );
        assert_eq!(
            offered(&[&haiku, &usual]),
            [
                item("default", "Opus 5.5", true),
                item("haiku", "Haiku 5.5", false)
            ],
            "o padrão não está na lista com outro nome"
        );
    }

    #[test]
    fn reads_what_the_plan_reports() {
        let usage = json!({ "rate_limits_available": true, "rate_limits": {
            "five_hour": { "utilization": 84.7, "resets_at": "2026-12-20T03:40:00+00:00" },
            "seven_day": { "utilization": 74, "resets_at": null },
            "seven_day_opus": null,
        }});
        let limit = |name: &str, used, resets_at| Limit {
            name: name.into(),
            used,
            resets_at,
        };
        let expected = [
            limit("5 horas", 85, Some(1_797_738_000)),
            limit("Semanal", 74, None),
        ];
        assert_eq!(read_limits(&usage), expected);
        // Com chave de API não há plano.
        assert_eq!(read_limits(&json!({ "rate_limits": null })), []);
        assert_eq!(seconds("1970-01-01T00:00:00Z"), Some(0));
        assert_eq!(seconds("2024-02-29T12:00:00+00:00"), Some(1_709_208_000));
        assert_eq!(seconds("2026-12-20T03:40:00-03:00"), None);
    }

    #[test]
    fn says_what_is_missing_before_the_first_message() {
        let account = |source: &str| json!({ "tokenSource": source });
        let started =
            |version: &str, account: Value| json!({ "claude_code_version": version, "account": account });
        assert!(check(&started("2.1.358", json!({ "email": "x" })), false).is_ok());
        assert!(check(&started("2.1.261", account("claude.ai")), false).is_ok());
        let old = check(&started("2.1.99", json!({})), false).unwrap_err();
        assert!(old.to_string().contains("claude update"));
        let out = check(&started("3.0.0", account("none")), false).unwrap_err();
        assert!(out.to_string().contains("auth login"));
        assert!(check(&started("3.0.0", account("none")), true).is_ok());
        let key = json!({ "tokenSource": "none", "apiKeySource": "ANTHROPIC_API_KEY" });
        assert!(check(&started("3.0.0", key), false).is_ok());
    }
}
