//! Estado da interface, sem nada de WinUI: recebe eventos do agente e ações do
//! usuário e devolve os comandos a enviar.

use crate::action::{self, Action, Icon, Stage};
use crate::adding::Adding;
use crate::agent::config::{ProviderEdit, is_valid_url};
use crate::agent::paths::is_remote;
use crate::agent::servers::ServerForm;
use crate::protocol::{
    Command, ConversationItem, Event, HistoryEntry, ItemChange, LibraryChange, Limit, ModelItem, Plugin,
    ProjectSkills, Provider, Server, ServerChange, Skill, SkillSource, Status, step_of,
};
use crate::settings::ProjectMark;
use crate::voice::script::{self, Part};
use serde_json::Value;
use std::collections::{HashMap, VecDeque};
use std::ops::Range;
use std::path::Path;
use std::rc::Rc;
use std::time::{Duration, Instant};

/// Idade a partir da qual o uso do plano é perguntado de novo.
const LIMITS_AGE: Duration = Duration::from_secs(5 * 60);
/// O mesmo, quando o usuário abre o painel para ver.
const LIMITS_AGE_OPEN: Duration = Duration::from_secs(20);

#[derive(Debug, Clone, PartialEq)]
pub enum Page {
    /// Conversa ainda não iniciada, na pasta `State::work_dir`.
    New,
    Conversation(String),
    Search,
    Projects,
    Skills,
    Plugins,
    /// Servidores MCP.
    Servers,
    /// Adicionar à biblioteca; veja `crate::adding`.
    Add,
    /// A seção geral dos ajustes.
    Settings,
    Providers,
}

impl Page {
    /// As seções dos ajustes, na ordem em que aparecem.
    pub const SECTIONS: [(Self, &'static str); 5] = [
        (Self::Settings, "Geral"),
        (Self::Providers, "Provedores"),
        (Self::Skills, "Skills"),
        (Self::Plugins, "Plugins"),
        (Self::Servers, "MCP"),
    ];

    pub fn is_section(&self) -> bool {
        Self::SECTIONS.iter().any(|(page, _)| page == self)
    }
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Link {
    Connecting,
    Ready,
    /// O agente terminou.
    Dead,
}

#[derive(Debug, Clone, PartialEq)]
pub enum Entry {
    User { text: String, files: Vec<String> },
    Agent(String),
    Tool(Step),
    Notice(String),
    Error(String),
}

/// Uma ação do agente, descrita uma vez só: comparar os textos a cada redesenho pesaria.
#[derive(Debug, Clone, PartialEq)]
pub struct Step {
    name: String,
    input: Value,
    pub action: Rc<Action>,
    pub stage: Stage,
}

impl Step {
    fn new(name: String, input: Value, work_dir: &str, stage: Stage) -> Self {
        let action = Rc::new(action::describe(&name, &input, work_dir));
        Self {
            name,
            input,
            action,
            stage,
        }
    }
}

/// Mensagem sendo escrita.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Draft {
    pub text: String,
    /// Caminhos dos anexos.
    pub files: Vec<String>,
}

impl Draft {
    pub fn is_empty(&self) -> bool {
        self.text.trim().is_empty() && self.files.is_empty()
    }
}

/// Nome de skill sendo digitado depois de um "@".
#[derive(Debug, Clone, PartialEq)]
pub struct Mention {
    /// Onde estão o "@" e o que já foi digitado do nome, em bytes.
    range: Range<usize>,
    /// Skill destacada, pela posição em `State::matches`.
    pub selected: usize,
}

#[derive(Debug, Clone, PartialEq)]
pub struct Permission {
    pub id: String,
    pub action: Rc<Action>,
    /// Um arquivo que já existe será trocado por inteiro.
    pub replaces: bool,
    /// Posição da ação em `Conversation::entries`.
    entry: Option<usize>,
}

#[derive(Debug, Clone, PartialEq)]
pub struct Conversation {
    pub item: ConversationItem,
    /// Modelo informado pelo provedor, ex.: o que está por trás de "opus".
    pub active_model: String,
    pub status: Status,
    pub entries: Vec<Entry>,
    pub permissions: VecDeque<Permission>,
    pub busy: bool,
    pub draft: Draft,
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Signal {
    None,
    Working,
    /// Espera uma decisão do usuário.
    Waiting,
}

/// Resposta sendo lida em voz alta.
#[derive(Debug, Clone, PartialEq)]
pub struct Reading {
    pub session_id: String,
    /// Primeira resposta a ler, pela posição em `Conversation::entries`.
    pub first: usize,
    /// Acompanha o trabalho do agente: lê tudo a partir de `first`, conforme é escrito.
    pub live: bool,
    /// O som já começou; antes disso, a voz está sendo preparada.
    pub sounding: bool,
    /// Resposta em que a leitura está e quantas partes dela já foram entregues.
    at: (usize, usize),
    /// Último pedido de permissão avisado em voz alta.
    warned: Option<String>,
}

#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub enum Dictation {
    #[default]
    Off,
    Listening,
    Transcribing,
}

/// Conversa por voz: o microfone fica aberto e cada fala vira uma mensagem.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Talk {
    /// Abrindo o microfone.
    Starting,
    Listening,
    /// A pessoa está falando.
    Hearing,
    /// Transcrevendo o que ela disse.
    Understanding,
}

/// Formulário de um provedor. Sem `Debug`: pode conter uma chave recém-digitada.
#[derive(Clone, PartialEq)]
pub struct ProviderForm {
    /// `None` em um provedor novo.
    pub id: Option<String>,
    pub kind: String,
    pub name: String,
    pub base_url: String,
    pub key: String,
    pub has_key: bool,
}

impl ProviderForm {
    /// Só os compatíveis com a OpenAI têm endereço próprio.
    pub fn has_url(&self) -> bool {
        self.kind == "openai-compatible"
    }

    pub fn is_valid(&self) -> bool {
        !self.name.trim().is_empty() && (!self.has_url() || is_valid_url(&self.base_url))
    }

    pub fn edit(self) -> ProviderEdit {
        ProviderEdit {
            base_url: if self.has_url() {
                self.base_url
            } else {
                String::new()
            },
            id: self.id,
            kind: self.kind,
            name: self.name,
            api_key: Some(self.key).filter(|key| !key.trim().is_empty()),
        }
    }
}

/// O que importar do Claude Code: cada item e se está marcado.
#[derive(Debug, Clone, PartialEq)]
pub struct ImportForm {
    pub skills: Vec<(Skill, bool)>,
    pub plugins: Vec<(Plugin, bool)>,
}

impl ImportForm {
    pub fn is_empty(&self) -> bool {
        self.skills.is_empty() && self.plugins.is_empty()
    }

    pub fn change(&self) -> LibraryChange {
        let skills = self.skills.iter().filter(|(_, chosen)| *chosen);
        let plugins = self.plugins.iter().filter(|(_, chosen)| *chosen);
        LibraryChange::Import {
            skills: skills.map(|(skill, _)| skill.name.clone()).collect(),
            plugins: plugins.map(|(plugin, _)| plugin.id.clone()).collect(),
        }
    }

    pub fn has_choice(&self) -> bool {
        self.skills.iter().any(|(_, chosen)| *chosen) || self.plugins.iter().any(|(_, chosen)| *chosen)
    }
}

/// Teste de um servidor MCP.
#[derive(Debug, Clone, PartialEq)]
pub enum Check {
    Running,
    /// Ligou e tem estas ferramentas.
    Works(usize),
    Failed(String),
}

/// Custo aproximado de manter as instruções na conversa, a quatro bytes por token.
pub fn size_label(bytes: usize) -> String {
    match (bytes / 4 + 500) / 1000 {
        0 => "menos de mil tokens".to_owned(),
        1 => "cerca de mil tokens".to_owned(),
        thousands => format!("cerca de {thousands} mil tokens"),
    }
}

/// Diálogo aberto sobre a janela.
#[derive(Clone, PartialEq)]
pub enum Dialog {
    Delete {
        session_id: String,
        title: String,
    },
    Rename {
        target: Target,
        title: String,
    },
    /// Seção nova, para pôr a conversa ou o projeto nela.
    Section {
        target: Target,
        name: String,
    },
    DeleteProject {
        folder: String,
        name: String,
        conversations: usize,
    },
    Provider(ProviderForm),
    RemoveProvider {
        id: String,
        name: String,
    },
    Import(ImportForm),
    RemoveSkill(String),
    RemovePlugin {
        id: String,
        name: String,
    },
    Server(ServerForm),
    RemoveServer(String),
}

impl Dialog {
    /// O que ele propõe não dá para desfazer.
    pub fn is_final(&self) -> bool {
        match self {
            Self::Delete { .. }
            | Self::DeleteProject { .. }
            | Self::RemoveProvider { .. }
            | Self::RemoveSkill(_)
            | Self::RemovePlugin { .. }
            | Self::RemoveServer(_) => true,
            Self::Rename { .. }
            | Self::Section { .. }
            | Self::Provider(_)
            | Self::Import(_)
            | Self::Server(_) => false,
        }
    }
}

/// O que está sendo organizado na lateral.
#[derive(Debug, Clone, PartialEq)]
pub enum Target {
    /// `session_id`
    Conversation(String),
    /// A pasta.
    Project(String),
}

#[derive(Debug, Clone, PartialEq)]
pub enum ProjectChange {
    Pin(bool),
    /// Só no app; a pasta não é renomeada.
    Rename(String),
    /// Vazio tira o projeto da seção em que está.
    Section(String),
    /// Vale também para as conversas dele.
    Archive(bool),
}

/// Para onde dá para mover conversas e projetos. Calculado uma vez por redesenho: cada linha
/// da lateral e da busca tem um menu com isto.
pub struct Places {
    pub projects: Vec<Project>,
    pub sections: Vec<String>,
    /// Os projetos usados há menos tempo: a pasta e o nome a mostrar.
    pub folders: Vec<(String, String)>,
}

/// Projetos oferecidos em um menu.
pub const MAX_FOLDERS: usize = 10;

/// Nome do projeto ou, se houver outro igual, a pasta.
pub fn project_label<'a>(projects: &[Project], project: &'a Project) -> &'a str {
    let same = projects.iter().filter(|other| other.name == project.name);
    if same.count() > 1 {
        &project.work_dir
    } else {
        &project.name
    }
}

#[derive(Debug, PartialEq)]
pub struct Project {
    pub work_dir: String,
    pub name: String,
    /// Sem contar as arquivadas.
    pub conversations: usize,
    pub section: String,
    pub pinned: bool,
    /// Foi arquivado e, desde então, nenhuma conversa dele voltou.
    pub archived: bool,
}

