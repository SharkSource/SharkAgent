//! O que o app precisa para conversar: o Claude Code, uma conta e a ponte com ele.

use serde::{Deserialize, Serialize};

/// O comando que a Anthropic publica para instalar o Claude Code. É este mesmo que roda.
pub const INSTALL: &str = "irm https://claude.ai/install.ps1 | iex";

/// Como entrar na conta.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub enum Way {
    /// A assinatura do Claude.
    Plan,
    /// A conta do Console, cobrada por uso.
    Console,
    /// O login da empresa (SSO).
    Company,
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub enum Step {
    #[default]
    Waiting,
    Ready,
    Failed(String),
}

/// A conta em que o usuário entrou. Só para mostrar: o app não a grava.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct Login {
    pub name: String,
    /// O plano, ou de onde ela vem.
    pub about: String,
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct Setup {
    /// A do Claude Code; nada, se ele não está neste computador.
    pub version: Option<String>,
    /// Antigo demais para o app.
    pub outdated: bool,
    pub login: Option<Login>,
    /// Uma chave de API salva dispensa a conta.
    pub has_key: bool,
    /// O componente que fala com ele, baixado no primeiro uso.
    pub bridge: Step,
}

impl Setup {
    pub fn has_program(&self) -> bool {
        self.version.is_some() && !self.outdated
    }

    pub fn has_account(&self) -> bool {
        self.login.is_some() || self.has_key
    }

    pub fn is_ready(&self) -> bool {
        self.has_program() && self.has_account() && self.bridge == Step::Ready
    }
}
