//! Cuida das conversas: quais existem em disco, quais têm uma sessão viva e para
//! qual delas vai cada mensagem.

use super::adapter::{AgentAdapter, AgentEvent, SessionConfig, uuid};
use super::config::{self, Paths};
use super::log::log;
use super::secrets::redact_event;
use super::store::{Conversation, Store};
use super::{attach, collection, incoming, library, mcp, providers, servers};
use crate::protocol::{Command, ConversationItem, Event, HistoryEntry, ReviewItem};
use anyhow::{Context, Result, anyhow, bail, ensure};
use reqwest::Client;
use serde_json::Value;
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering::SeqCst};
use std::sync::{Arc, Mutex, MutexGuard, OnceLock, PoisonError};
use std::time::{SystemTime, UNIX_EPOCH};
use tokio::sync::mpsc;

const MAX_TITLE: usize = 60;

/// Conversa com um agente pronto para responder.
struct Session {
    conversation: Mutex<Conversation>,
    adapter: OnceLock<Arc<dyn AgentAdapter>>,
    busy: AtomicBool,
    /// A biblioteca mudou no meio de uma resposta; o agente é refeito ao fim dela.
    stale: AtomicBool,
    /// Excluída: nada mais do que ela emitir interessa.
    muted: AtomicBool,
}