pub struct State {
    pub link: Link,
    pub page: Page,
    /// Conversas abertas em abas; `Page::New` aparece no máximo uma vez.
    pub tabs: Vec<Page>,
    /// Abas da última vez, até a lista de conversas dizer quais ainda existem.
    pub restoring: Option<Vec<String>>,
    pub providers: Vec<Provider>,
    pub provider: Option<usize>,
    pub model: Option<usize>,
    pub list: Vec<ConversationItem>,
    /// Escolhas do usuário para os projetos, salvas nas preferências.
    pub marks: Vec<ProjectMark>,
    pub open: HashMap<String, Conversation>,
    pub skills: Vec<Skill>,
    pub plugins: Vec<Plugin>,
    pub servers: Vec<Server>,
    /// Último teste de cada servidor, pelo nome.
    pub checks: HashMap<String, Check>,
    /// Skills que vêm na pasta das próximas conversas.
    pub project: ProjectSkills,
    /// Adição em andamento, mesmo com outra página na tela.
    pub adding: Option<Adding>,
    /// Número da última adição pedida ao agente.
    pub tickets: u64,
    /// Pasta das próximas conversas.
    pub work_dir: String,
    /// Mensagem da conversa nova.
    pub draft: Draft,
    pub mention: Option<Mention>,
    /// Primeira mensagem, guardada enquanto a sessão inicia.
    pub starting: Option<Draft>,
    pub error: Option<String>,
    pub dialog: Option<Dialog>,
    /// Esperando a lista de provedores.
    pub loading_providers: bool,
    /// Provedor e modelo da última vez, escolhidos quando a lista chegar.
    pub preferred: (String, String),
    /// Esforço das próximas conversas; nenhum, o padrão do provedor.
    pub effort: Option<String>,
    /// Limites de uso informados por cada provedor.
    pub limits: HashMap<String, Vec<Limit>>,
    limits_asked: HashMap<String, Instant>,
    /// Texto da página de busca.
    pub query: String,
    /// O modelo de voz está neste computador.
    pub has_voice: bool,
    /// Ler em voz alta cada resposta que termina na tela.
    pub read_aloud: bool,
    pub reading: Option<Reading>,
    /// O modelo de ditado está neste computador.
    pub has_dictation: bool,
    pub dictation: Dictation,
    /// Onde o ditado começou, e para onde vai o texto.
    dictating_on: Page,
    pub talk: Option<Talk>,
    /// Conversa interrompida pela voz: ao parar, recebe a mensagem que está na caixa.
    cut: Option<String>,
}

pub type Commands = Vec<Command>;

/// O caminho com o meio omitido quando passa de `max` letras: o disco e as últimas pastas.
pub fn short_path(path: &str, max: usize) -> String {
    let parts: Vec<&str> = path.split('\\').collect();
    if path.chars().count() <= max || parts.len() < 3 {
        return path.to_owned();
    }
    let mut end = parts[parts.len() - 1].to_owned();
    for part in parts[1..parts.len() - 1].iter().rev() {
        let longer = format!("{part}\\{end}");
        if parts[0].chars().count() + longer.chars().count() + 3 > max {
            break;
        }
        end = longer;
    }
    format!("{}\\…\\{end}", parts[0])
}

/// Nome curto de uma pasta; a raiz de um disco fica como está.
pub fn folder_name(path: &str) -> String {
    let trimmed = path.trim().trim_end_matches(['\\', '/']);
    Path::new(trimmed).file_name().map_or_else(
        || path.trim().to_owned(),
        |name| name.to_string_lossy().into_owned(),
    )
}

/// No Windows, `C:\Proj` e `c:\proj\` são a mesma pasta.
pub fn same_folder(a: &str, b: &str) -> bool {
    folder_key(a) == folder_key(b)
}

fn folder_key(path: &str) -> String {
    let path = path.trim().replace('/', "\\");
    path.trim_end_matches('\\').to_lowercase()
}

impl State {
    pub fn new(work_dir: String) -> Self {
        Self {
            link: Link::Connecting,
            page: Page::New,
            tabs: vec![Page::New],
            restoring: None,
            providers: Vec::new(),
            provider: None,
            model: None,
            list: Vec::new(),
            marks: Vec::new(),
            open: HashMap::new(),
            skills: Vec::new(),
            plugins: Vec::new(),
            servers: Vec::new(),
            checks: HashMap::new(),
            project: ProjectSkills::default(),
            adding: None,
            tickets: 0,
            work_dir,
            draft: Draft::default(),
            mention: None,
            starting: None,
            error: None,
            dialog: None,
            loading_providers: false,
            preferred: Default::default(),
            effort: None,
            limits: HashMap::new(),
            limits_asked: HashMap::new(),
            query: String::new(),
            has_voice: false,
            read_aloud: false,
            reading: None,
            has_dictation: false,
            dictation: Dictation::Off,
            dictating_on: Page::New,
            talk: None,
            cut: None,
        }
    }

    pub fn current(&self) -> Option<&Conversation> {
        match &self.page {
            Page::Conversation(id) => self.open.get(id),
            _ => None,
        }
    }

    fn current_mut(&mut self) -> Option<&mut Conversation> {
        match &self.page {
            Page::Conversation(id) => self.open.get_mut(id),
            _ => None,
        }
    }

    pub fn selected_model(&self) -> Option<(&Provider, &ModelItem)> {
        let provider = self.providers.get(self.provider?)?;
        Some((provider, provider.models.get(self.model?)?))
    }

    /// As skills, por origem: as do usuário, as do projeto e as de cada
    /// plugin, com o nome dele.
    pub fn skill_groups(&self) -> Vec<(&str, Vec<&Skill>)> {
        let mut groups: Vec<(&str, Vec<&Skill>)> = vec![("Suas", Vec::new()), ("Do projeto", Vec::new())];
        for skill in &self.skills {
            let plugin = skill.plugin.as_ref();
            let plugin = plugin.and_then(|id| self.plugins.iter().find(|plugin| plugin.id == *id));
            let index = match (plugin, skill.source) {
                (Some(plugin), _) => {
                    let found = groups[2..].iter().position(|(name, _)| *name == plugin.name);
                    found.map_or(groups.len(), |index| index + 2)
                }
                (None, SkillSource::Project) => 1,
                (None, _) => 0,
            };
            if index == groups.len() {
                groups.push((plugin.map_or("", |plugin| plugin.name.as_str()), Vec::new()));
            }
            groups[index].1.push(skill);
        }
        groups.retain(|(_, skills)| !skills.is_empty());
        groups
    }

    pub fn change_library(&self, change: LibraryChange) -> Commands {
        vec![Command::ChangeLibrary {
            change,
            work_dir: self.work_dir.clone(),
        }]
    }

    pub fn set_plugin(&mut self, id: String, on: bool) -> Commands {
        let plugin = self.plugins.iter_mut().find(|plugin| plugin.id == id);
        // O botão também avisa quando foi o app que mudou o valor dele.
        let Some(plugin) = plugin.filter(|plugin| plugin.on != on) else {
            return Vec::new();
        };
        plugin.on = on;
        self.change_library(LibraryChange::Plugin { id, on })
    }

    pub fn change_servers(&mut self, change: ServerChange) -> Commands {
        if let ServerChange::Remove(name) = &change {
            self.checks.remove(name);
        }
        vec![Command::ChangeServers {
            change,
            work_dir: self.work_dir.clone(),
        }]
    }

    pub fn set_server(&mut self, name: String, on: bool) -> Commands {
        let server = self.servers.iter_mut().find(|server| server.name == name);
        // Como em `set_plugin`, o botão avisa também das mudanças do app.
        let Some(server) = server.filter(|server| server.on != on) else {
            return Vec::new();
        };
        server.on = on;
        self.change_servers(ServerChange::Switch { name, on })
    }

    pub fn check_server(&mut self, name: String) -> Commands {
        self.checks.insert(name.clone(), Check::Running);
        vec![Command::CheckServer {
            name,
            work_dir: self.work_dir.clone(),
        }]
    }

    /// Depois de gravar um servidor: atualiza a lista e mostra se ele funciona.
    pub fn server_saved(&mut self, old: Option<String>, name: String) -> Commands {
        if let Some(old) = old {
            self.checks.remove(&old);
        }
        let mut commands = self.change_servers(ServerChange::Saved);
        commands.extend(self.check_server(name));
        commands
    }

    /// Skills da pasta de trabalho à espera de uma resposta: usar ou não.
    pub fn unanswered_skills(&self) -> &[String] {
        match self.project.allowed {
            None if matches!(self.page, Page::New | Page::Skills) => &self.project.names,
            _ => &[],
        }
    }

    pub fn provider_name<'a>(&'a self, id: &'a str) -> &'a str {
        self.providers.iter().find(|p| p.id == id).map_or(id, |p| &p.name)
    }

    pub fn signal(&self, session_id: &str) -> Signal {
        match self.open.get(session_id) {
            Some(conversation) if !conversation.permissions.is_empty() => Signal::Waiting,
            Some(conversation) if conversation.busy => Signal::Working,
            _ => Signal::None,
        }
    }

    fn mark(&self, folder: &str) -> Option<&ProjectMark> {
        self.marks.iter().find(|mark| same_folder(&mark.folder, folder))
    }

    /// O nome que o usuário deu ao projeto ou, sem um, o da pasta.
    pub fn project_name(&self, folder: &str) -> String {
        let name = self.mark(folder).map(|mark| mark.name.clone());
        name.filter(|name| !name.is_empty())
            .unwrap_or_else(|| folder_name(folder))
    }

    /// Pastas com conversas, da usada mais recentemente para a mais antiga. A pasta atual
    /// e as que o usuário organizou entram mesmo sem conversas.
    pub fn projects(&self) -> Vec<Project> {
        let mut projects = self.all_projects();
        projects.retain(|project| !project.archived);
        projects
    }

    /// Como `projects`, com os arquivados no fim.
    pub fn all_projects(&self) -> Vec<Project> {
        let mut projects: Vec<Project> = Vec::new();
        // Posição de cada pasta em `projects`.
        let mut known: HashMap<String, usize> = HashMap::new();
        let mut find = |projects: &mut Vec<Project>, folder: &str| {
            *known.entry(folder_key(folder)).or_insert_with(|| {
                projects.push(self.describe(folder));
                projects.len() - 1
            })
        };
        for item in &self.list {
            let at = find(&mut projects, &item.work_dir);
            projects[at].conversations += usize::from(!item.archived);
        }
        for mark in &self.marks {
            if mark.pinned || !mark.section.is_empty() {
                find(&mut projects, &mark.folder);
            }
        }
        if !self.work_dir.trim().is_empty() {
            let count = projects.len();
            if find(&mut projects, &self.work_dir) == count {
                projects.rotate_right(1);
            }
        }
        for project in &mut projects {
            project.archived &= project.conversations == 0;
        }
        projects.sort_by_key(|project| project.archived);
        projects
    }

    fn describe(&self, folder: &str) -> Project {
        let mark = self.mark(folder).cloned().unwrap_or_default();
        Project {
            work_dir: folder.to_owned(),
            name: self.project_name(folder),
            conversations: 0,
            section: mark.section,
            pinned: mark.pinned,
            archived: mark.archived,
        }
    }

    /// Conversas cujo título ou pasta contém o texto procurado, com as arquivadas no fim.
    pub fn search(&self) -> impl Iterator<Item = &ConversationItem> {
        let query = self.query.trim().to_lowercase();
        let found = self.list.iter().filter(|item| {
            format!("{}\n{}", item.title, item.work_dir)
                .to_lowercase()
                .contains(&query)
        });
        let (archived, active): (Vec<_>, Vec<_>) = found.partition(|item| item.archived);
        active.into_iter().chain(archived)
    }

    pub fn places(&self) -> Places {
        let projects = self.projects();
        // Um a mais: a pasta em que o item já está não é oferecida.
        let folders = projects.iter().take(MAX_FOLDERS + 1).map(|project| {
            let label = project_label(&projects, project).to_owned();
            (project.work_dir.clone(), label)
        });
        Places {
            folders: folders.collect(),
            sections: self.sections(&projects),
            projects,
        }
    }

    /// Seções criadas pelo usuário, em ordem alfabética. Uma seção existe enquanto tem
    /// conversas ou projetos.
    fn sections(&self, projects: &[Project]) -> Vec<String> {
        let active = self.list.iter().filter(|item| !item.archived);
        let projects = projects.iter().map(|project| project.section.clone());
        let names = active.map(|item| item.section.clone()).chain(projects);
        let mut names: Vec<_> = names.filter(|name| !name.is_empty()).collect();
        names.sort_by_key(|name| name.to_lowercase());
        names.dedup();
        names
    }

