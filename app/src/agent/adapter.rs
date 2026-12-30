//! Contrato comum a todos os provedores. Para incluir um que não se encaixe nos
//! existentes, implemente `AgentAdapter` e registre-o em `providers`.

use super::attach::Attachments;
use super::config::{Paths, ProviderConfig};
use crate::protocol::{Limit, Status};
use serde_json::Value;
use std::collections::HashMap;
use std::hash::{BuildHasher, Hasher, RandomState};
use std::path::PathBuf;
use std::pin::Pin;
use std::sync::{Arc, Mutex, PoisonError};
use tokio::sync::{oneshot, watch};

pub struct SessionConfig {
    pub provider: ProviderConfig,
    pub model: String,
    pub work_dir: PathBuf,
    /// Resultado de um `snapshot` anterior, para continuar uma conversa salva;
    /// nulo em uma conversa nova.
    pub resume: Value,
    /// O último conhecido; o esforço é o que a conversa deve usar.
    pub status: Status,
    pub paths: Paths,
}

/// O que um adaptador emite. O host acrescenta a conversa a que pertence.
#[derive(Debug, Clone, PartialEq)]
pub enum AgentEvent {
    Session { model: String },
    TextDelta(String),
    ToolUse { name: String, input: Value },
    PermissionRequest { id: String, tool: String, input: Value },
    PermissionClosed { id: String, denied: bool },
    TurnEnd { ok: bool },
    Status(Status),
    Limits(Vec<Limit>),
    Error(String),
}

pub type Emit = Arc<dyn Fn(AgentEvent) + Send + Sync>;
pub type BoxFuture<'a, T> = Pin<Box<dyn Future<Output = T> + Send + 'a>>;

/// Criar o adaptador inicia a sessão e emite `Session`.
pub trait AgentAdapter: Send + Sync {
    /// Inicia um turno e retorna sem esperar o fim dele. Todo turno termina com
    /// exatamente um `TurnEnd`, inclusive em erro ou interrupção.
    fn send(self: Arc<Self>, text: String, attachments: Attachments);

    fn respond_permission(&self, id: &str, allow: bool);

    /// Vale a partir da próxima resposta. Só o Claude tem essa opção.
    fn set_effort(self: Arc<Self>, _effort: &str) {}

    /// Falso se o programa por trás caiu: a próxima mensagem precisa de outro adaptador.
    fn is_alive(&self) -> bool {
        true
    }

    /// Estado em JSON que permite retomar a conversa.
    fn snapshot(&self) -> Value;

    /// Interrompe o turno atual; a sessão continua utilizável.
    fn interrupt(&self);

    /// Encerra a sessão e os processos dela.
    fn dispose(&self) -> BoxFuture<'_, ()>;
}

/// Aviso de interrupção, compartilhado por tudo que roda em um turno.
#[derive(Clone)]
pub struct Cancel(watch::Receiver<bool>);

impl Cancel {
    pub fn new() -> (watch::Sender<bool>, Self) {
        let (sender, receiver) = watch::channel(false);
        (sender, Self(receiver))
    }

    pub fn is_cancelled(&self) -> bool {
        *self.0.borrow()
    }

    /// Só termina se houver interrupção.
    pub async fn wait(&self) {
        if self.0.clone().wait_for(|cancelled| *cancelled).await.is_err() {
            std::future::pending::<()>().await;
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Answer {
    Allowed,
    Denied,
    /// Quem pediu não precisa mais da resposta.
    Withdrawn,
}

/// Pedidos de permissão em aberto.
pub struct PermissionGate {
    emit: Emit,
    waiting: Mutex<HashMap<String, oneshot::Sender<Answer>>>,
}

/// Avisa que o pedido acabou, mesmo que quem esperava a resposta tenha sido descartado.
struct Open<'a> {
    gate: &'a PermissionGate,
    id: String,
    answer: Answer,
}

impl Drop for Open<'_> {
    fn drop(&mut self) {
        self.gate.waiting().remove(&self.id);
        (self.gate.emit)(AgentEvent::PermissionClosed {
            id: std::mem::take(&mut self.id),
            denied: self.answer == Answer::Denied,
        });
    }
}

impl PermissionGate {
    pub fn new(emit: Emit) -> Self {
        Self {
            emit,
            waiting: Mutex::default(),
        }
    }

    fn waiting(&self) -> std::sync::MutexGuard<'_, HashMap<String, oneshot::Sender<Answer>>> {
        self.waiting.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// Pergunta ao usuário. Sem resposta possível, conta como negado.
    pub async fn request(&self, id: String, tool: String, input: Value) -> bool {
        let answer = self.ask(id.clone(), tool, input);
        self.wait(id, answer).await
    }

    /// A primeira metade de `request`, que vale já ao voltar: o pedido pode ser retirado antes
    /// de alguém começar a esperar a resposta. Precisa ser seguida de `wait`.
    pub fn ask(&self, id: String, tool: String, input: Value) -> oneshot::Receiver<Answer> {
        let (sender, answer) = oneshot::channel();
        self.waiting().insert(id.clone(), sender);
        (self.emit)(AgentEvent::PermissionRequest { id, tool, input });
        answer
    }

    pub async fn wait(&self, id: String, answer: oneshot::Receiver<Answer>) -> bool {
        let mut open = Open {
            gate: self,
            id,
            answer: Answer::Denied,
        };
        open.answer = answer.await.unwrap_or(Answer::Denied);
        open.answer == Answer::Allowed
    }

    pub fn respond(&self, id: &str, allow: bool) {
        self.close(id, if allow { Answer::Allowed } else { Answer::Denied });
    }

    /// O pedido foi resolvido de outro modo, e a resposta do usuário não importa mais.
    pub fn withdraw(&self, id: &str) {
        self.close(id, Answer::Withdrawn);
    }

    fn close(&self, id: &str, answer: Answer) {
        let sender = self.waiting().remove(id);
        if let Some(sender) = sender {
            _ = sender.send(answer);
        }
    }

    pub fn deny_all(&self) {
        self.waiting().clear();
    }
}

/// UUID v4. Identifica conversas e pedidos; não serve como segredo.
pub fn uuid() -> String {
    // Cada RandomState tem chaves próprias, sorteadas pelo sistema operacional.
    let random = || RandomState::new().build_hasher().finish();
    let (a, b) = (random(), random());
    format!(
        "{:08x}-{:04x}-4{:03x}-{:04x}-{:012x}",
        a >> 32,
        (a >> 16) & 0xffff,
        a & 0xfff,
        (b >> 48) & 0x3fff | 0x8000,
        b & 0xffff_ffff_ffff
    )
}
