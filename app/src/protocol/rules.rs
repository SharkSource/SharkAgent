//! O que o Claude Code segue sem que se peça: as regras de permissão, os hooks e os textos com
//! instruções.

use super::Scope;
use serde::{Deserialize, Serialize};

/// O que uma regra faz, na ordem em que o Claude Code as confere: a primeira que serve é a que vale.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Effect {
    Deny,
    Ask,
    #[default]
    Allow,
}

impl Effect {
    pub const ALL: [Self; 3] = [Self::Deny, Self::Ask, Self::Allow];

    /// Como o Claude Code o chama.
    pub fn word(self) -> &'static str {
        match self {
            Self::Deny => "deny",
            Self::Ask => "ask",
            Self::Allow => "allow",
        }
    }
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct Rule {
    pub effect: Effect,
    /// Como o Claude Code a escreve, ex.: `Bash(npm test:*)`.
    pub text: String,
    /// `Other` é a que a empresa definiu.
    pub scope: Scope,
}

/// Uma pasta de fora do projeto em que o Claude também trabalha.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct ExtraFolder {
    pub folder: String,
    pub scope: Scope,
}

/// Um programa que o Claude Code roda sozinho quando algo acontece.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct Hook {
    pub event: String,
    /// Com que ferramentas; vazio vale para todas.
    pub matcher: String,
    pub runs: String,
    pub scope: Scope,
    /// Onde está escrito; vazio nos da empresa.
    pub file: String,
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct RuleBook {
    pub rules: Vec<Rule>,
    pub folders: Vec<ExtraFolder>,
    pub hooks: Vec<Hook>,
    /// Um dos arquivos desliga todos os hooks.
    pub hooks_off: bool,
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum MemoryKind {
    /// Do usuário, em todas as pastas.
    #[default]
    User,
    /// Vai junto com o projeto.
    Project,
    /// Do usuário, só no projeto.
    Local,
    Company,
    /// O que o Claude anotou sozinho.
    Note,
}

/// Um texto que o Claude lê quando a conversa começa.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct MemoryFile {
    pub kind: MemoryKind,
    /// O que mostrar: o caminho a partir da pasta dele.
    pub name: String,
    pub file: String,
    /// Falso é um que ainda pode ser criado.
    pub exists: bool,
    pub lines: usize,
    /// Os arquivos com que ele é lido; vazio é sempre.
    pub only: String,
    pub description: String,
}

/// As anotações que o Claude faz sozinho em cada projeto.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct Notes {
    pub on: bool,
    /// Quem já decidiu isso no lugar do usuário.
    pub decided: Option<String>,
    pub folder: String,
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct Memory {
    pub files: Vec<MemoryFile>,
    pub notes: Notes,
}
