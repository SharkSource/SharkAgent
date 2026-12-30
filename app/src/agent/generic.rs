//! Agente próprio: alterna modelo e ferramentas até o modelo responder sem pedir
//! nenhuma. Serve a qualquer provedor que `models` saiba chamar.

use super::adapter::{
    AgentAdapter, AgentEvent, BoxFuture, Cancel, Emit, PermissionGate, SessionConfig, uuid,
};
use super::attach::Attachments;
use super::kit::{self, Kit};
use super::library::{self, Shelf};
use super::models::{Message, Model, Reply, ToolCall};
use super::secrets::redact;
use super::shell;
use super::tools::{self, Definition, Tool};
use anyhow::{Context, Result, bail, ensure};
use serde_json::{Value, json};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use tokio::sync::watch;
use tokio::task::JoinHandle;

const MAX_STEPS: usize = 50;

pub struct Generic {
    emit: Emit,
    model: Model,
    context: Arc<tools::Context>,
    shelf: Shelf,
    kit: Arc<Kit>,
    permissions: PermissionGate,
    history: Mutex<Vec<Message>>,
    turn: Mutex<Option<(watch::Sender<bool>, JoinHandle<()>)>>,
}

/// Uma sequência de passos do modelo: a da conversa ou a de um agente de plugin.
struct Job<'a> {
    instructions: String,
    tools: Vec<Definition>,
    history: &'a Mutex<Vec<Message>>,
    /// O texto de um agente de plugin vai só para quem o chamou.
    visible: bool,
}

fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(PoisonError::into_inner)
}

impl Generic {
    pub fn start(config: SessionConfig, model: Model, emit: Emit) -> Result<Arc<dyn AgentAdapter>> {
        let history = match config.resume {
            Value::Null => Vec::new(),
            saved => {
                serde_json::from_value(saved).context("o histórico salvo desta conversa não pôde ser lido")?
            }
        };
        let shelf = Shelf::new(&config.paths, &config.work_dir);
        let (helpers, servers) = library::kit(&shelf);
        emit(AgentEvent::Session { model: config.model });
        Ok(Arc::new(Self {
            permissions: PermissionGate::new(Arc::clone(&emit)),
            emit,
            kit: Arc::new(Kit::new(helpers, servers, &config.work_dir, &model.client)),
            shelf,
            model,
            context: Arc::new(tools::Context {
                work_dir: config.work_dir,
                protected: config.paths.providers,
            }),
            history: Mutex::new(history),
            turn: Mutex::default(),
        }))
    }

    fn instructions(&self) -> String {
        let own = [
            "Você é um agente de programação que trabalha na máquina do usuário por meio de ferramentas.",
            &format!("Pasta de trabalho: {}", self.context.work_dir.display()),
            &format!(
                "Sistema: {}. Os comandos rodam em {}.",
                std::env::consts::OS,
                shell::NAME
            ),
            "Leia os arquivos relevantes antes de alterá-los e siga o estilo do código existente.",
            "Se o usuário negar uma ação, não tente contorná-la; explique o que faria e pergunte como seguir.",
            "Depois de alterar código, verifique o resultado quando houver um teste ou build disponível.",
            kit::HINT,
            "Responda no idioma do usuário, de forma direta.",
        ];
        let text = format!("{}\n\n{}", own.join("\n"), library::guide(&self.shelf));
        text.trim_end().to_owned()
    }

    async fn turn(&self, text: String, attachments: Attachments, cancel: Cancel) {
        let text = library::expand(&text, &self.shelf);
        let text = [text, attachments.text].join("\n\n").trim().to_owned();
        lock(&self.history).push(Message::User {
            text,
            images: attachments.images,
        });
        let job = Job {
            instructions: self.instructions(),
            tools: self.tools(),
            history: &self.history,
            visible: true,
        };
        let ok = match self.run(&job, &cancel).await {
            Ok(()) => !cancel.is_cancelled(),
            Err(error) => {
                if !cancel.is_cancelled() {
                    (self.emit)(AgentEvent::Error(error.to_string()));
                }
                false
            }
        };
        (self.emit)(AgentEvent::TurnEnd { ok });
    }

