//! Skills, plugins, agentes e servidores MCP: o que os Ajustes mostram do Claude Code e o que o
//! usuário muda ali.

use super::draft::Cited;
use super::old::Old;
use super::places::folder_key;
use super::{Commands, Dialog, Page, State, same_folder};
use crate::agent::servers::ServerForm;
use crate::protocol::{
    AgentFile, AgentItem, Catalog, Command, Event, Extension, FolderTrust, Memory, Plugin, RuleBook, Scope,
    Server, ServerStage, Skill, SkillSource, SkillUse, Store, StoreItem, Subject,
};
use std::collections::HashMap;

/// Onde se procuram plugins para instalar.
#[derive(Default)]
pub struct Shop {
    pub query: String,
    pub items: Vec<StoreItem>,
    pub total: usize,
    pub stores: Vec<Store>,
    /// Esperando a resposta.
    pub searching: bool,
    pub problem: Option<String>,
}

#[derive(Default)]
pub struct Extensions {
    pub skills: Vec<Skill>,
    pub plugins: Vec<Plugin>,
    pub agents: Vec<AgentFile>,
    /// A primeira lista ainda não chegou.
    pub listing: bool,
    /// Por que faltam os plugins.
    pub problem: Option<String>,
    pub servers: Vec<Server>,
    pub linking: bool,
    pub servers_problem: Option<String>,
    pub book: RuleBook,
    /// O que não pôde ser lido das regras.
    pub book_problem: Option<String>,
    pub memory: Memory,
    /// O que uma versão 1.x deixou.
    pub old: Old,
    /// As regras ou os textos ainda não chegaram.
    pub reading: bool,
    pub shop: Shop,
    /// Mudanças em andamento, pelo item (`Extension::item`).
    working: HashMap<String, Extension>,
    /// A última que não deu certo em cada item.
    troubles: HashMap<String, String>,
    /// O servidor que está sendo gravado. Pode ter uma chave.
    pub saving: Option<ServerForm>,
}

impl Extensions {
    pub fn working(&self, item: &str) -> Option<&Extension> {
        self.working.get(item)
    }

    pub fn is_changing(&self, subject: Subject) -> bool {
        self.working.values().any(|change| change.subject() == subject)
    }

    /// O que não deu certo em itens que podem já não estar na lista.
    pub fn troubles(&self, about: &str) -> Vec<&str> {
        let about = self.troubles.iter().filter(|(item, _)| item.starts_with(about));
        about.map(|(_, trouble)| trouble.as_str()).collect()
    }

    pub fn trouble(&self, item: &str) -> Option<&str> {
        self.troubles.get(item).map(String::as_str)
    }
}

/// Grupos de uma lista, pela origem: os do usuário, os do projeto e os de cada plugin, com o nome
/// dele.
fn groups<'a, T>(
    items: &'a [T],
    own: &'a str,
    origin: impl Fn(&'a T) -> (SkillSource, Option<&'a str>),
) -> Vec<(&'a str, Vec<&'a T>)> {
    let mut groups: Vec<(&str, Vec<&T>)> = Vec::new();
    for item in items {
        let name = match origin(item) {
            (SkillSource::User, _) => own,
            (SkillSource::Project, _) => "Do projeto",
            (SkillSource::Plugin, plugin) => plugin.unwrap_or("De um plugin"),
        };
        match groups.iter_mut().find(|(known, _)| *known == name) {
            Some((_, group)) => group.push(item),
            None => groups.push((name, vec![item])),
        }
    }
    groups
}

impl State {
    pub fn skill_groups(&self) -> Vec<(&str, Vec<&Skill>)> {
        groups(&self.extensions.skills, "Suas", |skill| {
            (skill.source, skill.plugin.as_deref())
        })
    }

    pub fn agent_groups(&self) -> Vec<(&str, Vec<&AgentFile>)> {
        groups(&self.extensions.agents, "Seus", |agent| {
            (agent.source, agent.plugin.as_deref())
        })
    }

    /// Os que já vêm com o Claude Code e não têm um arquivo.
    pub fn builtin_agents(&self) -> Vec<&AgentItem> {
        let catalog = self.catalogs.get(&folder_key(&self.work_dir));
        let all = catalog
            .and_then(Option::as_ref)
            .map_or(&[][..], |catalog| &catalog.agents);
        let known = |name: &str| self.extensions.agents.iter().any(|agent| agent.name == name);
        // Os de um plugin têm o nome dele antes.
        let own = |agent: &&AgentItem| !agent.name.contains(':') && !known(&agent.name);
        all.iter().filter(own).collect()
    }

