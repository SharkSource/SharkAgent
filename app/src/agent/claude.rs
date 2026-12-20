//! Claude pelo Claude Code instalado na máquina: ferramentas, sessões e permissões
//! são as dele. As skills e os plugins são os da biblioteca do SharkAgent: as
//! configurações pessoais do Claude Code, com o CLAUDE.md global, não são lidas.
//!
//! O `claude` roda como processo filho e troca uma mensagem JSON por linha. As
//! mensagens `control_request` e `control_response` são as que o SDK oficial usa;
//! elas não têm documentação pública e podem mudar entre versões.

use super::adapter::{AgentAdapter, AgentEvent, BoxFuture, Emit, PermissionGate, SessionConfig, uuid};
use super::attach::Attachments;
use super::library::{self, Shelf};
use super::log::log;
use super::shell::{hidden, kill_tree};
use anyhow::{Context, Result, anyhow};
use serde_json::{Value, json};
use std::path::PathBuf;
use std::process::Stdio;
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::time::Duration;
use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};
use tokio::process::{Child, ChildStdout};
use tokio::sync::{mpsc, oneshot, watch};

const START_TIMEOUT: Duration = Duration::from_secs(60);
/// Tempo para o processo sair sozinho antes de ser encerrado.
const EXIT_TIMEOUT: Duration = Duration::from_secs(2);
const INITIALIZE: &str = "initialize";

pub struct Claude {
    emit: Emit,
    permissions: PermissionGate,
    pid: u32,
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
        if config.model != "default" {
            command.arg(format!("--model={}", config.model));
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
        let pid = child.id().context("o Claude Code encerrou ao iniciar")?;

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
            pid,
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
                complaint: String::new(),
            }),
        });
        let stdout = child.stdout.take().expect("pipe");
        tokio::spawn(Arc::clone(&this).read(child, stdout, exit));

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
        this.announce();
        Ok(this)
    }

    fn state(&self) -> MutexGuard<'_, State> {
        self.state.lock().unwrap_or_else(PoisonError::into_inner)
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
            let mut lines = BufReader::new(stderr).lines();
            while let Ok(Some(line)) = lines.next_line().await {
                log(format!("claude: {line}"));
                this.state().complaint = line;
            }
        });

        let mut lines = BufReader::new(stdout).lines();
        while let Ok(Some(line)) = lines.next_line().await {
            match serde_json::from_str(&line) {
                Ok(message) => self.handle(message),
                Err(error) => log(format!("linha do claude ignorada: {error}")),
            }
        }
        _ = child.wait().await;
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
                if response["request_id"] == INITIALIZE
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
                    .respond(message["request_id"].as_str().unwrap_or_default(), false);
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
            let exit = exited.wait_for(|exited| *exited);
            if tokio::time::timeout(EXIT_TIMEOUT, exit).await.is_err() {
                kill_tree(self.pid).await;
            }
        })
    }
}
