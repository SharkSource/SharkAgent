//! Claude pelo Claude Code instalado na máquina: ferramentas, sessões e permissões
//! são as dele. As skills e os plugins são os da biblioteca do SharkAgent: as
//! configurações pessoais do Claude Code, com o CLAUDE.md global, não são lidas.
//!
//! O `claude` roda como processo filho e troca uma mensagem JSON por linha. As
//! mensagens `control_request` e `control_response` são as que o SDK oficial usa;
//! elas não têm documentação pública e podem mudar entre versões.

use super::adapter::{AgentAdapter, AgentEvent, BoxFuture, Emit, PermissionGate, SessionConfig, uuid};
use super::attach::Attachments;
use super::config::ProviderConfig;
use super::library::{self, Shelf};
use super::log::log;
use super::shell::{hidden, next_line};
use super::tree::Tree;
use crate::protocol::{Limit, ModelItem, Status};
use anyhow::{Context, Result, anyhow};
use serde_json::{Value, json};
use std::collections::HashMap;
use std::path::PathBuf;
use std::process::Stdio;
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::time::Duration;
use tokio::io::{AsyncWriteExt, BufReader};
use tokio::process::{Child, ChildStdin, ChildStdout};
use tokio::sync::{mpsc, oneshot, watch};

const START_TIMEOUT: Duration = Duration::from_secs(60);
/// Tempo para o processo sair sozinho antes de ser encerrado.
const EXIT_TIMEOUT: Duration = Duration::from_secs(2);
/// Como o Claude Code chama o modelo padrão da conta.
pub const DEFAULT_MODEL: &str = "default";
const INITIALIZE: &str = "initialize";
/// Pedidos sobre a sessão, identificados pelo próprio nome. Nenhum usa o modelo.
const GET_SETTINGS: &str = "get_settings";
const GET_USAGE: &str = "get_usage";
const CONSULT_TIMEOUT: Duration = Duration::from_secs(20);

pub struct Claude {
    emit: Emit,
    permissions: PermissionGate,
    /// Vazio depois que o processo termina.
    tree: Mutex<Option<Tree>>,
    exited: watch::Receiver<bool>,
    shelf: Shelf,
    /// Skills que o Claude pode usar sem perguntar.
    free: Vec<String>,
    state: Mutex<State>,
}

struct State {
    /// Some enquanto o stdin do processo está aberto.
    input: Option<mpsc::UnboundedSender<Value>>,
    ready: Option<oneshot::Sender<Result<(), String>>>,
    session_id: String,
    model: String,
    busy: bool,
    interrupted: bool,
    /// Skills que o usuário chamou na última mensagem.
    called: Vec<String>,
    status: Status,
    /// Nome de cada modelo e se aceita esforço, pelo identificador.
    models: HashMap<String, (String, bool)>,
    /// Últimas linhas do stderr, para explicar uma saída inesperada.
    complaint: String,
}

/// O instalador oficial não põe o `claude` no PATH de processos já abertos, então
/// a pasta dele também é conferida.
pub fn find_claude() -> Result<PathBuf> {
    let path = std::env::var_os("PATH").unwrap_or_default();
    let mut folders: Vec<PathBuf> = std::env::split_paths(&path).collect();
    if let Some(home) = std::env::var_os("USERPROFILE").or_else(|| std::env::var_os("HOME")) {
        folders.push(PathBuf::from(home).join(".local").join("bin"));
    }
    let names: &[&str] = if cfg!(windows) {
        &["claude.exe", "claude.cmd"]
    } else {
        &["claude"]
    };
    folders
        .iter()
        .flat_map(|folder| names.iter().map(|name| folder.join(name)))
        .find(|file| file.is_file())
        .context("o Claude Code não foi encontrado; instale-o e faça login para usar o Claude")
}