    pub fn can_send(&self) -> bool {
        if self.link != Link::Ready || self.dictation != Dictation::Off {
            return false;
        }
        match &self.page {
            Page::New => self.starting.is_none() && !self.draft.is_empty() && self.selected_model().is_some(),
            Page::Conversation(_) => self.current().is_some_and(|c| !c.busy && !c.draft.is_empty()),
            _ => false,
        }
    }

    // Ações do usuário

    pub fn show(&mut self, page: Page) -> Commands {
        self.dialog = None;
        self.error = None;
        self.mention = None;
        if page != Page::Search {
            self.query.clear();
        }
        if page != self.page {
            // O botão de parar ficaria fora da tela.
            self.reading = None;
            self.cancel_dictation();
            self.talk = None;
        }
        let has_tab = matches!(page, Page::New | Page::Conversation(_));
        if has_tab && !self.tabs.contains(&page) {
            self.tabs.push(page.clone());
        }
        self.page = page;
        match &self.page {
            Page::Conversation(session_id) => {
                let session_id = session_id.clone();
                let mut commands = vec![Command::OpenConversation {
                    session_id: session_id.clone(),
                }];
                if self.find(&session_id).is_some_and(|item| item.unread) {
                    commands.extend(self.change(session_id, ItemChange::Unread(false)));
                }
                commands
            }
            Page::Skills | Page::Plugins | Page::Servers => vec![Command::ListLibrary {
                work_dir: self.work_dir.clone(),
            }],
            Page::Providers => self.refresh_providers(),
            Page::New => self.check_limits(),
            Page::Search | Page::Projects | Page::Add | Page::Settings => Vec::new(),
        }
    }

    /// Provedor da conversa na tela ou o escolhido para a próxima.
    pub fn shown_provider(&self) -> Option<&Provider> {
        match self.current() {
            Some(conversation) => self.providers.iter().find(|p| p.id == conversation.item.provider),
            None => self.selected_model().map(|(provider, _)| provider),
        }
    }

    /// O Claude é o único com plano.
    fn is_claude(&self) -> bool {
        self.shown_provider()
            .is_some_and(|provider| provider.kind == "claude-code")
    }

    /// O modelo de uma conversa, pela lista do provedor. "default" é como o Claude Code
    /// chama o padrão da conta, que é o primeiro da lista.
    fn model_item(&self, conversation: &Conversation) -> Option<&ModelItem> {
        let provider = &conversation.item.provider;
        let models = &self.providers.iter().find(|p| p.id == *provider)?.models;
        let model = &conversation.active_model;
        let listed = models.iter().find(|item| item.id == *model);
        listed.or_else(|| models.first().filter(|_| model == "default"))
    }

    /// O que o provedor informou ou, enquanto ele não responde, o nome da lista.
    pub fn model_name<'a>(&'a self, conversation: &'a Conversation) -> &'a str {
        if !conversation.status.model.is_empty() {
            return &conversation.status.model;
        }
        match (self.model_item(conversation), conversation.active_model.as_str()) {
            (Some(item), _) => &item.name,
            (None, "default") => "Claude",
            (None, model) => model,
        }
    }

    /// Esforço da conversa na tela ou da próxima; vazio se o modelo não aceita um.
    pub fn shown_effort(&self) -> Option<&str> {
        let (chosen, item) = match self.current() {
            Some(conversation) => {
                let chosen = conversation.status.effort.as_deref();
                if !conversation.status.model.is_empty() {
                    return chosen;
                }
                (chosen, self.model_item(conversation)?)
            }
            None => (self.effort.as_deref(), self.selected_model()?.1),
        };
        let usual = item.effort.as_deref()?;
        Some(chosen.unwrap_or(usual))
    }

    /// Atualiza o uso do plano do provedor na tela, se o que há já estiver velho.
    fn check_limits(&mut self) -> Commands {
        self.ask_limits(LIMITS_AGE)
    }

    /// O usuário abriu o painel de limites.
    pub fn view_limits(&mut self) -> Commands {
        self.ask_limits(LIMITS_AGE_OPEN)
    }

