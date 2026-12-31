//! Cuida das conversas: quais existem em disco, quais têm uma sessão viva e para
//! qual delas vai cada mensagem.

use super::attach::Attachments;
use super::bridge::Link;
use super::claude::{self, Claude, SessionConfig};
use super::config::{self, Paths};
use super::events::{AgentEvent, Cancel, Request, now, uuid};
use super::log::log;
use super::secrets::redact_event;
use super::sessions::{self, Copy, Mark, Sessions, title_from};
use super::store::{CLAUDE, Conversation, Store};
use super::{attach, collection, export, files, git, incoming, library, mcp, servers, terminal, trust};
use crate::protocol::{
    Answers, BackFiles, Call, Command, ConversationItem, Event, HistoryEntry, ItemChange, Mode, Queued,
    ReviewItem, Status, Task, TaskStage, Tune, find_call, keep_answers, replaces,
};
use anyhow::{Context, Result, anyhow, bail, ensure};
use reqwest::Client;
use serde_json::Value;
use std::collections::{BTreeSet, HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering::SeqCst};
use std::sync::{Arc, Mutex, MutexGuard, OnceLock, PoisonError};
use std::time::Duration;
use tokio::sync::mpsc;

/// De quanto em quanto tempo ver quais conversas estão abertas em um terminal.
const WATCH: Duration = Duration::from_secs(3);

/// Conversa com um agente pronto para responder.
struct Session {
    conversation: Mutex<Conversation>,
    agent: OnceLock<Arc<Claude>>,
    busy: AtomicBool,
    /// A biblioteca mudou no meio de uma resposta; o agente é refeito ao fim dela.
    stale: AtomicBool,
    /// Excluída: nada mais do que ela emitir interessa.
    muted: AtomicBool,
    /// De cada pedido de permissão em aberto, a ação.
    asking: Mutex<HashMap<String, String>>,
    /// De cada ação respondida antes de chegar aqui, se foi negada e o que se respondeu: o pedido
    /// e a ação vêm do Claude Code por caminhos diferentes.
    settled: Mutex<HashMap<String, (bool, Answers)>>,
    /// Mensagens que o Claude ainda não leu.
    queue: Mutex<Vec<Queued>>,
    tasks: Mutex<Vec<Task>>,
}

impl Session {
    fn conversation(&self) -> MutexGuard<'_, Conversation> {
        self.conversation.lock().unwrap_or_else(PoisonError::into_inner)
    }

    fn agent(&self) -> &Arc<Claude> {
        self.agent
            .get()
            .expect("definido antes de a sessão ficar visível")
    }

    fn busy(&self) -> bool {
        self.busy.load(SeqCst)
    }

    /// Põe em uma ação que acabou de chegar o que já foi respondido sobre ela.
    fn settle(&self, call: &mut Call) {
        let mut settled = self.settled.lock().unwrap_or_else(PoisonError::into_inner);
        if let Some((denied, answers)) = settled.remove(&call.id) {
            apply(call, denied, &answers);
        }
    }

    fn asking(&self) -> MutexGuard<'_, HashMap<String, String>> {
        self.asking.lock().unwrap_or_else(PoisonError::into_inner)
    }

    fn queue(&self) -> MutexGuard<'_, Vec<Queued>> {
        self.queue.lock().unwrap_or_else(PoisonError::into_inner)
    }

    fn tasks(&self) -> MutexGuard<'_, Vec<Task>> {
        self.tasks.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// Fechar o agente agora perderia uma resposta, uma mensagem ou uma tarefa.
    fn is_needed(&self) -> bool {
        self.busy() || !self.queue().is_empty() || self.tasks().iter().any(Task::is_running)
    }
}

type Live = Arc<Mutex<HashMap<String, Arc<Session>>>>;

fn find(live: &Live, id: &str) -> Option<Arc<Session>> {
    live.lock()
        .unwrap_or_else(PoisonError::into_inner)
        .get(id)
        .cloned()
}

/// Única saída de eventos, e por isso o lugar de remover as chaves.
#[derive(Clone)]
struct Outlet(mpsc::UnboundedSender<Event>);

impl Outlet {
    fn send(&self, event: Event) {
        _ = self.0.send(redact_event(event));
    }

    fn error(&self, error: &anyhow::Error) {
        self.send(Event::Error {
            session_id: None,
            message: format!("{error:#}"),
        });
    }
}

/// O que está sendo adicionado à biblioteca. Uma busca nova descarta a anterior.
type Additions = Arc<Mutex<Option<incoming::Adding>>>;

fn adding(additions: &Additions) -> MutexGuard<'_, Option<incoming::Adding>> {
    additions.lock().unwrap_or_else(PoisonError::into_inner)
}

/// Busca o que instalar e mostra antes de instalar. Usa a rede, por isso roda fora da
/// fila; a instalação entra nela.
#[derive(Clone)]
struct Finder {
    paths: Paths,
    client: Client,
    outlet: Outlet,
    additions: Additions,
}

impl Finder {
    async fn run(self, command: Command) {
        let (ticket, result) = match command {
            Command::Browse { ticket, source } => {
                let found = incoming::browse(&self.paths, &self.client, source).await;
                let offers = found.map(|(tree, items)| {
                    let place = tree.place.label();
                    *adding(&self.additions) = Some(incoming::Adding {
                        ticket,
                        tree: Some(tree),
                        staged: None,
                    });
                    Event::Offers { ticket, place, items }
                });
                (ticket, offers)
            }
            Command::Prepare { ticket, picks } => {
                let tree = adding(&self.additions)
                    .as_ref()
                    .filter(|adding| adding.ticket == ticket)
                    .and_then(|adding| adding.tree.clone());
                let staged = match &tree {
                    Some(tree) => incoming::prepare(&self.paths, tree, picks).await,
                    None => Err(anyhow!("a lista não vale mais; procure de novo")),
                };
                (ticket, staged.map(|staged| self.review(ticket, tree, staged)))
            }
            Command::PrepareUpdate { ticket, plugin, id } => {
                let staged = incoming::prepare_update(&self.paths, &self.client, plugin, &id).await;
                (ticket, staged.map(|staged| self.review(ticket, None, staged)))
            }
            _ => return,
        };
        self.outlet.send(result.unwrap_or_else(|error| Event::AddFailed {
            ticket,
            message: format!("{error:#}"),
        }));
    }

    fn review(
        &self,
        ticket: u64,
        tree: Option<Arc<super::source::Tree>>,
        (staged, items): (incoming::Staged, Vec<ReviewItem>),
    ) -> Event {
        *adding(&self.additions) = Some(incoming::Adding {
            ticket,
            tree,
            staged: Some(staged),
        });
        Event::Review { ticket, items }
    }
}

enum Job {
    Command(Command),
    Message(Message),
    AfterTurn(Arc<Session>),
    /// As conversas abertas em um terminal mudaram; estas são as de agora.
    Running(BTreeSet<String>),
    /// O terminal aberto daqui para esta conversa fechou.
    TerminalClosed(String),
    Shutdown,
}

