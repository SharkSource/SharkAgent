//! O que o usuário vê e muda nos Ajustes: skills, plugins, agentes e servidores MCP do Claude Code.
//! Fica fora da fila das conversas, porque quase tudo aqui espera a rede ou outro programa. As
//! mudanças são feitas uma de cada vez, e as conversas abertas são renovadas depois delas.

use super::bridge::Link;
use super::claude;
use super::cli::Cli;
use super::config::{self, Paths};
use super::host::{Job, Outlet};
use super::incoming::{self, Adding, Staged};
use super::log::log;
use super::plugins::{self, Cache};
use super::source::Tree;
use super::{memory, migration, rules, servers, setup, skills, trust};
use crate::protocol::{Command, Event, Extension, OldId, ReviewItem, Scope, Server, ServerStage, Subject};
use anyhow::{Context, Result, anyhow, ensure};
use reqwest::Client;
use serde_json::{Value, json};
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::time::Duration;
use tokio::sync::{mpsc, oneshot};
use tokio::task::JoinHandle;

/// Quanto o fechamento do app espera por uma mudança que já começou.
const FINISH: Duration = Duration::from_secs(4);

pub struct Keeper {
    paths: Paths,
    client: Client,
    link: Arc<Link>,
    outlet: Outlet,
    jobs: mpsc::UnboundedSender<Job>,
    /// Uma mudança por vez: elas gravam os mesmos arquivos.
    changing: tokio::sync::Mutex<()>,
    shelves: Cache,
    /// O que está sendo adicionado. Uma busca nova descarta a anterior.
    adding: Mutex<Option<Adding>>,
    /// A pasta de que a tela quer saber.
    folder: Mutex<String>,
    /// O que está em andamento e pode ser abandonado.
    tasks: Mutex<HashMap<String, JoinHandle<()>>>,
}

fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(PoisonError::into_inner)
}

fn problem<T>(result: Result<T>) -> Option<String> {
    result.err().map(|error| format!("{error:#}"))
}

impl Keeper {
    pub fn new(
        paths: Paths,
        client: Client,
        link: Arc<Link>,
        outlet: Outlet,
        jobs: mpsc::UnboundedSender<Job>,
    ) -> Arc<Self> {
        incoming::clean(&paths);
        Arc::new(Self {
            paths,
            client,
            link,
            outlet,
            jobs,
            changing: tokio::sync::Mutex::default(),
            shelves: Cache::default(),
            adding: Mutex::default(),
            folder: Mutex::default(),
            tasks: Mutex::default(),
        })
    }

    pub fn handle(self: &Arc<Self>, command: Command) {
        let this = Arc::clone(self);
        match command {
            Command::ListExtensions { work_dir } => {
                *lock(&self.folder) = work_dir;
                self.start("extensions", async move { this.list().await });
            }
            Command::ListServers { work_dir } => {
                self.start("servers", async move { this.list_servers(&work_dir).await });
            }
            Command::ListRules { work_dir } => {
                self.start("rules", async move { this.list_rules(work_dir).await });
            }
            Command::ListMemory { work_dir } => {
                self.start("memory", async move { this.list_memory(work_dir).await });
            }
            Command::ListOld => self.start("old", async move { this.list_old().await }),
            Command::SearchStore { query } => {
                self.start("store", async move { this.search(query).await });
            }
            Command::Extend { change, work_dir } => {
                let item = change.item();
                // Um login fica esperando o navegador e pode ser abandonado; as outras vão até o fim.
                if change.can_stop() {
                    self.start(&item, async move { this.extend(change, work_dir).await });
                } else {
                    tokio::spawn(async move { this.extend(change, work_dir).await });
                }
            }
            Command::StopExtending { item } => {
                self.stop(&item);
                self.outlet.send(Event::Extended {
                    item,
                    problem: None,
                    news: None,
                });
            }
            Command::Browse { ticket, source } => self.start("adding", async move {
                let found = incoming::browse(&this.paths, &this.client, source).await;
                let offers = found.map(|(tree, items)| {
                    let place = tree.place.label();
                    *lock(&this.adding) = Some(Adding {
                        ticket,
                        tree: Some(tree),
                        staged: None,
                    });
                    Event::Offers { ticket, place, items }
                });
                this.answer(ticket, offers);
            }),
            Command::Prepare { ticket, picks } => self.start("adding", async move {
                let tree = lock(&this.adding)
                    .as_ref()
                    .filter(|adding| adding.ticket == ticket)
                    .and_then(|adding| adding.tree.clone());
                let staged = match &tree {
                    Some(tree) => incoming::prepare(&this.paths, tree, picks).await,
                    None => Err(anyhow!("a lista não vale mais; procure de novo")),
                };
                this.answer(ticket, staged.map(|staged| this.review(ticket, tree, staged)));
            }),
            Command::PrepareUpdate { ticket, id } => self.start("adding", async move {
                let staged = incoming::prepare_update(&this.paths, &this.client, &id).await;
                this.answer(ticket, staged.map(|staged| this.review(ticket, None, staged)));
            }),
            Command::CancelAdding => {
                self.stop("adding");
                *lock(&self.adding) = None;
                let paths = self.paths.clone();
                tokio::task::spawn_blocking(move || incoming::clean(&paths));
            }
            Command::Install { ticket, work_dir } => {
                tokio::spawn(async move { this.install(ticket, work_dir).await });
            }
            _ => {}
        }
    }