    /// O que uma página dos Ajustes pede ao aparecer.
    pub(super) fn list_extensions(&mut self) -> Commands {
        self.extensions.troubles.clear();
        let work_dir = self.work_dir.clone();
        match self.page {
            Page::Servers => {
                self.extensions.linking = true;
                vec![Command::ListServers { work_dir }]
            }
            Page::Rules => {
                self.extensions.reading = true;
                vec![Command::ListRules { work_dir }]
            }
            Page::Memory => {
                self.extensions.reading = true;
                vec![Command::ListMemory { work_dir }]
            }
            Page::Store => self.search_store(self.extensions.shop.query.clone()),
            _ => {
                self.extensions.listing = true;
                vec![Command::ListExtensions { work_dir }]
            }
        }
    }

    /// O que valia na pasta de antes não vale na próxima.
    pub(super) fn leave_folder(&mut self) {
        let extensions = &mut self.extensions;
        extensions.skills.clear();
        extensions.agents.clear();
        extensions.servers.clear();
        extensions.book = RuleBook::default();
        extensions.memory = Memory::default();
    }

    pub fn search_store(&mut self, query: String) -> Commands {
        let shop = &mut self.extensions.shop;
        shop.query.clone_from(&query);
        shop.searching = true;
        vec![Command::SearchStore { query }]
    }

    pub fn extend(&mut self, change: Extension) -> Commands {
        let item = change.item();
        // Um clique a mais não repete.
        if self.extensions.working.contains_key(&item) {
            return Vec::new();
        }
        self.extensions.troubles.remove(&item);
        if matches!(change.subject(), Subject::Rules | Subject::Memory) {
            // Estas seções mostram os problemas juntos, no alto: os de antes já foram vistos.
            let old = ["rule:", "folder:", "memory:", "notes:"];
            let troubles = &mut self.extensions.troubles;
            troubles.retain(|item, _| !old.iter().any(|start| item.starts_with(start)));
        }
        self.extensions.working.insert(item, change.clone());
        vec![Command::Extend {
            change,
            work_dir: self.work_dir.clone(),
        }]
    }

    pub fn set_skill(&mut self, id: &str, source: SkillSource, usage: SkillUse) -> Commands {
        let id = id.to_owned();
        self.extend(Extension::Skill { id, source, usage })
    }

    /// O botão também avisa quando foi o app que mudou o valor dele: só vale o que é diferente.
    pub fn set_plugin(&mut self, id: &str, scope: Scope, on: bool) -> Commands {
        let mut plugins = self.extensions.plugins.iter_mut();
        let found = plugins.find(|plugin| plugin.id == id && plugin.scope == scope && plugin.on != on);
        let Some(plugin) = found else {
            return Vec::new();
        };
        plugin.on = on;
        let id = id.to_owned();
        self.extend(Extension::Plugin { id, scope, on })
    }

    pub fn set_server(&mut self, name: &str, on: bool) -> Commands {
        let mut servers = self.extensions.servers.iter_mut();
        let found = servers.find(|server| server.name == name && (server.stage != ServerStage::Off) != on);
        let Some(server) = found else {
            return Vec::new();
        };
        server.stage = if on {
            ServerStage::Connecting
        } else {
            ServerStage::Off
        };
        let name = name.to_owned();
        self.extend(Extension::Server { name, on })
    }

    /// Desiste de esperar o login.
    pub fn stop_login(&mut self, name: &str) -> Commands {
        let item = Extension::Login(name.to_owned()).item();
        vec![Command::StopExtending { item }]
    }

    /// Mostra o que um plugin traz.
    pub fn view_plugin(&mut self, id: &str, scope: Scope) {
        let mut plugins = self.extensions.plugins.iter();
        if let Some(plugin) = plugins.find(|plugin| plugin.id == id && plugin.scope == scope) {
            self.dialog = Some(Dialog::Plugin {
                plugin: plugin.clone(),
                arrived: false,
            });
        }
    }

    /// Formulário de um servidor novo.
    pub fn new_server(&mut self) {
        self.dialog = Some(Dialog::Server(ServerForm::new(
            &self.work_dir,
            self.server_names(None),
        )));
    }