    /// Por que não há limites a mostrar.
    pub fn no_limits(&self) -> &'static str {
        let Some(provider) = self.shown_provider() else {
            return "Escolha um modelo para ver os limites do provedor.";
        };
        match provider.kind.as_str() {
            "claude-code" if self.limits.contains_key(&provider.id) => {
                "Esta conta não tem limites de plano: o uso é cobrado pela chave de API."
            }
            "claude-code" => "Consultando o Claude Code.",
            "google" => "O Google não informa o uso pela API.",
            _ => "Aparecem depois da próxima resposta, se o provedor os informar.",
        }
    }

    fn ask_limits(&mut self, age: Duration) -> Commands {
        let Some(provider) = self.shown_provider().filter(|_| self.is_claude()) else {
            return Vec::new();
        };
        let id = provider.id.clone();
        let recent = |asked: &Instant| asked.elapsed() < age;
        if provider.problem.is_some() || self.limits_asked.get(&id).is_some_and(recent) {
            return Vec::new();
        }
        self.limits_asked.insert(id.clone(), Instant::now());
        vec![Command::CheckLimits { provider: id }]
    }

    pub fn set_effort(&mut self, effort: String) -> Commands {
        self.effort = Some(effort.clone());
        let Some(conversation) = self.current_mut() else {
            return Vec::new();
        };
        conversation.status.effort = Some(effort.clone());
        vec![Command::SetEffort {
            session_id: conversation.item.session_id.clone(),
            effort,
        }]
    }

    pub fn refresh_providers(&mut self) -> Commands {
        self.loading_providers = true;
        self.error = None;
        vec![Command::ListProviders]
    }

    /// Abre a tela de conversa nova. Sem pasta, usa a da conversa aberta.
    pub fn new_conversation(&mut self, work_dir: Option<String>) -> Commands {
        let current = self.current().map(|c| c.item.work_dir.clone());
        let work_dir = work_dir.or(current).unwrap_or_else(|| self.work_dir.clone());
        let mut commands = if same_folder(&work_dir, &self.work_dir) {
            Vec::new()
        } else {
            self.set_folder(work_dir)
        };
        commands.extend(self.show(Page::New));
        commands
    }

    /// Fecha a aba e, se ela estava na tela, mostra a vizinha. A conversa continua na
    /// lateral, e o agente não para.
    pub fn close_tab(&mut self, page: &Page) -> Commands {
        let Some(at) = self.tabs.iter().position(|tab| tab == page) else {
            return Vec::new();
        };
        self.tabs.remove(at);
        if self.page != *page {
            return Vec::new();
        }
        match self.tabs.get(at).or(self.tabs.last()).cloned() {
            Some(next) => self.show(next),
            None => self.new_conversation(None),
        }
    }

    /// Vai para a aba ao lado, dando a volta nas pontas.
    pub fn next_tab(&mut self, back: bool) -> Commands {
        let count = self.tabs.len();
        let here = self.tabs.iter().position(|tab| *tab == self.page);
        let next = match here {
            Some(at) => (at + if back { count - 1 } else { 1 }) % count,
            None => 0,
        };
        match self.tabs.get(next).filter(|_| here != Some(next)).cloned() {
            Some(page) => self.show(page),
            None => Vec::new(),
        }
    }

    /// Conversas a reabrir na próxima vez; nada enquanto as da última não voltaram.
    pub fn saved_tabs(&self) -> Option<Vec<String>> {
        let ids = self.tabs.iter().filter_map(|tab| match tab {
            Page::Conversation(id) => Some(id.clone()),
            _ => None,
        });
        self.restoring.is_none().then(|| ids.collect())
    }

    pub fn title(&self, session_id: &str) -> &str {
        self.find(session_id).map_or("Conversa", |item| &item.title)
    }

    /// Troca a pasta da próxima conversa; as skills do projeto dependem dela.
    pub fn set_folder(&mut self, work_dir: String) -> Commands {
        self.work_dir.clone_from(&work_dir);
        self.error = None;
        vec![Command::ListLibrary { work_dir }]
    }

    /// Mensagem sendo escrita na tela atual.
    pub fn composing(&self) -> &Draft {
        self.current()
            .map_or(&self.draft, |conversation| &conversation.draft)
    }

    fn composing_mut(&mut self) -> &mut Draft {
        // Duas buscas porque o verificador de empréstimos não aceita o retorno condicional.
        if self.current().is_none() {
            return &mut self.draft;
        }
        &mut self.current_mut().expect("conferido acima").draft
    }

    /// Começa uma conversa com a skill, mantendo o que já estava escrito.
    pub fn use_skill(&mut self, name: &str) -> Commands {
        self.draft.text = format!("@{name} {}", self.draft.text);
        self.show(Page::New)
    }

    /// Texto vindo do campo. É por aqui que a lista de skills abre e fecha.
    pub fn set_draft(&mut self, text: String) {
        // O campo também avisa quando foi o app que trocou o texto.
        if self.composing().text == text {
            return;
        }
        let old = std::mem::replace(&mut self.composing_mut().text, text);
        let range = mention_at(&old, &self.composing().text);
        self.mention = range.map(|range| Mention { range, selected: 0 });
        if self.matches().is_empty() {
            self.mention = None;
        }
    }

    /// Skills que combinam com o "@" sendo digitado; antes, as que começam por ele.
    pub fn matches(&self) -> Vec<&Skill> {
        let typed = self.mention.as_ref().and_then(|mention| {
            self.composing()
                .text
                .get(mention.range.start + 1..mention.range.end)
        });
        let Some(typed) = typed.map(str::to_lowercase) else {
            return Vec::new();
        };
        let mut found: Vec<_> = self
            .skills
            .iter()
            .filter(|skill| !skill.off && skill.name.to_lowercase().contains(&typed))
            .collect();
        found.sort_by_key(|skill| !skill.name.to_lowercase().starts_with(&typed));
        found
    }

    /// Move o destaque na lista, dando a volta nas pontas.
    pub fn move_mention(&mut self, down: bool) {
        let count = self.matches().len();
        if let Some(mention) = self.mention.as_mut().filter(|_| count > 0) {
            mention.selected = (mention.selected + if down { 1 } else { count - 1 }) % count;
        }
    }

    /// Completa o nome com a skill indicada.
    pub fn complete_mention(&mut self, index: usize) {
        let name = self.matches().get(index).map(|skill| skill.name.clone());
        if let (Some(name), Some(mention)) = (name, self.mention.take()) {
            let text = &mut self.composing_mut().text;
            let spaced = text[mention.range.end..].starts_with(char::is_whitespace);
            let space = if spaced { "" } else { " " };
            text.replace_range(mention.range, &format!("@{name}{space}"));
        }
    }

    pub fn attach(&mut self, files: Vec<String>) {
        let draft = self.composing_mut();
        for file in files {
            if !draft.files.iter().any(|other| same_folder(other, &file)) {
                draft.files.push(file);
            }
        }
    }

    pub fn detach(&mut self, file: &str) {
        self.composing_mut().files.retain(|other| other != file);
    }

    pub fn select(&mut self, provider: usize, model: usize) -> Commands {
        (self.provider, self.model) = (Some(provider), Some(model));
        self.check_limits()
    }

    pub fn send(&mut self) -> Commands {
        if !self.can_send() {
            return Vec::new();
        }
        self.reading = None;
        if let Some(conversation) = self.current_mut() {
            let message = std::mem::take(&mut conversation.draft);
            let say = conversation.say(message);
            let archived = conversation.item.archived;
            let session_id = conversation.item.session_id.clone();
            self.read_along();
            let mut commands = vec![say];
            if archived {
                commands.extend(self.change(session_id, ItemChange::Archive(false)));
            }
            return commands;
        }
        let Some((provider, model)) = self.selected_model() else {
            return Vec::new();
        };
        let start = Command::StartSession {
            provider: provider.id.clone(),
            model: model.id.clone(),
            work_dir: self.work_dir.trim().to_owned(),
            effort: self.effort.clone().filter(|_| model.effort.is_some()),
        };
        self.error = None;
        self.starting = Some(std::mem::take(&mut self.draft));
        vec![start]
    }

    pub fn stop(&self) -> Commands {
        let id = self
            .current()
            .filter(|c| c.busy)
            .map(|c| c.item.session_id.clone());
        id.map(|session_id| Command::Interrupt { session_id })
            .into_iter()
            .collect()
    }

    pub fn permit(&mut self, allow: bool) -> Commands {
        let Some(conversation) = self.current_mut() else {
            return Vec::new();
        };
        let Some(permission) = conversation.permissions.pop_front() else {
            return Vec::new();
        };
        conversation.settle(permission.entry, !allow);
        let session_id = conversation.item.session_id.clone();
        vec![Command::PermissionResponse {
            session_id,
            id: permission.id,
            allow,
        }]
    }

    fn find(&self, session_id: &str) -> Option<&ConversationItem> {
        let open = self.open.get(session_id).map(|conversation| &conversation.item);
        open.or_else(|| self.list.iter().find(|item| item.session_id == session_id))
    }

    /// Muda a conversa na tela já, sem esperar a lista voltar do agente.
    fn change_item(&mut self, session_id: &str, change: impl Fn(&mut ConversationItem)) {
        if let Some(conversation) = self.open.get_mut(session_id) {
            change(&mut conversation.item);
        }
        if let Some(item) = self.list.iter_mut().find(|item| item.session_id == session_id) {
            change(item);
        }
    }

    pub fn change(&mut self, session_id: String, change: ItemChange) -> Commands {
        // A pasta pode ser recusada; a tela só muda quando a lista voltar do agente.
        if !matches!(change, ItemChange::Move(_)) {
            self.change_item(&session_id, |item| change.apply(item));
        }
        let mut commands = match change {
            ItemChange::Archive(true) => self.close_tab(&Page::Conversation(session_id.clone())),
            _ => Vec::new(),
        };
        commands.push(Command::ChangeConversation { session_id, change });
        commands
    }

    /// Conversas da pasta, com as arquivadas.
    fn inside(&self, folder: &str) -> Vec<ConversationItem> {
        let items = self.list.iter();
        let items = items.filter(|item| same_folder(&item.work_dir, folder));
        items.cloned().collect()
    }

    pub fn change_project(&mut self, folder: String, change: ProjectChange) -> Commands {
        let at = self
            .marks
            .iter()
            .position(|mark| same_folder(&mark.folder, &folder));
        let at = at.unwrap_or_else(|| {
            self.marks.push(ProjectMark {
                folder: folder.clone(),
                ..ProjectMark::default()
            });
            self.marks.len() - 1
        });
        let mark = &mut self.marks[at];
        match change {
            ProjectChange::Pin(on) => mark.pinned = on,
            ProjectChange::Rename(name) => mark.name = name,
            ProjectChange::Section(name) => mark.section = name,
            ProjectChange::Archive(on) => {
                mark.archived = on;
                let mut commands = Vec::new();
                for item in self.inside(&folder) {
                    if item.archived != on {
                        commands.extend(self.change(item.session_id, ItemChange::Archive(on)));
                    }
                }
                if on {
                    commands.extend(self.leave(&folder));
                }
                return commands;
            }
        }
        Vec::new()
    }

    /// Apaga as conversas do projeto; os arquivos da pasta ficam como estão.
    pub fn delete_project(&mut self, folder: &str) -> Commands {
        let mut commands = Vec::new();
        for item in self.inside(folder) {
            commands.extend(self.delete(item.session_id));
        }
        self.list.retain(|item| !same_folder(&item.work_dir, folder));
        self.marks.retain(|mark| !same_folder(&mark.folder, folder));
        commands.extend(self.leave(folder));
        commands
    }

    /// Se a próxima conversa começaria na pasta, passa para a de outro projeto.
    fn leave(&mut self, folder: &str) -> Commands {
        let mut others = self.projects().into_iter();
        let other = others.find(|project| !same_folder(&project.work_dir, folder));
        match other {
            Some(other) if same_folder(&self.work_dir, folder) => self.set_folder(other.work_dir),
            _ => Vec::new(),
        }
    }

    pub fn ask_rename(&mut self, target: Target) {
        let title = match &target {
            Target::Conversation(id) => self.find(id).map(|item| item.title.clone()),
            Target::Project(folder) => Some(self.project_name(folder)),
        };
        self.dialog = title.map(|title| Dialog::Rename { target, title });
    }

    pub fn ask_delete_project(&mut self, folder: String) {
        self.dialog = Some(Dialog::DeleteProject {
            name: self.project_name(&folder),
            conversations: self.inside(&folder).len(),
            folder,
        });
    }

    pub fn ask_delete(&mut self, session_id: String) {
        let title = self.find(&session_id).map(|item| item.title.clone());
        self.dialog = title.map(|title| Dialog::Delete { session_id, title });
    }

    /// Com o nome digitado em um diálogo; vazio, não muda nada.
    pub fn rename(&mut self, target: Target, name: &str) -> Commands {
        let name = name.trim().to_owned();
        match target {
            _ if name.is_empty() => Vec::new(),
            Target::Conversation(id) => self.change(id, ItemChange::Rename(name)),
            Target::Project(folder) => self.change_project(folder, ProjectChange::Rename(name)),
        }
    }

    pub fn add_section(&mut self, target: Target, name: &str) -> Commands {
        let name = name.trim().to_owned();
        match target {
            _ if name.is_empty() => Vec::new(),
            Target::Conversation(id) => self.change(id, ItemChange::Section(name)),
            Target::Project(folder) => self.change_project(folder, ProjectChange::Section(name)),
        }
    }

    pub fn delete(&mut self, session_id: String) -> Commands {
        let mut commands = self.close_tab(&Page::Conversation(session_id.clone()));
        self.open.remove(&session_id);
        commands.push(Command::DeleteConversation { session_id });
        commands
    }

    /// Passa a ler em voz alta o que o agente escrever a partir de agora na tela.
    fn read_along(&mut self) {
        let wanted = (self.read_aloud || self.talk.is_some()) && self.has_voice;
        self.reading = self.current().filter(|_| wanted).map(|current| Reading {
            session_id: current.item.session_id.clone(),
            first: current.entries.len(),
            live: true,
            sounding: false,
            at: (current.entries.len(), 0),
            warned: None,
        });
    }

    /// A leitura em andamento, se incluir esta resposta da conversa na tela.
    pub fn reading_of(&self, entry: usize) -> Option<&Reading> {
        let reading = self.reading.as_ref()?;
        (entry == reading.first || (reading.live && entry > reading.first)).then_some(reading)
    }

    /// Lê a resposta em voz alta ou, se já estiver sendo lida, para.
    pub fn toggle_reading(&mut self, entry: usize) {
        self.reading = match (self.reading_of(entry), &self.page) {
            (None, Page::Conversation(session_id)) => Some(Reading {
                session_id: session_id.clone(),
                first: entry,
                live: false,
                sounding: false,
                at: (entry, 0),
                warned: None,
            }),
            _ => None,
        };
    }

    /// O que já dá para falar e ainda não foi entregue, e se é o fim da leitura.
    pub fn next_parts(&mut self) -> (Vec<Part>, bool) {
        let (mut found, done) = self.written_parts();
        // Quem conversa por voz pode não estar olhando para a tela.
        if let (Some(_), Some(reading)) = (self.talk, &mut self.reading)
            && let Some(conversation) = self.open.get(&reading.session_id)
            && let Some(permission) = conversation.permissions.front()
            && reading.warned.as_ref() != Some(&permission.id)
        {
            reading.warned = Some(permission.id.clone());
            found.extend(script::parts("Preciso da sua permissão. Responda na tela."));
        }
        (found, done)
    }

    fn written_parts(&mut self) -> (Vec<Part>, bool) {
        let mut found = Vec::new();
        let Some(reading) = &mut self.reading else {
            return (found, true);
        };
        let Some(conversation) = self.open.get(&reading.session_id) else {
            return (found, true);
        };
        let count = conversation.entries.len();
        let end = if reading.live {
            count
        } else {
            count.min(reading.first + 1)
        };
        let working = reading.live && conversation.busy;
        while reading.at.0 < end {
            let (entry, given) = reading.at;
            if let Entry::Agent(text) = &conversation.entries[entry] {
                let parts = script::parts(text);
                if working && entry + 1 == count {
                    // Ainda está sendo escrita: só as frases completas.
                    let ready = script::settled(&parts).max(given);
                    found.extend(parts.into_iter().take(ready).skip(given));
                    reading.at.1 = ready;
                    return (found, false);
                }
                found.extend(parts.into_iter().skip(given));
            }
            reading.at = (entry + 1, 0);
        }
        (found, !working)
    }

    /// Começa a ouvir o microfone ou, se já estiver ouvindo, passa a transcrever.
    pub fn toggle_dictation(&mut self) {
        self.dictation = match self.dictation {
            Dictation::Off => {
                // O microfone ouviria a voz do app.
                self.reading = None;
                self.error = None;
                self.dictating_on = self.page.clone();
                Dictation::Listening
            }
            _ => Dictation::Transcribing,
        };
    }

    /// Descarta o que está sendo gravado. O que já está sendo transcrito continua.
    pub fn cancel_dictation(&mut self) {
        if self.dictation == Dictation::Listening {
            self.dictation = Dictation::Off;
        }
    }

    /// Acrescenta o que foi ditado à mensagem em que o ditado começou.
    pub fn dictated(&mut self, text: &str) {
        self.dictation = Dictation::Off;
        let draft = match &self.dictating_on {
            Page::Conversation(id) => self.open.get_mut(id).map(|conversation| &mut conversation.draft),
            _ => Some(&mut self.draft),
        };
        if let Some(draft) = draft {
            append(&mut draft.text, text);
        }
    }

    /// Começa ou encerra a conversa por voz nesta tela.
    pub fn toggle_talk(&mut self) {
        self.reading = None;
        self.cut = None;
        let has_box = matches!(self.page, Page::New | Page::Conversation(_));
        let possible = self.has_voice && self.has_dictation && has_box && self.dictation == Dictation::Off;
        self.talk = match self.talk {
            None if possible => {
                self.error = None;
                Some(Talk::Starting)
            }
            _ => None,
        };
    }

    /// Em que pé está a conversa por voz, para quem olha a tela.
    pub fn talk_status(&self) -> Option<&'static str> {
        let current = self.current();
        let status = match self.talk? {
            Talk::Starting => "Abrindo o microfone",
            _ if current.is_some_and(|current| !current.permissions.is_empty()) => {
                "Responda ao pedido de permissão acima"
            }
            Talk::Hearing => "Ouvindo você",
            Talk::Understanding => "Entendendo",
            Talk::Listening if self.reading.as_ref().is_some_and(|reading| reading.sounding) => {
                "Fale para interromper"
            }
            Talk::Listening if self.starting.is_some() || current.is_some_and(|current| current.busy) => {
                "Pensando"
            }
            Talk::Listening => "Pode falar",
        };
        Some(status)
    }

    /// Envia o que foi dito na conversa por voz, interrompendo o que estiver em andamento.
    pub fn said(&mut self, text: &str) -> Commands {
        if self.talk.is_none() {
            return Vec::new();
        }
        self.talk = Some(Talk::Listening);
        // Uma permissão só vale com clique: o microfone também ouve outras pessoas.
        if self
            .current()
            .is_some_and(|current| !current.permissions.is_empty())
        {
            return Vec::new();
        }
        self.reading = None;
        if let Some(starting) = &mut self.starting {
            append(&mut starting.text, text);
            return Vec::new();
        }
        append(&mut self.composing_mut().text, text);
        let busy = self.current().filter(|current| current.busy);
        let Some(session_id) = busy.map(|current| current.item.session_id.clone()) else {
            return self.send();
        };
        if self.cut.as_ref() == Some(&session_id) {
            return Vec::new();
        }
        self.cut = Some(session_id);
        self.stop()
    }

    // Eventos do agente

    pub fn event(&mut self, event: Event) -> Commands {
        match event {
            Event::Ready => {
                self.link = Link::Ready;
                self.loading_providers = true;
                return vec![
                    Command::ListProviders,
                    Command::ListConversations,
                    Command::ListLibrary {
                        work_dir: self.work_dir.clone(),
                    },
                ];
            }
            Event::Providers { items } => {
                self.set_providers(items);
                return self.check_limits();
            }
            Event::Conversations { items } => {
                for item in &items {
                    if let Some(conversation) = self.open.get_mut(&item.session_id) {
                        conversation.item = item.clone();
                    }
                }
                self.list = items;
                if let Some(mut ids) = self.restoring.take() {
                    ids.retain(|id| self.list.iter().any(|item| item.session_id == *id));
                    let mut tabs: Vec<_> = ids.into_iter().map(Page::Conversation).collect();
                    tabs.retain(|tab| !self.tabs.contains(tab));
                    self.tabs.splice(0..0, tabs);
                }
            }
            Event::Library {
                skills,
                plugins,
                servers,
                project,
            } => {
                (self.skills, self.plugins) = (skills, plugins);
                (self.servers, self.project) = (servers, project);
            }
            Event::ServerChecked { name, result } => {
                let check = result.map_or_else(Check::Failed, Check::Works);
                self.checks.insert(name, check);
            }
            // Quem já saiu da página não quer mais a resposta.
            Event::Imports { skills, plugins } if matches!(self.page, Page::Skills | Page::Plugins) => {
                self.dialog = Some(Dialog::Import(ImportForm {
                    skills: skills.into_iter().map(|skill| (skill, true)).collect(),
                    plugins: plugins
                        .into_iter()
                        .map(|plugin| (plugin.clone(), plugin.on))
                        .collect(),
                }));
            }
            Event::Imports { .. } => {}
            event @ (Event::Offers { .. }
            | Event::Review { .. }
            | Event::AddFailed { .. }
            | Event::Installed { .. }) => return self.adding_event(event),
            Event::History {
                item,
                busy,
                entries,
                status,
            } => {
                self.set_history(item, busy, entries, status);
                return self.check_limits();
            }
            Event::Status { session_id, status } => {
                if let Some(conversation) = self.open.get_mut(&session_id) {
                    conversation.status = status;
                }
            }
            Event::Limits { provider, limits } => {
                self.limits_asked.insert(provider.clone(), Instant::now());
                self.limits.insert(provider, limits);
            }
            Event::Session {
                session_id,
                provider,
                model,
            } => {
                return self.session(session_id, provider, model);
            }
            Event::TextDelta { session_id, text } => {
                if let Some(conversation) = self.open.get_mut(&session_id) {
                    match conversation.entries.last_mut() {
                        Some(Entry::Agent(last)) => last.push_str(&text),
                        _ => conversation.entries.push(Entry::Agent(text)),
                    }
                }
            }
            Event::ToolUse {
                session_id,
                name,
                input,
            } => {
                if let Some(conversation) = self.open.get_mut(&session_id) {
                    let step = Step::new(name, input, &conversation.item.work_dir, Stage::Done);
                    conversation.entries.push(Entry::Tool(step));
                }
            }
            Event::PermissionRequest {
                session_id,
                id,
                tool,
                input,
            } => {
                if let Some(conversation) = self.open.get_mut(&session_id) {
                    conversation.ask(id, &tool, &input);
                }
            }
            Event::PermissionClosed {
                session_id,
                id,
                denied,
            } => {
                // O que o usuário respondeu já saiu da fila.
                if let Some(conversation) = self.open.get_mut(&session_id)
                    && let Some(at) = conversation.permissions.iter().position(|p| p.id == id)
                    && let Some(permission) = conversation.permissions.remove(at)
                {
                    conversation.settle(permission.entry, denied);
                }
            }
            Event::TurnEnd { session_id, ok } => {
                if let Some(conversation) = self.open.get_mut(&session_id) {
                    conversation.stop_waiting();
                    if !ok && !matches!(conversation.entries.last(), Some(Entry::Error(_))) {
                        conversation
                            .entries
                            .push(Entry::Notice("Resposta interrompida".into()));
                    }
                }
                let this = |reading: &Reading| reading.live && reading.session_id == session_id;
                if !ok && self.reading.as_ref().is_some_and(this) {
                    self.reading = None;
                }
                let shown = self.page == Page::Conversation(session_id.clone());
                if self.cut.take_if(|cut| *cut == session_id).is_some() && shown {
                    return self.send();
                }
            }
            Event::Error {
                session_id: Some(session_id),
                message,
            } => {
                if let Some(conversation) = self.open.get_mut(&session_id) {
                    conversation.entries.push(Entry::Error(message));
                }
            }
            Event::Error {
                session_id: None,
                message,
            } => {
                self.loading_providers = false;
                self.error = Some(message);
            }
            Event::StartFailed { message } => {
                self.give_back();
                self.error = Some(message);
            }
            Event::Exited => {
                self.link = Link::Dead;
                self.give_back();
                self.talk = None;
                for conversation in self.open.values_mut() {
                    conversation.stop_waiting();
                }
            }
        }
        Vec::new()
    }

    /// A mensagem de uma conversa que não começou volta para a caixa de texto, antes do que
    /// já tiver sido escrito nela.
    fn give_back(&mut self) {
        if let Some(message) = self.starting.take() {
            let written = std::mem::replace(&mut self.draft, message);
            if !written.text.is_empty() {
                append(&mut self.draft.text, &written.text);
            }
            self.draft.files.extend(written.files);
        }
    }

    /// Atualizar a lista mantém a escolha atual, se ela ainda existir.
    fn set_providers(&mut self, items: Vec<Provider>) {
        self.loading_providers = false;
        let previous = self.selected_model().map(|(p, m)| (p.id.clone(), m.id.clone()));
        let previous = previous.unwrap_or_else(|| self.preferred.clone());
        self.providers = items;
        let kept = Some(previous).and_then(|(id, model)| {
            let provider = self.providers.iter().position(|p| p.id == id)?;
            let models = &self.providers[provider].models;
            let model = models.iter().position(|m| m.id == model);
            // Um modelo que saiu da lista dá lugar ao primeiro do mesmo provedor.
            Some((provider, model.or((!models.is_empty()).then_some(0))?))
        });
        let first = || Some((self.providers.iter().position(|p| !p.models.is_empty())?, 0));
        (self.provider, self.model) = kept.or_else(first).unzip();
    }

    fn set_history(
        &mut self,
        item: ConversationItem,
        busy: bool,
        entries: Vec<HistoryEntry>,
        status: Status,
    ) {
        let entries = entries.into_iter().map(|entry| match entry {
            HistoryEntry::User { text, files } => Entry::User { text, files },
            HistoryEntry::Agent { text } => Entry::Agent(text),
            HistoryEntry::Error { text } => Entry::Error(text),
            HistoryEntry::Tool { name, input, denied } => {
                let stage = if denied { Stage::Denied } else { Stage::Done };
                Entry::Tool(Step::new(name, input, &item.work_dir, stage))
            }
        });
        match self.open.get_mut(&item.session_id) {
            // Já aberta nesta execução: o que está na tela tem também os avisos.
            Some(conversation) => (conversation.busy, conversation.status) = (busy, status),
            None => {
                let entries = entries.collect();
                let conversation = Conversation {
                    active_model: item.model.clone(),
                    status,
                    entries,
                    permissions: VecDeque::new(),
                    busy,
                    draft: Draft::default(),
                    item,
                };
                self.open
                    .insert(conversation.item.session_id.clone(), conversation);
            }
        }
    }

    fn session(&mut self, session_id: String, provider: String, model: String) -> Commands {
        if let Some(conversation) = self.open.get_mut(&session_id) {
            conversation.active_model = model;
            return Vec::new();
        }
        let Some(message) = self.starting.take() else {
            return Vec::new();
        };
        let mut conversation = Conversation {
            item: ConversationItem {
                session_id: session_id.clone(),
                title: title(&message),
                provider,
                model: model.clone(),
                work_dir: self.work_dir.trim().to_owned(),
                ..ConversationItem::default()
            },
            active_model: model,
            status: Status {
                effort: self.effort.clone(),
                ..Status::default()
            },
            entries: Vec::new(),
            permissions: VecDeque::new(),
            busy: false,
            draft: Draft::default(),
        };
        let say = conversation.say(message);
        self.open.insert(session_id.clone(), conversation);
        // A aba nova vira a da conversa, no mesmo lugar.
        if let Some(tab) = self.tabs.iter_mut().find(|tab| **tab == Page::New) {
            *tab = Page::Conversation(session_id.clone());
        }
        // Se o usuário já foi para outra tela, a conversa começa em segundo plano.
        if self.page == Page::New {
            self.page = Page::Conversation(session_id);
            self.read_along();
        }
        vec![say]
    }
}

