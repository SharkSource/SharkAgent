//! O agente: conduz o Claude Code e guarda as conversas.
//! A interface conversa com ele só pelos canais, com as mensagens de `protocol`.

mod asks;
pub mod attach;
mod bridge;
pub mod browser;
mod claude;
mod cli;
pub mod config;
pub mod disk;
mod events;
mod export;
mod extensions;
mod fields;
mod files;
mod git;
mod host;
pub mod http;
mod incoming;
pub mod log;
pub mod memory;
pub mod migration;
pub mod paths;
pub mod plugins;
mod protect;
pub mod rules;
mod runs;
mod secrets;
pub mod servers;
mod sessions;
mod setup;
mod shell;
mod skills;
mod source;
mod store;
mod terminal;
#[cfg(test)]
mod tests;
mod tree;
mod trust;

use crate::protocol::{Command, Event};
use anyhow::Result;
use config::Paths;
pub use events::{now, uuid};
pub use secrets::redact;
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
    let client = http::client()?;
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
