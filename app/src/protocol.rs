//! Mensagens entre a interface e o agente, trocadas por canais. Os eventos são
//! serializáveis para que nenhum saia com uma chave; veja `agent::secrets`.

use crate::diff::Block;
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::collections::BTreeMap;

/// Da interface para o agente.
#[derive(Debug, Clone, PartialEq)]
pub enum Command {
    /// Pergunta ao Claude Code se dá para usá-lo e com quais modelos.
    CheckAccount,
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
        /// A pasta de `LibraryChange::Always` e da lista enviada em resposta.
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
        model: String,
        work_dir: String,
        /// Um de `EFFORTS`; sem ele, o padrão do modelo.
        effort: Option<String>,
        mode: Mode,
        /// Estilo de resposta; sem ele, o do Claude Code.
        style: Option<String>,
        fast: bool,
        /// Em uma cópia do projeto, feita pelo git só para ela.
        apart: bool,
    },
    SetMode {
        session_id: String,
        mode: Mode,
    },
    /// Vale a partir da próxima resposta, e só nesta conversa.
    Tune {
        session_id: String,
        tune: Tune,
    },
    /// O que o Claude Code oferece na pasta: comandos, agentes e estilos.
    ListCatalog {
        work_dir: String,
    },
    /// Os arquivos da pasta, para citar.
    ListFiles {
        work_dir: String,
    },
    /// Pergunta quanto do plano já foi usado, sem precisar de uma conversa.
    CheckLimits,
    OpenConversation {
        session_id: String,
    },
    ChangeConversation {
        session_id: String,
        change: ItemChange,
    },
    DeleteConversation {
        session_id: String,
    },
    /// Copia a conversa em uma nova; a resposta é `Event::Forked`.
    ForkConversation {
        session_id: String,
    },
    /// Pergunta o que mudaria nos arquivos ao voltar para antes de uma mensagem; a resposta é
    /// `Event::Back`.
    LookBack {
        session_id: String,
        /// O UUID da mensagem.
        id: String,
    },
    /// Volta para antes da mensagem: os arquivos, a conversa ou os dois.
    GoBack {
        session_id: String,
        id: String,
        /// O que foi mostrado ao usuário. Se já não for isso, nada muda.
        files: Option<BackFiles>,
        talk: bool,
    },
    /// Pergunta o que ocupa a memória do modelo nesta conversa.
    CheckContext {
        session_id: String,
    },
    /// O que mudou na pasta desde o último commit.
    ListChanges {
        work_dir: String,
    },
    /// Continua a conversa no Claude Code, em um terminal.
    OpenTerminal {
        session_id: String,
    },
    /// Traz de volta uma conversa que está no terminal.
    LeaveTerminal {
        session_id: String,
    },
    /// Grava a conversa em um arquivo Markdown.
    ExportConversation {
        session_id: String,
        file: String,
    },
    /// O que a pasta traz e se o usuário confia nela.
    CheckFolder {
        work_dir: String,
    },
    TrustFolder {
        work_dir: String,
        trusted: bool,
    },
    /// Durante uma resposta, espera a vez; `Event::Reading` diz quando ela chega.
    UserMessage {
        session_id: String,
        /// Um UUID.
        id: String,
        text: String,
        /// Caminhos dos anexos.
        files: Vec<String>,
    },
    PermissionResponse {
        session_id: String,
        id: String,
        answer: Answer,
    },
    /// Resposta a `Event::Page`, com o mesmo `id`.
    PageReply {
        session_id: String,
        id: u64,
        reply: PageReply,
    },
    /// O usuário assumiu a página que o Claude usa, ou a devolveu.
    HoldPage {
        session_id: String,
        held: bool,
    },
    /// Para a resposta. As mensagens na fila voltam por `Event::Withdrawn`, e o que está em
    /// segundo plano continua.
    Interrupt {
        session_id: String,
    },
    /// Tira uma mensagem da fila, se ainda der tempo.
    Withdraw {
        session_id: String,
        id: String,
    },
    /// Para uma só tarefa.
    StopTask {
        session_id: String,
        id: String,
    },
    /// Lê o que fez um subagente de uma conversa antiga: `Call::id` e `Call::helper`.
    ReadHelper {
        session_id: String,
        call: String,
        helper: String,
    },
}