impl Claude {
    pub async fn start(config: SessionConfig, emit: Emit) -> Result<Arc<dyn AgentAdapter>> {
        let saved = config.resume["sessionId"].as_str().map(str::to_owned);
        let mut command = hidden(find_claude()?);
        command
            .args([
                "-p",
                "--input-format=stream-json",
                "--output-format=stream-json",
                "--verbose",
            ])
            .args(["--include-partial-messages", "--permission-prompt-tool=stdio"])
            // Explícito: sem isto, valeria o modo padrão do usuário (que pode ser "auto").
            .arg("--permission-mode=default")
            // Exige uma resposta estruturada, que permitir ou negar não carrega.
            .arg("--disallowedTools=AskUserQuestion");
        if config.model != DEFAULT_MODEL {
            command.arg(format!("--model={}", config.model));
        }
        if let Some(effort) = &config.status.effort {
            command.arg(format!("--effort={effort}"));
        }
        let shelf = Shelf::new(&config.paths, &config.work_dir);
        // Tudo isto vale só para este processo; as configurações do Claude Code não mudam.
        let delivery = library::delivery(&shelf);
        command
            .arg("--setting-sources=project,local")
            .arg(format!("--settings={}", delivery.settings))
            // Senão, a conversa retomada repetiria as instruções da primeira mensagem, e
            // ativar uma skill no projeto só valeria nas conversas novas.
            .arg("--system-prompt-snapshot=off");
        let folders = delivery.folders.iter().map(|folder| ("--plugin-dir=", folder));
        // Pelo arquivo: na linha de comando, as chaves ficariam à vista de outros programas.
        let servers = delivery.servers.iter().map(|file| ("--mcp-config=", file));
        for (name, path) in folders.chain(servers) {
            let mut option = std::ffi::OsString::from(name);
            option.push(path);
            command.arg(option);
        }
        let session_id = saved.clone().unwrap_or_else(uuid);
        let option = if saved.is_some() {
            "--resume"
        } else {
            "--session-id"
        };
        command.arg(format!("{option}={session_id}"));
        if let Some(key) = &config.provider.api_key {
            command.env("ANTHROPIC_API_KEY", key);
        }
        let mut child = command
            // Presente quando o próprio SharkAgent foi aberto de dentro do Claude Code.
            .env_remove("CLAUDECODE")
            .current_dir(&shelf.work_dir)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .kill_on_drop(true)
            .spawn()
            .context("não foi possível iniciar o Claude Code")?;
        let tree = Tree::of(&child);

        let mut stdin = child.stdin.take().expect("pipe");
        let (input, mut lines) = mpsc::unbounded_channel::<Value>();
        // Termina, fechando o stdin, quando `State::input` é descartado.
        tokio::spawn(async move {
            while let Some(message) = lines.recv().await {
                if stdin.write_all(format!("{message}\n").as_bytes()).await.is_err() {
                    break;
                }
            }
        });

        let (ready, started) = oneshot::channel();
        let (exit, exited) = watch::channel(false);
        let this = Arc::new(Self {
            permissions: PermissionGate::new(Arc::clone(&emit)),
            emit,
            tree: Mutex::new(Some(tree)),
            exited,
            shelf,
            free: delivery.free,
            state: Mutex::new(State {
                input: Some(input),
                ready: Some(ready),
                session_id,
                model: config.model,
                busy: false,
                interrupted: false,
                called: Vec::new(),
                status: config.status,
                models: HashMap::new(),
                complaint: String::new(),
            }),
        });
        let stdout = child.stdout.take().expect("pipe");
        tokio::spawn(Arc::clone(&this).read(child, stdout, exit));
        let mut abandoned = Abandoned(Some(Arc::clone(&this)));

        // Pelo stdin, porque as instruções não caberiam na linha de comando do Windows.
        let guide = library::guide(&this.shelf);
        let start = json!({ "subtype": INITIALIZE, "appendSystemPrompt": guide });
        this.write(json!({ "type": "control_request", "request_id": INITIALIZE, "request": start }));
        let started = match tokio::time::timeout(START_TIMEOUT, started).await {
            Ok(Ok(result)) => result,
            Ok(Err(_)) => Err("o Claude Code encerrou ao iniciar".to_owned()),
            Err(_) => Err("o Claude Code não respondeu ao iniciar".to_owned()),
        };
        if let Err(message) = started {
            this.dispose().await;
            return Err(anyhow!(message));
        }
        abandoned.0 = None;
        this.announce();
        for question in [GET_SETTINGS, GET_USAGE] {
            this.ask(question);
        }
        Ok(this)
    }

