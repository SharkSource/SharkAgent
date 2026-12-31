//! Uma conversa em Markdown, para guardar ou mostrar a alguém.

use super::disk;
use super::secrets::redact;
use super::store::Conversation;
use crate::action;
use crate::protocol::{Call, HistoryEntry, PLAN, QUESTIONS};
use anyhow::{Context, Result};
use serde_json::Value;
use std::path::Path;

pub fn write(conversation: &Conversation, file: &Path) -> Result<()> {
    disk::replace(file, redact(&markdown(conversation))).context("não foi possível gravar o arquivo")
}

/// O plano inteiro, ou as perguntas com as respostas.
fn said(tool: &str, input: &Value) -> Option<String> {
    if tool == PLAN {
        return input["plan"].as_str().map(str::to_owned);
    }
    let questions = input["questions"].as_array().filter(|_| tool == QUESTIONS)?;
    let lines = questions.iter().filter_map(|question| {
        let question = question["question"].as_str()?;
        let answer = input["answers"][question].as_str().unwrap_or("sem resposta");
        Some(format!("- {question} **{answer}**"))
    });
    Some(lines.collect::<Vec<_>>().join("\n"))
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
            HistoryEntry::User { text, files, .. } => {
                let files = files.iter().map(|file| format!("- Anexo: `{file}`"));
                let text = [text.clone()].into_iter().filter(|text| !text.is_empty());
                let files = files.collect::<Vec<_>>().join("\n");
                let files = Some(files).filter(|files| !files.is_empty());
                ("Você", text.chain(files).collect::<Vec<_>>().join("\n\n"))
            }
            HistoryEntry::Agent { text } => ("Claude", text.clone()),
            // Como na tela, só um resumo; não faz parte da resposta.
            HistoryEntry::Thinking { .. } => continue,
            HistoryEntry::Tool(call) => {
                let Call { name, input, .. } = call;
                let action = action::describe(name, input, &item.work_dir);
                let denied = match call {
                    Call { denied: true, .. } => " (negado)",
                    Call { failed: true, .. } => " (falhou)",
                    _ => "",
                };
                let text = format!("{} {}", action.verb, action.target.replace('\n', " "));
                let said = said(name, input).map(|said| format!("\n\n{said}"));
                let said = said.unwrap_or_default();
                ("Claude", format!("> {}{denied}{said}", text.trim()))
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

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn plans_and_answers_are_written_whole() {
        let plan = json!({ "plan": "# Plano\n\n- Um passo" });
        assert_eq!(said(PLAN, &plan).unwrap(), "# Plano\n\n- Um passo");
        let asked = json!({
            "questions": [{ "question": "Cor?" }, { "question": "Fruta?" }],
            "answers": { "Cor?": "Azul" },
        });
        assert_eq!(
            said(QUESTIONS, &asked).unwrap(),
            "- Cor? **Azul**\n- Fruta? **sem resposta**"
        );
        assert_eq!(said("Bash", &plan), None);
    }
}