/// O que muda nos arquivos ao voltar a um ponto.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct BackFiles {
    /// Caminhos completos.
    pub files: Vec<String>,
    pub added: usize,
    pub removed: usize,
    /// Quantos ficam como estão, porque o Claude Code não guardou uma cópia deles.
    pub left: usize,
}

/// O que ocupa a memória do modelo, em tokens.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct Context {
    /// O nome, para mostrar, e quanto ocupa; do maior para o menor.
    pub parts: Vec<(String, u64)>,
    pub used: u64,
    pub most: u64,
    /// Quando o Claude Code resume a conversa sozinho.
    pub compacts_at: Option<u64>,
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
pub enum ChangeKind {
    #[default]
    Edited,
    New,
    Deleted,
}

/// Um arquivo que mudou.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct FileChange {
    /// Dentro da pasta, com "/".
    pub path: String,
    pub kind: ChangeKind,
    pub added: usize,
    pub removed: usize,
    pub pieces: Vec<Piece>,
    /// Não é texto, ou é grande demais: não há linhas a mostrar.
    pub opaque: bool,
    /// Há mais linhas do que as que estão aqui.
    pub cut: bool,
}

/// Um trecho alterado, com as linhas em volta.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct Piece {
    /// A primeira linha dele no arquivo, se for conhecida.
    pub line: Option<u32>,
    pub blocks: Vec<Block>,
}

/// Como o Claude responde em uma conversa.
#[derive(Debug, Clone, PartialEq)]
pub enum Tune {
    Model(String),
    /// Um de `EFFORTS`.
    Effort(String),
    /// Um de `Catalog::styles`.
    Style(String),
    Fast(bool),
}

#[derive(Debug, Clone, PartialEq)]
pub enum ItemChange {
    Pin(bool),
    Rename(String),
    Unread(bool),
    Archive(bool),
    /// Grupo criado pelo usuário; vazio tira a conversa do grupo em que está.
    Section(String),
    /// Pasta em que o agente passa a trabalhar.
    Move(String),
    Display(Display),
}

impl ItemChange {
    pub fn apply(&self, item: &mut ConversationItem) {
        match self {
            Self::Pin(on) => item.pinned = *on,
            Self::Rename(title) => item.title.clone_from(title),
            Self::Unread(on) => item.unread = *on,
            Self::Archive(on) => item.archived = *on,
            Self::Section(name) => item.section.clone_from(name),
            Self::Move(folder) => item.work_dir.clone_from(folder),
            Self::Display(display) => item.display = *display,
        }
    }
}

#[derive(Debug, Clone, PartialEq)]
pub enum LibraryChange {
    /// Liga ou desliga uma skill solta da biblioteca.
    Skill {
        skill: String,
        on: bool,
    },
    /// Liga ou desliga um plugin.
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
pub struct ModelItem {
    pub id: String,
    pub name: String,
    /// O esforço que ele usa se ninguém escolher outro; vazio se não aceita um.
    pub effort: Option<String>,
    /// Aceita o modo rápido.
    #[serde(default)]
    pub fast: bool,
}

impl ModelItem {
    /// Um modelo de que só se sabe o identificador.
    pub fn plain(id: String) -> Self {
        Self {
            name: id.clone(),
            id,
            effort: None,
            fast: false,
        }
    }
}

/// O Claude, como o Claude Code o apresenta.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct Account {
    pub models: Vec<ModelItem>,
    /// Se há uma chave de API salva. A chave em si nunca sai do agente.
    pub has_key: bool,
    /// Por que não dá para usar agora, ex.: Claude Code não instalado.
    pub problem: Option<String>,
    /// Por que a conta não pode usar o modo rápido, como o Claude Code o identifica.
    #[serde(default)]
    pub no_fast: Option<String>,
}

/// O que o Claude Code oferece em uma pasta.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct Catalog {
    pub commands: Vec<CommandItem>,
    pub agents: Vec<AgentItem>,
    /// Os estilos de resposta, pelo nome que ele usa.
    pub styles: Vec<String>,
    /// O estilo de uma conversa em que ninguém escolheu outro.
    pub style: String,
}

