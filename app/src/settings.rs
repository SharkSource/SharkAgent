//! Preferências da interface, em `settings.json` ao lado do providers.json.

use crate::voice::Speaker;
use serde::{Deserialize, Serialize};
use std::path::PathBuf;

#[derive(Debug, Clone, Copy, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Theme {
    /// O mesmo do Windows.
    #[default]
    System,
    Light,
    Dark,
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Settings {
    pub theme: Theme,
    /// Letra do aplicativo; vazia, a padrão.
    pub font: String,
    /// O mesmo, para os trechos de código.
    pub code_font: String,
    /// O usuário recolheu a lateral.
    pub pane_closed: bool,
    /// Conversas nas abas, para reabri-las na próxima vez.
    pub tabs: Vec<String>,
    /// Escolhas da última conversa iniciada, para a próxima começar igual.
    pub work_dir: String,
    pub provider: String,
    pub model: String,
    /// Ler em voz alta cada resposta que termina.
    pub read_aloud: bool,
    /// Quanto a voz fala mais rápido que o normal, em porcentagem.
    pub voice_speedup: u32,
    /// Saída de som da voz; nada é a padrão do Windows.
    pub speaker: Option<Speaker>,
    /// O usuário não quer que o app se atualize sozinho.
    pub updates_off: bool,
}

fn path() -> PathBuf {
    crate::agent::config::Paths::from_env()
        .providers
        .with_file_name("settings.json")
}

/// Um arquivo ausente ou ilegível vale como as preferências padrão.
pub fn load() -> Settings {
    let text = std::fs::read_to_string(path()).unwrap_or_default();
    serde_json::from_str(&text).unwrap_or_default()
}

pub fn save(settings: &Settings) {
    if let Ok(text) = serde_json::to_string_pretty(settings)
        && let Err(error) = std::fs::write(path(), text)
    {
        crate::agent::log::log(format!("preferências não salvas: {error}"));
    }
}
