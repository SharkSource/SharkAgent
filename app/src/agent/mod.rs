//! O agente: fala com os provedores, roda as ferramentas e guarda as conversas.
//! A interface conversa com ele só pelos canais, com as mensagens de `protocol`.

mod adapter;
pub mod attach;
mod bridge;
mod claude;
mod collection;
pub mod config;
pub mod disk;
mod generic;
mod host;
mod incoming;
mod kit;
mod library;
pub mod log;
mod mcp;
mod models;
pub mod paths;
mod protect;
mod providers;
mod secrets;
pub mod servers;
mod shell;
mod source;
mod store;
#[cfg(test)]
mod tests;
mod tools;
mod tree;

use crate::protocol::{Command, Event};
use anyhow::Result;
use config::Paths;
use std::sync::Arc;
use std::time::Duration;
use tokio::sync::{Notify, mpsc};
use tokio::task::JoinHandle;

/// Cobre o tempo que um agente tem para sair sozinho, mais o de encerrá-lo.
const SHUTDOWN_TIMEOUT: Duration = Duration::from_secs(6);

pub struct Agent {
    pub tx: mpsc::UnboundedSender<Command>,
    /// Fecha quando o agente termina.
    pub rx: mpsc::UnboundedReceiver<Event>,
    pub handle: Handle,
}

pub struct Handle {
    shutdown: Arc<Notify>,
    task: JoinHandle<()>,
}

impl Handle {
    /// Salva as conversas e encerra os processos abertos por elas.
    pub async fn shutdown(self) {
        self.shutdown.notify_one();
        _ = tokio::time::timeout(SHUTDOWN_TIMEOUT, self.task).await;
    }
}

/// Precisa rodar dentro de um runtime tokio.
pub fn spawn(paths: Paths) -> Result<Agent> {
    let client = providers::http_client()?;
    let (tx, commands) = mpsc::unbounded_channel();
    let (events, rx) = mpsc::unbounded_channel();
    let shutdown = Arc::new(Notify::new());
    let task = tokio::spawn(host::serve(
        paths,
        client,
        commands,
        events,
        Arc::clone(&shutdown),
    ));
    Ok(Agent {
        tx,
        rx,
        handle: Handle { shutdown, task },
    })
}
