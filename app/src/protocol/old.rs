//! O que uma versão 1.x deixou e pode ir para o Claude Code.

use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum OldKind {
    #[default]
    Skill,
    Plugin,
    Server,
}

/// O que diz qual é um item.
#[derive(Debug, Clone, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub struct OldId {
    pub kind: OldKind,
    /// A pasta da skill ou do plugin, ou o nome do servidor.
    pub id: String,
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct OldItem {
    pub id: OldId,
    pub name: String,
    /// Em um servidor, o endereço ou o programa, sem chaves.
    pub description: String,
    /// Estava ligado na versão 1.x.
    pub on: bool,
    /// A configuração dele tem uma chave.
    pub has_key: bool,
    /// O que ele pode executar.
    pub runs: Vec<String>,
    /// O Claude Code já tem um com este nome.
    pub present: bool,
    /// Por que não pode ser levado.
    pub problem: Option<String>,
}