impl Session {
    fn conversation(&self) -> MutexGuard<'_, Conversation> {
        self.conversation.lock().unwrap_or_else(PoisonError::into_inner)
    }

    fn adapter(&self) -> &Arc<dyn AgentAdapter> {
        self.adapter
            .get()
            .expect("definido antes de a sessão ficar visível")
    }

    fn busy(&self) -> bool {
        self.busy.load(SeqCst)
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
    AfterTurn(Arc<Session>),
    Shutdown,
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
    let finder = Finder {
        paths: paths.clone(),
        client: client.clone(),
        outlet: outlet.clone(),
        additions: Additions::default(),
    };
    let mut finding: Option<tokio::task::JoinHandle<()>> = None;
    let mut checking: HashMap<String, tokio::task::JoinHandle<()>> = HashMap::new();
    incoming::clean(&paths);
    let (jobs, queue) = mpsc::unbounded_channel();
    let host = Host {
        outlet: outlet.clone(),
        paths: paths.clone(),
        client: client.clone(),
        store: Store::new(paths.conversations.clone()),
        live: Arc::clone(&live),
        additions: Arc::clone(&finder.additions),
        active: String::new(),
        jobs: jobs.clone(),
    };
    let worker = tokio::spawn(host.run(queue));
    outlet.send(Event::Ready);

    loop {
        let command = tokio::select! {
            command = commands.recv() => command,
            () = shutdown.notified() => None,
        };
        match command {
            None => break,
            Some(Command::ListProviders) => {
                tokio::spawn(list_providers(paths.clone(), client.clone(), outlet.clone()));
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
            Some(Command::PermissionResponse {
                session_id,
                id,
                allow,
            }) => {
                if let Some(session) = find(&live, &session_id) {
                    session.adapter().respond_permission(&id, allow);
                }
            }
            Some(Command::Interrupt { session_id }) => {
                if let Some(session) = find(&live, &session_id) {
                    session.adapter().interrupt();
                }
            }
            Some(command) => _ = jobs.send(Job::Command(command)),
        }
    }
    for check in checking.values() {
        check.abort();
    }
    // Entra no fim da fila, para não perder o salvamento do último turno.
    _ = jobs.send(Job::Shutdown);
    _ = worker.await;
}

fn list_library(paths: &Paths, work_dir: &str, outlet: &Outlet) {
    let listing = library::list(&library::Shelf::new(paths, Path::new(work_dir)));
    outlet.send(Event::Library {
        skills: listing.skills,
        plugins: listing.plugins,
        servers: listing.servers,
        project: listing.project,
    });
}

async fn check_server(mut shelf: library::Shelf, name: String, client: Client, outlet: Outlet) {
    if !shelf.work_dir.is_dir() {
        shelf.work_dir = std::env::temp_dir();
    }
    let check = async {
        let spec = library::server(&shelf, &name).context("este servidor não existe mais")?;
        let server = mcp::Server::connect(&spec, &shelf.work_dir, &client).await?;
        server.stop().await;
        anyhow::Ok(server.tools.len())
    };
    let result = check.await.map_err(|error| format!("{error:#}"));
    outlet.send(Event::ServerChecked { name, result });
}

async fn list_providers(paths: Paths, client: Client, outlet: Outlet) {
    let list = match config::load(&paths.providers) {
        Ok(list) => list,
        Err(error) => return outlet.error(&error),
    };
    let tasks: Vec<_> = list
        .into_iter()
        .map(|provider| tokio::spawn(providers::describe(provider, client.clone())))
        .collect();
    let mut items = Vec::new();
    for task in tasks {
        items.extend(task.await);
    }
    outlet.send(Event::Providers { items });
}

struct Host {
    outlet: Outlet,
    paths: Paths,
    client: Client,
    store: Store,
    live: Live,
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
                Job::AfterTurn(session) => self.after_turn(session).await,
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
                let adapter = Arc::clone(session.adapter());
                let interrupted = session.busy();
                (interrupted, tokio::spawn(async move { adapter.dispose().await }))
            })
            .collect();
        for (session, (interrupted, closed)) in sessions.iter().zip(closing) {
            _ = closed.await;
            self.save_interrupted(session, interrupted);
        }
    }

    fn live(&self) -> MutexGuard<'_, HashMap<String, Arc<Session>>> {
        self.live.lock().unwrap_or_else(PoisonError::into_inner)
    }

    async fn handle(&mut self, command: Command) -> Result<()> {
        match command {
            Command::ListConversations => self.list(),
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
                provider,
                model,
                work_dir,
            } => {
                let item = ConversationItem {
                    session_id: uuid(),
                    title: String::new(),
                    provider,
                    model,
                    work_dir,
                    pinned: false,
                    updated_at: now(),
                };
                self.activate(&item.session_id).await;
                let conversation = Conversation {
                    item,
                    entries: Vec::new(),
                    state: Value::Null,
                };
                self.connect(conversation).await.map(|_| ())
            }
            Command::OpenConversation { session_id } => {
                self.activate(&session_id).await;
                self.open(&session_id)
            }
            Command::PinConversation { session_id, pinned } => {
                self.change_item(&session_id, |item| item.pinned = pinned)
            }
            Command::RenameConversation { session_id, title } => {
                self.change_item(&session_id, |item| item.title = title)
            }
            Command::DeleteConversation { session_id } => {
                let session = self.live().remove(&session_id);
                if let Some(session) = session {
                    session.muted.store(true, SeqCst);
                    session.adapter().dispose().await;
                }
                self.store.remove(&session_id)?;
                self.list()
            }
            Command::UserMessage {
                session_id,
                text,
                files,
            } => self.message(session_id, text, files).await,
            Command::ListProviders
            | Command::ListLibrary { .. }
            | Command::ListImports
            | Command::Browse { .. }
            | Command::Prepare { .. }
            | Command::PrepareUpdate { .. }
            | Command::CancelAdding
            | Command::CheckServer { .. }
            | Command::PermissionResponse { .. }
            | Command::Interrupt { .. } => unreachable!("atendidos fora da fila"),
        }
    }

    async fn change_library(
        &mut self,
        work_dir: &str,
        work: impl FnOnce(&Paths) -> Result<()> + Send + 'static,
    ) -> Result<()> {
        // As ociosas reabrem na próxima mensagem, já com a escolha nova. Fechadas antes,
        // também soltam os arquivos de um plugin que vai ser removido ou trocado.
        for id in self.idle(|conversation| !conversation.entries.is_empty()) {
            self.close(&id).await;
        }
        for session in self.live().values() {
            session.stale.store(true, SeqCst);
        }
        let paths = self.paths.clone();
        let saved = tokio::task::spawn_blocking(move || work(&paths)).await;
        // Mesmo com erro: a tela volta a mostrar o que está valendo.
        list_library(&self.paths, work_dir, &self.outlet);
        saved?
    }

    fn change_item(&mut self, id: &str, change: impl FnOnce(&mut ConversationItem)) -> Result<()> {
        let conversation = match find(&self.live, id) {
            Some(session) => {
                let mut conversation = session.conversation();
                change(&mut conversation.item);
                conversation.clone()
            }
            None => {
                let mut conversation = self.store.read(id)?;
                change(&mut conversation.item);
                conversation
            }
        };
        if !conversation.entries.is_empty() {
            self.store.save(&conversation)?;
        }
        self.list()
    }

    fn list(&mut self) -> Result<()> {
        let items = self.store.list()?;
        self.outlet.send(Event::Conversations { items });
        Ok(())
    }

    fn open(&self, id: &str) -> Result<()> {
        let history = |conversation: &Conversation, busy| {
            self.outlet.send(Event::History {
                item: conversation.item.clone(),
                busy,
                entries: conversation.entries.clone(),
            });
        };
        match find(&self.live, id) {
            // Enviado com a conversa travada, para nenhum evento passar na frente.
            Some(session) => history(&session.conversation(), session.busy()),
            None => history(&self.store.read(id)?, false),
        }
        Ok(())
    }

    async fn message(&mut self, session_id: String, text: String, files: Vec<String>) -> Result<()> {
        let session = match find(&self.live, &session_id) {
            Some(session) if session.busy() => bail!("ainda há uma resposta em andamento"),
            Some(session) => Ok(session),
            // Uma conversa salva só volta a ter um agente quando recebe uma mensagem.
            None => match self.store.read(&session_id) {
                Ok(conversation) => self.connect(conversation).await,
                Err(error) => Err(error),
            },
        };
        let ready = session.and_then(|session| {
            let attachments = attach::load(&files, &self.paths.providers)?;
            Ok((session, attachments))
        });
        let (session, attachments) = match ready {
            Ok(ready) => ready,
            Err(error) => {
                self.outlet.send(Event::Error {
                    session_id: Some(session_id.clone()),
                    message: format!("{error:#}"),
                });
                self.outlet.send(Event::TurnEnd {
                    session_id,
                    ok: false,
                });
                return Ok(());
            }
        };
        {
            let mut conversation = session.conversation();
            if conversation.item.title.is_empty() {
                conversation.item.title = title_from(&text, &files);
            }
            conversation.entries.push(HistoryEntry::User {
                text: text.clone(),
                files,
            });
        }
        session.busy.store(true, SeqCst);
        Arc::clone(session.adapter()).send(text, attachments);
        self.save(&session)
    }

    /// Cria o agente da conversa, retomando o estado salvo se houver.
    async fn connect(&mut self, conversation: Conversation) -> Result<Arc<Session>> {
        let item = conversation.item.clone();
        let provider = config::load(&self.paths.providers)?
            .into_iter()
            .find(|provider| provider.id == item.provider)
            .with_context(|| format!("provedor \"{}\" não existe em providers.json", item.provider))?;
        let work_dir = PathBuf::from(&item.work_dir);
        ensure!(
            work_dir.is_absolute() && work_dir.is_dir(),
            "pasta de trabalho inválida: {}",
            item.work_dir
        );
        let config = SessionConfig {
            provider,
            model: item.model,
            work_dir,
            resume: conversation.state.clone(),
            paths: self.paths.clone(),
        };
        let session = Arc::new(Session {
            conversation: Mutex::new(conversation),
            adapter: OnceLock::new(),
            busy: AtomicBool::new(false),
            stale: AtomicBool::new(false),
            muted: AtomicBool::new(false),
        });
        // Fraca: o adaptador guarda `emit`, e a sessão guarda o adaptador.
        let target = Arc::downgrade(&session);
        let (outlet, jobs) = (self.outlet.clone(), self.jobs.clone());
        let emit = Arc::new(move |event| {
            if let Some(session) = target.upgrade() {
                forward(&session, event, &outlet, &jobs);
            }
        });
        let adapter = providers::start(config, &self.client, emit).await?;
        _ = session.adapter.set(adapter);
        self.live().insert(item.session_id, Arc::clone(&session));
        Ok(session)
    }

    async fn after_turn(&mut self, session: Arc<Session>) -> Result<()> {
        let id = session.conversation().item.session_id.clone();
        let current = find(&self.live, &id).is_some_and(|live| Arc::ptr_eq(&live, &session));
        if !current {
            return Ok(());
        }
        self.save(&session)?;
        let unneeded = id != self.active || session.stale.load(SeqCst);
        if unneeded && !session.busy() {
            self.close(&id).await;
        }
        Ok(())
    }

    fn save(&mut self, session: &Session) -> Result<()> {
        let state = session.adapter().snapshot();
        let conversation = {
            let mut conversation = session.conversation();
            conversation.state = state;
            conversation.item.updated_at = now();
            conversation.clone()
        };
        self.store.save(&conversation)?;
        self.list()
    }

    /// Troca a conversa aberta. As que estão trabalhando continuam; as ociosas fecham.
    async fn activate(&mut self, id: &str) {
        self.active = id.to_owned();
        for other in self.idle(|conversation| conversation.item.session_id != id) {
            self.close(&other).await;
        }
    }

    /// Conversas com agente, sem trabalho em andamento e que atendem à condição.
    fn idle(&self, wanted: impl Fn(&Conversation) -> bool) -> Vec<String> {
        let live = self.live();
        let idle = live
            .iter()
            .filter(|(_, session)| !session.busy() && wanted(&session.conversation()));
        idle.map(|(id, _)| id.clone()).collect()
    }

    async fn close(&mut self, id: &str) {
        let session = self.live().remove(id);
        if let Some(session) = session {
            session.adapter().dispose().await;
        }
    }

    /// Guarda o que já chegou de uma resposta cortada pelo fechamento do app.
    fn save_interrupted(&mut self, session: &Session, interrupted: bool) {
        if !interrupted {
            return;
        }
        let state = session.adapter().snapshot();
        let mut conversation = session.conversation();
        conversation.state = state;
        if let Err(error) = self.store.save(&conversation) {
            log(format!("falha ao salvar a conversa: {error:#}"));
        }
    }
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
        AgentEvent::Session { model } => Event::Session {
            session_id,
            provider: conversation.item.provider.clone(),
            model,
        },
        AgentEvent::TextDelta(text) => {
            match entries.last_mut() {
                Some(HistoryEntry::Agent { text: last }) => last.push_str(&text),
                _ => entries.push(HistoryEntry::Agent { text: text.clone() }),
            }
            Event::TextDelta { session_id, text }
        }
        AgentEvent::ToolUse { name, input } => {
            entries.push(HistoryEntry::Tool {
                name: name.clone(),
                input: input.clone(),
            });
            Event::ToolUse {
                session_id,
                name,
                input,
            }
        }
        AgentEvent::PermissionRequest { id, tool, input } => Event::PermissionRequest {
            session_id,
            id,
            tool,
            input,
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
        AgentEvent::TurnEnd { ok } => {
            session.busy.store(false, SeqCst);
            _ = jobs.send(Job::AfterTurn(Arc::clone(session)));
            Event::TurnEnd { session_id, ok }
        }
    });
}

/// Primeira linha da mensagem ou, sem texto, o nome do primeiro anexo.
fn title_from(text: &str, files: &[String]) -> String {
    let file = files
        .first()
        .and_then(|file| Path::new(file).file_name()?.to_str());
    let line = text.trim().lines().next().or(file).unwrap_or_default().trim();
    if line.chars().count() <= MAX_TITLE {
        return line.to_owned();
    }
    let start: String = line.chars().take(MAX_TITLE - 1).collect();
    format!("{}…", start.trim_end())
}

fn now() -> u64 {
    let time = SystemTime::now().duration_since(UNIX_EPOCH);
    time.map_or(0, |time| time.as_millis() as u64)
}