struct Message {
    session_id: String,
    content: Queued,
    /// Foi enviada durante uma resposta, e a tela a mostra na fila.
    queued: bool,
    /// O usuário mandou parar, talvez antes de haver um agente a interromper.
    cancel: Cancel,
}

/// Recebe os comandos até `shutdown`. Os que mudam conversas entram em uma fila;
/// os demais são atendidos na hora, mesmo com a fila ocupada.
pub async fn serve(
    paths: Paths,
    client: Client,
    mut commands: mpsc::UnboundedReceiver<Command>,
    events: mpsc::UnboundedSender<Event>,
    shutdown: Arc<tokio::sync::Notify>,
) {
    let outlet = Outlet(events);
    let live = Live::default();
    let link = Link::new(paths.bridge.clone(), client.clone());
    let finder = Finder {
        paths: paths.clone(),
        client: client.clone(),
        outlet: outlet.clone(),
        additions: Additions::default(),
    };
    let mut finding: Option<tokio::task::JoinHandle<()>> = None;
    let mut checking: HashMap<String, tokio::task::JoinHandle<()>> = HashMap::new();
    // Mensagens ainda não entregues a um agente.
    let mut sending: Vec<(String, tokio::sync::watch::Sender<bool>)> = Vec::new();
    incoming::clean(&paths);
    let (jobs, queue) = mpsc::unbounded_channel();
    let host = Host {
        outlet: outlet.clone(),
        paths: paths.clone(),
        link: Arc::clone(&link),
        store: Store::new(paths.conversations.clone()),
        sessions: Sessions::new(&paths, Arc::clone(&link)),
        kept: HashMap::new(),
        running: BTreeSet::new(),
        sent: HashSet::new(),
        claimed: HashSet::new(),
        unasked: HashSet::new(),
        live: Arc::clone(&live),
        additions: Arc::clone(&finder.additions),
        active: String::new(),
        jobs: jobs.clone(),
    };
    let worker = tokio::spawn(host.run(queue));
    let watching = tokio::spawn(watch(paths.claude.clone(), jobs.clone()));
    outlet.send(Event::Ready);

    loop {
        let command = tokio::select! {
            // O que o usuário pediu antes de fechar o app ainda vale.
            biased;
            command = commands.recv() => command,
            () = shutdown.notified() => None,
        };
        match command {
            None => break,
            Some(Command::CheckAccount) => {
                tokio::spawn(check_account(paths.clone(), Arc::clone(&link), outlet.clone()));
            }
            Some(Command::ListLibrary { work_dir }) => {
                let (outlet, paths) = (outlet.clone(), paths.clone());
                tokio::task::spawn_blocking(move || list_library(&paths, &work_dir, &outlet));
            }
            Some(Command::ListImports) => {
                let (outlet, paths) = (outlet.clone(), paths.clone());
                tokio::task::spawn_blocking(move || {
                    let (skills, plugins) = collection::importable(&paths);
                    outlet.send(Event::Imports { skills, plugins });
                });
            }
            Some(
                command @ (Command::Browse { .. } | Command::Prepare { .. } | Command::PrepareUpdate { .. }),
            ) => {
                if let Some(finding) = finding.replace(tokio::spawn(finder.clone().run(command))) {
                    finding.abort();
                }
            }
            Some(Command::CancelAdding) => {
                if let Some(finding) = finding.take() {
                    finding.abort();
                }
                *adding(&finder.additions) = None;
                let paths = paths.clone();
                tokio::task::spawn_blocking(move || incoming::clean(&paths));
            }
            Some(Command::CheckServer { name, work_dir }) => {
                let shelf = library::Shelf::new(&paths, Path::new(&work_dir));
                let check = check_server(shelf, name.clone(), client.clone(), outlet.clone());
                // Só o teste mais recente vale: o servidor pode ter acabado de mudar.
                if let Some(check) = checking.insert(name, tokio::spawn(check)) {
                    check.abort();
                }
            }
            Some(Command::CheckFolder { work_dir }) => {
                let (outlet, paths) = (outlet.clone(), paths.clone());
                tokio::task::spawn_blocking(move || show_folder(&paths, &work_dir, &outlet));
            }
            Some(Command::CheckLimits) => {
                tokio::spawn(check_limits(paths.clone(), Arc::clone(&link), outlet.clone()));
            }
            Some(Command::ListCatalog { work_dir }) => {
                tokio::spawn(list_catalog(
                    paths.clone(),
                    work_dir,
                    Arc::clone(&link),
                    outlet.clone(),
                ));
            }
            Some(Command::ListChanges { work_dir }) => {
                tokio::spawn(list_changes(paths.clone(), work_dir, outlet.clone()));
            }
            Some(Command::ListFiles { work_dir }) => {
                let outlet = outlet.clone();
                tokio::spawn(async move {
                    let files = files::list(Path::new(&work_dir)).await;
                    outlet.send(Event::Files { work_dir, files });
                });
            }
            Some(Command::PermissionResponse {
                session_id,
                id,
                answer,
            }) => {
                if let Some(session) = find(&live, &session_id) {
                    session.agent().respond_permission(&id, answer);
                }
            }
            Some(Command::UserMessage {
                session_id,
                id,
                text,
                files,
            }) => {
                let (stop, cancel) = Cancel::new();
                sending.retain(|(_, stop)| !stop.is_closed());
                let queued = sending.iter().any(|(id, _)| *id == session_id)
                    || find(&live, &session_id).is_some_and(|session| session.busy());
                sending.push((session_id.clone(), stop));
                _ = jobs.send(Job::Message(Message {
                    session_id,
                    content: Queued { id, text, files },
                    queued,
                    cancel,
                }));
            }
            Some(Command::Interrupt { session_id }) => {
                // O sinal vem antes: `message` o confere logo depois de entregar a mensagem.
                for (_, stop) in sending.iter().filter(|(id, _)| *id == session_id) {
                    stop.send_replace(true);
                }
                if let Some(session) = find(&live, &session_id) {
                    session.agent().interrupt();
                }
            }
            Some(Command::PageReply {
                session_id,
                id,
                reply,
            }) => {
                if let Some(session) = find(&live, &session_id) {
                    session.agent().page_reply(id, reply);
                }
            }
            Some(Command::HoldPage { session_id, held }) => {
                if let Some(session) = find(&live, &session_id) {
                    session.agent().hold_page(held);
                }
            }
            Some(Command::StopTask { session_id, id }) => {
                if let Some(session) = find(&live, &session_id) {
                    session.agent().stop_task(&id);
                }
            }
            Some(Command::ReadHelper {
                session_id,
                call,
                helper,
            }) => {
                let (link, outlet) = (Arc::clone(&link), outlet.clone());
                tokio::spawn(async move {
                    let read = sessions::helper(&link, &session_id, &call, &helper).await;
                    // Sem o que mostrar, o cartão fica só com a resposta.
                    let entries = read.unwrap_or_else(|error| {
                        log(format!("subagente não lido: {error:#}"));
                        Vec::new()
                    });
                    outlet.send(Event::Helper {
                        session_id,
                        call,
                        entries,
                    });
                });
            }
            Some(Command::Withdraw { session_id, id }) => {
                if let Some(session) = find(&live, &session_id) {
                    session.agent().withdraw(&id);
                }
                // De novo depois das mensagens que ainda não chegaram ao agente.
                _ = jobs.send(Job::Command(Command::Withdraw { session_id, id }));
            }
            Some(command) => _ = jobs.send(Job::Command(command)),
        }
    }
    for check in checking.values() {
        check.abort();
    }
    watching.abort();
    // Entra no fim da fila, para não perder o salvamento do último turno.
    _ = jobs.send(Job::Shutdown);
    _ = worker.await;
    link.close().await;
}

