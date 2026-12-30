//! Uma conversa em Markdown, para guardar ou mostrar a alguém.

use super::disk;
use super::secrets::redact;
use super::store::Conversation;
use crate::action;
use crate::protocol::HistoryEntry;
use anyhow::{Context, Result};
use std::path::Path;

pub fn write(conversation: &Conversation, file: &Path) -> Result<()> {
    disk::replace(file, redact(&markdown(conversation))).context("não foi possível gravar o arquivo")
}

fn markdown(conversation: &Conversation) -> String {
    let item = &conversation.item;
    let mut parts = vec![format!("# {}", item.title)];
    if !item.work_dir.is_empty() {
        parts.push(format!("Pasta: `{}`", item.work_dir));
    }
    // Quem fala só é dito quando muda.
    let mut speaker = "";
    for entry in &conversation.entries {
        let (who, text) = match entry {
            HistoryEntry::User { text, files } => {
                let files = files.iter().map(|file| format!("- Anexo: `{file}`"));
                let text = [text.clone()].into_iter().filter(|text| !text.is_empty());
                let files = files.collect::<Vec<_>>().join("\n");
                let files = Some(files).filter(|files| !files.is_empty());
                ("Você", text.chain(files).collect::<Vec<_>>().join("\n\n"))
            }
            HistoryEntry::Agent { text } => ("Claude", text.clone()),
            HistoryEntry::Tool { name, input, denied } => {
                let action = action::describe(name, input, &item.work_dir);
                let denied = if *denied { " (negado)" } else { "" };
                let text = format!("{} {}", action.verb, action.target.replace('\n', " "));
                ("Claude", format!("> {}{denied}", text.trim()))
            }
            HistoryEntry::Error { text } => ("Claude", format!("> Erro: {text}")),
            HistoryEntry::Notice { text } => ("Claude", format!("> {text}")),
        };
        if who != speaker {
            speaker = who;
            parts.push(format!("## {who}"));
        }
        parts.push(text);
    }
    parts.join("\n\n") + "\n"
}