    /// Os que o usuário adicionou, menos o que ele está mudando.
    pub fn server_names(&self, except: Option<&str>) -> Vec<String> {
        let servers = self.extensions.servers.iter();
        let own = servers.filter(|server| matches!(server.scope, Scope::User | Scope::Local));
        let names = own.map(|server| server.name.clone());
        names.filter(|name| Some(name.as_str()) != except).collect()
    }

    /// O usuário confia na pasta das próximas conversas, e dá para guardar algo só para ela.
    pub fn trusts_work_dir(&self) -> bool {
        let trust = self.trusts.get(&folder_key(&self.work_dir));
        !self.work_dir.is_empty() && trust.is_some_and(|trust| trust.trusted == Some(true))
    }

    /// Depois de gravar um servidor. Se não deu certo, o formulário volta como estava.
    pub fn server_saved(&mut self, problem: Option<String>) -> Commands {
        let Some(form) = self.extensions.saving.take() else {
            return Vec::new();
        };
        if problem.is_some() {
            self.error = problem;
            self.dialog = Some(Dialog::Server(form));
            return Vec::new();
        }
        self.extend(Extension::ServerSaved(form.name.trim().to_owned()))
    }

    /// Os comandos e os agentes que cada pasta oferece já são outros.
    pub fn catalogs_changed(&mut self) {
        self.catalogs.clear();
    }

    pub(super) fn extensions_event(&mut self, event: Event) -> Commands {
        let extensions = &mut self.extensions;
        match event {
            Event::Extensions {
                work_dir,
                skills,
                plugins,
                agents,
                problem,
            } if same_folder(&work_dir, &self.work_dir) => {
                extensions.listing = false;
                extensions.skills = skills;
                extensions.agents = agents;
                if problem.is_none() {
                    extensions.plugins = plugins;
                }
                extensions.problem = problem;
            }
            Event::Servers {
                work_dir,
                servers,
                problem,
            } if same_folder(&work_dir, &self.work_dir) => {
                extensions.linking = false;
                if problem.is_none() {
                    extensions.servers = servers;
                }
                extensions.servers_problem = problem;
            }
            Event::Rules {
                work_dir,
                book,
                problem,
            } if same_folder(&work_dir, &self.work_dir) => {
                extensions.reading = false;
                extensions.book = book;
                extensions.book_problem = problem;
            }
            Event::Old { items, keys } => extensions.old.set(items, keys),
            Event::Memory { work_dir, memory } if same_folder(&work_dir, &self.work_dir) => {
                extensions.reading = false;
                extensions.memory = memory;
            }
            Event::Store {
                query,
                items,
                total,
                stores,
                problem,
            } if query == extensions.shop.query => {
                extensions.shop = Shop {
                    query,
                    items,
                    total,
                    stores,
                    searching: false,
                    problem,
                };
            }
            Event::Extended { item, problem, news } => return self.extended(&item, problem, news),
            _ => {}
        }
        Vec::new()
    }

    fn extended(&mut self, item: &str, problem: Option<String>, news: Option<String>) -> Commands {
        let Some(change) = self.extensions.working.remove(item) else {
            return Vec::new();
        };
        let subject = change.subject();
        if let Some(problem) = problem {
            self.extensions.troubles.insert(item.to_owned(), problem);
            // O botão já mostrava o que se pediu.
            let work_dir = self.work_dir.clone();
            return match subject {
                Subject::Servers if self.page == Page::Servers => vec![Command::ListServers { work_dir }],
                Subject::Memory if self.page == Page::Memory => vec![Command::ListMemory { work_dir }],
                _ => Vec::new(),
            };
        }
        if subject == Subject::Claude {
            let commands = self.check_account();
            self.done = news;
            return commands;
        }
        if let Some(news) = news {
            self.done = Some(news);
        }
        if matches!(subject, Subject::Extensions | Subject::Servers) {
            self.catalogs_changed();
        }
        match change {
            Extension::InstallPlugin(id) => {
                let mut items = self.extensions.shop.items.iter_mut();
                if let Some(item) = items.find(|item| item.id == id) {
                    item.installed = true;
                }
                let mut plugins = self.extensions.plugins.iter();
                let plugin = plugins.find(|plugin| plugin.id == id && plugin.scope == Scope::User);
                let shown = matches!(self.page, Page::Store | Page::Plugins) && self.dialog.is_none();
                match plugin.cloned() {
                    Some(plugin) if shown => {
                        self.dialog = Some(Dialog::Plugin {
                            plugin,
                            arrived: true,
                        });
                    }
                    _ => {
                        let name = id.split('@').next().unwrap_or(&id);
                        self.done = Some(format!("O plugin {name} foi instalado e está desligado"));
                    }
                }
            }
            Extension::RemovePlugin { id, .. } => {
                let mut items = self.extensions.shop.items.iter_mut();
                if let Some(item) = items.find(|item| item.id == id) {
                    item.installed = false;
                }
            }
            Extension::RemoveServer { name, scope } => {
                let servers = &mut self.extensions.servers;
                servers.retain(|server| server.name != name || server.scope != scope);
            }
            _ => {}
        }
        let asks = match self.page {
            Page::Servers => subject == Subject::Servers,
            Page::Store => subject == Subject::Stores,
            _ => false,
        };
        let mut commands = if asks { self.list_extensions() } else { Vec::new() };
        commands.extend(self.check_catalog());
        commands
    }