    /// Só o pedido mais recente de cada assunto interessa.
    fn start(&self, about: &str, work: impl Future<Output = ()> + Send + 'static) {
        let task = tokio::spawn(work);
        if let Some(before) = lock(&self.tasks).insert(about.to_owned(), task) {
            before.abort();
        }
    }

    fn stop(&self, about: &str) {
        if let Some(task) = lock(&self.tasks).remove(about) {
            task.abort();
        }
    }

    pub async fn close(&self) {
        for (_, task) in lock(&self.tasks).drain() {
            task.abort();
        }
        _ = tokio::time::timeout(FINISH, self.changing.lock()).await;
    }

    fn answer(&self, ticket: u64, result: Result<Event>) {
        self.outlet.send(result.unwrap_or_else(|error| Event::AddFailed {
            ticket,
            message: format!("{error:#}"),
        }));
    }

    fn review(
        &self,
        ticket: u64,
        tree: Option<Arc<Tree>>,
        (staged, items): (Staged, Vec<ReviewItem>),
    ) -> Event {
        *lock(&self.adding) = Some(Adding {
            ticket,
            tree,
            staged: Some(staged),
        });
        Event::Review { ticket, items }
    }

    // Listas

    /// O Claude Code na pasta, ou fora dela, se o usuário ainda não confia no que há ali.
    fn cli(&self, work_dir: &str) -> Result<Cli> {
        let folder = Path::new(work_dir);
        if trust::is_trusted(&self.paths, folder) {
            Cli::new(&self.paths, folder)
        } else {
            Cli::outside(&self.paths)
        }
    }

    /// O mesmo, para mudar algo. O que é só de uma pasta exige confiar nela.
    fn cli_to_change(&self, work_dir: &str, scope: Scope) -> Result<Cli> {
        ensure!(
            scope == Scope::User || trust::is_trusted(&self.paths, Path::new(work_dir)),
            "isto é só desta pasta, e você ainda não confia nela"
        );
        self.cli(work_dir)
    }

    async fn list(&self) {
        let work_dir = lock(&self.folder).clone();
        let listed = async { plugins::list(&self.cli(&work_dir)?).await }.await;
        let (plugins, problem) = match listed {
            Ok(plugins) => (plugins, None),
            Err(error) => (Vec::new(), Some(format!("{error:#}"))),
        };
        let (paths, folder) = (self.paths.clone(), PathBuf::from(&work_dir));
        let read = move || {
            let skills = skills::skills(&paths, &folder, &plugins);
            let agents = skills::agents(&paths, &folder, &plugins);
            (skills, plugins, agents)
        };
        let Ok((skills, plugins, agents)) = tokio::task::spawn_blocking(read).await else {
            return;
        };
        self.outlet.send(Event::Extensions {
            work_dir,
            skills,
            plugins,
            agents,
            problem,
        });
    }

    /// O que a empresa definiu, que só o Claude Code sabe onde procurar.
    async fn company(&self) -> Value {
        let asked = self
            .link
            .sessions("resolveSettings", json!([{ "settingSources": [] }]));
        asked.await.unwrap_or_else(|error| {
            log(format!("configurações da empresa não informadas: {error:#}"));
            Value::Null
        })
    }