    fn state(&self) -> MutexGuard<'_, State> {
        self.state.lock().unwrap_or_else(PoisonError::into_inner)
    }

    fn tree(&self) -> MutexGuard<'_, Option<Tree>> {
        self.tree.lock().unwrap_or_else(PoisonError::into_inner)
    }

    fn write(&self, message: Value) -> bool {
        self.state()
            .input
            .as_ref()
            .is_some_and(|input| input.send(message).is_ok())
    }

    fn request(&self, id: &str, subtype: &str) {
        self.write(json!({ "type": "control_request", "request_id": id, "request": { "subtype": subtype } }));
    }

    /// Pergunta algo sobre a sessão; a resposta chega em `answered`.
    fn ask(&self, question: &str) {
        let mut request = json!({ "subtype": question });
        if question == GET_USAGE {
            request["skip_behaviors"] = json!(true);
        }
        self.write(json!({ "type": "control_request", "request_id": question, "request": request }));
    }

    fn answered(&self, question: &str, answer: &Value) {
        match question {
            GET_SETTINGS => {
                let applied = &answer["applied"];
                let model = applied["model"].as_str().unwrap_or_default();
                self.change_status(|state| {
                    let (name, thinks) = state.models.get(model).cloned().unwrap_or((String::new(), true));
                    state.status.model = name;
                    // O Claude Code informa um esforço até para os modelos que o ignoram.
                    let effort = applied["effort"].as_str().filter(|_| thinks);
                    state.status.effort = effort.map(str::to_owned);
                });
            }
            GET_USAGE => (self.emit)(AgentEvent::Limits(read_limits(answer))),
            _ => {}
        }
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

    fn announce(&self) {
        let model = self.state().model.clone();
        (self.emit)(AgentEvent::Session { model });
    }

    fn fail(&self, message: String) {
        (self.emit)(AgentEvent::Error(message));
        self.end_turn(false);
    }

    fn end_turn(&self, ok: bool) {
        if std::mem::take(&mut self.state().busy) {
            (self.emit)(AgentEvent::TurnEnd { ok });
        }
    }

    async fn read(self: Arc<Self>, mut child: Child, stdout: ChildStdout, exit: watch::Sender<bool>) {
        let stderr = child.stderr.take().expect("pipe");
        let this = Arc::clone(&self);
        let complaints = tokio::spawn(async move {
            let mut lines = BufReader::new(stderr);
            while let Some(line) = next_line(&mut lines).await {
                log(format!("claude: {line}"));
                this.state().complaint = line;
            }
        });

        let mut lines = BufReader::new(stdout);
        while let Some(line) = next_line(&mut lines).await {
            match serde_json::from_str(&line) {
                Ok(message) => self.handle(message),
                Err(error) => log(format!("linha do claude ignorada: {error}")),
            }
        }
        _ = child.wait().await;
        if let Some(tree) = self.tree().take() {
            tree.release();
        }
        _ = complaints.await;
        exit.send_replace(true);

        let (expected, ready, busy, complaint) = {
            let mut state = self.state();
            let expected = state.input.take().is_none();
            (
                expected,
                state.ready.take(),
                state.busy,
                std::mem::take(&mut state.complaint),
            )
        };
        self.permissions.deny_all();
        let detail = if complaint.is_empty() {
            String::new()
        } else {
            format!(": {complaint}")
        };
        if let Some(ready) = ready {
            _ = ready.send(Err(format!("o Claude Code encerrou ao iniciar{detail}")));
        } else if busy && !expected {
            self.fail(format!("o Claude Code encerrou no meio da resposta{detail}"));
        }
    }

    fn handle(self: &Arc<Self>, mut message: Value) {
        match message["type"].as_str().unwrap_or_default() {
            "control_response" => {
                let response = &message["response"];
                let question = response["request_id"].as_str().unwrap_or_default();
                if question != INITIALIZE && response["subtype"] == "success" {
                    self.answered(question, &response["response"]);
                }
                if question == INITIALIZE {
                    self.state().models = names(&response["response"]);
                }
                if question == INITIALIZE
                    && let Some(ready) = self.state().ready.take()
                {
                    let error = response["error"]
                        .as_str()
                        .unwrap_or("o Claude Code recusou a conexão");
                    let ok = response["subtype"] == "success";
                    _ = ready.send(if ok { Ok(()) } else { Err(error.to_owned()) });
                }
            }
            "control_request" => self.answer(message),
            // O Claude desistiu do pedido, por exemplo porque um hook respondeu antes.
            "control_cancel_request" => {
                self.permissions
                    .withdraw(message["request_id"].as_str().unwrap_or_default());
            }
            "system" if message["subtype"] == "init" => {
                let model = message["model"].as_str().unwrap_or_default();
                let mut state = self.state();
                if let Some(id) = message["session_id"].as_str() {
                    state.session_id = id.to_owned();
                }
                // Só aqui se sabe o modelo real por trás de "default", "opus" etc.
                if !model.is_empty() && state.model != model {
                    state.model = model.to_owned();
                    drop(state);
                    self.announce();
                    self.ask(GET_SETTINGS);
                }
            }
            "stream_event" => {
                // Texto de subagentes não faz parte da resposta ao usuário.
                let delta = &message["event"]["delta"];
                if message["parent_tool_use_id"].is_null()
                    && delta["type"] == "text_delta"
                    && let Some(text) = delta["text"].as_str()
                {
                    (self.emit)(AgentEvent::TextDelta(text.to_owned()));
                }
            }
            "assistant" => {
                // O texto já chegou via stream_event; aqui interessam só as ferramentas.
                for block in message["message"]["content"].as_array_mut().into_iter().flatten() {
                    if block["type"] == "tool_use" {
                        let name = block["name"].as_str().unwrap_or_default().to_owned();
                        let input = block["input"].take();
                        (self.emit)(AgentEvent::ToolUse { name, input });
                    }
                }
            }
            "result" => {
                let ok = message["subtype"] == "success" && message["is_error"] != true;
                if !ok && !self.state().interrupted {
                    (self.emit)(AgentEvent::Error(result_error(&message)));
                }
                self.ask(GET_USAGE);
                self.end_turn(ok);
            }
            _ => {}
        }
    }

    /// Responde a um pedido do Claude, perguntando ao usuário quando for de permissão.
    fn answer(self: &Arc<Self>, mut message: Value) {
        let id = message["request_id"].as_str().unwrap_or_default().to_owned();
        let mut request = message["request"].take();
        if request["subtype"] != "can_use_tool" {
            let response = json!({ "subtype": "error", "request_id": id, "error": "pedido não suportado" });
            self.write(json!({ "type": "control_response", "response": response }));
            return;
        }
        let tool = request["tool_name"].as_str().unwrap_or_default().to_owned();
        let input = request["input"].take();
        let this = Arc::clone(self);
        // Uma skill que o usuário liberou ou acabou de chamar não precisa de outra resposta.
        let skill = input["skill"].as_str().filter(|_| tool == "Skill");
        let known = |names: &[String]| skill.is_some_and(|skill| names.iter().any(|name| name == skill));
        let free = known(&self.free) || known(&self.state().called);
        tokio::spawn(async move {
            let allowed = free || this.permissions.request(id.clone(), tool, input.clone()).await;
            let decision = if allowed {
                json!({ "behavior": "allow", "updatedInput": input })
            } else {
                json!({ "behavior": "deny", "message": "O usuário negou esta ação." })
            };
            let response = json!({ "subtype": "success", "request_id": id, "response": decision });
            this.write(json!({ "type": "control_response", "response": response }));
        });
    }
}