    fn tools(&self) -> Vec<Definition> {
        let own = tools::definitions().into_iter();
        let skills = kit::skill_tool(&library::offered(&self.shelf));
        own.chain(self.kit.definitions()).chain(skills).collect()
    }

    async fn run(&self, job: &Job<'_>, cancel: &Cancel) -> Result<()> {
        let history = job.history;
        for _ in 0..MAX_STEPS {
            let messages = lock(history).clone();
            let mut reply = Reply::default();
            let on_text = |text: &str| {
                if job.visible {
                    (self.emit)(AgentEvent::TextDelta(text.to_owned()));
                }
            };
            let step = self
                .model
                .step(&job.instructions, &messages, &job.tools, &mut reply, &on_text);
            let result = tokio::select! {
                result = step => result,
                () = cancel.wait() => Ok(()),
            };
            let limits = lock(&self.model.limits).clone();
            if !limits.is_empty() {
                (self.emit)(AgentEvent::Limits(limits));
            }
            if result.is_err() || cancel.is_cancelled() {
                // Guarda só o que o usuário já viu, para o modelo saber onde parou.
                if !reply.text.is_empty() {
                    let text = reply.text;
                    lock(history).push(Message::Assistant(Reply {
                        text,
                        ..Reply::default()
                    }));
                }
                return result;
            }

            let calls = reply.calls.clone();
            lock(history).push(Message::Assistant(reply));
            if calls.is_empty() {
                return Ok(());
            }
            // Todo pedido precisa de um resultado, mesmo após interrupção; sem
            // isso os provedores rejeitam o histórico no turno seguinte.
            for call in calls {
                let outcome = self.call(job, &call, cancel).await;
                let ok = outcome.is_ok();
                let text = outcome.unwrap_or_else(|error| format!("Erro: {error:#}"));
                lock(history).push(Message::Tool {
                    call_id: call.id,
                    name: call.name,
                    text: redact(&text),
                    ok,
                });
            }
            if cancel.is_cancelled() {
                return Ok(());
            }
        }
        bail!("o agente parou após {MAX_STEPS} passos; envie outra mensagem para continuar");
    }

    /// Pergunta ao usuário. Se ele não permitir, devolve o que dizer ao modelo.
    async fn refused(&self, name: &str, input: Value, cancel: &Cancel) -> Option<String> {
        let request = self.permissions.request(uuid(), name.to_owned(), input);
        let allowed = tokio::select! {
            allowed = request => allowed,
            () = cancel.wait() => false,
        };
        if cancel.is_cancelled() {
            return Some("Interrompido pelo usuário.".into());
        }
        (!allowed).then(|| "O usuário negou esta ação.".into())
    }