/// Um comando ou uma skill, que se chama com "/nome".
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct CommandItem {
    pub name: String,
    pub aliases: Vec<String>,
    pub description: String,
    /// O que escrever depois do nome, ex.: "[instruções]".
    pub hint: String,
    pub origin: Origin,
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub enum Origin {
    #[default]
    ClaudeCode,
    User,
    Project,
    /// Veio da conta do usuário no claude.ai.
    Account,
    Plugin(String),
}

/// Um agente, que se cita com "@agent-nome".
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct AgentItem {
    pub name: String,
    pub description: String,
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct ConversationItem {
    pub session_id: String,
    pub title: String,
    /// De quem era o modelo, nas versões 1.x; hoje, sempre o Claude.
    pub provider: String,
    /// Feita com um provedor que o app não usa mais: só dá para ler.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub old: bool,
    pub model: String,
    pub work_dir: String,
    /// O projeto de que `work_dir` é uma cópia separada, se for uma.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub copy_of: String,
    pub pinned: bool,
    /// Grupo da lateral, criado pelo usuário.
    #[serde(default)]
    pub section: String,
    #[serde(default)]
    pub archived: bool,
    #[serde(default)]
    pub unread: bool,
    /// Está aberta em um terminal: aqui só dá para ler.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub outside: bool,
    /// Foi feita por um programa que usou o Claude Code, e não por alguém.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub automatic: bool,
    #[serde(default, skip_serializing_if = "Display::is_brief")]
    pub display: Display,
    /// Milissegundos desde 1970.
    pub updated_at: u64,
}

impl ConversationItem {
    /// A pasta do projeto, mesmo que a conversa trabalhe em uma cópia dele.
    pub fn project(&self) -> &str {
        if self.copy_of.is_empty() {
            &self.work_dir
        } else {
            &self.copy_of
        }
    }
}

/// Quanto o modelo pensa antes de responder, do menor para o maior.
pub const EFFORTS: [(&str, &str); 5] = [
    ("low", "Baixo"),
    ("medium", "Médio"),
    ("high", "Alto"),
    ("xhigh", "Muito alto"),
    ("max", "Máximo"),
];

/// O que o Claude faz sem perguntar. No arquivo e no SDK, os nomes são os do Claude Code.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum Mode {
    #[default]
    #[serde(rename = "default")]
    Manual,
    AcceptEdits,
    Plan,
    Auto,
    /// "Sem perguntas": só aparece se o usuário o ligar, e nunca é lembrado.
    #[serde(rename = "bypassPermissions")]
    Unasked,
}

impl Mode {
    pub fn is_manual(&self) -> bool {
        *self == Self::Manual
    }
}

/// Como começa o aviso de um pedido repetido ao servidor.
pub const RETRYING: &str = "Nova tentativa";

/// Só a última de várias tentativas seguidas fica na conversa.
pub fn replaces(notice: &str, last: Option<&str>) -> bool {
    notice.starts_with(RETRYING) && last.is_some_and(|last| last.starts_with(RETRYING))
}

/// Começo do nome das ferramentas do app, como o Claude Code as chama; veja `agent::browser`.
pub const OWN_TOOLS: &str = "mcp__sharkagent__";

/// As ferramentas com que o Claude pergunta ao usuário e apresenta um plano.
pub const QUESTIONS: &str = "AskUserQuestion";
pub const PLAN: &str = "ExitPlanMode";

/// O que o Claude Code diz de um pedido, além da ação.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Terms {
    /// Por que perguntou; vazio se não há nada além do comum.
    pub reason: String,
    /// O que "Permitir sempre" faria; ausente se ele não vale para este pedido.
    pub always: Option<Always>,
}

/// Uma permissão que vale além deste pedido. Tudo o que ela libera está aqui, para o usuário ver.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Always {
    /// Como o Claude Code as grava, ex.: "Bash(npm test *)".
    pub rules: Vec<String>,
    /// Pastas fora do projeto que passam a valer nesta conversa.
    pub folders: Vec<String>,
    /// A conversa passa para o modo Aceitar edições.
    pub edits: bool,
    /// Sites que o navegador do Claude passa a usar nesta conversa, sem perguntar.
    pub sites: Vec<String>,
    /// Onde as regras podem ser gravadas; o primeiro é o sugerido.
    pub places: Vec<Place>,
}