/// Encerra o Claude Code se o usuário desistir enquanto ele abre.
struct Abandoned(Option<Arc<Claude>>);

impl Drop for Abandoned {
    fn drop(&mut self) {
        if let Some(claude) = self.0.take() {
            claude.state().input = None;
            claude.tree().take();
        }
    }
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

/// Um Claude Code aberto só para perguntar algo, sem conversa e sem gastar a cota.
struct Consultation {
    input: ChildStdin,
    output: BufReader<ChildStdout>,
    _child: Child,
    /// Encerra tudo ao fim da consulta, mesmo abandonada.
    _tree: Tree,
}

impl Consultation {
    fn start(provider: &ProviderConfig) -> Result<Self> {
        let mut command = hidden(find_claude()?);
        command
            .args(["-p", "--input-format=stream-json", "--output-format=stream-json"])
            .args(["--verbose", "--setting-sources=project,local"]);
        if let Some(key) = &provider.api_key {
            command.env("ANTHROPIC_API_KEY", key);
        }
        let mut child = command
            .env_remove("CLAUDECODE")
            .current_dir(std::env::temp_dir())
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .kill_on_drop(true)
            .spawn()
            .context("não foi possível iniciar o Claude Code")?;
        Ok(Self {
            input: child.stdin.take().expect("pipe"),
            output: BufReader::new(child.stdout.take().expect("pipe")),
            _tree: Tree::of(&child),
            _child: child,
        })
    }