    async fn list_rules(&self, work_dir: String) {
        let company = self.company().await;
        let (paths, folder) = (self.paths.clone(), PathBuf::from(&work_dir));
        let read = move || rules::read(&paths, &folder, &company);
        if let Ok((book, problem)) = tokio::task::spawn_blocking(read).await {
            self.outlet.send(Event::Rules {
                work_dir,
                book,
                problem,
            });
        }
    }

    async fn list_old(&self) {
        let paths = self.paths.clone();
        let read = move || (migration::list(&paths), migration::keys(&paths));
        if let Ok((items, keys)) = tokio::task::spawn_blocking(read).await {
            self.outlet.send(Event::Old { items, keys });
        }
    }

    async fn list_memory(&self, work_dir: String) {
        let company = self.company().await;
        let (paths, folder) = (self.paths.clone(), PathBuf::from(&work_dir));
        let read = move || memory::read(&paths, &folder, &company);
        if let Ok(memory) = tokio::task::spawn_blocking(read).await {
            self.outlet.send(Event::Memory { work_dir, memory });
        }
    }

    async fn list_servers(&self, work_dir: &str) {
        let send = |servers: Vec<Server>, problem| {
            self.outlet.send(Event::Servers {
                work_dir: work_dir.to_owned(),
                servers,
                problem,
            });
        };
        let mut last = Vec::new();
        let watching = self.consult(work_dir, async |chat| {
            claude::watch_servers(chat, |servers| {
                if last != servers {
                    last.clone_from(&servers);
                    send(servers, None);
                }
            })
            .await
        });
        match watching.await {
            Ok(()) => {
                // Quem não respondeu até aqui não vai responder.
                for server in &mut last {
                    if server.stage == ServerStage::Connecting {
                        server.stage = ServerStage::Failed;
                        server.problem = Some("demorou demais para responder".to_owned());
                    }
                }
                send(last, None);
            }
            Err(error) => {
                log(format!("servidores não informados: {error:#}"));
                send(Vec::new(), Some(format!("{error:#}")));
            }
        }
    }

    /// Abre o Claude Code na pasta só para falar dos servidores.
    async fn consult<T>(
        &self,
        work_dir: &str,
        questions: impl AsyncFnOnce(&super::bridge::Chat) -> Result<T>,
    ) -> Result<T> {
        let account = config::load(&self.paths.providers)?;
        let outside = std::env::temp_dir();
        let folder = Some(Path::new(work_dir)).filter(|folder| !work_dir.is_empty() && folder.is_dir());
        let folder = folder.unwrap_or(&outside);
        claude::with_servers(&account, &self.paths, folder, &self.link, questions).await
    }

    async fn search(&self, query: String) {
        let found = async { self.shelves.read(&self.cli("")?).await }.await;
        let event = match found {
            Ok(shelves) => {
                let (items, total) = shelves.find(&query);
                Event::Store {
                    query,
                    items,
                    total,
                    stores: shelves.stores(),
                    problem: None,
                }
            }
            Err(error) => Event::Store {
                query,
                items: Vec::new(),
                total: 0,
                stores: Vec::new(),
                problem: Some(format!("{error:#}")),
            },
        };
        self.outlet.send(event);
    }

    // Mudanças

    /// As conversas leem tudo isto ao abrir: as paradas são fechadas, e as que respondem, refeitas
    /// quando terminarem.
    async fn renew(&self) {
        let (done, renewed) = oneshot::channel();
        if self.jobs.send(Job::Renew(done)).is_ok() {
            _ = renewed.await;
        }
    }

