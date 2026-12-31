//! O que o Claude Code tem além dele mesmo: skills, plugins, lojas, agentes e servidores MCP.

use super::{Brought, ExtraFolder, OldId, Rule, Way};
use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SkillSource {
    /// Da pasta do usuário, e vale em todo lugar.
    #[default]
    User,
    Project,
    Plugin,
}

/// Quando uma skill é usada.
#[derive(Debug, Clone, Copy, Default, PartialEq, Serialize, Deserialize)]
pub enum SkillUse {
    /// Também quando o Claude achar que ajuda.
    #[default]
    On,
    /// Só quando o usuário a chama.
    Asked,
    Off,
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct Skill {
    /// O nome da pasta dela, que é como o Claude Code guarda se está ligada.
    pub id: String,
    /// O que se escreve depois da "/".
    pub name: String,
    pub description: String,
    pub source: SkillSource,
    /// Nome do plugin que a traz.
    pub plugin: Option<String>,
    pub usage: SkillUse,
    /// De onde veio; vazia se não dá para buscar uma versão nova.
    pub origin: String,
    /// O caminho do `SKILL.md`.
    pub file: String,
}

/// Um subagente escrito em um arquivo.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct AgentFile {
    pub name: String,
    pub description: String,
    /// Vazio: o da conversa.
    pub model: Option<String>,
    pub source: SkillSource,
    pub plugin: Option<String>,
    pub file: String,
}

/// Onde o Claude Code guardou um plugin ou um servidor.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Scope {
    /// Para o usuário, em todas as pastas.
    #[default]
    User,
    /// Para o usuário, só em uma pasta.
    Local,
    /// Nos arquivos do projeto, e vale para quem os tiver.
    Project,
    /// De um plugin, da conta ou da empresa: aqui não dá para mudar.
    #[serde(other)]
    Other,
}

impl Scope {
    /// Como o Claude Code o chama; nada, se não dá para mudar o que há nele.
    pub fn word(self) -> Option<&'static str> {
        match self {
            Self::User => Some("user"),
            Self::Local => Some("local"),
            Self::Project => Some("project"),
            Self::Other => None,
        }
    }
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct Plugin {
    /// "nome@loja".
    pub id: String,
    pub name: String,
    pub description: String,
    pub version: String,
    pub on: bool,
    pub scope: Scope,
    /// Já vem com o Claude Code.
    pub builtin: bool,
    /// O usuário o desligou, mas o projeto o liga.
    pub forced: bool,
    pub brings: Vec<Brought>,
    /// Tudo o que ele pode executar, uma frase para cada.
    pub runs: Vec<String>,
    /// Onde estão os arquivos dele; vazia nos que vêm com o Claude Code.
    pub folder: String,
}

/// De onde vêm os plugins.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct Store {
    pub name: String,
    /// Repositório, endereço ou pasta.
    pub place: String,
    pub plugins: usize,
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct StoreItem {
    pub id: String,
    pub name: String,
    pub description: String,
    pub store: String,
    pub installed: bool,
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Serialize, Deserialize)]
pub enum ServerStage {
    #[default]
    Connecting,
    Connected,
    Failed,
    /// Pede uma conta, e o usuário ainda não entrou.
    NeedsLogin,
    /// Desligado nesta pasta.
    Off,
}

/// Um servidor MCP.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct Server {
    /// Como o Claude Code o chama.
    pub name: String,
    /// Nome do plugin que o traz.
    pub plugin: Option<String>,
    pub scope: Scope,
    /// Endereço ou programa, sem o que possa ter uma chave.
    pub address: String,
    /// Fica em um endereço, e não neste computador.
    pub remote: bool,
    pub stage: ServerStage,
    pub tools: usize,
    /// Por que não ligou.
    pub problem: Option<String>,
}