/// Tempo que falta até uma hora, ex.: "1d 21h". As duas em segundos desde 1970.
pub fn remaining(until: u64, now: u64) -> Option<String> {
    let minutes = until.checked_sub(now)?.div_ceil(60);
    Some(match minutes {
        0 => return None,
        1..60 => format!("{minutes}m"),
        60..1440 => format!("{}h {}m", minutes / 60, minutes % 60),
        _ => format!("{}d {}h", minutes / 1440, minutes % 1440 / 60),
    })
}

impl Conversation {
    /// A resposta final de um pedido, e não uma fala no meio do trabalho.
    pub fn ends_turn(&self, entry: usize) -> bool {
        let is_answer = matches!(self.entries.get(entry), Some(Entry::Agent(_)));
        is_answer
            && match self.entries.get(entry + 1) {
                None => !self.busy,
                Some(next) => matches!(next, Entry::User { .. }),
            }
    }

    fn ask(&mut self, id: String, tool: &str, input: &Value) {
        let work_dir = &self.item.work_dir;
        let free = self.entries.iter().enumerate();
        let free = free.filter_map(|(index, entry)| match entry {
            Entry::Tool(step) if step.stage == Stage::Done => Some((index, step.name.as_str(), &step.input)),
            _ => None,
        });
        let entry = step_of(free, tool, input);
        let mut action = action::describe(tool, input, work_dir);
        if matches!(tool, "Skill" | "use_skill") {
            action.verb = "O agente sugere a skill".to_owned();
        }
        // Na rede não se olha: só a pergunta já identificaria o usuário ao servidor.
        let file = action::file(input).map(|file| Path::new(work_dir).join(file));
        let exists = file.is_some_and(|file| !is_remote(&file) && file.is_file());
        self.permissions.push_back(Permission {
            id,
            replaces: action.icon == Icon::Create && exists,
            action: Rc::new(action),
            entry,
        });
        self.mark(entry, Stage::Waiting);
    }

    fn mark(&mut self, entry: Option<usize>, stage: Stage) {
        let entry = entry.and_then(|entry| self.entries.get_mut(entry));
        if let Some(Entry::Tool(step)) = entry {
            step.stage = stage;
        }
    }

    fn settle(&mut self, entry: Option<usize>, denied: bool) {
        self.mark(entry, if denied { Stage::Denied } else { Stage::Done });
    }

