//! Contrato comum a todos os provedores. Para incluir um que não se encaixe nos
//! existentes, implemente `AgentAdapter` e registre-o em `providers`.

use super::attach::Attachments;
use super::config::{Paths, ProviderConfig};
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
    pub paths: Paths,
}

/// O que um adaptador emite. O host acrescenta a conversa a que pertence.
#[derive(Debug, Clone, PartialEq)]
pub enum AgentEvent {
    Session { model: String },
    TextDelta(String),
    ToolUse { name: String, input: Value },
    PermissionRequest { id: String, tool: String, input: Value },
    TurnEnd { ok: bool },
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

/// Pedidos de permissão em aberto.
pub struct PermissionGate {
    emit: Emit,
    waiting: Mutex<HashMap<String, oneshot::Sender<bool>>>,
}

impl PermissionGate {
    pub fn new(emit: Emit) -> Self {
        Self {
            emit,
            waiting: Mutex::default(),
        }
    }

    fn waiting(&self) -> std::sync::MutexGuard<'_, HashMap<String, oneshot::Sender<bool>>> {
        self.waiting.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// Pergunta ao usuário. Sem resposta possível, conta como negado.
    pub async fn request(&self, id: String, tool: String, input: Value) -> bool {
        let (sender, answer) = oneshot::channel();
        self.waiting().insert(id.clone(), sender);
        (self.emit)(AgentEvent::PermissionRequest { id, tool, input });
        answer.await.unwrap_or(false)
    }

    pub fn respond(&self, id: &str, allow: bool) {
        if let Some(sender) = self.waiting().remove(id) {
            _ = sender.send(allow);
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