fn list_library(paths: &Paths, work_dir: &str, outlet: &Outlet) {
    let listing = library::list(&library::Shelf::new(paths, Path::new(work_dir)));
    outlet.send(Event::Library {
        skills: listing.skills,
        plugins: listing.plugins,
        servers: listing.servers,
    });
}

fn show_folder(paths: &Paths, work_dir: &str, outlet: &Outlet) {
    let trust = trust::check(paths, Path::new(work_dir));
    outlet.send(Event::Folder { trust });
}

async fn list_changes(paths: Paths, work_dir: String, outlet: Outlet) {
    let list = async {
        let folder = Path::new(&work_dir);
        ensure!(
            trust::is_trusted(&paths, folder),
            "o app só usa o git de uma pasta em que você confia"
        );
        git::changes(folder).await
    };
    let files = list.await.map_err(|error| format!("{error:#}"));
    outlet.send(Event::Changes { work_dir, files });
}

/// Avisa quando uma conversa é aberta ou fechada em um terminal.
async fn watch(claude: PathBuf, jobs: mpsc::UnboundedSender<Job>) {
    let mut before = BTreeSet::new();
    loop {
        let claude = claude.clone();
        let look = tokio::task::spawn_blocking(move || terminal::running(&claude));
        if let Ok(now) = look.await
            && now != before
        {
            before.clone_from(&now);
            if jobs.send(Job::Running(now)).is_err() {
                return;
            }
        }
        tokio::time::sleep(WATCH).await;
    }
}

async fn check_server(mut shelf: library::Shelf, name: String, client: Client, outlet: Outlet) {
    if !shelf.work_dir.is_dir() {
        shelf.work_dir = std::env::temp_dir();
    }
    let check = async {
        let spec = library::server(&shelf, &name).context("este servidor não existe mais")?;
        let server = mcp::Server::connect(&spec, &shelf.work_dir, &client).await?;
        server.stop().await;
        anyhow::Ok(server.tools)
    };
    let result = check.await.map_err(|error| format!("{error:#}"));
    outlet.send(Event::ServerChecked { name, result });
}

/// Sem resposta, a tela só não mostra o uso; não é um erro para interromper o usuário.
async fn check_limits(paths: Paths, link: Arc<Link>, outlet: Outlet) {
    let check = async { claude::limits(&config::load(&paths.providers)?, &paths, &link).await };
    match check.await {
        Ok(limits) => outlet.send(Event::Limits { limits }),
        Err(error) => log(format!("limites do plano não informados: {error:#}")),
    }
}

/// O menu de comandos funciona sem isto, só com os do app; não é um erro para o usuário.
async fn list_catalog(paths: Paths, work_dir: String, link: Arc<Link>, outlet: Outlet) {
    let ask = async {
        let account = config::load(&paths.providers)?;
        claude::catalog(&account, &paths, Path::new(&work_dir), &link).await
    };
    let catalog = ask.await.map_err(|error| {
        log(format!("comandos não informados: {error:#}"));
    });
    outlet.send(Event::Catalog {
        work_dir,
        catalog: catalog.ok(),
    });
}

async fn check_account(paths: Paths, link: Arc<Link>, outlet: Outlet) {
    match config::load(&paths.providers) {
        Ok(account) => outlet.send(Event::Account {
            account: claude::describe(&account, &paths, &link).await,
        }),
        Err(error) => outlet.error(&error),
    }
}

struct Host {
    outlet: Outlet,
    paths: Paths,
    link: Arc<Link>,
    /// As das versões 1.x.
    store: Store,
    sessions: Sessions,
    live: Live,
    /// Conversas fechadas com algo que o Claude Code não chegou a receber.
    kept: HashMap<String, Conversation>,
    /// Abertas agora em um terminal.
    running: BTreeSet<String>,
    /// Mandadas daqui para um terminal, que pode ainda não ter aberto.
    sent: HashSet<String>,
    /// O usuário quis continuar aqui, mesmo com o terminal aberto.
    claimed: HashSet<String>,
    /// Conversas em "Sem perguntas". Só na memória: ao abrir de novo o app, voltam a perguntar.
    unasked: HashSet<String>,
    additions: Additions,
    /// Conversa aberta na interface. Ociosa, só ela mantém o agente.
    active: String,
    jobs: mpsc::UnboundedSender<Job>,
}

impl Host {
    async fn run(mut self, mut queue: mpsc::UnboundedReceiver<Job>) {
        while let Some(job) = queue.recv().await {
            let result = match job {
                Job::Command(command) => self.handle(command).await,
                Job::Message(message) => self.message(message).await,
                Job::AfterTurn(session) => self.after_turn(session).await,
                Job::Running(now) => self.set_running(now).await,
                Job::TerminalClosed(id) => {
                    self.sent.remove(&id);
                    self.refresh().await
                }
                Job::Shutdown => break,
            };
            if let Err(error) = result {
                self.outlet.error(&error);
            }
        }
        // Ao mesmo tempo, porque cada agente pode demorar a sair.
        let sessions: Vec<_> = self.live().drain().map(|(_, session)| session).collect();
        let closing: Vec<_> = sessions
            .iter()
            .map(|session| {
                let agent = Arc::clone(session.agent());
                tokio::spawn(async move { agent.dispose().await })
            })
            .collect();
        // O Claude Code é interrompido antes de sair, e guarda o que já respondeu.
        for closed in closing {
            _ = closed.await;
        }
    }