    /// O agente parou: o que esperava permissão não foi feito.
    fn stop_waiting(&mut self) {
        self.busy = false;
        for permission in std::mem::take(&mut self.permissions) {
            self.settle(permission.entry, true);
        }
    }

    fn say(&mut self, message: Draft) -> Command {
        let (text, files) = (clean(&message.text), message.files);
        self.entries.push(Entry::User {
            text: text.clone(),
            files: files.clone(),
        });
        self.busy = true;
        Command::UserMessage {
            session_id: self.item.session_id.clone(),
            text,
            files,
        }
    }
}

/// Acrescenta um texto falado ao que já estava escrito.
fn append(written: &mut String, spoken: &str) {
    if !written.is_empty() && !written.ends_with(char::is_whitespace) {
        written.push(' ');
    }
    written.push_str(spoken);
}

/// Título até o agente mandar o definitivo.
fn title(message: &Draft) -> String {
    let text = clean(&message.text);
    let file = message.files.first().map(|file| folder_name(file));
    text.lines()
        .next()
        .map(str::to_owned)
        .or(file)
        .unwrap_or_default()
}

/// O "@" que está sendo digitado quando o texto muda de `old` para `new`. A posição do
/// cursor vem da própria mudança: o campo do WinUI não a informa.
fn mention_at(old: &str, new: &str) -> Option<Range<usize>> {
    let same = |pairs: &mut dyn Iterator<Item = (char, char)>| -> usize {
        pairs.take_while(|(a, b)| a == b).map(|(a, _)| a.len_utf8()).sum()
    };
    let start = same(&mut old.chars().zip(new.chars()));
    let end = same(&mut old[start..].chars().rev().zip(new[start..].chars().rev()));
    let caret = new.len() - end;
    let word = new[..caret]
        .rfind(char::is_whitespace)
        .map_or(0, |at| at + new[at..].chars().next().map_or(0, char::len_utf8));
    new[word..caret].starts_with('@').then_some(word..caret)
}

