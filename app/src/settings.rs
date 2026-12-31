//! Preferências da interface, em `settings.json` ao lado do providers.json.

use crate::agent::disk;
use crate::agent::log::log;
use crate::protocol::Mode;
use crate::voice::Speaker;
use serde::{Deserialize, Serialize};
use std::io::ErrorKind;
use std::path::{Path, PathBuf};

#[derive(Debug, Clone, Copy, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Theme {
    /// O mesmo do Windows.
    #[default]
    System,
    Light,
    Dark,
}

/// O que o usuário escolheu para um projeto, que é só uma pasta.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct ProjectMark {
    pub folder: String,
    /// Vazio, o da pasta.
    pub name: String,
    pub section: String,
    pub pinned: bool,
    pub archived: bool,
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
    pub projects: Vec<ProjectMark>,
    /// Escolhas da última conversa iniciada, para a próxima começar igual.
    pub work_dir: String,
    pub model: String,
    /// Último esforço escolhido; vazio, o padrão do modelo.
    pub effort: String,
    /// Último modo de permissão; "Sem perguntas" nunca fica aqui.
    pub mode: Mode,
    /// Mostrar "Sem perguntas" entre os modos.
    pub bypass_allowed: bool,
    /// Ler em voz alta cada resposta que termina.
    pub read_aloud: bool,
    /// Quanto a voz fala mais rápido que o normal, em porcentagem.
    pub voice_speedup: u32,
    /// Saída de som da voz; nada é a padrão do Windows.
    pub speaker: Option<Speaker>,
    /// O aviso sobre os dados da versão 1.x já foi visto.
    pub old_seen: bool,
    /// O usuário não quer os avisos do Windows.
    pub notices_off: bool,
    /// O usuário não quer que o app se atualize sozinho.
    pub updates_off: bool,
}

fn path() -> PathBuf {
    crate::agent::config::Paths::from_env()
        .providers
        .with_file_name("settings.json")
}

pub fn load() -> Settings {
    read(&path())
}

pub fn save(settings: &Settings) {
    write(&path(), settings);
}

/// Um arquivo ausente ou ilegível vale como as preferências padrão. O ilegível é guardado
/// ao lado, porque a próxima gravação o substituiria.
fn read(path: &Path) -> Settings {
    let text = match std::fs::read(path) {
        Ok(text) => text,
        Err(error) if error.kind() == ErrorKind::NotFound => return Settings::default(),
        Err(error) => {
            log(format!("preferências não lidas: {error}"));
            Vec::new()
        }
    };
    let content = text.strip_prefix(b"\xEF\xBB\xBF").unwrap_or(&text);
    serde_json::from_slice(content).unwrap_or_else(|error| {
        let kept = path.with_file_name("settings.ilegivel.json");
        let copied = std::fs::copy(path, &kept).is_ok();
        log(format!(
            "preferências ilegíveis (cópia guardada: {copied}): {error}"
        ));
        Settings::default()
    })
}

fn write(path: &Path, settings: &Settings) {
    let saved = serde_json::to_string_pretty(settings)
        .map_err(Into::into)
        .and_then(|text| disk::replace(path, text));
    if let Err(error) = saved {
        log(format!("preferências não salvas: {error}"));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_broken_file_is_kept_and_not_lost() {
        let folder = std::env::temp_dir().join(format!("sharkagent-ajustes-{}", std::process::id()));
        std::fs::create_dir_all(&folder).unwrap();
        let file = folder.join("settings.json");
        assert_eq!(read(&file), Settings::default());
        let mut settings = Settings {
            font: "Georgia".into(),
            ..Settings::default()
        };
        settings.projects.push(ProjectMark::default());
        write(&file, &settings);
        assert_eq!(read(&file), settings);
        assert!(!disk::temporary(&file).exists());

        let whole = std::fs::read(&file).unwrap();
        std::fs::write(&file, &whole[..whole.len() / 2]).unwrap();
        assert_eq!(read(&file), Settings::default());
        write(&file, &Settings::default());
        let kept = std::fs::read(folder.join("settings.ilegivel.json")).unwrap();
        assert_eq!(kept, whole[..whole.len() / 2]);
        std::fs::remove_dir_all(&folder).unwrap();
    }
}
