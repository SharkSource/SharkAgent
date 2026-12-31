//! O que uma conversa com o Claude emite, os pedidos de permissão em aberto e o aviso de parar.

use crate::protocol::{Answer, Answers, Call, Catalog, HistoryEntry, Limit, PageAsk, Status, Task, Terms};
use serde_json::Value;
use std::collections::HashMap;
use std::hash::{BuildHasher, Hasher, RandomState};
use std::sync::{Arc, Mutex, PoisonError};
use std::time::{SystemTime, UNIX_EPOCH};
use tokio::sync::{oneshot, watch};

/// O host acrescenta a conversa a que pertence.
#[derive(Debug, Clone, PartialEq)]
pub enum AgentEvent {
    Session {
        model: String,
    },
    TextDelta(String),
    Thinking {
        text: String,
        seconds: Option<u64>,
    },
    ToolUse(Call),
    ToolResult {
        id: String,
        output: String,
        failed: bool,
    },
    /// O que um subagente disse ou fez.
    Inside {
        call: String,
        entry: HistoryEntry,
    },
    Task(Task),
    /// Começou a ler a mensagem ou, sem nenhuma, a responder sozinho.
    Reading(Option<String>),
    /// A mensagem saiu da fila sem ser lida.
    Withdrawn(String),
    PermissionRequest(Request),
    PermissionClosed {
        id: String,
        denied: bool,
        /// O que o usuário respondeu, se eram perguntas.
        answers: Answers,
    },
    Page {
        id: u64,
        sites: Vec<String>,
        ask: PageAsk,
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

#[derive(Debug, Clone, PartialEq)]
pub struct Request {
    pub id: String,
    /// `Call::id` da ação.
    pub call: String,
    pub tool: String,
    pub input: Value,
    pub terms: Terms,
}

/// Pedidos de permissão em aberto.
pub struct PermissionGate {
    emit: Emit,
    waiting: Mutex<HashMap<String, Waiting>>,
}

struct Waiting {
    reply: oneshot::Sender<Reply>,
    /// O subagente que pediu, se foi um.
    helper: Option<String>,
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

    fn waiting(&self) -> std::sync::MutexGuard<'_, HashMap<String, Waiting>> {
        self.waiting.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// Pergunta ao usuário. Vale já ao voltar: o pedido pode ser retirado antes de alguém
    /// começar a esperar a resposta. Precisa ser seguida de `wait`.
    pub fn ask(&self, request: Request, helper: Option<String>) -> oneshot::Receiver<Reply> {
        let (reply, answer) = oneshot::channel();
        self.waiting()
            .insert(request.id.clone(), Waiting { reply, helper });
        (self.emit)(AgentEvent::PermissionRequest(request));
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
        let waiting = self.waiting().remove(id);
        if let Some(waiting) = waiting {
            _ = waiting.reply.send(reply);
        }
    }

    /// Os que seguram a resposta; os de subagentes em segundo plano continuam valendo.
    pub fn deny_awaited(&self, background: &[String]) {
        let stays = |helper: &String| background.contains(helper);
        self.waiting()
            .retain(|_, waiting| waiting.helper.as_ref().is_some_and(stays));
    }

    pub fn deny_all(&self) {
        self.waiting().clear();
    }
}

/// Milissegundos desde 1970.
pub fn now() -> u64 {
    let time = SystemTime::now().duration_since(UNIX_EPOCH);
    time.map_or(0, |time| time.as_millis() as u64)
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