    async fn extend(&self, change: Extension, work_dir: String) {
        let item = change.item();
        let subject = change.subject();
        if subject == Subject::Claude {
            return self.tend(change).await;
        }
        let result = if let Extension::Login(name) = &change {
            // Sem a vez das mudanças: pode levar minutos.
            async { self.cli(&work_dir)?.login(name).await }
                .await
                .map(|()| None)
        } else {
            let _turn = self.changing.lock().await;
            if matches!(
                change,
                Extension::RemoveSkill(_) | Extension::UpdatePlugin { .. } | Extension::RemovePlugin { .. }
            ) {
                // Para soltarem os arquivos que vão sair.
                self.renew().await;
            }
            let folder = Path::new(&work_dir);
            let before = trust::check(&self.paths, folder);
            let own = match &change {
                Extension::Plugin { id, .. } => vec![id.clone()],
                Extension::SaveRules { rules, .. } => rules.iter().map(|rule| rule.text.clone()).collect(),
                _ => Vec::new(),
            };
            let changed = self.change(change, &work_dir).await;
            if !work_dir.is_empty()
                && let Err(error) = trust::keep(&self.paths, folder, &before, &own)
            {
                log(format!("{error:#}"));
            }
            changed
        };
        if !matches!(subject, Subject::Stores | Subject::Old) {
            self.renew().await;
        }
        // A lista vem antes do fim: quando a tela souber que acabou, já tem o que mostrar.
        match subject {
            Subject::Extensions => {
                self.stop("extensions");
                self.list().await;
            }
            Subject::Rules => {
                self.stop("rules");
                self.list_rules(work_dir).await;
            }
            Subject::Memory => {
                self.stop("memory");
                self.list_memory(work_dir).await;
            }
            // A tela pede a lista de novo.
            Subject::Servers | Subject::Stores => {}
            Subject::Old => self.list_old().await,
            Subject::Claude => {}
        }
        let (news, problem) = match result {
            Ok(news) => (news, None),
            Err(error) => (None, Some(format!("{error:#}"))),
        };
        self.outlet.send(Event::Extended { item, problem, news });
    }

    /// O próprio Claude Code e a conta. A tela verifica de novo depois.
    async fn tend(&self, change: Extension) {
        let item = change.item();
        if change == Extension::UpdateClaude {
            // Para soltarem o programa que vai ser trocado.
            self.renew().await;
        }
        let result = match change {
            Extension::InstallClaude => setup::install(&self.paths).await.map(|()| None),
            Extension::UpdateClaude => setup::update(&self.paths).await.map(Some),
            Extension::SignIn(way) => setup::sign_in(&self.paths, way).await.map(|()| None),
            _ => setup::sign_out(&self.paths).await.map(|()| None),
        };
        self.renew().await;
        let (news, problem) = match result {
            Ok(news) => (news, None),
            Err(error) => (None, Some(format!("{error:#}"))),
        };
        self.outlet.send(Event::Extended { item, problem, news });
    }