/// O TextBox do WinUI separa linhas com `\r`.
fn clean(text: &str) -> String {
    text.replace("\r\n", "\n").replace('\r', "\n").trim().to_owned()
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn long_paths_lose_the_middle() {
        assert_eq!(short_path(r"D:\DEV\loja", 20), r"D:\DEV\loja");
        assert_eq!(
            short_path(r"C:\Users\Ana\projetos\loja", 20),
            r"C:\…\projetos\loja"
        );
        assert_eq!(
            short_path(r"C:\Users\pasta-de-nome-muito-comprido", 20),
            r"C:\…\pasta-de-nome-muito-comprido"
        );
        assert_eq!(short_path("", 20), "");
    }

    fn item(id: &str, work_dir: &str) -> ConversationItem {
        ConversationItem {
            session_id: id.into(),
            title: id.into(),
            provider: "a".into(),
            model: "m1".into(),
            work_dir: work_dir.into(),
            updated_at: 1,
            ..ConversationItem::default()
        }
    }

    fn ready() -> State {
        let mut state = State::new(r"C:\proj".into());
        state.event(Event::Ready);
        let provider = |id: &str, models: &[&str]| Provider {
            id: id.into(),
            name: id.to_uppercase(),
            models: models.iter().map(|m| ModelItem::plain(m.to_string())).collect(),
            kind: "openai".into(),
            base_url: String::new(),
            has_key: true,
            problem: None,
        };
        state.event(Event::Providers {
            items: vec![provider("vazio", &[]), provider("a", &["m1", "m2"])],
        });
        state
    }

    fn started() -> State {
        let mut state = ready();
        state.set_draft("olá\rmundo ".into());
        state.send();
        state.event(Event::Session {
            session_id: "s".into(),
            provider: "a".into(),
            model: "m1".into(),
        });
        state
    }

    #[test]
    fn first_message_starts_a_session_and_is_sent_after_it() {
        let mut state = ready();
        assert_eq!(state.provider, Some(1), "pula provedores sem modelos");
        assert!(!state.can_send());
        state.set_draft("olá\rmundo ".into());
        let start = Command::StartSession {
            provider: "a".into(),
            model: "m1".into(),
            work_dir: r"C:\proj".into(),
            effort: None,
        };
        assert_eq!(state.send(), [start]);
        assert!(!state.can_send(), "não inicia duas vezes");
        let sent = state.event(Event::Session {
            session_id: "s".into(),
            provider: "a".into(),
            model: "m1".into(),
        });
        assert_eq!(
            sent,
            [Command::UserMessage {
                session_id: "s".into(),
                text: "olá\nmundo".into(),
                files: Vec::new(),
            }]
        );
        assert_eq!(state.page, Page::Conversation("s".into()));
        assert_eq!(state.signal("s"), Signal::Working);
    }

    #[test]
    fn effort_and_limits_follow_the_provider_on_screen() {
        let mut state = ready();
        state.set_effort("high".into());
        assert_eq!(state.shown_effort(), None, "o modelo não aceita esforço");
        state.providers[1].kind = "claude-code".into();
        for model in &mut state.providers[1].models {
            (model.name, model.effort) = ("Opus 5.5".into(), Some("medium".into()));
        }
        state.effort = None;
        assert_eq!(state.shown_effort(), Some("medium"), "o padrão do modelo");
        state.set_effort("high".into());
        let asks = [Command::CheckLimits { provider: "a".into() }];
        assert_eq!(state.select(1, 0), asks);
        assert!(state.no_limits().contains("Consultando"));
        state.event(Event::Limits {
            provider: "a".into(),
            limits: Vec::new(),
        });
        assert!(state.no_limits().contains("chave de API"));
        assert!(state.select(1, 1).is_empty(), "acabou de perguntar");
        state.select(1, 0);
        state.set_draft("olá".into());
        let sent = state.send();
        assert!(
            matches!(&sent[..], [Command::StartSession { effort: Some(effort), .. }] if effort == "high")
        );
        state.event(Event::Session {
            session_id: "s".into(),
            provider: "a".into(),
            model: "m1".into(),
        });
        assert_eq!(state.shown_effort(), Some("high"));
        let conversation = state.current_mut().unwrap();
        (conversation.status.effort, conversation.active_model) = (None, "default".into());
        assert_eq!(state.model_name(state.current().unwrap()), "Opus 5.5");
        assert_eq!(state.shown_effort(), Some("medium"));
        let change = Command::SetEffort {
            session_id: "s".into(),
            effort: "max".into(),
        };
        assert_eq!(state.set_effort("max".into()), [change]);
        let status = Status {
            model: "Opus 5.5".into(),
            effort: Some("xhigh".into()),
        };
        state.event(Event::Status {
            session_id: "s".into(),
            status: status.clone(),
        });
        assert_eq!(
            state.current().unwrap().status,
            status,
            "vale o que o provedor aplicou"
        );
        assert_eq!(
            state.effort.as_deref(),
            Some("max"),
            "a próxima começa com a última escolha"
        );
        assert_eq!(state.shown_effort(), Some("xhigh"));
        let status = Status {
            effort: None,
            ..status
        };
        state.event(Event::Status {
            session_id: "s".into(),
            status,
        });
        assert_eq!(state.shown_effort(), None, "o modelo não aceita esforço");
    }

    #[test]
    fn tells_how_long_until_a_limit_resets() {
        let text = |seconds: u64| remaining(1000 + seconds, 1000);
        assert_eq!(text(1).as_deref(), Some("1m"));
        assert_eq!(text(20 * 60).as_deref(), Some("20m"));
        assert_eq!(text(3 * 3600 + 300).as_deref(), Some("3h 5m"));
        assert_eq!(text(45 * 3600).as_deref(), Some("1d 21h"));
        assert_eq!((text(0), remaining(1, 2)), (None, None));
    }

    fn delta(text: &str) -> Event {
        Event::TextDelta {
            session_id: "s".into(),
            text: text.into(),
        }
    }

    fn end(ok: bool) -> Event {
        Event::TurnEnd {
            session_id: "s".into(),
            ok,
        }
    }

    /// O que a voz receberia agora, separado por barras, e se a leitura acabou.
    fn spoken(state: &mut State) -> (String, bool) {
        let (parts, done) = state.next_parts();
        let texts: Vec<_> = parts.into_iter().map(|part| part.text).collect();
        (texts.join("|"), done)
    }

    #[test]
    fn reads_along_while_the_agent_works() {
        let mut state = started();
        assert_eq!(state.reading, None, "só quando o usuário pede");
        state.event(end(true));
        (state.has_voice, state.read_aloud) = (true, true);
        state.set_draft("outra".into());
        state.send();
        assert_eq!(spoken(&mut state), ("".into(), false));
        state.event(delta("Vou olhar o arquivo. Depois eu corr"));
        assert_eq!(spoken(&mut state), ("Vou olhar o arquivo.".into(), false));
        state.event(delta("ijo"));
        assert_eq!(
            spoken(&mut state),
            ("".into(), false),
            "a frase ainda não terminou"
        );
        state.event(Event::ToolUse {
            session_id: "s".into(),
            name: "Read".into(),
            input: json!({}),
        });
        assert_eq!(spoken(&mut state), ("Depois eu corrijo.".into(), false));
        state.event(delta("Está tudo pronto"));
        state.event(end(true));
        assert_eq!(spoken(&mut state), ("Está tudo pronto.".into(), true));
        let last = state.current().unwrap().entries.len() - 1;
        assert!(state.reading_of(last).is_some());
        state.toggle_reading(last);
        assert_eq!(state.reading, None, "o botão da resposta para a leitura");
    }

    #[test]
    fn voice_stops_when_it_would_be_in_the_way() {
        let mut state = started();
        state.event(delta("Uma resposta. Com duas frases."));
        state.event(end(true));
        let current = state.current().unwrap();
        assert!(current.ends_turn(1) && !current.ends_turn(0));
        state.toggle_reading(1);
        assert_eq!(
            spoken(&mut state),
            ("Uma resposta.|Com duas frases.".into(), true)
        );
        state.show(Page::Settings);
        assert_eq!(state.reading, None, "sair da conversa cala a voz");

        state.show(Page::Conversation("s".into()));
        (state.has_voice, state.read_aloud) = (true, true);
        state.set_draft("outra".into());
        state.send();
        state.event(delta("quase"));
        state.event(end(false));
        assert_eq!(state.reading, None, "resposta interrompida não é lida");

        state.toggle_reading(1);
        state.toggle_dictation();
        assert_eq!(state.reading, None, "o microfone não pode ouvir a voz");
    }

    #[test]
    fn dictation_goes_to_the_message_where_it_started() {
        let mut state = started();
        state.event(end(true));
        state.set_draft("Corrija isto:".into());
        state.toggle_dictation();
        assert_eq!(state.dictation, Dictation::Listening);
        assert!(!state.can_send(), "o texto ditado ainda não chegou");
        state.toggle_dictation();
        assert_eq!(state.dictation, Dictation::Transcribing);
        state.show(Page::New);
        state.dictated("o total está errado.");
        assert_eq!(state.composing().text, "");
        state.show(Page::Conversation("s".into()));
        assert_eq!(state.composing().text, "Corrija isto: o total está errado.");
        assert!(state.can_send());

        state.toggle_dictation();
        state.show(Page::New);
        assert_eq!(
            state.dictation,
            Dictation::Off,
            "sair da tela descarta a gravação"
        );
    }

    fn message(text: &str) -> Command {
        Command::UserMessage {
            session_id: "s".into(),
            text: text.into(),
            files: Vec::new(),
        }
    }

    #[test]
    fn talking_sends_each_sentence_and_reads_the_answer() {
        let mut state = ready();
        state.toggle_talk();
        assert_eq!(state.talk, None, "sem os modelos não há conversa");
        (state.has_voice, state.has_dictation) = (true, true);
        state.toggle_talk();
        assert_eq!(state.talk_status(), Some("Abrindo o microfone"));
        state.talk = Some(Talk::Listening);
        assert_eq!(state.talk_status(), Some("Pode falar"));
        assert_eq!(state.said("Olá.").len(), 1, "inicia a sessão");
        assert_eq!(state.talk_status(), Some("Pensando"));
        assert_eq!(
            state.said("Tudo bem?"),
            [],
            "completa a mensagem que ainda não saiu"
        );
        let sent = state.event(Event::Session {
            session_id: "s".into(),
            provider: "a".into(),
            model: "m1".into(),
        });
        assert_eq!(sent, [message("Olá. Tudo bem?")]);
        state.event(delta("Está tudo ótimo por aqui. Depois eu corr"));
        assert_eq!(spoken(&mut state), ("Está tudo ótimo por aqui.".into(), false));

        // Falar por cima cala a voz e interrompe; a mensagem sai quando o agente parar.
        let stop = Command::Interrupt {
            session_id: "s".into(),
        };
        assert_eq!(state.said("Espere."), [stop]);
        assert_eq!(state.reading, None);
        assert_eq!(state.said("Faça outra coisa."), [], "não interrompe duas vezes");
        assert_eq!(state.event(end(false)), [message("Espere. Faça outra coisa.")]);
        assert!(state.reading.is_some() && state.composing().is_empty());

        state.show(Page::Settings);
        assert_eq!(state.talk, None, "sair da conversa fecha o microfone");
        assert_eq!(state.said("atrasada"), []);
    }

    #[test]
    fn voice_never_grants_a_permission() {
        let mut state = started();
        (state.has_voice, state.has_dictation) = (true, true);
        state.event(end(true));
        state.toggle_talk();
        state.said("Apague a pasta.");
        state.event(Event::PermissionRequest {
            session_id: "s".into(),
            id: "p".into(),
            tool: "Bash".into(),
            input: json!({}),
        });
        let (warning, _) = spoken(&mut state);
        assert!(warning.starts_with("Preciso da sua permissão"), "{warning}");
        assert_eq!(spoken(&mut state).0, "", "avisa uma vez só");
        assert_eq!(state.said("Sim, pode."), []);
        assert_eq!(state.signal("s"), Signal::Waiting);
        assert_eq!(state.talk_status(), Some("Responda ao pedido de permissão acima"));
    }

    #[test]
    fn tabs_follow_the_open_conversations() {
        let conversation = |id: &str| Page::Conversation(id.into());
        let mut state = started();
        assert_eq!(state.tabs, [conversation("s")], "a aba nova virou a conversa");
        state.event(Event::Conversations {
            items: vec![
                item("s", r"C:\proj"),
                item("b", r"C:\proj"),
                item("c", r"C:\proj"),
            ],
        });
        state.new_conversation(None);
        state.new_conversation(None);
        state.show(conversation("b"));
        state.show(Page::Settings);
        state.show(conversation("s"));
        assert_eq!(state.tabs, [conversation("s"), Page::New, conversation("b")]);

        state.next_tab(true);
        assert_eq!(state.page, conversation("b"));
        state.next_tab(false);
        assert_eq!(state.page, conversation("s"));
        // Fechar não interrompe nem esquece a conversa.
        assert_eq!(state.close_tab(&conversation("s")), []);
        assert_eq!(state.page, Page::New);
        assert_eq!(state.signal("s"), Signal::Working);
        assert_eq!(state.saved_tabs(), Some(vec!["b".to_owned()]));
        state.close_tab(&conversation("b"));
        assert_eq!(state.page, Page::New, "fechar outra aba não muda a tela");
        state.close_tab(&Page::New);
        assert_eq!(
            (state.page.clone(), state.tabs.len()),
            (Page::New, 1),
            "sempre sobra uma"
        );

        // Excluir a conversa na tela leva à aba vizinha, que precisa ser carregada.
        state.show(conversation("b"));
        state.show(conversation("c"));
        let commands = state.delete("c".into());
        assert!(matches!(&commands[0], Command::OpenConversation { session_id } if session_id == "b"));
        assert_eq!(state.tabs, [Page::New, conversation("b")]);
    }

    #[test]
    fn tabs_come_back_when_the_app_opens() {
        let mut state = ready();
        state.restoring = Some(vec!["b".into(), "apagada".into()]);
        assert_eq!(
            state.saved_tabs(),
            None,
            "ainda não pode gravar por cima das antigas"
        );
        state.event(Event::Conversations {
            items: vec![item("a", r"C:\proj"), item("b", r"C:\proj")],
        });
        assert_eq!(state.tabs, [Page::Conversation("b".into()), Page::New]);
        assert_eq!(state.page, Page::New);
        assert_eq!(state.saved_tabs(), Some(vec!["b".to_owned()]));
    }

    #[test]
    fn failed_start_gives_the_text_back() {
        let mut state = ready();
        state.set_draft("olá".into());
        state.send();
        // Outra falha, no meio do caminho, não desfaz o envio.
        state.event(Event::Error {
            session_id: None,
            message: "lista ilegível".into(),
        });
        assert!(state.starting.is_some());
        state.set_draft("e mais".into());
        state.event(Event::StartFailed {
            message: "sem chave".into(),
        });
        assert_eq!(
            (state.draft.text.as_str(), state.error.as_deref()),
            ("olá e mais", Some("sem chave"))
        );
        assert!(state.can_send());
        state.send();
        state.event(Event::Exited);
        assert_eq!(state.draft.text, "olá e mais", "o agente caiu antes de receber");
    }

    #[test]
    fn a_step_shows_whether_it_was_done() {
        let mut state = started();
        let tool = |command: &str| Event::ToolUse {
            session_id: "s".into(),
            name: "Bash".into(),
            input: json!({ "command": command }),
        };
        let ask = |id: &str, command: &str| Event::PermissionRequest {
            session_id: "s".into(),
            id: id.into(),
            tool: "Bash".into(),
            input: json!({ "command": command }),
        };
        let close = |id: &str, denied| Event::PermissionClosed {
            session_id: "s".into(),
            id: id.into(),
            denied,
        };
        for command in ["a", "b", "c", "d"] {
            state.event(tool(command));
        }
        for (id, command) in [("1", "a"), ("2", "b"), ("3", "c"), ("4", "outro")] {
            state.event(ask(id, command));
        }
        let stages = |state: &State| -> Vec<Stage> {
            let entries = state.current().unwrap().entries.iter();
            let steps = entries.filter_map(|entry| match entry {
                Entry::Tool(step) => Some(step.stage),
                _ => None,
            });
            steps.collect()
        };
        assert_eq!(
            stages(&state),
            [Stage::Waiting; 4],
            "o alterado fica com o que sobrou"
        );
        state.permit(true);
        state.permit(false);
        // A confirmação do agente não mexe no pedido seguinte.
        state.event(close("1", false));
        state.event(close("2", true));
        assert_eq!(state.current().unwrap().permissions.len(), 2);
        // Resolvido sem o usuário: o cartão some.
        state.event(close("3", false));
        assert_eq!(state.current().unwrap().permissions.len(), 1);
        state.event(end(false));
        assert_eq!(
            stages(&state),
            [Stage::Done, Stage::Denied, Stage::Done, Stage::Denied]
        );
        assert!(state.current().unwrap().permissions.is_empty());
    }

    #[test]
    fn background_conversation_keeps_receiving_and_signals() {
        let mut state = started();
        state.new_conversation(None);
        state.event(Event::TextDelta {
            session_id: "s".into(),
            text: "a".into(),
        });
        state.event(Event::TextDelta {
            session_id: "s".into(),
            text: "b".into(),
        });
        let request = |id: &str| Event::PermissionRequest {
            session_id: "s".into(),
            id: id.into(),
            tool: "run_command".into(),
            input: json!({"command": "x"}),
        };
        state.event(request("1"));
        state.event(request("2"));
        assert_eq!(state.signal("s"), Signal::Waiting);
        assert!(
            state.permit(true).is_empty(),
            "não responde a uma conversa que não está na tela"
        );

        state.show(Page::Conversation("s".into()));
        assert_eq!(state.current().unwrap().entries[1], Entry::Agent("ab".into()));
        let allow = |id: &str, allow| Command::PermissionResponse {
            session_id: "s".into(),
            id: id.into(),
            allow,
        };
        assert_eq!(state.permit(true), [allow("1", true)]);
        assert_eq!(state.permit(false), [allow("2", false)]);
        assert_eq!(state.signal("s"), Signal::Working);
        state.event(Event::TurnEnd {
            session_id: "s".into(),
            ok: true,
        });
        assert_eq!(state.signal("s"), Signal::None);
    }

    #[test]
    fn searches_titles_and_folders() {
        let mut state = ready();
        let items = vec![item("Corrigir Frete", r"D:\loja"), item("Resumo", r"D:\site")];
        state.event(Event::Conversations { items });
        let mut found = |query: &str| {
            state.query = query.into();
            state.search().map(|item| item.title.clone()).collect::<Vec<_>>()
        };
        assert_eq!(found(" frete "), ["Corrigir Frete"]);
        assert_eq!(found("SITE"), ["Resumo"]);
        assert_eq!(found("").len(), 2);
        assert!(found("nada").is_empty());
    }

    fn with_skills(mut state: State) -> State {
        let skill = |name: &str| Skill {
            name: name.into(),
            ..Skill::default()
        };
        state.event(Event::Library {
            skills: ["kit:revisar", "medir", "revisar"].map(skill).into(),
            plugins: Vec::new(),
            servers: Vec::new(),
            project: ProjectSkills::default(),
        });
        state
    }

    #[test]
    fn at_sign_completes_a_skill_anywhere_in_the_text() {
        let mut state = with_skills(started());
        let names = |state: &State| state.matches().iter().map(|s| s.name.clone()).collect::<Vec<_>>();
        state.set_draft("veja @".into());
        assert_eq!(names(&state).len(), 3);
        state.set_draft("veja @re".into());
        assert_eq!(
            names(&state),
            ["revisar", "kit:revisar"],
            "primeiro as que começam assim"
        );
        state.move_mention(false);
        assert_eq!(state.mention.as_ref().unwrap().selected, 1);
        state.move_mention(true);
        state.complete_mention(0);
        assert_eq!(state.composing().text, "veja @revisar ");
        assert!(state.mention.is_none());
        state.set_draft("veja @revisar ".into());
        assert!(
            state.mention.is_none(),
            "o aviso do próprio campo não reabre a lista"
        );

        // No meio do texto, com acentos por perto.
        state.set_draft("é @ já".into());
        state.set_draft("é @m já".into());
        state.complete_mention(0);
        assert_eq!(state.composing().text, "é @medir já");
        for text in ["a@m", "@nada", "@m x"] {
            state.set_draft(String::new());
            state.set_draft(text.into());
            assert!(state.mention.is_none(), "{text}");
        }
    }

    fn plugin(name: &str, on: bool) -> Plugin {
        Plugin {
            id: name.into(),
            name: name.into(),
            description: String::new(),
            version: String::new(),
            on,
            skills: 1,
            agents: 0,
            servers: 0,
            origin: String::new(),
        }
    }

    #[test]
    fn one_switch_turns_a_plugin_on_everywhere() {
        let mut state = ready();
        let skill = |name: &str, plugin: Option<&str>| Skill {
            name: name.into(),
            plugin: plugin.map(str::to_owned),
            ..Skill::default()
        };
        state.event(Event::Library {
            skills: vec![skill("kit:medir", Some("kit")), skill("minha", None)],
            plugins: vec![plugin("kit", true)],
            servers: Vec::new(),
            project: ProjectSkills::default(),
        });
        let groups = state.skill_groups().into_iter();
        let groups: Vec<_> = groups.map(|(name, skills)| (name, skills.len())).collect();
        assert_eq!(groups, [("Suas", 1), ("kit", 1)]);
        let off = LibraryChange::Plugin {
            id: "kit".into(),
            on: false,
        };
        let off = state.change_library(off);
        assert_eq!(state.set_plugin("kit".into(), false), off);
        assert!(
            state.set_plugin("kit".into(), false).is_empty(),
            "o aviso do próprio botão não repete o pedido"
        );
    }

    #[test]
    fn servers_are_checked_when_saved() {
        let mut state = ready();
        let list = |on| Event::Library {
            skills: Vec::new(),
            plugins: Vec::new(),
            servers: vec![Server {
                name: "conta".into(),
                plugin: None,
                on,
                address: "npx conta".into(),
            }],
            project: ProjectSkills::default(),
        };
        state.event(list(true));
        assert_eq!(state.set_server("conta".into(), false).len(), 1);
        assert!(
            state.set_server("conta".into(), false).is_empty(),
            "o aviso do próprio botão não repete o pedido"
        );
        state.checks.insert("antigo".into(), Check::Works(1));
        let commands = state.server_saved(Some("antigo".into()), "conta".into());
        assert!(matches!(
            &commands[..],
            [Command::ChangeServers { change: ServerChange::Saved, .. }, Command::CheckServer { name, .. }] if name == "conta"
        ));
        assert_eq!(state.checks, HashMap::from([("conta".into(), Check::Running)]));
        state.event(Event::ServerChecked {
            name: "conta".into(),
            result: Ok(2),
        });
        assert_eq!(state.checks["conta"], Check::Works(2));
        state.change_servers(ServerChange::Remove("conta".into()));
        assert!(state.checks.is_empty());
    }

    #[test]
    fn folder_skills_wait_for_an_answer() {
        let mut state = ready();
        let project = |allowed| Event::Library {
            skills: Vec::new(),
            plugins: Vec::new(),
            servers: Vec::new(),
            project: ProjectSkills {
                names: vec!["local".into()],
                allowed,
            },
        };
        state.event(project(None));
        assert_eq!(state.unanswered_skills(), ["local"]);
        for allowed in [true, false] {
            state.event(project(Some(allowed)));
            assert!(state.unanswered_skills().is_empty());
        }
        let commands = state.new_conversation(Some(r"E:\outra".into()));
        let list = Command::ListLibrary {
            work_dir: r"E:\outra".into(),
        };
        assert_eq!(commands, [list], "cada pasta tem as suas");
    }

    #[test]
    fn import_takes_only_what_is_checked() {
        let mut state = ready();
        let found = || Event::Imports {
            skills: vec![Skill {
                name: "unslop".into(),
                ..Skill::default()
            }],
            plugins: vec![plugin("ligado", true), plugin("parado", false)],
        };
        state.event(found());
        assert!(state.dialog.is_none(), "só a página que pediu mostra a lista");
        state.show(Page::Skills);
        state.event(found());
        let Some(Dialog::Import(form)) = &mut state.dialog else {
            panic!("sem a lista");
        };
        let expected = LibraryChange::Import {
            skills: vec!["unslop".into()],
            plugins: vec!["ligado".into()],
        };
        assert_eq!(form.change(), expected);
        (form.skills[0].1, form.plugins[0].1) = (false, false);
        assert!(!form.has_choice());
    }

    #[test]
    fn size_is_shown_in_thousands() {
        assert_eq!(size_label(600), "menos de mil tokens");
        assert_eq!(size_label(4000), "cerca de mil tokens");
        assert_eq!(size_label(32_295), "cerca de 8 mil tokens");
    }

    #[test]
    fn skill_page_starts_a_message() {
        let mut state = with_skills(ready());
        state.set_draft("os testes".into());
        state.show(Page::Skills);
        state.use_skill("medir");
        assert_eq!(
            (state.page.clone(), state.draft.text.as_str()),
            (Page::New, "@medir os testes")
        );
    }

    #[test]
    fn attachments_go_with_the_message() {
        let mut state = ready();
        state.attach(vec![r"C:\a.png".into(), r"c:\A.png".into(), r"C:\b.txt".into()]);
        assert_eq!(state.draft.files, [r"C:\a.png", r"C:\b.txt"], "sem repetir");
        state.detach(r"C:\a.png");
        assert!(state.can_send(), "um anexo basta");
        state.send();
        assert!(state.draft.is_empty());
        let sent = state.event(Event::Session {
            session_id: "s".into(),
            provider: "a".into(),
            model: "m1".into(),
        });
        assert!(matches!(&sent[0], Command::UserMessage { files, .. } if files == &[r"C:\b.txt"]));
        assert_eq!(state.current().unwrap().item.title, "b.txt");
    }

    #[test]
    fn groups_conversations_by_folder() {
        let mut state = ready();
        let items = vec![
            item("1", r"D:\x\app"),
            item("2", r"d:\x\App\"),
            item("3", r"C:\proj"),
        ];
        state.event(Event::Conversations { items });
        let projects = state.projects();
        let summary: Vec<_> = projects
            .iter()
            .map(|p| (p.name.as_str(), p.conversations))
            .collect();
        assert_eq!(summary, [("app", 2), ("proj", 1)]);
        state.new_conversation(Some(r"E:\novo".into()));
        assert_eq!(state.projects()[0].name, "novo");
        assert_eq!(folder_name(r"C:\"), r"C:\");
    }

    #[test]
    fn deleting_goes_back_to_a_new_conversation_in_the_same_folder() {
        let mut state = started();
        state.open.get_mut("s").unwrap().item.work_dir = r"D:\outro".into();
        assert_eq!(
            state.delete("s".into()),
            [
                Command::ListLibrary {
                    work_dir: r"D:\outro".into()
                },
                Command::DeleteConversation {
                    session_id: "s".into()
                }
            ]
        );
        assert_eq!(
            (state.page.clone(), state.work_dir.as_str()),
            (Page::New, r"D:\outro")
        );
        assert!(state.open.is_empty());
    }

    #[test]
    fn acts_on_conversations_that_are_not_open() {
        let mut state = ready();
        state.event(Event::Conversations {
            items: vec![item("1", r"D:\x"), item("2", r"D:\x")],
        });
        state.ask_rename(Target::Conversation("1".into()));
        assert!(matches!(&state.dialog, Some(Dialog::Rename { title, .. }) if title == "1"));
        assert!(state.rename(Target::Conversation("1".into()), "  ").is_empty());
        let changed = |id: &str, change| Command::ChangeConversation {
            session_id: id.into(),
            change,
        };
        let rename = ItemChange::Rename("novo".into());
        assert_eq!(
            state.rename(Target::Conversation("1".into()), " novo "),
            [changed("1", rename)]
        );
        assert_eq!(state.list[0].title, "novo");
        let pin = ItemChange::Pin(true);
        assert_eq!(state.change("2".into(), pin.clone()), [changed("2", pin)]);
        assert!(state.list[1].pinned);
        state.show(Page::Conversation("2".into()));
        state.delete("1".into());
        assert_eq!(
            state.page,
            Page::Conversation("2".into()),
            "excluir outra não troca de tela"
        );
    }

    #[test]
    fn organizes_conversations() {
        let mut state = ready();
        let items = ["1", "2", "3"].map(|id| item(id, r"D:\x")).to_vec();
        state.event(Event::Conversations { items });
        let found = |state: &State| -> Vec<_> {
            let ids = state.search().map(|item| item.session_id.clone());
            ids.collect()
        };
        state.add_section(Target::Conversation("1".into()), " Trabalho ");
        state.add_section(Target::Conversation("2".into()), "casa");
        state.change("3".into(), ItemChange::Section("Trabalho".into()));
        assert_eq!(state.places().sections, ["casa", "Trabalho"]);

        state.show(Page::Conversation("2".into()));
        state.change("2".into(), ItemChange::Archive(true));
        assert!(!state.tabs.contains(&Page::Conversation("2".into())));
        assert_eq!(state.places().sections, ["Trabalho"]);
        assert_eq!(found(&state), ["1", "3", "2"], "as arquivadas vão para o fim");
        assert_eq!(state.projects().last().unwrap().conversations, 2);

        state.change("1".into(), ItemChange::Unread(true));
        assert!(state.list[0].unread);
        let sent = state.show(Page::Conversation("1".into()));
        assert!(!state.list[0].unread && sent.len() == 2, "abrir marca como lida");

        state.change("1".into(), ItemChange::Move(r"D:\y".into()));
        assert_eq!(state.list[0].work_dir, r"D:\x", "o agente ainda pode recusar");
    }

    #[test]
    fn organizes_projects() {
        let mut state = ready();
        let items = vec![item("1", r"D:\x"), item("2", r"d:\X\"), item("3", r"D:\y")];
        state.event(Event::Conversations { items });
        let names = |state: &State| -> Vec<_> {
            let projects = state.projects().into_iter();
            projects.map(|project| project.name).collect()
        };
        assert_eq!(names(&state), ["proj", "x", "y"]);
        let x = || Target::Project(r"D:\x".into());
        assert!(
            state.rename(x(), " Loja ").is_empty(),
            "o agente não precisa saber"
        );
        state.add_section(x(), "Trabalho");
        assert_eq!(names(&state), ["proj", "Loja", "y"]);
        assert_eq!(state.project_name(r"d:\x\"), "Loja");
        assert_eq!(state.places().sections, ["Trabalho"]);

        state.new_conversation(Some(r"D:\x".into()));
        let commands = state.change_project(r"D:\x".into(), ProjectChange::Archive(true));
        let archived = commands.iter().filter(|command| {
            matches!(command, Command::ChangeConversation { change, .. } if *change == ItemChange::Archive(true))
        });
        assert_eq!(archived.count(), 2);
        assert_eq!(
            (names(&state).as_slice(), state.work_dir.as_str()),
            (&["y".to_owned()][..], r"D:\y")
        );
        assert!(state.places().sections.is_empty());
        assert!(state.all_projects().last().unwrap().archived);
        state.change("1".into(), ItemChange::Archive(false));
        assert_eq!(names(&state), ["Loja", "y"], "volta com a primeira conversa");

        state.ask_delete_project(r"D:\x".into());
        assert!(matches!(
            &state.dialog,
            Some(Dialog::DeleteProject { conversations: 2, .. })
        ));
        let deleted = state.delete_project(r"D:\x");
        let deleted = deleted
            .iter()
            .filter(|c| matches!(c, Command::DeleteConversation { .. }));
        assert_eq!(deleted.count(), 2);
        assert_eq!(names(&state), ["y"]);
        assert!(state.marks.is_empty());
    }

    #[test]
    fn starts_with_the_model_used_last_time() {
        let items = ready().providers;
        let mut state = State::new(String::new());
        state.preferred = ("a".into(), "m2".into());
        state.event(Event::Providers { items });
        assert_eq!((state.provider, state.model), (Some(1), Some(1)));
    }

    #[test]
    fn provider_form_needs_a_name_and_an_address() {
        let mut form = ProviderForm {
            id: None,
            kind: "openai-compatible".into(),
            name: "Groq".into(),
            base_url: "api.groq.com".into(),
            key: " ".into(),
            has_key: false,
        };
        assert!(!form.is_valid());
        form.base_url = "https://api.groq.com/openai/v1".into();
        assert!(form.is_valid());
        assert!(
            form.clone().edit().api_key.is_none(),
            "chave em branco mantém a atual"
        );
        form.name.clear();
        assert!(!form.is_valid());
    }
}
