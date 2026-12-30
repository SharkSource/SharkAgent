//! O que uma conversa com o Claude emite, os pedidos de permissão em aberto e o aviso de parar.

use crate::protocol::{Answer, Answers, Catalog, Limit, Status, Terms};
use serde_json::Value;
use std::collections::HashMap;
use std::hash::{BuildHasher, Hasher, RandomState};
use std::sync::{Arc, Mutex, PoisonError};
use tokio::sync::{oneshot, watch};

/// O host acrescenta a conversa a que pertence.
#[derive(Debug, Clone, PartialEq)]
pub enum AgentEvent {
    Session {
        model: String,
    },
    TextDelta(String),
    ToolUse {
        name: String,
        input: Value,
    },
    PermissionRequest {
        id: String,
        tool: String,
        input: Value,
        terms: Terms,
    },
    PermissionClosed {
        id: String,
        denied: bool,
        /// O que o usuário respondeu, se eram perguntas.
        answers: Answers,
    },
    TurnEnd {
        ok: bool,
    },
    Status(Status),
    Limits(Vec<Limit>),
    Catalog(Catalog),
    /// Algo que aconteceu e não é uma fala.
    Notice(String),
    Error(String),
}

pub type Emit = Arc<dyn Fn(AgentEvent) + Send + Sync>;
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

/// Pedidos de permissão em aberto.
pub struct PermissionGate {
    emit: Emit,
    waiting: Mutex<HashMap<String, oneshot::Sender<Reply>>>,
}

/// Ausente se quem pediu não precisa mais da resposta.
type Reply = Option<Answer>;

/// Avisa que o pedido acabou, mesmo que quem esperava a resposta tenha sido descartado.
struct Open<'a> {
    gate: &'a PermissionGate,
    id: String,
    denied: bool,
    answers: Answers,
}

impl Drop for Open<'_> {
    fn drop(&mut self) {
        self.gate.waiting().remove(&self.id);
        (self.gate.emit)(AgentEvent::PermissionClosed {
            id: std::mem::take(&mut self.id),
            denied: self.denied,
            answers: std::mem::take(&mut self.answers),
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

    fn waiting(&self) -> std::sync::MutexGuard<'_, HashMap<String, oneshot::Sender<Reply>>> {
        self.waiting.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// Pergunta ao usuário. Vale já ao voltar: o pedido pode ser retirado antes de alguém
    /// começar a esperar a resposta. Precisa ser seguida de `wait`.
    pub fn ask(&self, id: String, tool: String, input: Value, terms: Terms) -> oneshot::Receiver<Reply> {
        let (sender, answer) = oneshot::channel();
        self.waiting().insert(id.clone(), sender);
        (self.emit)(AgentEvent::PermissionRequest {
            id,
            tool,
            input,
            terms,
        });
        answer
    }

    /// Sem resposta possível, conta como negado.
    pub async fn wait(&self, id: String, reply: oneshot::Receiver<Reply>) -> Answer {
        let mut open = Open {
            gate: self,
            id,
            denied: true,
            answers: Answers::new(),
        };
        let refused = Answer::Deny(String::new());
        let reply = reply.await.unwrap_or_else(|_| Some(refused.clone()));
        open.denied = reply.as_ref().is_some_and(Answer::is_denied);
        if let Some(Answer::Answers(answers)) = &reply {
            open.answers.clone_from(answers);
        }
        reply.unwrap_or(refused)
    }

    pub fn respond(&self, id: &str, answer: Answer) {
        self.close(id, Some(answer));
    }

    /// O pedido foi resolvido de outro modo, e a resposta do usuário não importa mais.
    pub fn withdraw(&self, id: &str) {
        self.close(id, None);
    }

    fn close(&self, id: &str, reply: Reply) {
        let sender = self.waiting().remove(id);
        if let Some(sender) = sender {
            _ = sender.send(reply);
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
