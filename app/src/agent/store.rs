//! Conversas das versões 1.x, um arquivo JSON por conversa. As de hoje são do Claude Code; veja
//! `sessions`.

use super::disk;
use super::log::log;
use super::secrets::redact;
use crate::protocol::{ConversationItem, HistoryEntry, Status};
use anyhow::{Context, Result};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::collections::HashMap;
use std::io::ErrorKind;
use std::path::PathBuf;

/// Vai em `ConversationItem::provider`.
pub const CLAUDE: &str = "claude";

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Conversation {
    #[serde(flatten)]
    pub item: ConversationItem,
    pub entries: Vec<HistoryEntry>,
    /// O que é preciso para retomar: a conversa do Claude Code em `sessionId`.
    #[serde(default)]
    pub state: Value,
    #[serde(default)]
    pub status: Status,
}

impl Conversation {
    /// A conversa do Claude Code que esta continua, se alguma.
    pub fn session(&self) -> Option<&str> {
        self.state["sessionId"].as_str()
    }
}

struct Saved {
    item: ConversationItem,
    session: Option<String>,
}

pub struct Store {
    folder: PathBuf,
    index: Option<HashMap<String, Saved>>,
}

impl Store {
    pub fn new(folder: PathBuf) -> Self {
        Self { folder, index: None }
    }

    fn file(&self, id: &str) -> PathBuf {
        self.folder.join(format!("{id}.json"))
    }

    /// As conversas e, de cada uma, a do Claude Code que ela continua.
    pub fn list(&mut self) -> Result<Vec<(ConversationItem, Option<String>)>> {
        let saved = self.index()?.values();
        Ok(saved
            .map(|saved| (saved.item.clone(), saved.session.clone()))
            .collect())
    }

    pub fn has(&mut self, id: &str) -> bool {
        self.index().is_ok_and(|index| index.contains_key(id))
    }

    pub fn read(&self, id: &str) -> Result<Conversation> {
        let read = || -> Result<Conversation> { Ok(serde_json::from_slice(&std::fs::read(self.file(id))?)?) };
        let mut conversation = read()
            .inspect_err(|error| log(format!("conversa {id} ilegível: {error}")))
            .context("esta conversa não existe mais ou está corrompida")?;
        // O nome do arquivo é quem manda: é com ele que a conversa será gravada.
        conversation.item.session_id = id.to_owned();
        // Se o Claude Code ainda a tiver, é a dele que aparece; veja `Host::adopt`.
        conversation.item.old = true;
        Ok(conversation)
    }

    pub fn save(&mut self, conversation: &Conversation) -> Result<()> {
        let id = &conversation.item.session_id;
        let saved = Saved {
            item: conversation.item.clone(),
            session: conversation.session().map(str::to_owned),
        };
        self.index()?.insert(id.clone(), saved);
        disk::replace(&self.file(id), redact(&serde_json::to_string(conversation)?))
            .context("não foi possível salvar a conversa")
    }

    pub fn remove(&mut self, id: &str) -> Result<()> {
        self.index()?.remove(id);
        match std::fs::remove_file(self.file(id)) {
            Err(error) if error.kind() != ErrorKind::NotFound => {
                Err(error).context("não foi possível excluir a conversa")
            }
            _ => Ok(()),
        }
    }

    fn index(&mut self) -> Result<&mut HashMap<String, Saved>> {
        if self.index.is_none() {
            let mut index = HashMap::new();
            let entries = match std::fs::read_dir(&self.folder) {
                Ok(entries) => Some(entries),
                Err(error) if error.kind() == ErrorKind::NotFound => None,
                Err(error) => return Err(error).context("não foi possível ler a pasta de conversas"),
            };
            for entry in entries.into_iter().flatten() {
                let path = entry?.path();
                let id = path.file_stem().and_then(|stem| stem.to_str());
                if let (Some(id), Some("json")) = (id, path.extension().and_then(|e| e.to_str()))
                    && let Ok(conversation) = self.read(id)
                {
                    let session = conversation.session().map(str::to_owned);
                    let item = conversation.item;
                    index.insert(id.to_owned(), Saved { item, session });
                }
            }
            self.index = Some(index);
        }
        Ok(self.index.as_mut().expect("preenchido acima"))
    }
}