    fn live(&self) -> MutexGuard<'_, HashMap<String, Arc<Session>>> {
        self.live.lock().unwrap_or_else(PoisonError::into_inner)
    }

    async fn handle(&mut self, command: Command) -> Result<()> {
        match command {
            Command::ListConversations => self.refresh().await,
            Command::ChangeLibrary { change, work_dir } => {
                let folder = PathBuf::from(&work_dir);
                let work = move |paths: &Paths| collection::change(paths, &folder, change);
                self.change_library(&work_dir, work).await
            }
            Command::ChangeServers { change, work_dir } => {
                let work = move |paths: &Paths| servers::change(&paths.servers, change);
                self.change_library(&work_dir, work).await
            }
            Command::Install { ticket, work_dir } => {
                let staged = adding(&self.additions)
                    .as_mut()
                    .filter(|adding| adding.ticket == ticket)
                    .and_then(|adding| adding.staged.take());
                let installed = match staged {
                    Some(staged) => {
                        let work = move |paths: &Paths| incoming::install(paths, &staged);
                        self.change_library(&work_dir, work).await
                    }
                    None => Err(anyhow!("o que foi mostrado não está mais aqui; procure de novo")),
                };
                let problem = installed.err().map(|error| format!("{error:#}"));
                self.outlet.send(Event::Installed { ticket, problem });
                Ok(())
            }
            Command::StartSession {
                model,
                work_dir,
                effort,
                mode,
                style,
                fast,
                apart,
            } => {
                let session_id = uuid();
                let (work_dir, copy_of) = if apart {
                    match self.copy(&work_dir, &session_id).await {
                        Ok(copy) => {
                            let folder = copy.clone();
                            self.outlet.send(Event::Copied { folder });
                            (copy, work_dir)
                        }
                        Err(error) => {
                            let message = format!("{error:#}");
                            self.outlet.send(Event::StartFailed { message });
                            return Ok(());
                        }
                    }
                } else {
                    // Uma pasta que já é a cópia de outra conversa continua sendo uma.
                    let of = self.sessions.copied_from(&work_dir);
                    (work_dir, of.unwrap_or_default())
                };
                let item = ConversationItem {
                    session_id,
                    copy_of,
                    provider: CLAUDE.into(),
                    model,
                    work_dir,
                    updated_at: now(),
                    ..ConversationItem::default()
                };
                self.activate(&item.session_id).await;
                if mode == Mode::Unasked {
                    self.unasked.insert(item.session_id.clone());
                }
                let conversation = Conversation {
                    item,
                    entries: Vec::new(),
                    state: Value::Null, // Nada a retomar.
                    status: Status {
                        effort,
                        mode,
                        style,
                        fast,
                        ..Status::default()
                    },
                };
                if let Err(error) = self.connect(conversation).await {
                    self.outlet.send(Event::StartFailed {
                        message: format!("{error:#}"),
                    });
                }
                Ok(())
            }
            Command::OpenConversation { session_id } => {
                self.activate(&session_id).await;
                self.open(&session_id).await
            }
            Command::ChangeConversation { session_id, change } => self.change_item(&session_id, change).await,
            Command::Tune { session_id, tune } => {
                if let Some(session) = find(&self.live, &session_id) {
                    let mut conversation = session.conversation();
                    let status = &mut conversation.status;
                    match tune.clone() {
                        Tune::Model(model) => conversation.item.model = model,
                        Tune::Effort(effort) => status.effort = Some(effort),
                        Tune::Style(style) => status.style = Some(style),
                        Tune::Fast(on) => status.fast = on,
                    }
                    drop(conversation);
                    Arc::clone(session.agent()).tune(tune.clone());
                }
                self.sessions.change(&session_id, |mark| match tune {
                    Tune::Model(model) => mark.model = model,
                    Tune::Effort(effort) => mark.effort = Some(effort),
                    Tune::Style(style) => mark.style = Some(style),
                    Tune::Fast(on) => mark.fast = on,
                })
            }
            Command::SetMode { session_id, mode } => self.set_mode(&session_id, mode).await,
            Command::DeleteConversation { session_id } => self.delete(&session_id).await,
            Command::ForkConversation { session_id } => {
                let busy = find(&self.live, &session_id).is_some_and(|session| session.busy());
                ensure!(!busy, "espere a resposta terminar para ramificar a conversa");
                let copy = self.sessions.fork(&session_id, "cópia").await?;
                self.refresh().await?;
                self.outlet.send(Event::Forked { session_id: copy });
                Ok(())
            }
            Command::LookBack { session_id, id } => {
                let files = match self.wake(&session_id).await {
                    Ok(session) => session.agent().look_back(&id).await,
                    Err(error) => Err(error),
                };
                self.outlet.send(Event::Back {
                    session_id,
                    id,
                    files: files.map_err(|error| format!("{error:#}")),
                    changed: false,
                });
                Ok(())
            }
            Command::GoBack {
                session_id,
                id,
                files,
                talk,
            } => self.go_back(session_id, id, files, talk).await,
            Command::CheckContext { session_id } => {
                let session = self.wake(&session_id).await;
                let outlet = self.outlet.clone();
                // Fora da fila: conta tudo de novo, e pode demorar.
                tokio::spawn(async move {
                    let context = match session {
                        Ok(session) => session.agent().context().await,
                        Err(error) => Err(error),
                    };
                    outlet.send(Event::Context {
                        session_id,
                        context: context.map_err(|error| format!("{error:#}")),
                    });
                });
                Ok(())
            }
            Command::OpenTerminal { session_id } => self.open_terminal(&session_id).await,
            Command::LeaveTerminal { session_id } => {
                self.sent.remove(&session_id);
                if self.running.contains(&session_id) {
                    self.claimed.insert(session_id);
                }
                self.refresh().await
            }
            Command::ExportConversation { session_id, file } => {
                let conversation = self.find(&session_id).await?;
                export::write(&conversation, Path::new(&file))?;
                self.outlet.send(Event::Exported { file });
                Ok(())
            }
            Command::TrustFolder { work_dir, trusted } => {
                let folder = PathBuf::from(&work_dir);
                // Quem está aberto nela leu a pasta com a resposta de antes.
                self.renew().await;
                let answered = trust::answer(&self.paths, &folder, trusted);
                show_folder(&self.paths, &work_dir, &self.outlet);
                answered
            }
            Command::Withdraw { session_id, id } => {
                if let Some(session) = find(&self.live, &session_id) {
                    session.agent().withdraw(&id);
                }
                Ok(())
            }
            Command::CheckAccount
            | Command::StopTask { .. }
            | Command::ReadHelper { .. }
            | Command::ListLibrary { .. }
            | Command::ListImports
            | Command::Browse { .. }
            | Command::Prepare { .. }
            | Command::PrepareUpdate { .. }
            | Command::CancelAdding
            | Command::CheckServer { .. }
            | Command::CheckFolder { .. }
            | Command::CheckLimits
            | Command::ListCatalog { .. }
            | Command::ListFiles { .. }
            | Command::ListChanges { .. }
            | Command::PermissionResponse { .. }
            | Command::UserMessage { .. }
            | Command::PageReply { .. }
            | Command::HoldPage { .. }
            | Command::Interrupt { .. } => unreachable!("atendidos fora da fila"),
        }
    }

    /// Uma cópia do projeto só para a conversa. Devolve a pasta em que ela trabalha.
    async fn copy(&self, work_dir: &str, session_id: &str) -> Result<String> {
        let folder = Path::new(work_dir);
        ensure!(
            trust::is_trusted(&self.paths, folder),
            "o app só usa o git de uma pasta em que você confia"
        );
        let copy = git::copy(folder, &self.paths.copies, session_id).await?;
        trust::follow(&self.paths, &copy, folder)?;
        Ok(copy.to_string_lossy().into_owned())
    }

    /// A conversa com um agente, aberto agora se preciso, para lhe perguntar algo.
    async fn wake(&mut self, id: &str) -> Result<Arc<Session>> {
        ensure!(!self.is_outside(id), "esta conversa está aberta no terminal");
        if let Some(session) = find(&self.live, id).filter(|session| session.agent().is_alive()) {
            return Ok(session);
        }
        let conversation = self.find(id).await?;
        ensure!(
            conversation.session().is_some(),
            "o Claude Code ainda não conhece esta conversa"
        );
        self.connect(conversation).await
    }

    /// Volta para antes de uma mensagem. Primeiro se confere e se copia tudo; só depois algo muda.
    async fn go_back(
        &mut self,
        session_id: String,
        id: String,
        files: Option<BackFiles>,
        talk: bool,
    ) -> Result<()> {
        let session = self.wake(&session_id).await?;
        ensure!(
            !session.is_needed(),
            "espere a resposta e as tarefas terminarem para voltar a este ponto"
        );
        if let Some(shown) = &files {
            let now = session.agent().look_back(&id).await?;
            if now != *shown {
                self.outlet.send(Event::Back {
                    session_id,
                    id,
                    files: Ok(now),
                    changed: true,
                });
                return Ok(());
            }
        }
        let cut = if talk {
            self.sessions.cut_before(&session_id, &id).await?
        } else {
            None
        };
        let whole = talk && cut.is_none();
        const BEFORE: &str = "antes de voltar";
        let copy = match &cut {
            Some(_) => {
                let copy = self.sessions.fork(&session_id, BEFORE).await?;
                self.sessions.archive(&copy, true).await?;
                Some(copy)
            }
            None => None,
        };
        if files.is_some()
            && let Err(error) = session.agent().go_back(&id).await
        {
            if let Some(copy) = copy {
                self.sessions.refresh().await?;
                self.sessions.remove(&copy).await?;
            }
            return Err(error);
        }
        if let Some(cut) = cut {
            self.sessions.change(&session_id, |mark| mark.cut = Some(cut))?;
            // O agente aberto ainda lembra de tudo; a próxima mensagem abre outro.
            self.close(&session_id).await;
        } else if whole {
            self.close(&session_id).await;
            let title = self.sessions.item(&session_id).map(|item| item.title);
            let title = format!("{} ({BEFORE})", title.unwrap_or_default());
            self.sessions.rename(&session_id, &title).await?;
            self.sessions.archive(&session_id, true).await?;
        } else {
            let undone = {
                let entries = &mut session.conversation().entries;
                let from = entries
                    .iter()
                    .position(|entry| matches!(entry, HistoryEntry::User { id: other, .. } if *other == id));
                let from = from.unwrap_or(entries.len());
                sessions::undo(&mut entries[from..], &|call| !call.denied)
            };
            self.sessions
                .change(&session_id, |mark| mark.undone.extend(undone))?;
        }
        self.outlet.send(Event::WentBack {
            session_id,
            id,
            files: files.is_some(),
            talk,
            whole,
        });
        self.refresh().await
    }

    async fn change_library(
        &mut self,
        work_dir: &str,
        work: impl FnOnce(&Paths) -> Result<()> + Send + 'static,
    ) -> Result<()> {
        // Antes, para soltarem os arquivos de um plugin que vai ser removido ou trocado.
        self.renew().await;
        let paths = self.paths.clone();
        let saved = tokio::task::spawn_blocking(move || work(&paths)).await;
        // Mesmo com erro: a tela volta a mostrar o que está valendo.
        list_library(&self.paths, work_dir, &self.outlet);
        saved?
    }

    /// Fecha os agentes ociosos, que reabrem na próxima mensagem já com a escolha nova; os
    /// outros são refeitos quando terminarem de responder.
    async fn renew(&mut self) {
        for id in self.idle(|conversation| !conversation.entries.is_empty()) {
            self.close(&id).await;
        }
        for session in self.live().values() {
            session.stale.store(true, SeqCst);
        }
    }

    async fn set_mode(&mut self, id: &str, mode: Mode) -> Result<()> {
        let session = find(&self.live, id);
        if let Some(session) = &session
            && !session.agent().accepts_mode(mode)
        {
            if session.is_needed() {
                let status = session.conversation().status.clone();
                self.outlet.send(Event::Status {
                    session_id: id.to_owned(),
                    status,
                });
                bail!("espere a resposta e as tarefas terminarem para passar para Sem perguntas");
            }
            // Só vale em um Claude Code aberto para isso; a próxima mensagem abre outro.
            session.conversation().status.mode = mode;
            self.close(id).await;
        } else if let Some(session) = session {
            Arc::clone(session.agent()).set_mode(mode);
            session.conversation().status.mode = mode;
        }
        if let Some(conversation) = self.kept.get_mut(id) {
            conversation.status.mode = mode;
        }
        self.keep_mode(id, mode)
    }

    /// Lembra o modo da conversa para a próxima vez, menos "Sem perguntas".
    fn keep_mode(&mut self, id: &str, mode: Mode) -> Result<()> {
        if mode == Mode::Unasked {
            self.unasked.insert(id.to_owned());
            return Ok(());
        }
        self.unasked.remove(id);
        self.sessions.change(id, |mark| mark.mode = mode)
    }

    async fn change_item(&mut self, id: &str, change: ItemChange) -> Result<()> {
        if !self.sessions.has(id) && self.store.has(id) {
            let mut conversation = self.store.read(id)?;
            change.apply(&mut conversation.item);
            self.store.save(&conversation)?;
            self.list();
            return Ok(());
        }
        if let ItemChange::Move(folder) = &change {
            let path = Path::new(folder);
            ensure!(
                path.is_absolute() && path.is_dir(),
                "a pasta não existe: {folder}"
            );
            let needed = find(&self.live, id).is_some_and(|session| session.is_needed());
            ensure!(
                !needed,
                "espere a resposta e as tarefas terminarem para mover a conversa"
            );
        }
        if let Some(session) = find(&self.live, id) {
            change.apply(&mut session.conversation().item);
        }
        if let Some(conversation) = self.kept.get_mut(id) {
            change.apply(&mut conversation.item);
        }
        match change {
            ItemChange::Pin(on) => self.sessions.change(id, |mark| mark.pinned = on)?,
            ItemChange::Unread(on) => self.sessions.change(id, |mark| mark.unread = on)?,
            ItemChange::Display(display) => self.sessions.change(id, |mark| mark.display = display)?,
            ItemChange::Section(name) => self.sessions.change(id, |mark| mark.section = name)?,
            ItemChange::Move(folder) => {
                self.sessions.change(id, |mark| mark.work_dir = folder)?;
                // A próxima mensagem abre outro agente, já na pasta nova.
                self.close(id).await;
            }
            // O nome e o arquivo são do Claude Code, e valem também no terminal. O que ele ainda
            // não conhece muda só aqui.
            ItemChange::Rename(_) | ItemChange::Archive(_) if !self.sessions.has(id) => {}
            ItemChange::Rename(title) => self.sessions.rename(id, &title).await?,
            ItemChange::Archive(on) => self.sessions.archive(id, on).await?,
        }
        self.refresh().await
    }

    async fn delete(&mut self, id: &str) -> Result<()> {
        if self.is_outside(id) {
            self.list();
            bail!("feche a conversa no terminal antes de apagá-la");
        }
        let session = self.live().remove(id);
        if let Some(session) = session {
            session.muted.store(true, SeqCst);
            session.agent().dispose().await;
        }
        self.kept.remove(id);
        // As da versão 1.x que ela continua iriam reaparecer.
        for (item, session) in self.store.list()? {
            if item.session_id == id || session.as_deref() == Some(id) {
                self.store.remove(&item.session_id)?;
            }
        }
        let copy = self.sessions.mark(id).copy;
        let removed = self.sessions.remove(id).await;
        if let Some(copy) = copy.filter(|copy| removed.is_ok() && !self.sessions.uses(copy)) {
            let gone = git::discard(Path::new(&copy.folder), Path::new(&copy.of)).await;
            if !gone.unwrap_or(false) {
                self.outlet.send(Event::CopyKept { folder: copy.folder });
            }
        }
        self.refresh().await?;
        removed
    }

    async fn open_terminal(&mut self, id: &str) -> Result<()> {
        let needed = find(&self.live, id).is_some_and(|session| session.is_needed());
        ensure!(
            !needed,
            "espere a resposta e as tarefas terminarem para abrir no terminal"
        );
        ensure!(
            self.sessions.mark(id).cut.is_none(),
            "você voltou esta conversa, e o terminal ainda a mostraria inteira; envie uma mensagem aqui antes"
        );
        self.close(id).await;
        self.sessions.refresh().await?;
        let item = self.sessions.item(id);
        let item = item.context("o Claude Code ainda não conhece esta conversa; envie uma mensagem antes")?;
        ensure!(!self.is_outside(id), "esta conversa já está aberta no terminal");
        let folder = work_dir(&item)?;
        let mut terminal = terminal::open(&self.paths, &folder, id)?;
        // Ele pode fechar antes de se anunciar, e aí `watch` não o veria.
        let (jobs, closed) = (self.jobs.clone(), id.to_owned());
        std::thread::spawn(move || {
            _ = terminal.wait();
            _ = jobs.send(Job::TerminalClosed(closed));
        });
        self.claimed.remove(id);
        self.sent.insert(id.to_owned());
        self.list();
        Ok(())
    }

    /// Chega sempre que uma conversa é aberta ou fechada em um terminal.
    async fn set_running(&mut self, now: BTreeSet<String>) -> Result<()> {
        self.sent.retain(|id| !now.contains(id));
        self.claimed.retain(|id| now.contains(id));
        // O terminal vai mudar a conversa: o que se guardou dela aqui fica velho.
        self.kept
            .retain(|id, conversation| !now.contains(id) || conversation.session().is_none());
        self.running = now;
        // As ociosas daqui dão lugar às de lá.
        for id in self.idle(|conversation| self.is_outside(&conversation.item.session_id)) {
            self.close(&id).await;
        }
        self.refresh().await
    }

    fn is_outside(&self, id: &str) -> bool {
        (self.running.contains(id) || self.sent.contains(id)) && !self.claimed.contains(id)
    }

    /// Pergunta ao Claude Code e manda a lista. Mesmo com erro, vai o que já se sabia.
    async fn refresh(&mut self) -> Result<()> {
        let refreshed = self.sessions.refresh().await;
        if refreshed.is_ok()
            && let Err(error) = self.adopt()
        {
            log(format!("conversas da versão anterior: {error:#}"));
        }
        self.list();
        refreshed
    }

    /// As conversas do Claude feitas na versão 1.x continuam no Claude Code: as marcas delas
    /// passam para lá, uma vez.
    fn adopt(&mut self) -> Result<()> {
        for (item, session) in self.store.list()? {
            let Some(session) = session.filter(|id| self.sessions.has(id) && !self.sessions.is_marked(id))
            else {
                continue;
            };
            let mark = Mark {
                pinned: item.pinned,
                section: item.section,
                unread: item.unread,
                used: true,
                work_dir: item.work_dir,
                model: item.model,
                title: item.title,
                ..Mark::default()
            };
            self.sessions.change(&session, |new| *new = mark)?;
        }
        Ok(())
    }

    /// Manda à interface todas as conversas, da mais recente para a mais antiga.
    fn list(&mut self) {
        let mut items: HashMap<String, ConversationItem> = HashMap::new();
        for item in self.sessions.items() {
            items.insert(item.session_id.clone(), item);
        }
        let old = self.store.list().unwrap_or_else(|error| {
            log(format!("{error:#}"));
            Vec::new()
        });
        for (item, session) in old {
            if !session.is_some_and(|session| self.sessions.has(&session)) {
                items.insert(item.session_id.clone(), item);
            }
        }
        // As que o Claude Code ainda não conhece, e o que ele ainda não gravou das outras.
        let live: Vec<_> = self.live().values().cloned().collect();
        let live = live.iter().map(|session| session.conversation().clone());
        for conversation in live.chain(self.kept.values().cloned()) {
            if conversation.entries.is_empty() {
                continue;
            }
            let updated_at = conversation.item.updated_at;
            let item = items.entry(conversation.item.session_id.clone());
            let item = item.or_insert(conversation.item);
            item.updated_at = item.updated_at.max(updated_at);
        }
        let mut items: Vec<_> = items.into_values().collect();
        for item in &mut items {
            item.outside = self.is_outside(&item.session_id);
        }
        items.sort_by_key(|item| std::cmp::Reverse(item.updated_at));
        self.outlet.send(Event::Conversations { items });
    }

    /// Uma conversa que não tem agente, com as mensagens.
    async fn find(&mut self, id: &str) -> Result<Conversation> {
        if let Some(session) = find(&self.live, id) {
            return Ok(session.conversation().clone());
        }
        if let Some(conversation) = self.kept.get(id) {
            return Ok(conversation.clone());
        }
        if !self.sessions.has(id) {
            if self.store.has(id) {
                return self.store.read(id);
            }
            self.sessions.refresh().await?;
        }
        let mut conversation = self.sessions.read(id).await?;
        conversation.item.outside = self.is_outside(id);
        if self.unasked.contains(id) {
            conversation.status.mode = Mode::Unasked;
        }
        Ok(conversation)
    }

    async fn open(&mut self, id: &str) -> Result<()> {
        if let Some(session) = find(&self.live, id) {
            // Enviado com a conversa travada, para nenhum evento passar na frente.
            let conversation = session.conversation();
            self.outlet.send(Event::History {
                item: conversation.item.clone(),
                busy: session.busy(),
                entries: conversation.entries.clone(),
                status: conversation.status.clone(),
            });
            return Ok(());
        }
        let conversation = self.find(id).await?;
        self.outlet.send(Event::History {
            item: conversation.item,
            busy: false,
            entries: conversation.entries,
            status: conversation.status,
        });
        Ok(())
    }

    async fn message(&mut self, message: Message) -> Result<()> {
        let session_id = message.session_id.clone();
        let (session, attachments) = match self.prepare(&message).await {
            Ok(Some(ready)) => ready,
            failed => return self.give_up(message, failed.err()).await,
        };
        let Message { content, cancel, .. } = message;
        let (id, text) = (content.id.clone(), content.text.clone());
        // Sai de lá quando o Claude a lê; se ele estiver livre, `send` já o avisa.
        session.queue().push(content);
        let (model, status) = {
            let conversation = session.conversation();
            (conversation.item.model.clone(), conversation.status.clone())
        };
        let new = !self.sessions.has(&session_id);
        let copy = {
            let item = &session.conversation().item;
            (!item.copy_of.is_empty()).then(|| Copy {
                folder: item.work_dir.clone(),
                of: item.copy_of.clone(),
            })
        };
        let marked = self.sessions.change(&session_id, |mark| {
            mark.used = true;
            if new {
                (mark.model, mark.effort) = (model, status.effort);
                (mark.style, mark.fast) = (status.style, status.fast);
                mark.copy = copy;
            }
        });
        session.agent().send(id, text, attachments);
        if cancel.is_cancelled() {
            session.agent().interrupt();
        }
        self.list();
        marked
    }

    /// A mensagem não chegou ao agente: o usuário mandou parar ou houve um erro.
    async fn give_up(&mut self, message: Message, error: Option<anyhow::Error>) -> Result<()> {
        let session_id = message.session_id.clone();
        let id = message.content.id.clone();
        self.outlet.send(if message.queued {
            Event::Withdrawn {
                session_id: session_id.clone(),
                id,
            }
        } else {
            Event::Reading {
                session_id: session_id.clone(),
                id: Some(id),
            }
        });
        let queued = message.queued;
        let mut kept = Ok(());
        match error {
            Some(error) => self.outlet.send(Event::Error {
                session_id: Some(session_id.clone()),
                message: format!("{error:#}"),
            }),
            None if !queued => kept = self.keep_unsent(message).await,
            None => {}
        }
        if !queued {
            self.outlet.send(Event::TurnEnd {
                session_id,
                ok: false,
            });
        }
        kept
    }

    /// O agente e os anexos de uma mensagem; nada, se o usuário mandou parar antes.
    async fn prepare(&mut self, message: &Message) -> Result<Option<(Arc<Session>, Attachments)>> {
        ensure!(
            !self.is_outside(&message.session_id),
            "esta conversa está aberta no terminal; feche-a lá ou escolha \"Continuar aqui\""
        );
        let session = match find(&self.live, &message.session_id) {
            Some(session) if session.agent().is_alive() => session,
            // Uma conversa salva só volta a ter um agente quando recebe uma mensagem. O mesmo
            // vale para uma aberta em que ele caiu.
            open => {
                let conversation = match open {
                    Some(session) => {
                        let begun = session.agent().has_begun();
                        let mut conversation = session.conversation().clone();
                        if begun {
                            conversation.state = self.sessions.resume(&message.session_id).await?;
                        }
                        conversation
                    }
                    None => self.find(&message.session_id).await?,
                };
                tokio::select! {
                    session = self.connect(conversation) => session?,
                    () = message.cancel.wait() => return Ok(None),
                }
            }
        };
        if message.cancel.is_cancelled() {
            return Ok(None);
        }
        let attachments = attach::load(&message.content.files, &self.paths.providers)?;
        Ok(Some((session, attachments)))
    }

    /// A mensagem que parou antes de chegar ao agente fica na conversa, sem resposta.
    async fn keep_unsent(&mut self, message: Message) -> Result<()> {
        let id = message.session_id;
        if let Some(session) = find(&self.live, &id) {
            ask(&mut session.conversation(), message.content);
        } else {
            let mut conversation = self.find(&id).await?;
            ask(&mut conversation, message.content);
            self.kept.insert(id, conversation);
        }
        self.list();
        Ok(())
    }

    /// Cria o agente da conversa, retomando o estado salvo se houver.
    async fn connect(&mut self, conversation: Conversation) -> Result<Arc<Session>> {
        let item = conversation.item.clone();
        ensure!(
            !item.old,
            "esta conversa é da versão anterior do SharkAgent; só dá para ler"
        );
        let account = config::load(&self.paths.providers)?;
        // Em uma conversa retomada, só o modelo escolhido aqui; senão, fica o do Claude Code.
        let resume = conversation.session().is_some();
        let model = if resume {
            self.sessions.mark(&item.session_id).model
        } else {
            item.model.clone()
        };
        let config = SessionConfig {
            account,
            model,
            work_dir: work_dir(&item)?,
            session_id: item.session_id.clone(),
            resume,
            at: conversation.state["at"].as_str().map(str::to_owned),
            status: conversation.status.clone(),
            paths: self.paths.clone(),
        };
        let session = Arc::new(Session {
            conversation: Mutex::new(conversation),
            agent: OnceLock::new(),
            busy: AtomicBool::new(false),
            stale: AtomicBool::new(false),
            muted: AtomicBool::new(false),
            asking: Mutex::default(),
            settled: Mutex::default(),
            queue: Mutex::default(),
            tasks: Mutex::default(),
        });
        // Fraca: o agente guarda `emit`, e a sessão guarda o agente.
        let target = Arc::downgrade(&session);
        let (outlet, jobs) = (self.outlet.clone(), self.jobs.clone());
        let emit = Arc::new(move |event| {
            if let Some(session) = target.upgrade() {
                forward(&session, event, &outlet, &jobs);
            }
        });
        let agent = Claude::start(config, &self.link, emit).await?;
        _ = session.agent.set(agent);
        self.kept.remove(&item.session_id);
        self.live().insert(item.session_id, Arc::clone(&session));
        Ok(session)
    }

    async fn after_turn(&mut self, session: Arc<Session>) -> Result<()> {
        let id = session.conversation().item.session_id.clone();
        let current = find(&self.live, &id).is_some_and(|live| Arc::ptr_eq(&live, &session));
        if !current {
            return Ok(());
        }
        let mode = {
            let mut conversation = session.conversation();
            conversation.item.updated_at = now();
            conversation.status.mode
        };
        // Um plano aprovado, por exemplo, muda o modo sem passar por `SetMode`.
        self.keep_mode(&id, mode)?;
        // Se a conversa seguiu depois de um corte, ele é esquecido.
        self.sessions.resume(&id).await?;
        let unneeded = id != self.active || session.stale.load(SeqCst);
        if (unneeded || self.is_outside(&id)) && !session.is_needed() {
            self.close(&id).await;
        }
        self.refresh().await
    }

    /// Troca a conversa aberta. As que estão trabalhando continuam; as ociosas fecham.
    async fn activate(&mut self, id: &str) {
        self.active = id.to_owned();
        for other in self.idle(|conversation| conversation.item.session_id != id) {
            self.close(&other).await;
        }
    }

    /// Conversas com agente, sem trabalho em andamento, nem em segundo plano, e que atendem à condição.
    fn idle(&self, wanted: impl Fn(&Conversation) -> bool) -> Vec<String> {
        let live = self.live();
        let idle = live
            .iter()
            .filter(|(_, session)| !session.is_needed() && wanted(&session.conversation()));
        idle.map(|(id, _)| id.clone()).collect()
    }

    async fn close(&mut self, id: &str) {
        let session = self.live().remove(id);
        if let Some(session) = session {
            session.agent().dispose().await;
            let conversation = session.conversation().clone();
            if !session.agent().has_begun() && !conversation.entries.is_empty() {
                self.kept.insert(id.to_owned(), conversation);
            }
        }
    }
}