/// Onde uma regra é gravada. Os nomes são os do Claude Code. Falta o arquivo que vai junto com o
/// projeto: mudá-lo faria a pasta pedir confiança de novo, a este usuário e aos outros.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum Place {
    /// Na pasta, só para este usuário.
    #[serde(rename = "localSettings")]
    Folder,
    #[serde(rename = "userSettings")]
    User,
    /// Só nesta conversa.
    #[serde(rename = "session")]
    Session,
}

/// De cada pergunta do Claude, pelo texto dela, a resposta.
pub type Answers = BTreeMap<String, String>;

/// A resposta do usuário a um pedido.
#[derive(Debug, Clone, PartialEq)]
pub enum Answer {
    Allow,
    /// Aceita também o que `Terms::always` propõe, com as regras gravadas ali.
    Always(Place),
    /// Com o que fazer em vez disso, que pode ser vazio.
    Deny(String),
    Answers(Answers),
    /// Aprova o plano e segue no modo informado.
    Approve(Mode),
}

impl Answer {
    pub fn is_denied(&self) -> bool {
        matches!(self, Self::Deny(_))
    }
}

/// As respostas ficam junto das perguntas, como no resultado que o Claude recebe.
pub fn keep_answers(input: &mut Value, answers: &Answers) {
    if input.is_object() && !answers.is_empty() {
        input["answers"] = serde_json::json!(answers);
    }
}

/// Como está uma conversa. O que o Claude Code não informa fica vazio.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Status {
    /// Nome do modelo para mostrar, ex.: "Opus 5.5".
    pub model: String,
    pub effort: Option<String>,
    pub mode: Mode,
    /// Estilo de resposta, pelo nome do Claude Code.
    pub style: Option<String>,
    pub fast: bool,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Limit {
    /// Para mostrar, ex.: "Semanal".
    pub name: String,
    /// Quanto já foi usado, em porcentagem.
    pub used: u8,
    /// Quando volta a zero, em segundos desde 1970.
    pub resets_at: Option<u64>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "role", rename_all = "snake_case")]
pub enum HistoryEntry {
    User {
        /// O UUID da mensagem no Claude Code; vazio nas conversas das versões 1.x.
        #[serde(default, skip_serializing_if = "String::is_empty")]
        id: String,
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
    /// Algo que aconteceu na conversa, como uma interrupção.
    Notice {
        text: String,
    },
    /// O resumo do que o modelo pensou.
    Thinking {
        text: String,
        /// Quanto tempo levou, em segundos.
        seconds: Option<u64>,
    },
    Tool(Call),
}

/// Uma ação do agente.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Call {
    /// Dado pelo Claude Code; vazio nas conversas das versões 1.x.
    #[serde(skip_serializing_if = "String::is_empty")]
    pub id: String,
    pub name: String,
    pub input: Value,
    /// O usuário negou, ou a resposta parou antes de ele permitir: não foi feita.
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub denied: bool,
    /// O usuário voltou os arquivos a antes dela.
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub undone: bool,
    /// O que ela devolveu, encurtado se for longo.
    #[serde(skip_serializing_if = "String::is_empty")]
    pub output: String,
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub failed: bool,
    /// O que fez o subagente que ela abriu.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub inside: Vec<HistoryEntry>,
    /// O subagente, para `Command::ReadHelper`, quando `inside` ainda não foi lido.
    #[serde(skip_serializing_if = "String::is_empty")]
    pub helper: String,
}

/// As ferramentas que mudam arquivos de um jeito que o Claude Code sabe desfazer.
pub fn edits_files(tool: &str) -> bool {
    matches!(tool, "Edit" | "Write" | "NotebookEdit")
}

/// As ferramentas que abrem um subagente.
pub fn opens_helper(tool: &str) -> bool {
    matches!(tool, "Agent" | "Task")
}