    /// A pasta da tela atual: a da conversa aberta ou a das próximas.
    pub fn folder(&self) -> Option<&FolderTrust> {
        let folder = match &self.page {
            Page::Conversation(_) => {
                let item = &self.current()?.item;
                (!item.old && !item.outside).then_some(&item.work_dir)?
            }
            Page::New
            | Page::Skills
            | Page::Plugins
            | Page::Agents
            | Page::Servers
            | Page::Rules
            | Page::Memory => &self.work_dir,
            _ => return None,
        };
        self.trusts.get(&folder_key(folder))
    }

    /// A pasta, se o usuário ainda não disse se confia nela. No primeiro uso, vem antes o que falta.
    pub fn unanswered_folder(&self) -> Option<&FolderTrust> {
        if self.page == Page::New && self.lacking().is_some() {
            return None;
        }
        self.folder().filter(|folder| folder.trusted.is_none())
    }

    pub(super) fn set_trust(&mut self, trust: FolderTrust) -> Commands {
        let key = folder_key(&trust.folder);
        let before = self.trusts.insert(key, trust.clone());
        let changed = before.is_some_and(|before| before.trusted != trust.trusted);
        if changed {
            // O que vem nela aparece ou some.
            self.catalogs.remove(&folder_key(&trust.folder));
        }
        let mut commands = self.check_catalog();
        let lists = matches!(
            self.page,
            Page::Skills | Page::Plugins | Page::Agents | Page::Servers | Page::Rules | Page::Memory
        );
        if changed && lists && same_folder(&trust.folder, &self.work_dir) {
            commands.extend(self.list_extensions());
        }
        commands
    }

    /// A pasta da tela: a da conversa ou a da próxima.
    pub fn folder_here(&self) -> &str {
        self.current()
            .map_or(&self.work_dir, |current| &current.item.work_dir)
    }

    /// O que o Claude Code oferece nela; nada, enquanto ele não responde.
    pub fn catalog(&self) -> Option<&Catalog> {
        self.catalogs.get(&folder_key(self.folder_here()))?.as_ref()
    }

    /// Pergunta o que a pasta da tela oferece, uma vez só.
    pub(super) fn check_catalog(&mut self) -> Commands {
        let work_dir = self.folder_here().to_owned();
        let key = folder_key(&work_dir);
        if work_dir.is_empty() || !self.has_box() || self.catalogs.contains_key(&key) {
            return Vec::new();
        }
        self.catalogs.insert(key, None);
        vec![Command::ListCatalog { work_dir }]
    }

    pub(super) fn set_catalog(&mut self, work_dir: &str, catalog: Option<Catalog>) {
        let key = folder_key(work_dir);
        match catalog {
            Some(catalog) => _ = self.catalogs.insert(key, Some(catalog)),
            // Pergunta de novo quando precisar.
            None if self.catalogs.get(&key).is_some_and(Option::is_none) => _ = self.catalogs.remove(&key),
            None => {}
        }
        self.look_again();
    }

    /// Os arquivos da pasta da tela.
    pub(super) fn files_here(&self) -> &[Cited] {
        let here = |(folder, _): &&(String, Vec<Cited>)| same_folder(folder, self.folder_here());
        self.files.as_ref().filter(here).map_or(&[], |(_, files)| files)
    }

    pub fn trust(&mut self, trusted: bool) -> Commands {
        let Some(work_dir) = self.folder().map(|folder| folder.folder.clone()) else {
            return Vec::new();
        };
        vec![Command::TrustFolder { work_dir, trusted }]
    }
}