/// A pasta em que o agente vai trabalhar.
fn work_dir(item: &ConversationItem) -> Result<PathBuf> {
    ensure!(
        !item.work_dir.is_empty(),
        "o Claude Code não guardou a pasta desta conversa; escolha uma em \"Mover para projeto\""
    );
    let folder = PathBuf::from(&item.work_dir);
    ensure!(
        folder.is_absolute() && folder.is_dir(),
        "a pasta de trabalho não existe: {}",
        item.work_dir
    );
    Ok(folder)
}

/// Acrescenta o que o usuário disse.
fn ask(conversation: &mut Conversation, message: Queued) {
    let Queued { id, text, files } = message;
    if conversation.item.title.is_empty() {
        conversation.item.title = title_from(&text, &files);
    }
    conversation.item.updated_at = now();
    conversation.entries.push(HistoryEntry::User { id, text, files });
}

/// Registra na conversa e repassa à interface.
fn forward(session: &Arc<Session>, event: AgentEvent, outlet: &Outlet, jobs: &mpsc::UnboundedSender<Job>) {
    if session.muted.load(SeqCst) {
        return;
    }
    let mut conversation = session.conversation();
    let session_id = conversation.item.session_id.clone();
    let entries = &mut conversation.entries;
    outlet.send(match event {
        AgentEvent::Session { model } => Event::Session { session_id, model },
        AgentEvent::TextDelta(text) => {
            match entries.last_mut() {
                Some(HistoryEntry::Agent { text: last }) => last.push_str(&text),
                _ => entries.push(HistoryEntry::Agent { text: text.clone() }),
            }
            Event::TextDelta { session_id, text }
        }
        AgentEvent::Thinking { text, seconds } => {
            match entries.last_mut() {
                Some(HistoryEntry::Thinking {
                    text: last,
                    seconds: time @ None,
                }) => {
                    last.push_str(&text);
                    *time = seconds;
                }
                _ => entries.push(HistoryEntry::Thinking {
                    text: text.clone(),
                    seconds,
                }),
            }
            Event::Thinking {
                session_id,
                text,
                seconds,
            }
        }
        AgentEvent::ToolUse(mut call) => {
            session.settle(&mut call);
            entries.push(HistoryEntry::Tool(call.clone()));
            Event::ToolUse { session_id, call }
        }
        AgentEvent::ToolResult { id, output, failed } => {
            let Some(call) = find_call(entries, &id) else {
                return;
            };
            sessions::finish(call, output, failed);
            Event::ToolResult {
                session_id,
                id,
                output: call.output.clone(),
                failed: call.failed,
            }
        }
        AgentEvent::Inside { call, mut entry } => {
            if let HistoryEntry::Tool(call) = &mut entry {
                session.settle(call);
            }
            let Some(opener) = find_call(entries, &call) else {
                return;
            };
            opener.inside.push(entry.clone());
            Event::Inside {
                session_id,
                call,
                entry,
            }
        }
        AgentEvent::Task(task) => {
            task.clone().keep(&mut session.tasks());
            // Depois das outras o Claude costuma responder, e é o fim da resposta que conta.
            if task.stage == TaskStage::Stopped && !session.busy() {
                _ = jobs.send(Job::AfterTurn(Arc::clone(session)));
            }
            Event::Task { session_id, task }
        }
        AgentEvent::Reading(id) => {
            session.busy.store(true, SeqCst);
            let read = id.as_ref().and_then(|id| {
                let queue = &mut session.queue();
                let at = queue.iter().position(|message| message.id == *id)?;
                Some(queue.remove(at))
            });
            if let Some(message) = read {
                ask(&mut conversation, message);
            }
            Event::Reading { session_id, id }
        }
        AgentEvent::Withdrawn(id) => {
            session.queue().retain(|message| message.id != id);
            Event::Withdrawn { session_id, id }
        }
        AgentEvent::PermissionRequest(request) => {
            let Request {
                id,
                call,
                tool,
                input,
                terms,
            } = request;
            session.asking().insert(id.clone(), call.clone());
            Event::PermissionRequest {
                session_id,
                id,
                call,
                tool,
                input,
                terms,
            }
        }
        AgentEvent::PermissionClosed { id, denied, answers } => {
            let call = session.asking().remove(&id).unwrap_or_default();
            if let Some(call) = find_call(entries, &call) {
                apply(call, denied, &answers);
            } else if !call.is_empty() {
                let mut settled = session.settled.lock().unwrap_or_else(PoisonError::into_inner);
                settled.insert(call, (denied, answers));
            }
            Event::PermissionClosed {
                session_id,
                id,
                denied,
            }
        }
        AgentEvent::Page { id, sites, ask } => Event::Page {
            session_id,
            id,
            sites,
            ask,
        },
        AgentEvent::Error(message) => {
            entries.push(HistoryEntry::Error {
                text: message.clone(),
            });
            Event::Error {
                session_id: Some(session_id),
                message,
            }
        }
        AgentEvent::Status(status) => {
            conversation.status = status.clone();
            Event::Status { session_id, status }
        }
        AgentEvent::Limits(limits) => Event::Limits { limits },
        AgentEvent::Catalog(catalog) => Event::Catalog {
            work_dir: conversation.item.work_dir.clone(),
            catalog: Some(catalog),
        },
        AgentEvent::Notice(text) => {
            let last = match entries.last() {
                Some(HistoryEntry::Notice { text }) => Some(text.as_str()),
                _ => None,
            };
            if replaces(&text, last) {
                entries.pop();
            }
            entries.push(HistoryEntry::Notice { text: text.clone() });
            Event::Notice { session_id, text }
        }
        AgentEvent::TurnEnd { ok } => {
            session.busy.store(false, SeqCst);
            _ = jobs.send(Job::AfterTurn(Arc::clone(session)));
            Event::TurnEnd { session_id, ok }
        }
    });
}

/// Grava em uma ação a resposta do usuário.
fn apply(call: &mut Call, denied: bool, answers: &Answers) {
    if denied {
        call.denied = true;
    } else {
        keep_answers(&mut call.input, answers);
    }
}