/// Uma ação da conversa, também dentro de um subagente.
pub fn find_call<'a>(entries: &'a mut [HistoryEntry], id: &str) -> Option<&'a mut Call> {
    if id.is_empty() {
        return None;
    }
    entries.iter_mut().rev().find_map(|entry| {
        let HistoryEntry::Tool(call) = entry else {
            return None;
        };
        if call.id == id {
            return Some(call);
        }
        find_call(&mut call.inside, id)
    })
}

/// Algo que o Claude Code faz enquanto a conversa segue: um subagente ou um comando.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct Task {
    pub id: String,
    /// `Call::id` da ação que a começou.
    pub call: String,
    /// É um subagente, e não um comando.
    pub helper: bool,
    pub name: String,
    /// A resposta não espera por ela.
    pub background: bool,
    pub stage: TaskStage,
    /// Milissegundos desde 1970.
    pub started: u64,
    pub ended: Option<u64>,
    /// Quantas ações o subagente já fez.
    pub actions: u64,
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
pub enum TaskStage {
    #[default]
    Running,
    Done,
    Failed,
    /// Alguém mandou parar.
    Stopped,
}

impl Task {
    pub fn is_running(&self) -> bool {
        self.stage == TaskStage::Running
    }

    /// Troca a de mesmo identificador ou acrescenta ao fim.
    pub fn keep(self, tasks: &mut Vec<Self>) {
        match tasks.iter_mut().find(|task| task.id == self.id) {
            Some(task) => *task = self,
            None => tasks.push(self),
        }
    }
}

/// Uma mensagem que o Claude ainda não leu.
#[derive(Debug, Clone)]
pub struct Queued {
    pub id: String,
    pub text: String,
    pub files: Vec<String>,
}

/// Quanto da conversa aparece.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum Display {
    /// Respostas inteiras, com as ações juntas em uma linha.
    #[default]
    Brief,
    /// O mesmo, com o raciocínio aberto.
    Thinking,
    /// Cada ação, com o que entrou e o que saiu.
    Full,
}