    /// Devolve o que dizer ao usuário, se a tela não o mostra.
    async fn change(&self, change: Extension, work_dir: &str) -> Result<Option<String>> {
        let folder = PathBuf::from(work_dir);
        match change {
            Extension::Skill { id, source, usage } => {
                self.write(move |paths| skills::set_use(paths, &folder, &id, source, usage))
                    .await?;
            }
            Extension::RemoveSkill(id) => self.write(move |paths| skills::remove_skill(paths, &id)).await?,
            Extension::RemoveAgent(file) => {
                self.write(move |paths| skills::remove_agent(paths, &folder, &file))
                    .await?;
            }
            Extension::Plugin { id, scope, on } => {
                let cli = self.cli_to_change(work_dir, scope)?;
                plugins::switch(&cli, &id, scope, on).await?;
            }
            Extension::InstallPlugin(id) => {
                plugins::install(&self.cli("")?, &id).await?;
                self.shelves.mark(&id, true);
            }
            Extension::UpdatePlugin { id, scope } => {
                let cli = self.cli_to_change(work_dir, scope)?;
                let version = plugins::update(&cli, &id, scope).await?;
                self.shelves.forget();
                return Ok(Some(match version {
                    Some(version) => format!("Atualizado para a versão {version}"),
                    None => "Já é a versão mais recente".to_owned(),
                }));
            }
            Extension::RemovePlugin { id, scope } if id.ends_with(plugins::LOOSE) => {
                ensure!(scope == Scope::User, "este plugin não foi adicionado por você");
                self.write(move |paths| plugins::remove_loose(paths, &id)).await?;
            }
            Extension::RemovePlugin { id, scope } => {
                plugins::remove(&self.cli_to_change(work_dir, scope)?, &id, scope).await?;
                self.shelves.mark(&id, false);
            }
            Extension::AddStore(source) => {
                self.shelves.forget();
                plugins::add_store(&self.cli("")?, &source).await?;
            }
            Extension::UpdateStore(name) => {
                self.shelves.forget();
                plugins::update_store(&self.cli("")?, &name).await?;
                return Ok(Some("A lista da loja está em dia".to_owned()));
            }
            Extension::RemoveStore(name) => {
                self.shelves.forget();
                plugins::remove_store(&self.cli("")?, &name).await?;
            }
            Extension::Server { name, on } => {
                ensure!(folder.is_dir(), "escolha antes uma pasta");
                self.call(work_dir, "toggleServer", json!([name, on])).await?;
            }
            Extension::RemoveServer { name, scope } => {
                let cli = self.cli_to_change(work_dir, scope)?;
                servers::remove(&cli, &name, scope).await?;
            }
            Extension::Reconnect(name) => {
                self.call(work_dir, "reconnectServer", json!([name])).await?;
            }
            Extension::SaveRules { rules, old } => {
                self.write(move |paths| rules::save(paths, &folder, &rules, old.as_ref()))
                    .await?;
            }
            Extension::RemoveRule(rule) => {
                self.write(move |paths| rules::remove(paths, &folder, &rule))
                    .await?;
            }
            Extension::AddFolder(extra) => {
                self.write(move |paths| rules::add_folder(paths, &folder, &extra))
                    .await?;
            }
            Extension::RemoveFolder(extra) => {
                self.write(move |paths| rules::remove_folder(paths, &folder, &extra))
                    .await?;
            }
            Extension::RemoveMemory(file) => {
                let company = self.company().await;
                self.write(move |paths| memory::remove(paths, &folder, &company, &file))
                    .await?;
            }
            Extension::Notes(on) => self.write(move |paths| memory::set_notes(paths, on)).await?,
            Extension::BringOld(items) => {
                let brought = self.bring_old(&items).await;
                // O que já foi levado muda na lista, mesmo que o resto não tenha dado certo.
                self.list_old().await;
                return brought.map(Some);
            }
            Extension::EraseOldKeys => {
                self.write(migration::erase_keys).await?;
                return Ok(Some("As chaves antigas foram apagadas".to_owned()));
            }
            Extension::ServerSaved(_)
            | Extension::Login(_)
            | Extension::MemorySaved(_)
            | Extension::InstallClaude
            | Extension::UpdateClaude
            | Extension::SignIn(_)
            | Extension::SignOut => {}
        }
        Ok(None)
    }

    async fn write(&self, work: impl FnOnce(&Paths) -> Result<()> + Send + 'static) -> Result<()> {
        let paths = self.paths.clone();
        tokio::task::spawn_blocking(move || work(&paths)).await?
    }

    /// Um que falhe não impede os outros.
    async fn bring_old(&self, items: &[OldId]) -> Result<String> {
        let cli = self.cli("")?;
        let mut problems = Vec::new();
        for item in items {
            if let Err(error) = migration::bring(&self.paths, &cli, item).await {
                problems.push(format!("{}: {error:#}", item.id));
            }
        }
        let done = items.len() - problems.len();
        ensure!(
            problems.is_empty(),
            "{done} de {} foram copiados. {}",
            items.len(),
            problems.join("; ")
        );
        Ok(match done {
            1 => "Um item foi copiado para o Claude Code".to_owned(),
            done => format!("{done} itens foram copiados para o Claude Code"),
        })
    }

    async fn call(&self, work_dir: &str, method: &str, args: Value) -> Result<()> {
        let called = self.consult(work_dir, async |chat| chat.call(method, args).await);
        called.await.map(|_| ())
    }

    async fn install(&self, ticket: u64, work_dir: String) {
        let staged = lock(&self.adding)
            .as_mut()
            .filter(|adding| adding.ticket == ticket)
            .and_then(|adding| adding.staged.take());
        let installed = async {
            let staged = staged.context("o que foi mostrado não está mais aqui; procure de novo")?;
            let _turn = self.changing.lock().await;
            self.renew().await;
            self.write(move |paths| incoming::install(paths, &staged)).await
        };
        let problem = problem(installed.await);
        self.renew().await;
        *lock(&self.folder) = work_dir;
        self.stop("extensions");
        self.list().await;
        self.outlet.send(Event::Installed { ticket, problem });
    }
}