    /// Roda um agente de plugin até ele terminar e devolve a última resposta dele.
    fn delegate<'a>(
        &'a self,
        agent: &'a str,
        task: &'a str,
        cancel: &'a Cancel,
    ) -> BoxFuture<'a, Result<String>> {
        Box::pin(async move {
            let helper = self.kit.helper(agent)?;
            let history = Mutex::new(vec![Message::User {
                text: task.to_owned(),
                images: Vec::new(),
            }]);
            // Um ajudante não aciona outros.
            let allowed = |tool: &Definition| tool.0 != kit::DELEGATE && helper.can_use(tool.0);
            let job = Job {
                instructions: format!("{}\n\n{}", self.instructions(), helper.prompt),
                tools: self.tools().into_iter().filter(allowed).collect(),
                history: &history,
                visible: false,
            };
            self.run(&job, cancel).await?;
            let history = lock(&history);
            let answer = history.iter().rev().find_map(|message| match message {
                Message::Assistant(reply) if !reply.text.is_empty() => Some(reply.text.clone()),
                _ => None,
            });
            Ok(answer.unwrap_or_else(|| "O agente terminou sem resposta.".into()))
        })
    }

    /// Ferramentas que vêm da biblioteca.
    async fn call_kit(&self, call: &ToolCall, cancel: &Cancel) -> Result<String> {
        let text = |field: &str| {
            let text = call.input[field].as_str().filter(|text| !text.trim().is_empty());
            text.with_context(|| format!("chamada inválida de {}: falta {field}", call.name))
        };
        let announce = |input: &Value| {
            (self.emit)(AgentEvent::ToolUse {
                name: call.name.clone(),
                input: input.clone(),
            });
        };
        let work: BoxFuture<'_, Result<String>> = match call.name.as_str() {
            kit::DELEGATE => {
                let (agent, task) = (text("agent")?, text("task")?);
                announce(&call.input);
                // Termina sozinho ao ser interrompido.
                return self.delegate(agent, task, cancel).await;
            }
            kit::SKILL => {
                let name = text("skill")?;
                let request = call.input["request"].as_str().unwrap_or_default();
                let (skill, instructions) = library::load(&self.shelf, name, request)
                    .with_context(|| format!("não existe uma skill chamada {name}"))?;
                let mut shown = json!({ "skill": skill.name });
                if !request.is_empty() {
                    shown["request"] = request.into();
                }
                announce(&shown);
                // Sem a liberação do usuário, escolher uma skill é só uma sugestão.
                if !skill.auto
                    && !skill.always
                    && let Some(answer) = self.refused(&call.name, shown, cancel).await
                {
                    return Ok(answer);
                }
                return Ok(instructions);
            }
            kit::FIND => {
                let query = text("query")?;
                announce(&call.input);
                Box::pin(async move { Ok(self.kit.find(query).await) })
            }
            _ => {
                let tool = text("tool")?;
                self.kit.knows(tool)?;
                // Alguns modelos mandam o objeto como texto.
                let input = match &call.input["input"] {
                    Value::String(text) => {
                        serde_json::from_str(text).context("input não é um objeto JSON")?
                    }
                    Value::Null => json!({}),
                    input => input.clone(),
                };
                let shown = json!({ "tool": tool, "input": input });
                announce(&shown);
                if let Some(answer) = self.refused(&call.name, shown, cancel).await {
                    return Ok(answer);
                }
                Box::pin(async move { self.kit.call(tool, &input).await })
            }
        };
        tokio::select! {
            result = work => result.map(|text| tools::truncate(&text)),
            () = cancel.wait() => Ok("Interrompido pelo usuário.".into()),
        }
    }

    async fn call(&self, job: &Job<'_>, call: &ToolCall, cancel: &Cancel) -> Result<String> {
        if cancel.is_cancelled() {
            return Ok("Interrompido pelo usuário.".into());
        }
        // É também o que limita um agente de plugin às ferramentas dele.
        ensure!(
            job.tools.iter().any(|(name, ..)| *name == call.name),
            "a ferramenta {} não existe aqui",
            call.name
        );
        if [kit::FIND, kit::CALL, kit::DELEGATE, kit::SKILL].contains(&call.name.as_str()) {
            return self.call_kit(call, cancel).await;
        }
        let tool = Tool::parse(&call.name, &call.input)?;
        let input = tool.input();
        (self.emit)(AgentEvent::ToolUse {
            name: call.name.clone(),
            input: input.clone(),
        });
        let asks = tool.needs_permission(&self.context)?;
        if asks && let Some(answer) = self.refused(&call.name, input, cancel).await {
            return Ok(answer);
        }
        tool.run(Arc::clone(&self.context), cancel.clone(), asks).await
    }
}

impl AgentAdapter for Generic {
    fn send(self: Arc<Self>, text: String, attachments: Attachments) {
        let (sender, cancel) = Cancel::new();
        let this = Arc::clone(&self);
        let task = tokio::spawn(async move { this.turn(text, attachments, cancel).await });
        *lock(&self.turn) = Some((sender, task));
    }

    fn respond_permission(&self, id: &str, allow: bool) {
        self.permissions.respond(id, allow);
    }

    fn snapshot(&self) -> Value {
        serde_json::to_value(&*lock(&self.history)).unwrap_or_default()
    }

    fn interrupt(&self) {
        if let Some((sender, _)) = &*lock(&self.turn) {
            sender.send_replace(true);
        }
        self.permissions.deny_all();
    }

    fn dispose(&self) -> BoxFuture<'_, ()> {
        self.interrupt();
        let turn = lock(&self.turn).take();
        Box::pin(async move {
            if let Some((_sender, task)) = turn {
                _ = task.await; // deixa o histórico completo para o snapshot
            }
            self.kit.stop().await;
        })
    }
}