/// Algo que o usuário pediu para mudar.
#[derive(Debug, Clone, PartialEq)]
pub enum Extension {
    Skill {
        id: String,
        source: SkillSource,
        usage: SkillUse,
    },
    RemoveSkill(String),
    /// Pelo caminho do arquivo.
    RemoveAgent(String),
    Plugin {
        id: String,
        scope: Scope,
        on: bool,
    },
    InstallPlugin(String),
    UpdatePlugin {
        id: String,
        scope: Scope,
    },
    RemovePlugin {
        id: String,
        scope: Scope,
    },
    /// Repositório, endereço ou pasta.
    AddStore(String),
    UpdateStore(String),
    RemoveStore(String),
    /// Vale só na pasta.
    Server {
        name: String,
        on: bool,
    },
    RemoveServer {
        name: String,
        scope: Scope,
    },
    /// A janela gravou um servidor, por `agent::servers`: as chaves não passam por aqui.
    ServerSaved(String),
    /// Liga de novo um servidor que falhou, também nas conversas abertas.
    Reconnect(String),
    /// Abre o navegador para o usuário entrar.
    Login(String),
    /// Grava regras novas, no lugar de `old`, se há uma.
    SaveRules {
        rules: Vec<Rule>,
        old: Option<Rule>,
    },
    RemoveRule(Rule),
    AddFolder(ExtraFolder),
    RemoveFolder(ExtraFolder),
    /// A janela gravou um texto, por `agent::memory`: ele não passa por aqui.
    MemorySaved(String),
    RemoveMemory(String),
    /// As anotações que o Claude faz sozinho.
    Notes(bool),
    /// Copia o que uma versão 1.x deixou.
    BringOld(Vec<OldId>),
    /// Apaga as chaves que só as versões 1.x usavam.
    EraseOldKeys,
    InstallClaude,
    UpdateClaude,
    /// Abre o navegador para o usuário entrar na conta do Claude.
    SignIn(Way),
    SignOut,
}

/// O que uma mudança muda, e que lista fazer de novo.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Subject {
    /// Skills, plugins e agentes.
    Extensions,
    Servers,
    Stores,
    Rules,
    Memory,
    /// O que ficou das versões 1.x e o Claude Code não vê.
    Old,
    /// O próprio Claude Code e a conta.
    Claude,
}

impl Extension {
    /// O item da tela a que ela diz respeito, onde aparecem o andamento e o erro.
    pub fn item(&self) -> String {
        match self {
            Self::Skill { id, .. } | Self::RemoveSkill(id) => format!("skill:{id}"),
            Self::RemoveAgent(file) => format!("agent:{file}"),
            Self::Plugin { id, .. }
            | Self::InstallPlugin(id)
            | Self::UpdatePlugin { id, .. }
            | Self::RemovePlugin { id, .. } => format!("plugin:{id}"),
            Self::AddStore(_) => "store:".to_owned(),
            Self::UpdateStore(name) | Self::RemoveStore(name) => format!("store:{name}"),
            Self::Server { name, .. }
            | Self::RemoveServer { name, .. }
            | Self::ServerSaved(name)
            | Self::Reconnect(name)
            | Self::Login(name) => format!("server:{name}"),
            Self::SaveRules { rules, old } => {
                let rule = old.as_ref().or(rules.first());
                rule.map_or_else(String::new, rule_item)
            }
            Self::RemoveRule(rule) => rule_item(rule),
            Self::AddFolder(extra) | Self::RemoveFolder(extra) => {
                format!("folder:{:?}:{}", extra.scope, extra.folder)
            }
            Self::MemorySaved(file) | Self::RemoveMemory(file) => format!("memory:{file}"),
            Self::Notes(_) => "notes:".to_owned(),
            Self::BringOld(_) => "old:".to_owned(),
            Self::EraseOldKeys => "old-keys:".to_owned(),
            Self::InstallClaude | Self::UpdateClaude => "claude:".to_owned(),
            Self::SignIn(_) | Self::SignOut => "account:".to_owned(),
        }
    }

    pub fn subject(&self) -> Subject {
        match self {
            Self::Skill { .. }
            | Self::RemoveSkill(_)
            | Self::RemoveAgent(_)
            | Self::Plugin { .. }
            | Self::InstallPlugin(_)
            | Self::UpdatePlugin { .. }
            | Self::RemovePlugin { .. }
            | Self::BringOld(_) => Subject::Extensions,
            Self::AddStore(_) | Self::UpdateStore(_) | Self::RemoveStore(_) => Subject::Stores,
            Self::Server { .. }
            | Self::RemoveServer { .. }
            | Self::ServerSaved(_)
            | Self::Reconnect(_)
            | Self::Login(_) => Subject::Servers,
            Self::SaveRules { .. } | Self::RemoveRule(_) | Self::AddFolder(_) | Self::RemoveFolder(_) => {
                Subject::Rules
            }
            Self::MemorySaved(_) | Self::RemoveMemory(_) | Self::Notes(_) => Subject::Memory,
            Self::EraseOldKeys => Subject::Old,
            Self::InstallClaude | Self::UpdateClaude | Self::SignIn(_) | Self::SignOut => Subject::Claude,
        }
    }

    /// Pode levar minutos, e o usuário pode desistir no meio.
    pub fn can_stop(&self) -> bool {
        matches!(self, Self::Login(_) | Self::SignIn(_) | Self::InstallClaude)
    }
}

fn rule_item(rule: &Rule) -> String {
    format!("rule:{:?}:{}:{}", rule.scope, rule.effect.word(), rule.text)
}
