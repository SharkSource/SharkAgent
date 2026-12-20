//! Mensagens entre a interface e o agente, trocadas por canais. Os eventos são
//! serializáveis para que nenhum saia com uma chave; veja `agent::secrets`.

use serde::{Deserialize, Serialize};
use serde_json::Value;

/// Da interface para o agente.
#[derive(Debug, Clone, PartialEq)]
pub enum Command {
    ListProviders,
    ListConversations,
    /// Skills, plugins e servidores MCP; as skills do projeto dependem da pasta.
    ListLibrary {
        work_dir: String,
    },
    /// O que há no Claude Code que ainda não está na biblioteca.
    ListImports,
    /// Procura skills e plugins em um lugar. `ticket` identifica a adição nas respostas;
    /// uma nova encerra a anterior.
    Browse {
        ticket: u64,
        source: Source,
    },
    /// Baixa o que foi escolhido e mostra o que chegou, ainda fora da biblioteca.
    Prepare {
        ticket: u64,
        picks: Vec<Pick>,
    },
    /// Baixa a versão atual de algo que já está na biblioteca: o nome de uma skill ou o
    /// id de um plugin.
    PrepareUpdate {
        ticket: u64,
        plugin: bool,
        id: String,
    },
    /// Põe na biblioteca o que `Event::Review` mostrou.
    Install {
        ticket: u64,
        work_dir: String,
    },
    CancelAdding,
    ChangeLibrary {
        change: LibraryChange,
        /// A pasta de `LibraryChange::Always` e `Trust`, e da lista enviada em resposta.
        work_dir: String,
    },
    ChangeServers {
        change: ServerChange,
        work_dir: String,
    },
    /// Liga um servidor MCP só para ver se funciona.
    CheckServer {
        name: String,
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
    /// Liga ou desliga uma skill solta da biblioteca.
    Skill {
        skill: String,
        on: bool,
    },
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

/// Mudança nos servidores MCP do usuário.
#[derive(Debug, Clone, PartialEq)]
pub enum ServerChange {
    Switch {
        name: String,
        on: bool,
    },
    Remove(String),
    /// A janela gravou o mcp.json, por `agent::servers`.
    Saved,
}

/// De onde instalar.
#[derive(Debug, Clone, PartialEq)]
pub enum Source {
    /// Endereço, como "dono/repositório".
    GitHub(String),
    Folder(String),
}

/// Algo escolhido para instalar.
#[derive(Debug, Clone, PartialEq)]
pub struct Pick {
    pub plugin: bool,
    /// `Offer::path`.
    pub path: String,
}

/// Uma skill ou um plugin encontrado em `Source`.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct Offer {
    pub plugin: bool,
    pub name: String,
    pub description: String,
    /// Pasta dentro do lugar; vazia é a raiz.
    pub path: String,
    pub files: usize,
    /// Em bytes.
    pub size: u64,
    /// Já há um com este nome na biblioteca.
    pub present: bool,
}

/// O que vai entrar na biblioteca, para o usuário conferir.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct ReviewItem {
    pub plugin: bool,
    pub name: String,
    pub description: String,
    /// Tudo o que pode ser executado, uma frase para cada.
    pub runs: Vec<String>,
    /// Quantos arquivos o item tem.
    pub total: usize,
    /// Os arquivos; em uma atualização, só os que mudam.
    pub files: Vec<ReviewFile>,
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct ReviewFile {
    pub path: String,
    pub size: u64,
    pub added: bool,
    pub removed: bool,
    /// Conteúdo antes e depois; ausente se não é texto ou é grande demais.
    pub old: Option<String>,
    pub new: Option<String>,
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
    /// Está na biblioteca, mas não é usada.
    pub off: bool,
    /// De onde veio; vazia se não dá para buscar uma versão nova.
    pub origin: String,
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
    /// Como em `Skill::origin`.
    pub origin: String,
}

/// Servidor MCP: do usuário ou de um plugin ligado.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Server {
    pub name: String,
    /// Nome do plugin que o traz.
    pub plugin: Option<String>,
    pub on: bool,
    /// Endereço ou programa, sem o que possa ter uma chave.
    pub address: String,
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
        servers: Vec<Server>,
        project: ProjectSkills,
    },
    /// Resposta a `Command::CheckServer`: quantas ferramentas há ou o que deu errado.
    ServerChecked {
        name: String,
        result: Result<usize, String>,
    },
    /// Resposta a `Command::ListImports`.
    Imports {
        skills: Vec<Skill>,
        plugins: Vec<Plugin>,
    },
    /// Resposta a `Command::Browse`.
    Offers {
        ticket: u64,
        /// O lugar, para mostrar.
        place: String,
        items: Vec<Offer>,
    },
    /// Resposta a `Command::Prepare` e `PrepareUpdate`. Vazia: não há nada novo.
    Review {
        ticket: u64,
        items: Vec<ReviewItem>,
    },
    AddFailed {
        ticket: u64,
        message: String,
    },
    /// Resposta a `Command::Install`, com o motivo se nem tudo entrou.
    Installed {
        ticket: u64,
        problem: Option<String>,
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