impl Display {
    pub const ALL: [(Self, &'static str); 3] = [
        (Self::Brief, "Resumido"),
        (Self::Thinking, "Raciocínio"),
        (Self::Full, "Completo"),
    ];

    pub fn is_brief(&self) -> bool {
        *self == Self::Brief
    }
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

/// O que uma pasta de trabalho traz e que muda o que o Claude Code faz.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct FolderTrust {
    pub folder: String,
    pub brings: Vec<Brought>,
    /// Resposta do usuário; antes dela, nada disso é usado.
    pub trusted: Option<bool>,
    /// Está em um repositório git.
    #[serde(default)]
    pub git: bool,
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct Brought {
    /// Para mostrar, ex.: "Hooks".
    pub kind: String,
    pub names: Vec<String>,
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
    /// Em `Event::Imports`, se está ligado no Claude Code.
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

/// O que o agente pede à página que o Claude usa, no Visor.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub enum PageAsk {
    /// Abre o endereço, no painel ao lado da conversa. Responde logo; `Look` diz quando ele abriu.
    Open(String),
    /// Onde a página está; a resposta é um `PageState`.
    Look,
    /// Uma função do protocolo de depuração do Chromium, com a resposta dela.
    Call { method: String, params: Value },
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct PageState {
    pub address: String,
    pub loading: bool,
    /// O que foi recusado desde a última vez, como a ida a outro site.
    pub refused: Option<String>,
}

pub type PageReply = Result<Value, PageTrouble>;

/// Por que a página não atendeu.
#[derive(Debug, Clone, PartialEq)]
pub enum PageTrouble {
    /// A conversa não está na tela, e nada acontece em uma página sem o usuário ver.
    Away,
    /// O usuário assumiu a página.
    Held,
    /// Não há página aberta por esta conversa.
    Closed,
    Failed(String),
}

/// Do agente para a interface.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum Event {
    Ready,
    Account {
        account: Account,
    },
    Conversations {
        items: Vec<ConversationItem>,
    },
    Library {
        skills: Vec<Skill>,
        plugins: Vec<Plugin>,
        servers: Vec<Server>,
    },
    /// Resposta a `Command::ListCatalog`, ou o que uma conversa aberta na pasta informou.
    /// Ausente: não foi possível perguntar.
    Catalog {
        work_dir: String,
        catalog: Option<Catalog>,
    },
    /// Resposta a `Command::ListFiles`: caminhos dentro da pasta, com "/".
    Files {
        work_dir: String,
        files: Vec<String>,
    },
    /// Algo que aconteceu na conversa, como um resumo dela.
    Notice {
        session_id: String,
        text: String,
    },
    /// Resposta a `Command::CheckFolder` e `TrustFolder`.
    Folder {
        trust: FolderTrust,
    },
    /// Resposta a `Command::ForkConversation`.
    Forked {
        session_id: String,
    },
    /// Resposta a `Command::LookBack`, ou o motivo de não dar para voltar os arquivos.
    Back {
        session_id: String,
        id: String,
        files: Result<BackFiles, String>,
        /// Resposta a um `Command::GoBack` que não foi feito: o que se mostrou não vale mais.
        changed: bool,
    },
    /// Resposta a `Command::GoBack`.
    WentBack {
        session_id: String,
        id: String,
        files: bool,
        talk: bool,
        /// Era a primeira mensagem: a conversa inteira foi arquivada, e não há onde continuar.
        whole: bool,
    },
    /// Resposta a `Command::CheckContext`.
    Context {
        session_id: String,
        context: Result<Context, String>,
    },
    /// Resposta a `Command::ListChanges`.
    Changes {
        work_dir: String,
        files: Result<Vec<FileChange>, String>,
    },
    /// A cópia separada em que a conversa que está começando vai trabalhar.
    Copied {
        folder: String,
    },
    /// A conversa apagada trabalhava em uma cópia separada, que ficou porque há algo nela.
    CopyKept {
        folder: String,
    },
    /// Resposta a `Command::ExportConversation`.
    Exported {
        file: String,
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
        status: Status,
    },
    Status {
        session_id: String,
        status: Status,
    },
    /// Limites de uso do plano, os mesmos em todas as conversas. Vazio: não há nenhum.
    Limits {
        limits: Vec<Limit>,
    },
    Session {
        session_id: String,
        model: String,
    },
    TextDelta {
        session_id: String,
        text: String,
    },
    /// Mais um pedaço do raciocínio. Com o tempo, ele acabou.
    Thinking {
        session_id: String,
        text: String,
        seconds: Option<u64>,
    },
    ToolUse {
        session_id: String,
        call: Call,
    },
    /// O fim de uma ação, pelo `Call::id`.
    ToolResult {
        session_id: String,
        id: String,
        output: String,
        failed: bool,
    },
    /// O que um subagente disse ou fez, pelo `Call::id` da ação que o abriu.
    Inside {
        session_id: String,
        call: String,
        entry: HistoryEntry,
    },
    /// Resposta a `Command::ReadHelper`.
    Helper {
        session_id: String,
        call: String,
        entries: Vec<HistoryEntry>,
    },
    /// Uma tarefa começou ou mudou.
    Task {
        session_id: String,
        task: Task,
    },
    /// O Claude começou a ler esta mensagem ou, sem nenhuma, a responder sozinho, porque algo
    /// em segundo plano terminou.
    Reading {
        session_id: String,
        id: Option<String>,
    },
    /// A mensagem saiu da fila sem ser lida.
    Withdrawn {
        session_id: String,
        id: String,
    },
    PermissionRequest {
        session_id: String,
        id: String,
        /// `Call::id` da ação.
        call: String,
        tool: String,
        input: Value,
        terms: Terms,
    },
    /// O pedido acabou: foi respondido ou não vale mais.
    PermissionClosed {
        session_id: String,
        id: String,
        /// A ação não será feita.
        denied: bool,
    },
    /// O Claude está usando uma página; a resposta é `Command::PageReply`.
    Page {
        session_id: String,
        id: u64,
        /// Os sites aonde ela pode ir enquanto ele a usa.
        sites: Vec<String>,
        ask: PageAsk,
    },
    /// A conversa pedida em `StartSession` não pôde começar.
    StartFailed {
        message: String,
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
