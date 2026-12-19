//! Mensagens entre a interface e o agente, trocadas por canais. Os eventos são
//! serializáveis para que nenhum saia com uma chave; veja `agent::secrets`.

use serde::{Deserialize, Serialize};
use serde_json::Value;

/// Da interface para o agente.
#[derive(Debug, Clone, PartialEq)]
pub enum Command {
    ListProviders,
    ListConversations,
    /// Skills e plugins; as skills do projeto dependem da pasta.
    ListLibrary {
        work_dir: String,
    },
    /// O que há no Claude Code que ainda não está na biblioteca.
    ListImports,
    ChangeLibrary {
        change: LibraryChange,
        /// A pasta de `LibraryChange::Always` e `Trust`, e da lista enviada em resposta.
        work_dir: String,
    },
    StartSession {
        provider: String,
        model: String,
        work_dir: String,
    },
    OpenConversation {
        session_id: String,
    },
    PinConversation {
        session_id: String,
        pinned: bool,
    },
    RenameConversation {
        session_id: String,
        title: String,
    },
    DeleteConversation {
        session_id: String,
    },
    UserMessage {
        session_id: String,
        text: String,
        /// Caminhos dos anexos.
        files: Vec<String>,
    },
    PermissionResponse {
        session_id: String,
        id: String,
        allow: bool,
    },
    Interrupt {
        session_id: String,
    },
}

#[derive(Debug, Clone, PartialEq)]
pub enum LibraryChange {
    /// Liga ou desliga um plugin, em todos os provedores.
    Plugin {
        id: String,
        on: bool,
    },
    /// O agente pode usar a skill sem perguntar.
    Auto {
        skill: String,
        on: bool,
    },
    /// A skill vale em toda conversa da pasta.
    Always {
        skill: String,
        on: bool,
    },
    /// Se as skills que vêm na pasta podem ser usadas.
    Trust(bool),
    /// Copia do Claude Code: nomes de skills e ids de plugins.
    Import {
        skills: Vec<String>,
        plugins: Vec<String>,
    },
    RemoveSkill(String),
    RemovePlugin(String),
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Provider {
    pub id: String,
    /// O campo "type" do providers.json.
    pub kind: String,
    pub name: String,
    pub models: Vec<String>,
    pub base_url: String,
    /// Se há uma chave salva. A chave em si nunca sai do agente.
    pub has_key: bool,
    /// Por que não dá para usar agora, ex.: servidor desligado.
    pub problem: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ConversationItem {
    pub session_id: String,
    pub title: String,
    pub provider: String,
    pub model: String,
    pub work_dir: String,
    pub pinned: bool,
    /// Milissegundos desde 1970.
    pub updated_at: u64,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "role", rename_all = "snake_case")]
pub enum HistoryEntry {
    User {
        text: String,
        #[serde(default, skip_serializing_if = "Vec::is_empty")]
        files: Vec<String>,
    },
    Agent {
        text: String,
    },
    Error {
        text: String,
    },
    Tool {
        name: String,
        input: Value,
    },
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct Skill {
    pub name: String,
    pub description: String,
    pub source: SkillSource,
    /// Plugin de onde veio (`Plugin::id`).
    pub plugin: Option<String>,
    /// O agente usa sem perguntar; senão, ele sugere e o usuário decide.
    pub auto: bool,
    /// Vale em toda conversa da pasta de trabalho.
    pub always: bool,
    /// Tamanho das instruções, em bytes.
    pub size: usize,
}

/// Skills que vêm na pasta de trabalho.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct ProjectSkills {
    pub names: Vec<String>,
    /// Resposta do usuário; antes dela, as skills não são usadas.
    pub allowed: Option<bool>,
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SkillSource {
    /// Solta na biblioteca.
    #[default]
    User,
    Project,
    Plugin,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Plugin {
    /// Pasta na biblioteca; em `Event::Imports`, o "nome@loja" do Claude Code.
    pub id: String,
    pub name: String,
    pub description: String,
    pub version: String,
    /// Ligado, em todos os provedores; em `Event::Imports`, se está ligado no Claude Code.
    pub on: bool,
    /// Inclui os comandos.
    pub skills: usize,
    pub agents: usize,
    /// Servidores MCP.
    pub servers: usize,
}

/// Do agente para a interface.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum Event {
    Ready,
    Providers {
        items: Vec<Provider>,
    },
    Conversations {
        items: Vec<ConversationItem>,
    },
    Library {
        skills: Vec<Skill>,
        plugins: Vec<Plugin>,
        project: ProjectSkills,
    },
    /// Resposta a `Command::ListImports`.
    Imports {
        skills: Vec<Skill>,
        plugins: Vec<Plugin>,
    },
    /// Conteúdo de uma conversa, em resposta a `Command::OpenConversation`.
    History {
        #[serde(flatten)]
        item: ConversationItem,
        busy: bool,
        entries: Vec<HistoryEntry>,
    },
    Session {
        session_id: String,
        provider: String,
        model: String,
    },
    TextDelta {
        session_id: String,
        text: String,
    },
    ToolUse {
        session_id: String,
        name: String,
        input: Value,
    },
    PermissionRequest {
        session_id: String,
        id: String,
        tool: String,
        input: Value,
    },
    TurnEnd {
        session_id: String,
        ok: bool,
    },
    Error {
        /// Ausente quando o erro não pertence a uma conversa.
        session_id: Option<String>,
        message: String,
    },
    /// O agente terminou; não haverá mais eventos.
    #[serde(skip)]
    Exited,
}
