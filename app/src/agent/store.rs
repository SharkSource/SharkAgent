//! Conversas salvas, um arquivo JSON por conversa.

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
    /// O que é preciso para retomar; veja `Claude::snapshot`.
    #[serde(default)]
    pub state: Value,
    #[serde(default)]
    pub status: Status,
}

pub struct Store {
    folder: PathBuf,
    index: Option<HashMap<String, ConversationItem>>,
}

impl Store {
    pub fn new(folder: PathBuf) -> Self {
        Self { folder, index: None }
    }

    fn file(&self, id: &str) -> PathBuf {
        self.folder.join(format!("{id}.json"))
    }

    /// Da mais recente para a mais antiga.
    pub fn list(&mut self) -> Result<Vec<ConversationItem>> {
        let mut items: Vec<_> = self.index()?.values().cloned().collect();
        items.sort_by_key(|item| std::cmp::Reverse(item.updated_at));
        Ok(items)
    }

    pub fn read(&self, id: &str) -> Result<Conversation> {
        let read = || -> Result<Conversation> { Ok(serde_json::from_slice(&std::fs::read(self.file(id))?)?) };
        let mut conversation = read()
            .inspect_err(|error| log(format!("conversa {id} ilegível: {error}")))
            .context("esta conversa não existe mais ou está corrompida")?;
        // O nome do arquivo é quem manda: é com ele que a conversa será gravada.
        conversation.item.session_id = id.to_owned();
        // Os outros provedores da versão 1.x guardavam aqui a lista de mensagens.
        conversation.item.old = match &conversation.state {
            Value::Array(_) => true,
            Value::Null => conversation.item.provider != CLAUDE,
            _ => false,
        };
        Ok(conversation)
    }

    pub fn save(&mut self, conversation: &Conversation) -> Result<()> {
        let id = &conversation.item.session_id;
        let item = conversation.item.clone();
        self.index()?.insert(id.clone(), item);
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

    fn index(&mut self) -> Result<&mut HashMap<String, ConversationItem>> {
        if self.index.is_none() {
            std::fs::create_dir_all(&self.folder).context("não foi possível criar a pasta de conversas")?;
            let mut index = HashMap::new();
            for entry in std::fs::read_dir(&self.folder)? {
                let path = entry?.path();
                let id = path.file_stem().and_then(|stem| stem.to_str());
                if let (Some(id), Some("json")) = (id, path.extension().and_then(|e| e.to_str()))
                    && let Ok(conversation) = self.read(id)
                {
                    index.insert(id.to_owned(), conversation.item);
                }
            }
            self.index = Some(index);
        }
        Ok(self.index.as_mut().expect("preenchido acima"))
    }
}