    /// Um pedido recusado volta como resposta vazia.
    async fn ask(&mut self, request: Value) -> Result<Value> {
        let id = request["subtype"].clone();
        let message = json!({ "type": "control_request", "request_id": id, "request": request });
        self.input.write_all(format!("{message}\n").as_bytes()).await?;
        while let Some(line) = next_line(&mut self.output).await {
            let mut message: Value = serde_json::from_str(&line).unwrap_or_default();
            if message["type"] == "control_response" && message["response"]["request_id"] == id {
                return Ok(message["response"]["response"].take());
            }
        }
        Err(anyhow!("o Claude Code encerrou sem responder"))
    }

    async fn run<T>(mut self, questions: impl AsyncFnOnce(&mut Self) -> Result<T>) -> Result<T> {
        let answer = tokio::time::timeout(CONSULT_TIMEOUT, questions(&mut self)).await;
        answer.context("o Claude Code não respondeu")?
    }
}

/// Quanto do plano foi usado.
pub async fn limits(provider: &ProviderConfig) -> Result<Vec<Limit>> {
    let questions = async |claude: &mut Consultation| {
        claude.ask(json!({ "subtype": INITIALIZE })).await?;
        let usage = json!({ "subtype": GET_USAGE, "skip_behaviors": true });
        Ok(read_limits(&claude.ask(usage).await?))
    };
    Consultation::start(provider)?.run(questions).await
}

/// Os modelos da conta, com o padrão dela em primeiro, e o esforço que cada um usa.
pub async fn models(provider: &ProviderConfig) -> Result<Vec<ModelItem>> {
    let questions = async |claude: &mut Consultation| {
        let started = claude.ask(json!({ "subtype": INITIALIZE })).await?;
        let mut models = Vec::new();
        for (mut model, thinks) in offered(&started) {
            if thinks {
                let choose = json!({ "subtype": "set_model", "model": model.id });
                claude.ask(choose).await?;
                let settings = claude.ask(json!({ "subtype": GET_SETTINGS })).await?;
                model.effort = settings["applied"]["effort"].as_str().map(str::to_owned);
            }
            models.push(model);
        }
        Ok(models)
    };
    Consultation::start(provider)?.run(questions).await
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

impl AgentAdapter for Claude {
    fn send(self: Arc<Self>, text: String, attachments: Attachments) {
        let (text, called) = library::command(&text, &self.shelf);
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
        {
            let mut state = self.state();
            (state.busy, state.interrupted, state.called) = (true, false, called);
        }
        let message = json!({ "role": "user", "content": content });
        if !self.write(json!({ "type": "user", "message": message, "parent_tool_use_id": null })) {
            self.fail("a sessão do Claude foi encerrada; abra a conversa de novo para continuar".into());
        }
    }

    fn respond_permission(&self, id: &str, allow: bool) {
        self.permissions.respond(id, allow);
    }

    fn set_effort(&self, effort: &str) {
        // Soma-se ao que foi dado em `--settings`, e some com o processo.
        let request = json!({ "subtype": "apply_flag_settings", "settings": { "effortLevel": effort } });
        self.write(json!({ "type": "control_request", "request_id": uuid(), "request": request }));
        self.ask(GET_SETTINGS);
    }

    fn snapshot(&self) -> Value {
        json!({ "sessionId": self.state().session_id })
    }

    fn interrupt(&self) {
        {
            let mut state = self.state();
            if !state.busy {
                return;
            }
            state.interrupted = true;
        }
        self.permissions.deny_all();
        self.request(&uuid(), "interrupt");
    }

    fn dispose(&self) -> BoxFuture<'_, ()> {
        self.interrupt();
        self.permissions.deny_all();
        self.state().input = None;
        Box::pin(async {
            let mut exited = self.exited.clone();
            let mut left = async || {
                let exit = exited.wait_for(|exited| *exited);
                tokio::time::timeout(EXIT_TIMEOUT, exit).await.is_ok()
            };
            if !left().await {
                self.tree().take();
                left().await;
            }
        })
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
}
