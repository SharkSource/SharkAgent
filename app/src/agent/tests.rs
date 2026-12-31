//! Testes do agente inteiro, pela ponte de verdade e um Agent SDK de mentira
//! (`bridge/test/fake-sdk.mjs`). O GitHub e o servidor MCP também são falsos, por HTTP.

use super::config::{self, Account, Paths};
use super::servers::{self, ServerForm};
use super::source::GitHub;
use super::{Agent, events::uuid, spawn};
use crate::protocol::{
    self, AgentFile, Answer, Answers, BackFiles, Call, Catalog, Command, ConversationItem, Display, Effect,
    Event, Extension, ExtraFolder, FolderTrust, HistoryEntry, ItemChange, Login, Memory, MemoryKind, Mode,
    Offer, Origin, PLAN, PageAsk, PageReply, PageState, PageTrouble, Place, Plugin, QUESTIONS, ReviewItem,
    Rule, RuleBook, Scope, Server, ServerStage, Setup, Skill, SkillSource, SkillUse, Source, Step, Task,
    TaskStage, Terms, Tune, Way,
};
use serde_json::{Value, json};
use std::collections::BTreeMap;
use std::io::{BufRead, BufReader, Read, Write};
use std::net::{TcpListener, TcpStream};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::Duration;

const API_KEY: &str = "sk-teste-0123456789abcdef";
const TIMEOUT: Duration = Duration::from_secs(20);

/// O repositório "dono/repo" de um GitHub falso: os arquivos dele e os que foram baixados.
#[derive(Clone, Default)]
struct Hub(Arc<Mutex<HubFiles>>);

#[derive(Default)]
struct HubFiles {
    published: Vec<(String, String)>,
    downloaded: Vec<String>,
}

impl Hub {
    fn publish(&self, files: &[(&str, &str)]) {
        let files = files.iter().map(|(path, text)| ((*path).into(), (*text).into()));
        self.0.lock().unwrap().published = files.collect();
    }

    fn downloaded(&self) -> Vec<String> {
        std::mem::take(&mut self.0.lock().unwrap().downloaded)
    }

    fn answer(&self, path: &str) -> Option<String> {
        let mut hub = self.0.lock().unwrap();
        if path == "/hub/repos/dono/repo/commits/HEAD" {
            return Some(json!({ "sha": "abc" }).to_string());
        }
        if path == "/hub/repos/dono/repo/git/trees/abc?recursive=1" {
            let files = hub.published.iter().map(|(path, text)| {
                let mode = if path.ends_with("atalho") {
                    "120000"
                } else {
                    "100644"
                };
                json!({ "path": path, "type": "blob", "mode": mode, "size": text.len() })
            });
            let tree: Vec<_> = files.collect();
            return Some(json!({ "tree": tree, "truncated": false }).to_string());
        }
        let path = path.strip_prefix("/raw/dono/repo/abc/")?.replace("%20", " ");
        let text = hub.published.iter().find(|(name, _)| *name == path)?.1.clone();
        hub.downloaded.push(path);
        Some(text)
    }
}

struct Fixture {
    root: PathBuf,
    work_dir: PathBuf,
    agent: Option<Agent>,
    /// Endereço do servidor falso.
    url: String,
    hub: Hub,
    github: GitHub,
    session: String,
    /// As conversas começadas por este teste.
    made: Vec<String>,
    seen: Vec<Event>,
    /// Usa o Claude Code instalado, e não o de mentira.
    real: bool,
}

impl Drop for Fixture {
    fn drop(&mut self) {
        _ = std::fs::remove_dir_all(&self.root);
    }
}

impl Fixture {
    fn new() -> Self {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let server = format!("http://{}", listener.local_addr().unwrap());
        let hub = Hub::default();
        let github = GitHub {
            api: format!("{server}/hub"),
            raw: format!("{server}/raw"),
        };
        let files = hub.clone();
        std::thread::spawn(move || {
            for stream in listener.incoming().flatten() {
                let files = files.clone();
                std::thread::spawn(move || serve(stream, &files));
            }
        });

        let root = std::env::temp_dir().join(format!("sharkagent-{}", uuid()));
        let work_dir = root.join("trabalho");
        std::fs::create_dir_all(&work_dir).unwrap();
        // Como o de uma versão 1.x, que tinha outros provedores.
        let providers = json!({ "providers": [
            { "id": "openai", "type": "openai", "name": "OpenAI", "apiKey": API_KEY },
            { "id": "local", "type": "openai-compatible", "baseUrl": "http://localhost:1/v1", "models": ["x"] },
            { "id": "claude", "type": "claude-code" },
        ]});
        std::fs::write(root.join("providers.json"), format!("\u{FEFF}{providers}")).unwrap();
        super::bridge::fake(&root.join("bridge"));
        let mut paths = paths(&root);
        paths.github = github.clone();
        let agent = Some(spawn(paths).unwrap());
        Self {
            hub,
            github,
            root,
            work_dir,
            agent,
            url: format!("{server}/mcp"),
            session: String::new(),
            made: Vec::new(),
            seen: Vec::new(),
            real: false,
        }
    }

    /// O mesmo, com o Claude Code instalado. O SDK de verdade fica guardado entre os testes.
    async fn real(model: &str) -> Self {
        let mut fixture = Self::new();
        fixture.real = true;
        let file = json!({ "providers": [{ "id": "claude", "type": "claude-code", "models": [model] }] });
        std::fs::write(fixture.root.join("providers.json"), file.to_string()).unwrap();
        fixture.restart().await;
        fixture
    }

    /// Uma conversa com o Claude, pela ponte de verdade e um SDK de mentira.
    async fn started() -> Self {
        let mut fixture = Self::new();
        fixture.start("fake-a").await;
        fixture
    }

    async fn start(&mut self, model: &str) {
        self.request_session(model);
        self.session = self
            .until(|event| match event {
                Event::Session { session_id, .. } => Some(session_id.clone()),
                _ => None,
            })
            .await;
        self.made.push(self.session.clone());
    }

    fn request_session(&self, model: &str) {
        self.send(Command::StartSession {
            model: model.into(),
            work_dir: self.work_dir.display().to_string(),
            effort: Some("low".into()),
            mode: Mode::Manual,
            style: None,
            fast: false,
            apart: false,
        });
    }

    /// Envia uma mensagem e devolve a resposta inteira.
    async fn reply(&mut self, message: &str) -> String {
        self.seen.clear();
        self.say(message);
        assert!(self.turn_end().await, "{:#?}", self.seen);
        self.texts().concat()
    }

    /// As opções com que o Claude Code foi aberto.
    async fn options(&mut self) -> Value {
        serde_json::from_str(&self.reply("opcoes").await).unwrap()
    }

    /// Espera o começo de uma resposta que não termina sozinha.
    async fn begin(&mut self) {
        self.say("demora");
        self.until(|event| matches!(event, Event::TextDelta { .. }).then_some(()))
            .await;
    }

    fn turn_ends(&self) -> usize {
        let ends = self.seen.iter();
        ends.filter(|event| matches!(event, Event::TurnEnd { .. }))
            .count()
    }

    fn errors(&self) -> usize {
        let errors = self.seen.iter();
        errors
            .filter(|event| matches!(event, Event::Error { .. }))
            .count()
    }

    fn send(&self, command: Command) {
        self.agent.as_ref().unwrap().tx.send(command).unwrap();
    }

    /// Devolve o identificador da mensagem.
    fn say(&self, text: &str) -> String {
        self.say_with(text, &[])
    }

    fn say_with(&self, text: &str, files: &[&Path]) -> String {
        let id = uuid();
        self.send(Command::UserMessage {
            session_id: self.session.clone(),
            id: id.clone(),
            text: text.into(),
            files: files.iter().map(|file| file.display().to_string()).collect(),
        });
        id
    }

    /// Espera um evento e, até lá, permite tudo o que for pedido.
    async fn allowing<T>(&mut self, mut wanted: impl FnMut(&Event) -> Option<T>) -> T {
        loop {
            let found = self
                .until(|event| match event {
                    Event::PermissionRequest { id, .. } => Some(Err(id.clone())),
                    other => wanted(other).map(Ok),
                })
                .await;
            match found {
                Ok(found) => return found,
                Err(id) => self.send(Command::PermissionResponse {
                    session_id: self.session.clone(),
                    id,
                    answer: Answer::Allow,
                }),
            }
        }
    }

    /// Espera o Claude começar a ler uma mensagem ou, sem nenhuma, a responder sozinho.
    async fn reading(&mut self, wanted: Option<&str>) {
        self.until(|event| match event {
            Event::Reading { id, .. } if id.as_deref() == wanted => Some(()),
            _ => None,
        })
        .await
    }

    async fn withdrawn(&mut self, wanted: &str) {
        self.until(|event| match event {
            Event::Withdrawn { id, .. } if id == wanted => Some(()),
            _ => None,
        })
        .await
    }

    /// Espera uma tarefa chegar a esta situação.
    async fn task(&mut self, name: &str, stage: TaskStage) -> Task {
        self.until(|event| match event {
            Event::Task { task, .. } if task.name == name && task.stage == stage => Some(task.clone()),
            _ => None,
        })
        .await
    }

    /// Espera um evento, pulando os outros.
    async fn until<T>(&mut self, mut pick: impl FnMut(&Event) -> Option<T>) -> T {
        let rx = &mut self.agent.as_mut().unwrap().rx;
        loop {
            let event = tokio::time::timeout(TIMEOUT, rx.recv()).await;
            let event = event.unwrap_or_else(|_| panic!("evento não chegou; recebidos: {:#?}", self.seen));
            let event = event.expect("o agente encerrou");
            let picked = pick(&event);
            // As conversas de verdade do usuário não aparecem nos erros dos testes.
            if !(self.real && matches!(event, Event::Conversations { .. })) {
                self.seen.push(event);
            }
            if let Some(picked) = picked {
                return picked;
            }
        }
    }

    async fn turn_end(&mut self) -> bool {
        self.until(|event| {
            if let Event::TurnEnd { ok, .. } = event {
                Some(*ok)
            } else {
                None
            }
        })
        .await
    }

    async fn error(&mut self) -> String {
        self.until(|event| {
            if let Event::Error { message, .. } | Event::StartFailed { message } = event {
                Some(message.clone())
            } else {
                None
            }
        })
        .await
    }

    async fn permission(&mut self) -> (String, String) {
        self.until(|event| match event {
            Event::PermissionRequest { id, tool, .. } => Some((id.clone(), tool.clone())),
            _ => None,
        })
        .await
    }

    async fn conversations(&mut self) -> Vec<ConversationItem> {
        self.until(|event| {
            if let Event::Conversations { items } = event {
                Some(items.clone())
            } else {
                None
            }
        })
        .await
    }

    async fn history(&mut self) -> Vec<HistoryEntry> {
        self.send(Command::OpenConversation {
            session_id: self.session.clone(),
        });
        self.until(|event| match event {
            Event::History {
                entries, busy: false, ..
            } => Some(entries.iter().cloned().map(unnamed).collect()),
            _ => None,
        })
        .await
    }

    /// Responde ao próximo pedido e devolve o que ele mostrou.
    async fn answer(&mut self, answer: Answer) -> (String, Value, Terms) {
        let (id, tool, input, terms) = self
            .until(|event| match event {
                Event::PermissionRequest {
                    id,
                    tool,
                    input,
                    terms,
                    ..
                } => Some((id.clone(), tool.clone(), input.clone(), terms.clone())),
                _ => None,
            })
            .await;
        self.send(Command::PermissionResponse {
            session_id: self.session.clone(),
            id,
            answer,
        });
        (tool, input, terms)
    }

    /// Espera a conversa passar para o modo.
    async fn mode(&mut self, mode: Mode) {
        self.until(|event| match event {
            Event::Status { status, .. } if status.mode == mode => Some(()),
            _ => None,
        })
        .await;
    }

    fn set_mode(&self, mode: Mode) {
        self.send(Command::SetMode {
            session_id: self.session.clone(),
            mode,
        });
    }

    /// Encerra e abre de novo, como quem reinicia o app.
    async fn restart(&mut self) {
        self.shut().await;
        let mut paths = paths(&self.root);
        paths.github = self.github.clone();
        if self.real {
            paths.program = None;
            paths.bridge = Path::new(env!("CARGO_MANIFEST_DIR")).join("target/real-bridge");
        }
        self.agent = Some(spawn(paths).unwrap());
    }

    async fn close(&mut self) {
        // O Claude Code de verdade guarda as conversas dos testes junto das do usuário.
        for id in std::mem::take(&mut self.made) {
            if !self.real {
                break;
            }
            self.send(Command::DeleteConversation {
                session_id: id.clone(),
            });
            while self
                .conversations()
                .await
                .iter()
                .any(|item| item.session_id == id)
            {}
        }
        self.shut().await;
    }

    async fn shut(&mut self) {
        let Some(agent) = self.agent.take() else {
            return;
        };
        let started = std::time::Instant::now();
        agent.handle.shutdown().await;
        assert!(
            started.elapsed() < Duration::from_secs(5),
            "o agente demorou a encerrar"
        );
    }

    fn interrupt(&self) {
        self.send(Command::Interrupt {
            session_id: self.session.clone(),
        });
    }

    /// De cada pedido de permissão encerrado, se foi negado.
    fn closed(&self) -> Vec<bool> {
        let closed = self.seen.iter().filter_map(|event| match event {
            Event::PermissionClosed { denied, .. } => Some(*denied),
            _ => None,
        });
        closed.collect()
    }

    fn texts(&self) -> Vec<&str> {
        let texts = self.seen.iter().filter_map(|event| match event {
            Event::TextDelta { text, .. } => Some(text.as_str()),
            _ => None,
        });
        texts.collect()
    }

    fn asked_permission(&self) -> bool {
        self.seen
            .iter()
            .any(|event| matches!(event, Event::PermissionRequest { .. }))
    }
}

fn paths(root: &Path) -> Paths {
    // Nunca lê as skills reais.
    let mut paths = Paths::new(root.join("providers.json"), root.join("claude"));
    let program = root.join("claude.cmd");
    let script = Path::new(env!("CARGO_MANIFEST_DIR")).join("../bridge/test/fake-claude.mjs");
    let line = format!(
        "@node \"{}\" \"{}\" %*\r\n",
        script.display(),
        root.join("claude").display()
    );
    std::fs::write(&program, line).unwrap();
    paths.program = Some(program);
    paths.window = true;
    paths
}

fn serve(stream: TcpStream, hub: &Hub) {
    let mut reader = BufReader::new(stream.try_clone().unwrap());
    let mut out = stream;
    let (mut first, mut length) = (String::new(), 0);
    loop {
        let mut line = String::new();
        if reader.read_line(&mut line).unwrap_or(0) == 0 {
            return;
        }
        if first.is_empty() {
            first.clone_from(&line);
        }
        if let Some((name, value)) = line.split_once(':')
            && name.eq_ignore_ascii_case("content-length")
        {
            length = value.trim().parse().unwrap();
        }
        if line == "\r\n" {
            break;
        }
    }
    if first.starts_with("GET /hub/") || first.starts_with("GET /raw/") {
        let answer = hub.answer(first.split(' ').nth(1).unwrap());
        let status = if answer.is_some() { 200 } else { 404 };
        return respond(&mut out, status, &answer.unwrap_or_default());
    }
    if first.starts_with("GET") {
        // O servidor MCP falso não envia nada por conta própria.
        return respond(&mut out, 405, "");
    }
    let mut body = vec![0; length];
    reader.read_exact(&mut body).unwrap();
    let body: Value = serde_json::from_slice(&body).unwrap();
    let (status, reply) = mcp(&body);
    respond(&mut out, status, &reply.to_string());
}

fn respond(out: &mut TcpStream, status: u16, body: &str) {
    _ = write!(
        out,
        "HTTP/1.1 {status} X\r\ncontent-type: application/json\r\ncontent-length: {}\r\nconnection: close\r\n\r\n{body}",
        body.len()
    );
}

#[tokio::test]
async fn describes_the_claude_account() {
    let mut fixture = Fixture::new();
    fixture.send(Command::CheckAccount);
    let account = |event: &Event| match event {
        Event::Account { account } => Some(account.clone()),
        _ => None,
    };
    let found = fixture.until(account).await;
    assert_eq!((found.has_key, &found.problem), (false, &None));
    // O padrão da conta aparece pelo nome verdadeiro, e só quem pensa tem esforço.
    let models = found.models.iter();
    let models: Vec<_> = models
        .map(|model| (model.name.as_str(), model.effort.as_deref()))
        .collect();
    assert_eq!(models, [("Falso A", Some("medium")), ("Falso B", None)]);

    config::save_key(
        &fixture.root.join("providers.json"),
        Some("sk-outra-chave-secreta"),
    )
    .unwrap();
    fixture.close().await;
    let mut paths = paths(&fixture.root);
    paths.program = Some("antigo".into());
    fixture.agent = Some(spawn(paths).unwrap());
    fixture.send(Command::CheckAccount);
    let found = fixture.until(account).await;
    assert!(found.has_key && found.models.is_empty());
    assert!(found.problem.unwrap().contains("claude update"));
    assert!(!format!("{:?}", fixture.seen).contains("sk-outra"));
    fixture.close().await;
}

impl Fixture {
    /// O que há e o que falta, pela última notícia antes da conta.
    async fn setup(&mut self) -> (Setup, protocol::Account) {
        self.send(Command::CheckAccount);
        let mut last = Setup::default();
        let account = self
            .until(|event| match event {
                Event::Setup { setup } => {
                    last = setup.clone();
                    None
                }
                Event::Account { account } => Some(account.clone()),
                _ => None,
            })
            .await;
        (last, account)
    }

    /// O que o Claude Code de mentira diz de si.
    fn pretend(&self, state: Value) {
        write(self.root.join("claude/fake.json"), &state.to_string());
    }
}

#[tokio::test]
async fn says_what_is_missing_and_fixes_it() {
    let mut fixture = Fixture::new();
    let login = Login {
        name: "ana@exemplo.test".into(),
        about: "Plano Pro".into(),
    };
    let (setup, account) = fixture.setup().await;
    assert!(setup.is_ready() && account.problem.is_none());
    assert_eq!(
        (setup.version.as_deref(), &setup.login),
        (Some("9.0.0"), &Some(login.clone()))
    );

    // Antigo demais: nem pergunta pela conta. Atualizado, volta a servir.
    fixture.pretend(json!({ "version": "2.0.0" }));
    let (setup, account) = fixture.setup().await;
    assert_eq!((setup.version.as_deref(), setup.outdated), (Some("2.0.0"), true));
    assert!(account.problem.unwrap().contains("Ajustes › Conta") && account.models.is_empty());
    let news = fixture.extend(Extension::UpdateClaude).await.unwrap();
    assert_eq!(
        news.as_deref(),
        Some("Claude Code atualizado para a versão 9.0.0")
    );
    let news = fixture.extend(Extension::UpdateClaude).await.unwrap();
    assert_eq!(news.as_deref(), Some("Já é a versão mais recente do Claude Code"));

    // Sair e entrar.
    assert_eq!(fixture.extend(Extension::SignOut).await, Ok(None));
    let (setup, account) = fixture.setup().await;
    assert_eq!((setup.login, setup.bridge), (None, Step::Ready));
    assert!(account.problem.unwrap().contains("sem uma conta"));
    let refused = fixture.extend(Extension::SignIn(Way::Console)).await.unwrap_err();
    assert!(refused.contains("Request was denied"), "{refused}");
    // Quem desiste no navegador não fica preso.
    let waiting = Extension::SignIn(Way::Company);
    let (item, work_dir) = (waiting.item(), String::new());
    fixture.send(Command::Extend {
        change: waiting,
        work_dir,
    });
    tokio::time::sleep(Duration::from_millis(300)).await;
    fixture.send(Command::StopExtending { item: item.clone() });
    let stopped = |event: &Event| {
        matches!(event, Event::Extended { item: about, problem: None, .. } if *about == item).then_some(())
    };
    fixture.until(stopped).await;
    assert_eq!(fixture.extend(Extension::SignIn(Way::Plan)).await, Ok(None));
    assert_eq!(fixture.setup().await.0.login, Some(login));

    // Uma chave dispensa a conta.
    fixture.pretend(json!({ "out": true }));
    config::save_key(&fixture.root.join("providers.json"), Some("sk-uma-chave-nova")).unwrap();
    let (setup, account) = fixture.setup().await;
    assert!(setup.is_ready() && setup.login.is_none() && account.has_key);
    fixture.close().await;
}

#[tokio::test]
async fn installs_claude_code_when_it_is_not_here() {
    let mut fixture = Fixture::new();
    fixture.close().await;
    let mut paths = paths(&fixture.root);
    let ready = fixture.root.join("claude.cmd");
    let (there, installer) = (
        fixture.root.join("novo/claude.cmd"),
        fixture.root.join("instala.cmd"),
    );
    std::fs::create_dir_all(there.parent().unwrap()).unwrap();
    paths.program = Some(there.clone());
    paths.installer = Some(installer.clone());
    fixture.agent = Some(spawn(paths).unwrap());
    let (setup, account) = fixture.setup().await;
    assert_eq!((setup.version, setup.bridge), (None, Step::Ready));
    assert!(account.problem.unwrap().contains("não foi encontrado"));

    write(
        installer.clone(),
        "@echo Checksum verification failed 1>&2\r\n@exit 1\r\n",
    );
    let failed = fixture.extend(Extension::InstallClaude).await.unwrap_err();
    assert!(
        failed.ends_with("falhou: Checksum verification failed"),
        "{failed}"
    );
    write(installer.clone(), "@exit 0\r\n");
    let failed = fixture.extend(Extension::InstallClaude).await.unwrap_err();
    assert!(failed.contains("não foi encontrado"), "{failed}");
    let copy = format!("@copy \"{}\" \"{}\" >nul\r\n", ready.display(), there.display());
    write(installer, &copy);
    assert_eq!(fixture.extend(Extension::InstallClaude).await, Ok(None));
    let (setup, account) = fixture.setup().await;
    assert!(setup.is_ready() && !account.models.is_empty());
    fixture.close().await;
}

/// Sem rede no primeiro uso, o componente não vem, e o resto continua à vista.
#[tokio::test]
async fn shows_the_rest_while_the_bridge_is_missing() {
    let mut fixture = Fixture::new();
    fixture.close().await;
    std::fs::remove_dir_all(fixture.root.join("bridge")).unwrap();
    let mut paths = paths(&fixture.root);
    // Um arquivo no lugar da pasta: nada pode ser gravado nela.
    paths.bridge = fixture.root.join("bloqueada");
    write(paths.bridge.clone(), "");
    let client = reqwest::Client::builder()
        .proxy(reqwest::Proxy::all("http://127.0.0.1:1").unwrap())
        .build()
        .unwrap();
    let link = super::bridge::Link::new(paths.bridge.clone(), client);
    assert!(!link.is_installed());
    let problem = format!("{:#}", link.prepare().await.unwrap_err());
    assert!(problem.contains("confira a internet"), "{problem}");
    let setup = super::setup::look(&paths, false).await;
    assert!(setup.has_program() && setup.has_account() && !setup.is_ready());
}

/// Só pergunta: não entra, não sai e não atualiza.
#[tokio::test]
#[ignore = "usa o Claude real"]
async fn real_claude_describes_the_account() {
    let mut fixture = Fixture::real("haiku").await;
    let (setup, account) = fixture.setup().await;
    assert!(setup.is_ready() && account.problem.is_none());
    let paths = Paths::new(
        fixture.root.join("providers.json"),
        config::home().join(".claude"),
    );
    let looked = super::setup::look(&paths, false).await;
    // Pelo SDK ou pelo comando, a conta é a mesma. Sem mostrar qual, se não for.
    assert!(
        looked.login == setup.login && looked.login.is_some(),
        "as contas diferem"
    );
    assert_eq!(looked.version, setup.version);
    fixture.close().await;
}

#[test]
fn the_key_changes_and_the_old_providers_stay() {
    let folder = std::env::temp_dir().join(format!("sharkagent-{}", uuid()));
    std::fs::create_dir_all(&folder).unwrap();
    let path = folder.join("providers.json");
    assert_eq!(config::load(&path).unwrap(), Account::default());
    assert!(!path.exists(), "só ler não cria o arquivo");

    let old = json!({ "outro": 1, "providers": [
        { "id": "openai", "type": "openai", "name": "OpenAI", "models": ["gpt"], "apiKey": API_KEY },
        { "id": "x", "type": "desconhecido", "models": 3 },
        { "id": "meu", "type": "claude-code", "models": ["y"] },
        { "id": "claude", "type": "claude-code", "models": ["haiku"], "name": "Claude" },
    ]});
    std::fs::write(&path, format!("\u{FEFF}{old}")).unwrap();
    let saved = || -> Value { serde_json::from_str(&std::fs::read_to_string(&path).unwrap()).unwrap() };
    let expected = |key: Option<&str>| Account {
        api_key: key.map(str::to_owned),
        models: vec!["haiku".into()],
    };
    assert_eq!(config::load(&path).unwrap(), expected(None));
    config::save_key(&path, Some(" sk-outra-chave-secreta ")).unwrap();
    let key = Some("sk-outra-chave-secreta");
    assert_eq!(config::load(&path).unwrap(), expected(key));
    let mut now = saved();
    for (index, field) in [(0, "apiKey"), (3, "apiKey")] {
        let key = now["providers"][index][field].take();
        if cfg!(windows) {
            assert!(key.as_str().unwrap().starts_with("dpapi:"), "chave sem cifra");
        }
    }
    let mut before = old.clone();
    before["providers"][0]["apiKey"] = Value::Null;
    before["providers"][3]["apiKey"] = Value::Null;
    assert_eq!(now, before, "o resto do arquivo não muda");

    #[cfg(windows)]
    {
        // Colada à mão, vale na hora e é cifrada na primeira leitura.
        let mut file = saved();
        file["providers"][3]["apiKey"] = "sk-colada-no-arquivo".into();
        std::fs::write(&path, file.to_string()).unwrap();
        for _ in 0..2 {
            let key = config::load(&path).unwrap().api_key;
            assert_eq!(key.as_deref(), Some("sk-colada-no-arquivo"));
            assert!(!std::fs::read_to_string(&path).unwrap().contains("sk-colada"));
        }
        // A de outro computador não abre: é como não ter chave.
        file["providers"][3]["apiKey"] = "dpapi:00ff".into();
        std::fs::write(&path, file.to_string()).unwrap();
        assert_eq!(config::load(&path).unwrap(), expected(None));
    }
    config::save_key(&path, None).unwrap();
    assert_eq!(config::load(&path).unwrap(), expected(None));
    assert_eq!(saved()["providers"].as_array().unwrap().len(), 4);

    std::fs::write(&path, "{").unwrap();
    assert!(
        config::save_key(&path, key).is_err(),
        "não sobrescreve um arquivo inválido"
    );
    assert_eq!(std::fs::read_to_string(&path).unwrap(), "{");

    // Sem arquivo, a chave cria um só com o Claude.
    std::fs::remove_file(&path).unwrap();
    config::save_key(&path, key).unwrap();
    assert_eq!(config::load(&path).unwrap().api_key.as_deref(), key);
    std::fs::remove_dir_all(&folder).unwrap();
}

#[tokio::test]
async fn a_conversation_with_another_provider_is_only_read() {
    let mut fixture = Fixture::new();
    let file = fixture.root.join("conversations").join("velha.json");
    let conversation = json!({
        "session_id": "velha", "title": "antiga", "provider": "openai", "model": "gpt", "updated_at": 1, "pinned": false,
        "work_dir": fixture.work_dir.display().to_string(),
        "entries": [
            { "role": "user", "text": "oi" },
            { "role": "agent", "text": "olá" },
        ],
        "state": [{ "role": "user", "content": "oi" }, { "role": "assistant", "content": "olá" }],
    });
    write(file.clone(), &conversation.to_string());
    let before = std::fs::read(&file).unwrap();
    fixture.send(Command::ListConversations);
    let items = fixture.conversations().await;
    assert!(items[0].old && items[0].provider == "openai");
    fixture.session = "velha".into();
    assert_eq!(fixture.history().await.len(), 2);
    fixture.say("continue");
    assert!(fixture.error().await.contains("só dá para ler"));
    assert!(!fixture.turn_end().await);
    assert_eq!(fixture.turn_ends(), 1);
    fixture.close().await;
    assert_eq!(std::fs::read(&file).unwrap(), before, "o arquivo não muda");
}

#[tokio::test]
async fn stopping_closes_the_open_request() {
    let mut fixture = Fixture::started().await;
    fixture.say("grava");
    fixture.permission().await;
    fixture.interrupt();
    assert!(!fixture.turn_end().await);
    assert_eq!(fixture.closed(), [true]);
    let entry = fixture.history().await.remove(1);
    assert!(
        matches!(entry, HistoryEntry::Tool(Call { denied: true, .. })),
        "{entry:?}"
    );
    fixture.close().await;
}

/// Uma conversa salva precisa de um agente novo, que pode demorar a abrir. A mensagem que não
/// chegou a ele fica na conversa enquanto o app está aberto.
#[tokio::test]
async fn stopping_works_before_there_is_an_agent() {
    let mut fixture = Fixture::started().await;
    fixture.say("demora");
    fixture.interrupt();
    assert!(!fixture.turn_end().await);
    assert_eq!(fixture.history().await.len(), 1);
    fixture.reply("eco oi").await;
    for _ in 0..4 {
        fixture.restart().await;
        fixture.say("demora de novo");
        fixture.interrupt();
        assert!(!fixture.turn_end().await);
        let history = fixture.history().await;
        let kept = |entry: &HistoryEntry| matches!(entry, HistoryEntry::User { text, .. } if text == "demora de novo");
        assert!(history.iter().any(kept), "{history:?}");
        assert_eq!(fixture.reply("quem").await, "retomada");
    }
    fixture.close().await;
}

#[tokio::test]
async fn the_key_never_leaves() {
    let mut fixture = Fixture::new();
    let key = "sk-do-claude-0123456789";
    config::save_key(&fixture.root.join("providers.json"), Some(key)).unwrap();
    fixture.start("fake-a").await;
    // O Claude Code a recebe; na tela e no histórico, não aparece.
    assert_eq!(fixture.reply("chave").await, "[REDACTED]");
    assert_eq!(fixture.reply(&format!("eco {API_KEY}")).await, "[REDACTED]");
    // Nem quando a conversa volta do Claude Code, que não sabe esconder nada.
    fixture.restart().await;
    let history = format!("{:?}", fixture.history().await);
    assert!(history.contains("REDACTED"), "{history}");
    assert!(!history.contains(key) && !history.contains(API_KEY), "{history}");
    assert!(!format!("{:?}", fixture.seen).contains(key));
    let file = fixture.root.join("conversa.md");
    fixture.send(Command::ExportConversation {
        session_id: fixture.session.clone(),
        file: file.display().to_string(),
    });
    let exported = |event: &Event| matches!(event, Event::Exported { .. }).then_some(());
    fixture.until(exported).await;
    let text = std::fs::read_to_string(file).unwrap();
    assert!(text.contains("## Você\n\nchave\n\n## Claude"), "{text}");
    assert!(!text.contains(key) && !text.contains(API_KEY), "{text}");
    fixture.close().await;
}

#[tokio::test]
async fn one_conversation_works_while_another_is_used() {
    let mut fixture = Fixture::started().await;
    let first = fixture.session.clone();
    fixture.say("grava");
    let (id, _) = fixture.permission().await;

    fixture.start("fake-b").await;
    let second = fixture.session.clone();
    assert_ne!(first, second);
    fixture.say("eco oi");
    let ended = |event: &Event| {
        if let Event::TurnEnd { session_id, ok: true } = event {
            Some(session_id.clone())
        } else {
            None
        }
    };
    assert_eq!(fixture.until(ended).await, second);
    fixture.send(Command::PermissionResponse {
        session_id: first.clone(),
        id,
        answer: Answer::Allow,
    });
    assert_eq!(fixture.until(ended).await, first);
    assert_eq!(fixture.texts(), ["oi", "permitido"]);
    fixture.close().await;
}

#[tokio::test]
async fn saved_conversation_continues_after_a_restart() {
    let mut fixture = Fixture::started().await;
    fixture.say("eco primeira\ncom detalhes");
    fixture.turn_end().await;
    fixture.say("grava");
    fixture.answer(Answer::Allow).await;
    fixture.turn_end().await;
    fixture.restart().await;

    fixture.send(Command::ListConversations);
    let items = fixture.conversations().await;
    assert_eq!((items[0].title.as_str(), items[0].old), ("eco primeira", false));
    assert_eq!(items[0].work_dir, fixture.work_dir.display().to_string());
    let user = |text: &str| HistoryEntry::User {
        id: String::new(),
        text: text.into(),
        files: Vec::new(),
    };
    let expected = [
        user("eco primeira\ncom detalhes"),
        HistoryEntry::Agent {
            text: "primeira\ncom detalhes".into(),
        },
        user("grava"),
        HistoryEntry::Tool(Call {
            name: "Write".into(),
            input: json!({ "file_path": "a.txt" }),
            output: "feito".into(),
            ..Call::default()
        }),
        HistoryEntry::Agent {
            text: "permitido".into(),
        },
    ];
    let mut history = fixture.history().await;
    if let HistoryEntry::Tool(call) = &mut history[3] {
        assert!(!std::mem::take(&mut call.id).is_empty());
    }
    assert_eq!(history, expected);
    assert_eq!(fixture.reply("quem").await, "retomada");
    fixture.close().await;
}

#[tokio::test]
async fn closing_mid_answer_keeps_what_arrived() {
    let mut fixture = Fixture::started().await;
    fixture.begin().await;
    fixture.restart().await;
    let expected = [
        HistoryEntry::User {
            id: String::new(),
            text: "demora".into(),
            files: Vec::new(),
        },
        HistoryEntry::Agent {
            text: "começou".into(),
        },
    ];
    assert_eq!(fixture.history().await, expected);
    fixture.close().await;
}

#[tokio::test]
async fn a_moved_conversation_continues_in_the_new_folder() {
    let mut fixture = Fixture::started().await;
    fixture.reply("eco oi").await;
    let session_id = fixture.session.clone();
    let change = |folder: &Path| Command::ChangeConversation {
        session_id: session_id.clone(),
        change: ItemChange::Move(folder.display().to_string()),
    };
    let (folder, missing) = (fixture.root.join("outra"), fixture.root.join("nenhuma"));
    std::fs::create_dir_all(&folder).unwrap();
    fixture.send(change(&missing));
    assert!(fixture.error().await.contains("não existe"));
    fixture.send(change(&folder));
    while fixture.conversations().await[0].work_dir != folder.display().to_string() {}
    let options = fixture.options().await;
    assert_eq!(options["cwd"], folder.display().to_string());
    fixture.close().await;
}

#[tokio::test]
async fn pins_and_deletes_conversations() {
    let mut fixture = Fixture::started().await;
    fixture.reply("eco oi").await;
    let session_id = fixture.session.clone();
    fixture.send(Command::ChangeConversation {
        session_id: session_id.clone(),
        change: ItemChange::Pin(true),
    });
    while !fixture.conversations().await[0].pinned {}
    let sessions = fixture.sessions();
    let file = sessions.join(format!("{session_id}.json"));
    assert!(file.exists());
    fixture.send(Command::ChangeConversation {
        session_id: session_id.clone(),
        change: ItemChange::Rename("outro nome".into()),
    });
    while fixture.conversations().await[0].title != "outro nome" {}
    let info = |field: &str| {
        let saved: Value = serde_json::from_slice(&std::fs::read(&file).unwrap()).unwrap();
        saved["info"][field].clone()
    };
    assert_eq!(info("customTitle"), "outro nome", "vale também no terminal");
    fixture.send(Command::ChangeConversation {
        session_id: session_id.clone(),
        change: ItemChange::Archive(true),
    });
    while !fixture.conversations().await[0].archived {}
    assert_eq!(info("archived"), true);
    fixture.restart().await;
    fixture.send(Command::ListConversations);
    assert!(fixture.conversations().await[0].pinned, "a marca fica");

    fixture.send(Command::ForkConversation {
        session_id: session_id.clone(),
    });
    let forked = |event: &Event| match event {
        Event::Forked { session_id } => Some(session_id.clone()),
        _ => None,
    };
    let copy = fixture.until(forked).await;
    fixture.send(Command::DeleteConversation { session_id });
    while fixture.conversations().await.len() != 1 {}
    assert!(!file.exists());
    fixture.session = copy;
    assert_eq!(fixture.history().await.len(), 2);
    assert_eq!(fixture.reply("quem").await, "retomada");
    fixture.send(Command::ListConversations);
    let items = fixture.conversations().await;
    assert_eq!(items[0].title, "outro nome (cópia)");
    assert!(!items[0].pinned);
    fixture.close().await;
}

impl Fixture {
    /// Onde o SDK de mentira guarda as conversas.
    fn sessions(&self) -> PathBuf {
        let sdk = format!("sdk-{}", super::bridge::SDK);
        self.root.join("bridge").join(sdk).join("sessions")
    }

    /// Uma conversa que o app não fez, com uma pergunta e uma resposta.
    fn made_elsewhere(&self, id: &str, folder: Option<&Path>, automatic: bool, updated_at: u64) {
        let message = |role: &str, text: &str| json!({ "type": role, "message": { "role": role, "content": text, "model": "claude-opus-5-6" } });
        let session = json!({
            "info": { "sessionId": id, "firstPrompt": format!("pergunta de {id}"), "cwd": folder,
                "lastModified": updated_at, "programmatic": automatic },
            "messages": [message("user", "oi"), message("assistant", "olá")],
        });
        write(self.sessions().join(format!("{id}.json")), &session.to_string());
    }

    /// Diz, como o Claude Code, que a conversa está aberta em um terminal: o deste teste.
    fn open_in_terminal(&self, id: &str) -> PathBuf {
        let file = self.root.join("claude/sessions/1.json");
        let now = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH);
        let note = json!({ "pid": std::process::id(), "sessionId": id, "entrypoint": "cli",
            "startedAt": now.unwrap().as_millis() as u64 });
        write(file.clone(), &note.to_string());
        file
    }
}

#[tokio::test]
async fn lists_every_conversation_of_claude_code() {
    let mut fixture = Fixture::new();
    let (home, project) = (fixture.root.join("principal"), fixture.root.join("avulso"));
    std::fs::create_dir_all(&project).unwrap();
    fixture.made_elsewhere("na-principal", Some(&home), false, 3);
    fixture.made_elsewhere("em-um-projeto", Some(&project), false, 2);
    fixture.made_elsewhere("sem-pasta", None, false, 1);
    fixture.made_elsewhere("de-um-programa", Some(&project), true, 4);
    fixture.send(Command::ListConversations);
    let items = fixture.conversations().await;
    let found: Vec<_> = items
        .iter()
        .map(|item| (item.session_id.as_str(), item.work_dir.clone(), item.automatic))
        .collect();
    let folder = |path: &Path| path.display().to_string();
    let expected = [
        ("de-um-programa", folder(&project), true),
        ("na-principal", folder(&home), false),
        ("em-um-projeto", folder(&project), false),
        ("sem-pasta", String::new(), false),
    ];
    assert_eq!(found, expected);
    assert_eq!(items[1].title, "pergunta de na-principal");
    assert!(
        !fixture.root.join("sessions.json").exists(),
        "só olhar não grava nada"
    );

    // Qualquer uma abre e continua, na pasta dela.
    fixture.session = "em-um-projeto".into();
    let entries = fixture.history().await;
    assert_eq!(entries.len(), 2, "{entries:?}");
    let options = fixture.options().await;
    assert_eq!(
        (&options["resume"], &options["cwd"]),
        (&json!("em-um-projeto"), &json!(folder(&project)))
    );
    assert!(options["model"].is_null(), "fica o modelo que ela tinha");
    // A que não tem pasta, ou perdeu a dela, só abre.
    for (id, expected) in [
        ("sem-pasta", "não guardou a pasta"),
        ("na-principal", "pasta de trabalho não existe"),
    ] {
        fixture.session = id.into();
        assert_eq!(fixture.history().await.len(), 2);
        fixture.say("quem");
        let error = fixture.error().await;
        assert!(error.contains(expected), "{error}");
        assert!(!fixture.turn_end().await);
    }
    // Usada aqui, a de um programa passa a ser como as outras.
    fixture.session = "de-um-programa".into();
    assert_eq!(fixture.reply("quem").await, "retomada");
    while fixture.conversations().await[0].automatic {}
    fixture.close().await;
}

#[tokio::test]
async fn a_conversation_open_in_the_terminal_is_only_read() {
    let mut fixture = Fixture::started().await;
    fixture.reply("eco oi").await;
    let note = fixture.open_in_terminal(&fixture.session);
    while !fixture.conversations().await[0].outside {}
    fixture.say("quem");
    assert!(fixture.error().await.contains("aberta no terminal"));
    assert!(!fixture.turn_end().await);
    fixture.send(Command::DeleteConversation {
        session_id: fixture.session.clone(),
    });
    assert!(fixture.error().await.contains("feche a conversa no terminal"));

    // O usuário insiste.
    fixture.send(Command::LeaveTerminal {
        session_id: fixture.session.clone(),
    });
    while fixture.conversations().await[0].outside {}
    assert_eq!(fixture.reply("quem").await, "retomada");

    // Fechada e aberta de novo lá, volta a valer; fechada, a conversa é daqui outra vez.
    std::fs::remove_file(&note).unwrap();
    tokio::time::sleep(Duration::from_secs(4)).await;
    fixture.open_in_terminal(&fixture.session);
    while !fixture.conversations().await[0].outside {}
    std::fs::remove_file(&note).unwrap();
    while fixture.conversations().await[0].outside {}
    assert_eq!(fixture.reply("quem").await, "retomada");
    fixture.close().await;
}

/// As conversas do Claude feitas na versão 1.x: a que ele ainda tem continua, com as marcas.
#[tokio::test]
async fn adopts_the_conversations_of_the_old_version() {
    let mut fixture = Fixture::new();
    fixture.made_elsewhere("no-claude", Some(&fixture.work_dir), true, 5);
    for (id, session) in [("velha", "no-claude"), ("perdida", "apagada")] {
        let conversation = json!({
            "session_id": id, "title": format!("nome {id}"), "provider": "claude", "model": "fake-b",
            "updated_at": 1, "pinned": true, "work_dir": fixture.work_dir.display().to_string(),
            "entries": [{ "role": "user", "text": "oi" }], "state": { "sessionId": session },
        });
        let file = fixture.root.join("conversations").join(format!("{id}.json"));
        write(file, &conversation.to_string());
    }
    fixture.send(Command::ListConversations);
    let items = fixture.conversations().await;
    let found: Vec<_> = items
        .iter()
        .map(|item| {
            (
                item.session_id.as_str(),
                item.title.as_str(),
                item.old,
                item.pinned,
            )
        })
        .collect();
    let expected = [
        ("no-claude", "nome velha", false, true),
        ("perdida", "nome perdida", true, true),
    ];
    assert_eq!(found, expected);
    fixture.session = "no-claude".into();
    assert_eq!(fixture.reply("quem").await, "retomada");

    // Apagada, não volta pela cópia antiga.
    fixture.send(Command::DeleteConversation {
        session_id: "no-claude".into(),
    });
    while fixture.conversations().await.len() != 1 {}
    fixture.restart().await;
    fixture.send(Command::ListConversations);
    assert_eq!(fixture.conversations().await[0].session_id, "perdida");
    fixture.close().await;
}

/// O que a versão 1.1.0 deixaria em um computador.
fn old_data(fixture: &Fixture) {
    let root = &fixture.root;
    let library = root.join("library");
    write(
        library.join("skills/medir/SKILL.md"),
        "---\nname: medir\ndescription: Mede\n---\nMeça.",
    );
    write(library.join("skills/medir/ajuda/medir.py"), "print(1)");
    write(library.join("skills/parada/SKILL.md"), "Pare.");
    write(library.join("skills/repetida/SKILL.md"), "A antiga.");
    write(library.join("skills/sem-texto/leia.txt"), "não é skill");
    let manifest = json!({ "name": "kit", "description": "Caixa", "version": "1.0.0" });
    let kit = library.join("plugins/kit-antigo");
    write(kit.join(".claude-plugin/plugin.json"), &manifest.to_string());
    write(
        kit.join("skills/contar/SKILL.md"),
        "---\ndescription: Conta\n---\nConte.",
    );
    write(library.join("plugins/quebrado/leia.txt"), "sem manifesto");
    let github = json!({ "owner": "dono", "repo": "skills", "reference": "main", "path": "medir" });
    let choices = json!({
        "plugins": ["kit-antigo"], "off": ["parada"], "auto": ["medir"],
        "skill_origins": { "medir": { "github": github }, "parada": { "claude": "parada" } },
    });
    write(library.join("library.json"), &choices.to_string());
    let servers = json!({
        "mcpServers": {
            "notas": { "url": "https://exemplo.test/mcp", "headers": { "Authorization": "Bearer chave-antiga-123" } },
            "com espaço": { "command": "npx", "args": ["-y", "pacote"] },
        },
        "disabledMcpServers": { "base": { "command": "npx", "args": ["-y", "base"], "env": { "API_KEY": "outra-chave-456" } } },
    });
    write(root.join("mcp.json"), &servers.to_string());
    let work_dir = fixture.work_dir.display().to_string();
    let entries = json!([
        { "role": "user", "text": "oi", "files": ["C:\\fora\\nota.txt"] },
        { "role": "tool", "name": "read_file", "input": { "path": "a.txt" } },
        { "role": "tool", "name": "run_command", "input": { "command": "dir" }, "denied": true },
        { "role": "error", "text": "caiu" },
        { "role": "agent", "text": "Pronto" },
    ]);
    // Como a 1.1.0 gravava, e como a 0.1.0, que tinha menos campos.
    let last = json!({
        "session_id": "de-outro", "title": "Com outro provedor", "provider": "openai", "model": "gpt",
        "work_dir": work_dir, "pinned": true, "section": "Estudos", "archived": false, "unread": false,
        "updated_at": 2, "entries": entries, "state": { "messages": [] },
        "status": { "model": "GPT", "effort": "high" },
    });
    let first = json!({
        "session_id": "primeira", "title": "Da primeira versão", "provider": "ollama", "model": "llama",
        "work_dir": work_dir, "pinned": false, "updated_at": 1, "entries": entries,
    });
    for conversation in [last, first] {
        let id = conversation["session_id"].as_str().unwrap();
        write(
            root.join(format!("conversations/{id}.json")),
            &conversation.to_string(),
        );
    }
    write(
        root.join("settings.json"),
        r#"{"provider":"openai","theme":"dark"}"#,
    );
    let providers = json!({ "providers": [
        { "id": "openai", "type": "openai", "name": "OpenAI", "apiKey": "sk-antiga-0123456789" },
        { "id": "claude", "type": "claude-code", "name": "Claude", "apiKey": API_KEY },
    ] });
    write(root.join("providers.json"), &providers.to_string());
}

/// Todos os arquivos antigos e o que há neles.
fn old_files(root: &Path) -> BTreeMap<String, Vec<u8>> {
    let mut files = BTreeMap::new();
    for folder in ["library", "conversations"] {
        super::runs::list(&root.join(folder), &format!("{folder}/"), &mut files).unwrap();
    }
    for name in ["mcp.json", "providers.json", "settings.json"] {
        files.insert(name.to_owned(), root.join(name));
    }
    let read = |(name, file): (String, PathBuf)| (name, std::fs::read(file).unwrap());
    files.into_iter().map(read).collect()
}

#[tokio::test]
async fn what_the_old_version_left_goes_to_claude_code_once() {
    let mut fixture = Fixture::new();
    old_data(&fixture);
    write(fixture.claude("skills/repetida/SKILL.md"), "A do usuário.");
    super::migration::keep(&paths(&fixture.root));
    let before = old_files(&fixture.root);
    let old = |event: &Event| match event {
        Event::Old { items, .. } => Some(items.clone()),
        _ => None,
    };

    fixture.send(Command::ListOld);
    let items = fixture.until(old).await;
    let found: Vec<_> = items
        .iter()
        .map(|item| (item.name.as_str(), item.on, item.present, item.problem.is_some()))
        .collect();
    let expected = [
        ("medir", true, false, false),
        ("parada", false, false, false),
        ("repetida", true, true, false),
        ("kit", true, false, false),
        ("quebrado", false, false, true),
        ("base", false, false, false),
        ("com espaço", true, false, true),
        ("notas", true, false, false),
    ];
    assert_eq!(found, expected);
    assert_eq!(items[0].runs.len(), 1, "o script aparece antes");

    let all: Vec<_> = items.iter().map(|item| item.id.clone()).collect();
    let good: Vec<_> = items
        .iter()
        .filter(|item| !item.present && item.problem.is_none())
        .map(|item| item.id.clone())
        .collect();
    let news = fixture.extend(Extension::BringOld(good)).await.unwrap();
    assert_eq!(news.as_deref(), Some("5 itens foram copiados para o Claude Code"));
    let listed = fixture.list().await;
    let off = |name: &str| {
        let skill = listed.skills.iter().find(|skill| skill.name == name);
        skill.unwrap().usage == SkillUse::Off
    };
    assert!(
        off("medir") && off("parada") && !off("repetida"),
        "chegam desligadas"
    );
    let medir = listed.skills.iter().find(|skill| skill.name == "medir").unwrap();
    assert_eq!(medir.origin, "github.com/dono/skills");
    assert!(fixture.claude("skills/medir/ajuda/medir.py").is_file());
    let kit = listed
        .plugins
        .iter()
        .find(|plugin| plugin.id == "kit@skills-dir")
        .unwrap();
    assert!(!kit.on, "chega desligado");
    let state: Value =
        serde_json::from_slice(&std::fs::read(fixture.claude(".claude.json")).unwrap()).unwrap();
    assert_eq!(state["mcpServers"]["notas"]["type"], "http");
    assert_eq!(
        state["mcpServers"]["notas"]["headers"]["Authorization"],
        "Bearer chave-antiga-123"
    );
    assert_eq!(state["mcpServers"]["base"]["env"]["API_KEY"], "outra-chave-456");
    let text = std::fs::read_to_string(fixture.claude("skills/repetida/SKILL.md")).unwrap();
    assert_eq!(text, "A do usuário.");

    // De novo, com o app reaberto: nada se repete e nada antigo mudou.
    fixture.restart().await;
    super::migration::keep(&paths(&fixture.root));
    fixture.send(Command::ListOld);
    let again = fixture.until(old).await;
    assert!(again.iter().all(|item| item.present || item.problem.is_some()));
    let refused = fixture.extend(Extension::BringOld(all)).await.unwrap_err();
    assert!(refused.starts_with("0 de 8 foram copiados"), "{refused}");
    assert!(!refused.contains("chave"), "{refused}");
    assert_eq!(fixture.list().await.skills, listed.skills);
    fixture.send(Command::ListConversations);
    let conversations = fixture.conversations().await;
    let kept: Vec<_> = conversations
        .iter()
        .map(|item| (item.title.as_str(), item.section.as_str(), item.pinned, item.old))
        .collect();
    let expected = [
        ("Com outro provedor", "Estudos", true, true),
        ("Da primeira versão", "", false, true),
    ];
    assert_eq!(kept, expected);
    for id in ["de-outro", "primeira"] {
        fixture.session = id.into();
        let entries = fixture.history().await;
        assert_eq!(entries.len(), 5, "{id}: {entries:?}");
        assert!(
            matches!(&entries[2], HistoryEntry::Tool(call) if call.denied),
            "{entries:?}"
        );
    }
    assert_eq!(old_files(&fixture.root), before);

    // As chaves antigas só saem a pedido, também da cópia de segurança.
    let keys = |event: &Event| match event {
        Event::Old { keys, .. } => Some(keys.clone()),
        _ => None,
    };
    fixture.send(Command::ListOld);
    assert_eq!(fixture.until(keys).await, ["OpenAI", "base", "notas"]);
    let copy = super::migration::backup(&fixture.root.join("providers.json"));
    let providers = [fixture.root.join("providers.json"), copy.join("providers.json")];
    assert!(
        providers
            .iter()
            .all(|file| config::other_keys(file) == ["OpenAI"])
    );
    fixture.extend(Extension::EraseOldKeys).await.unwrap();
    fixture.send(Command::ListOld);
    assert!(fixture.until(keys).await.is_empty());
    assert!(providers.iter().all(|file| config::other_keys(file).is_empty()));
    assert_eq!(
        config::load(&providers[0]).unwrap().api_key.as_deref(),
        Some(API_KEY)
    );
    let servers = std::fs::read_to_string(fixture.root.join("mcp.json")).unwrap();
    assert!(!servers.contains("chave-") && servers.contains("https://exemplo.test/mcp"));
    config::save_key(&providers[0], None).unwrap();
    assert_eq!(config::load(&providers[1]).unwrap().api_key, None, "nem na cópia");
    let before = old_files(&fixture.root);

    // Sem loja, o plugin sai com a pasta dele.
    let remove = Extension::RemovePlugin {
        id: "kit@skills-dir".into(),
        scope: Scope::User,
    };
    assert_eq!(fixture.extend(remove).await, Ok(None));
    assert!(!fixture.claude("skills/kit-antigo").exists());
    assert_eq!(old_files(&fixture.root), before);
    fixture.close().await;
}

#[tokio::test]
async fn nothing_from_a_folder_is_used_before_the_answer() {
    let mut fixture = Fixture::new();
    let sources = |options: Value| (options["settingSources"].clone(), options["settings"].clone());
    let all = json!(["user", "project", "local"]);
    fixture.start("fake-a").await;
    assert_eq!(sources(fixture.options().await).0, all, "a pasta não traz nada");
    write(
        fixture.work_dir.join(".mcp.json"),
        r#"{"mcpServers":{"banco":{"command":"banco.exe"}}}"#,
    );
    let work_dir = fixture.work_dir.display().to_string();
    fixture.start("fake-a").await;
    let (from, settings) = sources(fixture.options().await);
    assert_eq!(
        (from, &settings["enableAllProjectMcpServers"]),
        (json!(["user"]), &json!(false))
    );

    fixture.send(Command::CheckFolder {
        work_dir: work_dir.clone(),
    });
    let trust = fixture.trust().await;
    assert_eq!((trust.trusted, trust.brings[0].names.len()), (None, 1));
    for (trusted, expected) in [(false, json!(["user"])), (true, all)] {
        fixture.send(Command::TrustFolder {
            work_dir: work_dir.clone(),
            trusted,
        });
        assert_eq!(fixture.trust().await.trusted, Some(trusted));
        // Vale já na conversa aberta.
        assert_eq!(sources(fixture.options().await).0, expected);
    }
    fixture.close().await;
}

fn write(path: PathBuf, text: &str) {
    std::fs::create_dir_all(path.parent().unwrap()).unwrap();
    std::fs::write(path, text).unwrap();
}

/// O que a tela recebe da pasta do teste.
#[derive(Debug, Clone, PartialEq)]
struct Listed {
    skills: Vec<Skill>,
    plugins: Vec<Plugin>,
    agents: Vec<AgentFile>,
    problem: Option<String>,
}

fn listed(event: &Event) -> Option<Listed> {
    match event {
        Event::Extensions {
            skills,
            plugins,
            agents,
            problem,
            ..
        } => Some(Listed {
            skills: skills.clone(),
            plugins: plugins.clone(),
            agents: agents.clone(),
            problem: problem.clone(),
        }),
        _ => None,
    }
}

impl Fixture {
    async fn list(&mut self) -> Listed {
        self.send(Command::ListExtensions {
            work_dir: self.work_dir.display().to_string(),
        });
        self.until(listed).await
    }

    /// Muda algo e devolve o que a tela diz: a novidade ou o motivo de não ter dado certo.
    async fn extend(&mut self, change: Extension) -> Result<Option<String>, String> {
        let wanted = change.item();
        self.send(Command::Extend {
            change,
            work_dir: self.work_dir.display().to_string(),
        });
        self.until(|event| match event {
            Event::Extended { item, problem, news } if *item == wanted => Some(match problem {
                Some(problem) => Err(problem.clone()),
                None => Ok(news.clone()),
            }),
            _ => None,
        })
        .await
    }

    /// Como cada servidor ficou, depois de todos se ligarem ou falharem.
    async fn servers(&mut self) -> Vec<Server> {
        self.send(Command::ListServers {
            work_dir: self.work_dir.display().to_string(),
        });
        self.until(|event| match event {
            Event::Servers { servers, problem, .. } => {
                assert_eq!(*problem, None);
                let mut stages = servers.iter().map(|server| server.stage);
                (!stages.any(|stage| stage == ServerStage::Connecting)).then(|| servers.clone())
            }
            _ => None,
        })
        .await
    }

    async fn trust(&mut self) -> FolderTrust {
        self.until(|event| match event {
            Event::Folder { trust } => Some(trust.clone()),
            _ => None,
        })
        .await
    }

    async fn trust_folder(&mut self) {
        self.send(Command::TrustFolder {
            work_dir: self.work_dir.display().to_string(),
            trusted: true,
        });
        assert_eq!(self.trust().await.trusted, Some(true));
    }

    fn claude(&self, path: &str) -> PathBuf {
        self.root.join("claude").join(path)
    }

    /// Um arquivo de configuração do Claude Code.
    fn saved(&self, path: &str) -> Value {
        serde_json::from_slice(&std::fs::read(self.claude(path)).unwrap()).unwrap()
    }
}

fn names(skills: &[Skill]) -> Vec<&str> {
    skills.iter().map(|skill| skill.name.as_str()).collect()
}

#[tokio::test]
async fn skills_and_agents_are_those_of_claude_code() {
    let mut fixture = Fixture::new();
    let skill = "---\nname: revisar\ndescription: >\n  Revisa\n  o código\n---\nRevise: $ARGUMENTS";
    write(fixture.claude("skills/pasta/SKILL.md"), skill);
    write(fixture.claude("skills/.trash/velha.txt"), "não é skill");
    write(
        fixture.claude("agents/time/leitor.md"),
        "---\nname: leitor\ndescription: Lê\nmodel: haiku\n---\nLeia.",
    );
    write(fixture.claude("agents/LEIAME.md"), "Sem cabeçalho não é agente.");
    let local = fixture.work_dir.join(".claude/skills/local/SKILL.md");
    write(local, "---\r\ndescription: \"Do projeto\"\r\n---\r\nFaça.");

    let found = fixture.list().await;
    assert_eq!(
        names(&found.skills),
        ["revisar"],
        "as da pasta só depois da resposta"
    );
    assert_eq!(found.skills[0].description, "Revisa o código");
    assert_eq!(found.skills[0].id, "pasta");
    let agents = found.agents.iter();
    let agents: Vec<_> = agents
        .map(|agent| (&*agent.name, agent.model.as_deref()))
        .collect();
    assert_eq!(agents, [("leitor", Some("haiku"))]);

    fixture.trust_folder().await;
    let found = fixture.list().await;
    assert_eq!(names(&found.skills), ["revisar", "local"]);
    assert_eq!(found.skills[1].source, SkillSource::Project);

    // O nome da pasta é que vale para o Claude Code, e a do projeto muda só para este usuário.
    let set = |id: &str, source, usage| Extension::Skill {
        id: id.into(),
        source,
        usage,
    };
    let off = set("pasta", SkillSource::User, SkillUse::Off);
    assert_eq!(fixture.extend(off).await, Ok(None));
    assert_eq!(fixture.saved("settings.json")["skillOverrides"]["pasta"], "off");
    let asked = set("local", SkillSource::Project, SkillUse::Asked);
    assert_eq!(fixture.extend(asked).await, Ok(None));
    assert!(fixture.work_dir.join(".claude/settings.local.json").is_file());
    // O que o app escreveu na pasta muda o que ela traz: a confiança continua.
    let uses = fixture.list().await.skills.into_iter().map(|skill| skill.usage);
    assert_eq!(uses.collect::<Vec<_>>(), [SkillUse::Off, SkillUse::Asked]);

    let gone = Extension::RemoveSkill("pasta".into());
    assert_eq!(fixture.extend(gone.clone()).await, Ok(None));
    assert!(!fixture.claude("skills/pasta").exists());
    assert!(
        fixture.saved("settings.json")["skillOverrides"].is_null(),
        "outra de mesmo nome não herda nada"
    );
    assert!(
        fixture
            .extend(gone)
            .await
            .unwrap_err()
            .contains("não existe mais")
    );
    let outside = fixture.root.join("providers.json").display().to_string();
    assert!(fixture.extend(Extension::RemoveAgent(outside)).await.is_err());
    assert!(fixture.root.join("providers.json").exists());
    let agent = fixture.claude("agents/time/leitor.md");
    let remove = Extension::RemoveAgent(found.agents[0].file.clone());
    assert_eq!(fixture.extend(remove).await, Ok(None));
    assert!(!agent.exists() && fixture.claude("agents/LEIAME.md").exists());
}

impl Fixture {
    async fn rules(&mut self) -> RuleBook {
        self.send(Command::ListRules {
            work_dir: self.work_dir.display().to_string(),
        });
        self.until(|event| match event {
            Event::Rules { book, problem, .. } => {
                assert_eq!(*problem, None);
                Some(book.clone())
            }
            _ => None,
        })
        .await
    }

    async fn memory(&mut self) -> Memory {
        self.send(Command::ListMemory {
            work_dir: self.work_dir.display().to_string(),
        });
        self.until(|event| match event {
            Event::Memory { memory, .. } => Some(memory.clone()),
            _ => None,
        })
        .await
    }
}

#[tokio::test]
async fn rules_change_in_each_place_and_nothing_else_does() {
    let mut fixture = Fixture::new();
    let own = r#"{
  "futuro": { "b": 1.50, "a": [ 1 ] },
  "permissions": { "defaultMode": "plan", "novo": [1,  2], "allow": ["Read"] }
}"#;
    write(fixture.claude("settings.json"), own);
    let project = fixture.work_dir.join(".claude/settings.json");
    let hooks =
        r#"{ "hooks": { "Stop": [ { "hooks": [ { "type": "command", "command": "limpa.cmd" } ] } ] } }"#;
    write(project.clone(), hooks);
    let company = r#"{ "permissions": { "deny": ["Read(.env)"] } }"#;
    write(fixture.claude("empresa.json"), company);
    let rule = |scope, effect, text: &str| Rule {
        effect,
        text: text.into(),
        scope,
    };

    // Sem confiança, a pasta não é lida nem mudada.
    let book = fixture.rules().await;
    let company = rule(Scope::Other, Effect::Deny, "Read(.env)");
    let read = rule(Scope::User, Effect::Allow, "Read");
    assert_eq!(book.rules, [company.clone(), read.clone()]);
    assert!(book.hooks.is_empty());
    let save = |rules: &[Rule], old: Option<&Rule>| Extension::SaveRules {
        rules: rules.to_vec(),
        old: old.cloned(),
    };
    let early = rule(Scope::Project, Effect::Allow, "Bash(ls)");
    let refused = fixture.extend(save(&[early], None)).await;
    assert!(refused.unwrap_err().contains("ainda não confia"));
    fixture.trust_folder().await;
    assert_eq!(fixture.rules().await.hooks[0].runs, "limpa.cmd");

    for (scope, file) in [
        (Scope::User, fixture.claude("settings.json")),
        (Scope::Project, project.clone()),
        (Scope::Local, fixture.work_dir.join(".claude/settings.local.json")),
    ] {
        let before = std::fs::read_to_string(&file).ok();
        let new = [
            rule(scope, Effect::Allow, "Bash(npm test:*)"),
            rule(scope, Effect::Allow, "PowerShell(npm test:*)"),
        ];
        assert_eq!(fixture.extend(save(&new, None)).await, Ok(None));
        let book = fixture.rules().await;
        assert!(new.iter().all(|rule| book.rules.contains(rule)), "{scope:?}");
        let other = rule(scope, Effect::Deny, "Bash(npm publish)");
        assert_eq!(
            fixture
                .extend(save(std::slice::from_ref(&other), Some(&new[0])))
                .await,
            Ok(None)
        );
        for rule in [&other, &new[1]] {
            let gone = Extension::RemoveRule(rule.clone());
            assert_eq!(fixture.extend(gone.clone()).await, Ok(None));
            assert!(fixture.extend(gone).await.is_err(), "só uma vez");
        }
        let after = std::fs::read_to_string(&file).unwrap();
        match before {
            Some(before) => {
                let value = |text: &str| serde_json::from_str::<Value>(text).unwrap();
                assert_eq!(value(&after), value(&before), "{scope:?}");
            }
            None => assert_eq!(after.split_whitespace().collect::<String>(), "{}"),
        }
    }
    let text = std::fs::read_to_string(fixture.claude("settings.json")).unwrap();
    for kept in [r#"{ "b": 1.50, "a": [ 1 ] }"#, "[1,  2]"] {
        assert!(text.contains(kept), "o texto dos outros campos não muda: {text}");
    }

    let extra = ExtraFolder {
        folder: r"D:\Fotos".into(),
        scope: Scope::Local,
    };
    assert_eq!(
        fixture.extend(Extension::AddFolder(extra.clone())).await,
        Ok(None)
    );
    assert_eq!(fixture.rules().await.folders, std::slice::from_ref(&extra));
    assert_eq!(fixture.extend(Extension::RemoveFolder(extra)).await, Ok(None));
    assert!(fixture.rules().await.folders.is_empty());

    let refused = fixture.extend(Extension::RemoveRule(company)).await;
    assert!(refused.unwrap_err().contains("da sua empresa"));
    // Mudar a pasta pelo app não é motivo para perguntar de novo.
    assert!(super::trust::is_trusted(&paths(&fixture.root), &fixture.work_dir));
    fixture.close().await;
}

#[tokio::test]
async fn an_unreadable_file_is_told_and_never_replaced() {
    let mut fixture = Fixture::new();
    write(fixture.claude("settings.json"), "{ quebrado");
    fixture.send(Command::ListRules {
        work_dir: fixture.work_dir.display().to_string(),
    });
    let problem = fixture
        .until(|event| match event {
            Event::Rules { problem, .. } => Some(problem.clone()),
            _ => None,
        })
        .await;
    assert!(problem.unwrap().contains("settings.json"));
    let new = Extension::SaveRules {
        rules: vec![Rule {
            text: "Read".into(),
            ..Rule::default()
        }],
        old: None,
    };
    assert!(fixture.extend(new).await.is_err());
    assert!(fixture.extend(Extension::Notes(false)).await.is_err());
    let text = std::fs::read_to_string(fixture.claude("settings.json")).unwrap();
    assert_eq!(text, "{ quebrado");
    fixture.close().await;
}

#[tokio::test]
async fn shows_what_claude_reads_and_what_it_noted() {
    let mut fixture = Fixture::new();
    write(fixture.claude("CLAUDE.md"), "Fale pouco.\n");
    write(fixture.root.join("CLAUDE.md"), "De cima\n");
    write(
        fixture.work_dir.join(".claude/rules/api/rotas.md"),
        "---\npaths: src/**\n---\nRotas\n",
    );
    // Só textos não pedem confiança; um hook, sim.
    let hooks =
        r#"{ "hooks": { "Stop": [ { "hooks": [ { "type": "command", "command": "limpa.cmd" } ] } ] } }"#;
    write(fixture.work_dir.join(".claude/settings.json"), hooks);
    // A pasta dos testes fica dentro da do usuário, que pode ter as instruções dele.
    let home = super::config::home().join(".claude");
    let shown = |memory: &Memory| -> Vec<(MemoryKind, String, bool)> {
        let files = memory
            .files
            .iter()
            .filter(|file| file.kind != MemoryKind::Company && !Path::new(&file.file).starts_with(&home));
        files
            .map(|file| (file.kind, file.name.clone(), file.exists))
            .collect()
    };
    let memory = fixture.memory().await;
    let own = (MemoryKind::User, "CLAUDE.md".to_owned(), true);
    assert_eq!(
        shown(&memory),
        std::slice::from_ref(&own),
        "a pasta espera a confiança"
    );
    assert!(memory.notes.on);

    let notes = PathBuf::from(&memory.notes.folder);
    assert!(notes.starts_with(fixture.claude("projects")));
    write(
        notes.join("MEMORY.md"),
        "- [Porta](porta.md) — a do servidor\n- [Outra](outra.md)\n",
    );
    write(
        notes.join("porta.md"),
        "---\nname: porta\ndescription: A porta é 4000\n---\nx\n",
    );
    fixture.trust_folder().await;
    let memory = fixture.memory().await;
    let above = format!(r"{}\CLAUDE.md", fixture.root.display());
    let expected = [
        own,
        (MemoryKind::Project, above, true),
        (MemoryKind::Project, "CLAUDE.md".to_owned(), false),
        (MemoryKind::Project, r"rules\api\rotas.md".to_owned(), true),
        (MemoryKind::Local, "CLAUDE.local.md".to_owned(), false),
        (MemoryKind::Note, "MEMORY.md".to_owned(), true),
        (MemoryKind::Note, "porta.md".to_owned(), true),
    ];
    assert_eq!(shown(&memory), expected);
    let file = |name: &str| memory.files.iter().find(|file| file.name == name).unwrap();
    assert_eq!(file(r"rules\api\rotas.md").only, "src/**");
    assert_eq!(file("porta.md").description, "A porta é 4000");

    let gone = Extension::RemoveMemory(file("porta.md").file.clone());
    assert_eq!(fixture.extend(gone.clone()).await, Ok(None));
    assert!(!notes.join("porta.md").exists());
    let index = std::fs::read_to_string(notes.join("MEMORY.md")).unwrap();
    assert_eq!(index, "- [Outra](outra.md)\n", "sai também do índice");
    assert!(fixture.extend(gone).await.is_err());
    let outside = fixture.root.join("providers.json").display().to_string();
    assert!(fixture.extend(Extension::RemoveMemory(outside)).await.is_err());
    assert!(fixture.root.join("providers.json").exists());

    assert_eq!(fixture.extend(Extension::Notes(false)).await, Ok(None));
    assert_eq!(fixture.saved("settings.json")["autoMemoryEnabled"], false);
    assert!(!fixture.memory().await.notes.on);
    write(fixture.claude("empresa.json"), r#"{ "autoMemoryEnabled": true }"#);
    let notes = fixture.memory().await.notes;
    assert!(notes.on && notes.decided.unwrap().contains("empresa"));
    fixture.close().await;
}

/// Uma loja em uma pasta, com um plugin.
fn store(fixture: &Fixture, version: &str) -> String {
    let store = fixture.root.join("loja");
    let offer = json!({ "name": "kit", "description": "Caixa", "source": "kit" });
    let other = json!({ "name": "outro", "description": "Mede coisas", "source": "outro" });
    write(
        store.join(".claude-plugin/marketplace.json"),
        &json!({ "name": "loja", "plugins": [other, offer] }).to_string(),
    );
    let manifest = json!({ "name": "kit", "description": "Caixa", "version": version });
    for (path, text) in [
        (".claude-plugin/plugin.json", manifest.to_string().as_str()),
        ("skills/medir/SKILL.md", "---\ndescription: Mede\n---\nMeça."),
        ("agents/ajudante.md", "---\ndescription: Ajuda\n---\nAjude."),
        (
            ".mcp.json",
            r#"{"mcpServers":{"base":{"command":"npx","args":["-y","base"]}}}"#,
        ),
        (
            "hooks/hooks.json",
            r#"{"hooks":{"Stop":[{"hooks":[{"type":"command","command":"node fim.js"}]}]}}"#,
        ),
    ] {
        write(store.join("kit").join(path), text);
    }
    store.display().to_string()
}

#[tokio::test]
async fn a_plugin_arrives_off_and_shows_what_it_brings() {
    let mut fixture = Fixture::new();
    let source = store(&fixture, "1.0.0");
    let search = |query: &str| Command::SearchStore { query: query.into() };
    let answer = |event: &Event| match event {
        Event::Store { items, stores, .. } => Some((items.clone(), stores.clone())),
        _ => None,
    };
    fixture.send(search(""));
    assert_eq!(fixture.until(answer).await, (Vec::new(), Vec::new()));
    let missing = Extension::AddStore("nada".into());
    let refused = fixture.extend(missing).await.unwrap_err();
    assert_eq!(refused, "o Claude Code recusou: Path does not exist: nada");
    assert_eq!(fixture.extend(Extension::AddStore(source)).await, Ok(None));
    fixture.send(search("caixa"));
    let (items, stores) = fixture.until(answer).await;
    assert_eq!((stores[0].name.as_str(), stores[0].plugins), ("loja", 2));
    assert_eq!((items.len(), items[0].id.as_str()), (1, "kit@loja"));

    let id = || "kit@loja".to_owned();
    assert_eq!(fixture.extend(Extension::InstallPlugin(id())).await, Ok(None));
    fixture.send(search("kit"));
    assert!(fixture.until(answer).await.0[0].installed);
    let found = fixture.list().await;
    let plugin = &found.plugins[0];
    assert!(!plugin.on && !plugin.builtin, "chega desligado");
    assert!(names(&found.skills).is_empty() && found.agents.is_empty());
    let brings = plugin.brings.iter();
    let brings: Vec<_> = brings
        .map(|brought| (&*brought.kind, brought.names.join(",")))
        .collect();
    let expected = [
        ("Skills", "medir"),
        ("Agentes", "ajudante"),
        ("Hooks", "Stop"),
        ("Servidores MCP", "base"),
    ];
    assert_eq!(brings, expected.map(|(kind, names)| (kind, names.to_owned())));
    assert_eq!(
        plugin.runs,
        ["Automação Stop: node fim.js", "Servidor MCP base: npx -y base"]
    );
    assert!(found.plugins[1].builtin, "os do Claude Code vêm depois");

    let on = |on| Extension::Plugin {
        id: id(),
        scope: Scope::User,
        on,
    };
    assert_eq!(fixture.extend(on(true)).await, Ok(None));
    assert_eq!(
        fixture.extend(on(true)).await,
        Ok(None),
        "já estar ligado não é erro"
    );
    let found = fixture.list().await;
    assert_eq!(names(&found.skills), ["kit:medir"]);
    assert_eq!(found.agents[0].name, "kit:ajudante");

    let update = || Extension::UpdatePlugin {
        id: id(),
        scope: Scope::User,
    };
    let said = |news: Result<Option<String>, String>| news.unwrap().unwrap();
    assert!(said(fixture.extend(update()).await).contains("mais recente"));
    store(&fixture, "1.1.0");
    assert!(said(fixture.extend(update()).await).contains("1.1.0"));

    let remove = |scope| Extension::RemovePlugin { id: id(), scope };
    let refused = fixture.extend(remove(Scope::Other)).await.unwrap_err();
    assert!(
        refused.contains("confia") || refused.contains("empresa"),
        "{refused}"
    );
    assert_eq!(fixture.extend(remove(Scope::User)).await, Ok(None));
    assert!(fixture.list().await.plugins.iter().all(|plugin| plugin.builtin));
    let gone = Extension::RemoveStore("loja".into());
    assert_eq!(fixture.extend(gone).await, Ok(None));
}

#[tokio::test]
async fn a_change_reaches_the_open_conversation() {
    let mut fixture = Fixture::started().await;
    write(fixture.claude("skills/medir/SKILL.md"), "Meça.");
    assert_eq!(fixture.reply("quem").await, "nova");
    let off = Extension::Skill {
        id: "medir".into(),
        source: SkillSource::User,
        usage: SkillUse::Off,
    };
    assert_eq!(fixture.extend(off).await, Ok(None));
    assert_eq!(
        fixture.reply("quem").await,
        "retomada",
        "o Claude Code lê tudo ao abrir"
    );
    fixture.close().await;
}

#[tokio::test]
async fn servers_are_saved_in_claude_code_without_showing_the_keys() {
    let mut fixture = Fixture::new();
    fixture.trust_folder().await;
    let work_dir = fixture.work_dir.display().to_string();
    let paths = paths(&fixture.root);
    let mut form = ServerForm::new(&work_dir, Vec::new());
    (form.name, form.remote) = ("banco".into(), true);
    form.target = "https://servidor/mcp?api_key=chave-no-endereco".into();
    form.fields = "Authorization: Bearer chave-do-usuario\rX-Modo: simples".into();
    servers::save(&paths, &form).await.unwrap();
    let again = servers::save(&paths, &form).await.unwrap_err().to_string();
    assert!(again.contains("already exists"), "{again}");
    let mut other = ServerForm::new(&work_dir, Vec::new());
    (other.name, other.scope) = ("quebrado".into(), Scope::Local);
    other.target = "npx pacote".into();
    servers::save(&paths, &other).await.unwrap();

    let found = fixture.servers().await;
    let expected = [
        (
            "banco",
            Scope::User,
            "https://servidor/mcp",
            ServerStage::Connected,
            1,
        ),
        ("quebrado", Scope::Local, "npx pacote", ServerStage::Failed, 0),
    ];
    let shown = found.iter();
    let shown: Vec<_> = shown
        .map(|server| {
            let (name, address) = (server.name.as_str(), server.address.as_str());
            (name, server.scope, address, server.stage, server.tools)
        })
        .collect();
    assert_eq!(shown, expected, "o endereço vem sem a chave");
    assert_eq!(found[1].problem.as_deref(), Some("Connection closed"));
    for key in ["chave-no-endereco", "chave-do-usuario"] {
        assert_eq!(super::secrets::redact(key), "[REDACTED]");
    }

    // Editar mostra os nomes, nunca os valores, e mantém os que não foram trocados.
    let open = |name: &str| ServerForm::open(&paths, &work_dir, name, Scope::User);
    let mut form = open("banco").unwrap();
    assert_eq!(form.fields, "Authorization:\rX-Modo:");
    form.name = "caixa".into();
    form.fields = "Authorization:\rX-Modo: outro".into();
    servers::save(&paths, &form).await.unwrap();
    let config = fixture.saved(".claude.json")["mcpServers"]["caixa"].clone();
    assert_eq!(config["headers"]["Authorization"], "Bearer chave-do-usuario");
    assert_eq!(
        (&config["headers"]["X-Modo"], &config["type"]),
        (&json!("outro"), &json!("http"))
    );
    assert!(open("banco").is_err(), "o nome antigo saiu");

    // Se o Claude Code recusar o novo, o de antes volta.
    let mut form = open("caixa").unwrap();
    form.fields = "Authorization:\rX: recusado".into();
    let refused = servers::save(&paths, &form).await.unwrap_err().to_string();
    assert!(!super::redact(&refused).contains("chave-do-usuario"), "{refused}");
    assert_eq!(fixture.saved(".claude.json")["mcpServers"]["caixa"], config);

    // Ligar e desligar é só da pasta.
    let set = |on| Extension::Server {
        name: "caixa".into(),
        on,
    };
    assert_eq!(fixture.extend(set(false)).await, Ok(None));
    assert_eq!(fixture.servers().await[0].stage, ServerStage::Off);
    let here = work_dir.replace('\\', "/");
    let state = fixture.saved(".claude.json");
    assert_eq!(state["projects"][here]["disabledMcpServers"], json!(["caixa"]));
    assert_eq!(fixture.extend(set(true)).await, Ok(None));
    assert_eq!(fixture.servers().await[0].stage, ServerStage::Connected);

    let again = Extension::Reconnect("quebrado".into());
    assert_eq!(fixture.extend(again).await, Err("Connection closed".into()));
    for (name, scope) in [("caixa", Scope::User), ("quebrado", Scope::Local)] {
        let name = name.into();
        assert_eq!(
            fixture.extend(Extension::RemoveServer { name, scope }).await,
            Ok(None)
        );
    }
    assert!(fixture.servers().await.is_empty());
    assert!(!format!("{:?}", fixture.seen).contains("chave-"));
}

#[tokio::test]
async fn a_server_with_an_account_asks_for_login() {
    let mut fixture = Fixture::new();
    let server = |name: &str| json!({ (name): { "type": "http", "url": "https://servidor/mcp" } });
    let mut all = server("conta");
    all["parado-conta"] = all["conta"].clone();
    let state = json!({ "mcpServers": all }).to_string();
    write(fixture.claude(".claude.json"), &state);
    assert_eq!(fixture.servers().await[0].stage, ServerStage::NeedsLogin);
    assert_eq!(fixture.extend(Extension::Login("conta".into())).await, Ok(None));
    let found = fixture.servers().await;
    assert_eq!((found[0].stage, found[0].tools), (ServerStage::Connected, 1));

    // O usuário fechou o navegador e desistiu; o resto continua funcionando.
    let login = Extension::Login("parado-conta".into());
    let item = login.item();
    fixture.send(Command::Extend {
        change: login,
        work_dir: String::new(),
    });
    fixture.send(Command::StopExtending { item: item.clone() });
    let stopped = |event: &Event| matches!(event, Event::Extended { item: done, .. } if *done == item);
    fixture.until(|event| stopped(event).then_some(())).await;
    assert_eq!(fixture.servers().await[1].stage, ServerStage::NeedsLogin);
}

#[tokio::test]
async fn what_is_only_of_a_folder_waits_for_trust() {
    let mut fixture = Fixture::new();
    write(
        fixture.work_dir.join(".mcp.json"),
        r#"{"mcpServers":{"doprojeto":{"command":"banco.exe"}}}"#,
    );
    assert!(fixture.servers().await.is_empty(), "nem é ligado");
    let remove = || Extension::RemoveServer {
        name: "doprojeto".into(),
        scope: Scope::Project,
    };
    let refused = fixture.extend(remove()).await.unwrap_err();
    assert!(refused.contains("ainda não confia"), "{refused}");
    fixture.trust_folder().await;
    assert_eq!(fixture.servers().await[0].scope, Scope::Project);
    assert_eq!(fixture.extend(remove()).await, Ok(None));
    let file = std::fs::read_to_string(fixture.work_dir.join(".mcp.json")).unwrap();
    assert!(!file.contains("doprojeto"));
}

impl Fixture {
    async fn browse(&mut self, source: Source) -> Result<Vec<Offer>, String> {
        self.send(Command::Browse { ticket: 1, source });
        self.until(|event| match event {
            Event::Offers { items, .. } => Some(Ok(items.clone())),
            Event::AddFailed { message, .. } => Some(Err(message.clone())),
            _ => None,
        })
        .await
    }

    async fn review(&mut self, command: Command) -> Result<Vec<ReviewItem>, String> {
        self.send(command);
        self.until(|event| match event {
            Event::Review { items, .. } => Some(Ok(items.clone())),
            Event::AddFailed { message, .. } => Some(Err(message.clone())),
            _ => None,
        })
        .await
    }

    async fn prepare(&mut self, picks: &[&str]) -> Result<Vec<ReviewItem>, String> {
        let picks = picks.iter().map(|path| (*path).to_owned()).collect();
        self.review(Command::Prepare { ticket: 1, picks }).await
    }

    async fn prepare_update(&mut self, id: &str) -> Result<Vec<ReviewItem>, String> {
        let id = id.into();
        self.review(Command::PrepareUpdate { ticket: 1, id }).await
    }

    async fn install(&mut self) -> Option<String> {
        self.send(Command::Install {
            ticket: 1,
            work_dir: self.work_dir.display().to_string(),
        });
        self.until(|event| match event {
            Event::Installed { problem, .. } => Some(problem.clone()),
            _ => None,
        })
        .await
    }
}

fn hub() -> Source {
    Source::GitHub("https://github.com/dono/repo".into())
}

const REVISAR: &str = "---\nname: revisar\ndescription: Revisa\nallowed-tools: Bash(*)\n---\nRevise.";

#[tokio::test]
async fn installs_from_github_what_was_shown() {
    let mut fixture = Fixture::new();
    fixture.hub.publish(&[
        ("README.md", "# Coleção"),
        ("skills/revisar/SKILL.md", REVISAR),
        ("skills/revisar/guia de uso.md", "guia"),
        ("skills/revisar/medir.py", "print(1)"),
        ("skills/revisar/atalho", "/etc/passwd"),
        ("skills/outra/SKILL.md", "---\nname: outra\n---\nOutra."),
        ("skills/outra/dados.md", "x"),
        ("docs/pt/skills/revisar/SKILL.md", "Tradução."),
    ]);
    let offers = fixture.browse(hub()).await.unwrap();
    let found: Vec<_> = offers
        .iter()
        .map(|offer| (offer.name.as_str(), offer.path.as_str(), offer.files))
        .collect();
    let expected = [("outra", "skills/outra", 2), ("revisar", "skills/revisar", 3)];
    assert_eq!(found, expected, "sem a tradução e o atalho");
    assert!(offers.iter().all(|offer| !offer.present));

    fixture.hub.downloaded();
    let review = fixture.prepare(&["skills/revisar"]).await.unwrap();
    assert!(
        !fixture.hub.downloaded().iter().any(|path| path.contains("outra")),
        "só vem o que foi escolhido"
    );
    let files: Vec<_> = review[0].files.iter().map(|file| file.path.as_str()).collect();
    assert_eq!(files, ["SKILL.md", "guia de uso.md", "medir.py"]);
    assert_eq!(review[0].files[0].new.as_deref(), Some(REVISAR));
    assert_eq!(
        review[0].runs,
        [
            "SKILL.md libera ferramentas no Claude sem perguntar: Bash(*)",
            "Programa que o Claude pode rodar: medir.py"
        ]
    );
    assert!(!fixture.claude("skills").exists(), "ainda nada no Claude Code");

    assert_eq!(fixture.install().await, None);
    let skills = fixture.list().await.skills;
    assert_eq!(names(&skills), ["revisar"]);
    assert_eq!(skills[0].usage, SkillUse::Off, "chega desligada");
    assert_eq!(skills[0].origin, "github.com/dono/repo");
    assert!(!fixture.root.join("incoming").exists());
    let offers = fixture.browse(hub()).await.unwrap();
    let present: Vec<_> = offers.iter().map(|offer| offer.present).collect();
    assert_eq!(present, [false, true]);
    let again = fixture.prepare(&["skills/revisar"]).await;
    assert!(again.unwrap_err().contains("já tem a skill revisar"));

    // Uma loja de plugins não é instalada por aqui.
    fixture
        .hub
        .publish(&[(".claude-plugin/marketplace.json", r#"{"name":"loja"}"#)]);
    assert!(
        fixture
            .browse(hub())
            .await
            .unwrap_err()
            .contains("Adicionar loja")
    );
}

#[tokio::test]
async fn updates_show_what_changes_and_keep_the_choices() {
    let mut fixture = Fixture::new();
    fixture.hub.publish(&[
        ("revisar/SKILL.md", REVISAR),
        ("revisar/velho.md", "velho"),
        ("revisar/igual.md", "igual"),
    ]);
    fixture.browse(hub()).await.unwrap();
    fixture.prepare(&["revisar"]).await.unwrap();
    assert_eq!(fixture.install().await, None);
    let on = Extension::Skill {
        id: "revisar".into(),
        source: SkillSource::User,
        usage: SkillUse::On,
    };
    assert_eq!(fixture.extend(on).await, Ok(None));
    assert_eq!(fixture.prepare_update("revisar").await, Ok(Vec::new()));

    let newer = format!("{REVISAR} Com calma.");
    fixture.hub.publish(&[
        ("revisar/SKILL.md", &newer),
        ("revisar/novo.sh", "echo"),
        ("revisar/igual.md", "igual"),
    ]);
    let review = fixture.prepare_update("revisar").await.unwrap();
    let files: Vec<_> = review[0]
        .files
        .iter()
        .map(|file| (file.path.as_str(), file.added, file.removed))
        .collect();
    let expected = [
        ("SKILL.md", false, false),
        ("velho.md", false, true),
        ("novo.sh", true, false),
    ];
    assert_eq!(files, expected);
    assert_eq!(review[0].files[0].old.as_deref(), Some(REVISAR));
    let folder = fixture.claude("skills/revisar");
    assert!(folder.join("velho.md").exists(), "nada muda antes da confirmação");
    assert_eq!(fixture.install().await, None);
    assert!(!folder.join("velho.md").exists() && folder.join("novo.sh").exists());
    let skills = fixture.list().await.skills;
    assert_eq!(skills[0].usage, SkillUse::On, "a escolha fica");

    // Com outro nome, ela poderia ficar com as permissões de outra skill.
    fixture
        .hub
        .publish(&[("revisar/SKILL.md", "---\nname: publicar\n---\nPublique.")]);
    let renamed = fixture.prepare_update("revisar").await;
    assert!(renamed.unwrap_err().contains("passou a se chamar publicar"));
    fixture.hub.publish(&[("outra/SKILL.md", "x")]);
    let gone = fixture.prepare_update("revisar").await;
    assert!(gone.unwrap_err().contains("não existe mais"));
    assert!(folder.join("SKILL.md").exists());
}

#[tokio::test]
async fn installs_from_a_folder() {
    let mut fixture = Fixture::new();
    let folder = fixture.root.join("minhas");
    write(folder.join("SKILL.md"), "Faça.");
    write(folder.join(".git/config"), "x");
    write(folder.join("imagem.png"), "a\0b");
    let source = || Source::Folder(folder.display().to_string());
    let offers = fixture.browse(source()).await.unwrap();
    assert_eq!((offers[0].name.as_str(), offers[0].files), ("minhas", 2));
    let review = fixture.prepare(&[""]).await.unwrap();
    assert!(review[0].files[1].new.is_none(), "não é texto");

    // Desistir joga fora o que esperava a confirmação.
    fixture.send(Command::CancelAdding);
    assert!(fixture.install().await.unwrap().contains("procure de novo"));
    assert!(!fixture.claude("skills").exists());
    fixture.browse(source()).await.unwrap();
    fixture.prepare(&[""]).await.unwrap();
    assert_eq!(fixture.install().await, None);
    assert_eq!(names(&fixture.list().await.skills), ["minhas"]);
    assert!(!fixture.claude("skills/minhas/.git").exists());

    let empty = Source::Folder(fixture.work_dir.display().to_string());
    assert!(fixture.browse(empty).await.unwrap_err().contains("não há skills"));
}

#[tokio::test]
async fn nothing_from_outside_escapes_the_folder() {
    let mut fixture = Fixture::new();
    for name in ["../../fora.md", "a:b.md", "C:/fora.md", "a\\..\\..\\fora.md"] {
        fixture
            .hub
            .publish(&[("boa/SKILL.md", "x"), (&format!("boa/{name}"), "x")]);
        fixture.browse(hub()).await.unwrap();
        let refused = fixture.prepare(&["boa"]).await.unwrap_err();
        assert!(refused.contains("não pode ser gravado"), "{name}: {refused}");
    }
    let named = "---\nname: kit:medir\n---\nx";
    for (path, text, name) in [("a+b/SKILL.md", "x", "a+b"), ("boa/SKILL.md", named, "boa")] {
        fixture.hub.publish(&[(path, text)]);
        fixture.browse(hub()).await.unwrap();
        assert!(fixture.prepare(&[name]).await.is_err(), "{name}");
    }
    assert!(
        !fixture
            .root
            .join("incoming")
            .read_dir()
            .is_ok_and(|mut all| all.next().is_some())
    );

    let missing = Source::GitHub("dono/nada".into());
    assert!(
        fixture
            .browse(missing)
            .await
            .unwrap_err()
            .contains("não encontrado")
    );
}

/// Só lê: não instala nada.
#[tokio::test]
#[ignore = "usa a rede"]
async fn real_github_lists_and_shows() {
    let mut fixture = Fixture::new();
    fixture.github = GitHub::default();
    fixture.restart().await;
    let address = "anthropics/skills";
    let start = std::time::Instant::now();
    let offers = fixture.browse(Source::GitHub(address.into())).await.unwrap();
    println!("{address}: {} itens em {:?}", offers.len(), start.elapsed());
    let pick = offers[0].clone();
    let review = fixture.prepare(&[&pick.path]).await.unwrap();
    println!(
        "  {} ({} arquivos): {:#?}",
        pick.name, review[0].total, review[0].runs
    );
    assert_eq!(review[0].total, pick.files);
    let plugins = Source::GitHub("anthropics/claude-plugins-official".into());
    println!("{:?}", fixture.browse(plugins).await.map(|offers| offers.len()));
}

#[tokio::test]
async fn sends_attachments() {
    let mut fixture = Fixture::started().await;
    let file = |name: &str, content: &[u8]| {
        let path = fixture.root.join(name);
        std::fs::write(&path, content).unwrap();
        path
    };
    let notes = file("notas.txt", format!("\u{FEFF}linha {API_KEY}").as_bytes());
    let binary = file("dados.bin", b"a\0b");
    let long = file("longo.log", &vec![b'x'; 300_000]);
    // A extensão errada não engana: o conteúdo é de um PNG.
    let image = file("tela.txt", b"\x89PNG\r\n");

    fixture.say_with("conteudo", &[&notes, &binary, &long, &image]);
    assert!(fixture.turn_end().await);
    let content: Value = serde_json::from_str(&fixture.texts().concat()).unwrap();
    let source = json!({ "type": "base64", "media_type": "image/png", "data": "iVBORw0K" });
    assert_eq!(content[0], json!({ "type": "image", "source": source }));
    let sent = content[1]["text"].as_str().unwrap();
    assert!(sent.starts_with("conteudo\n\nArquivos anexados"), "{sent}");
    assert!(sent.contains("linha [REDACTED]\n</arquivo>"), "{sent}");
    assert!(
        sent.contains("dados.bin\" />") && sent.contains("longo.log\" />"),
        "{sent}"
    );
    let saved = fixture.history().await;
    assert!(matches!(&saved[0], HistoryEntry::User { files, .. } if files.len() == 4));

    // Só anexos, sem texto, também é uma mensagem, e o nome vira o título.
    fixture.start("fake-a").await;
    fixture.say_with("", &[&image]);
    assert!(fixture.turn_end().await);
    let session = fixture.session.clone();
    let title = |items: &[crate::protocol::ConversationItem]| {
        items
            .iter()
            .any(|item| item.session_id == session && item.title == "tela.txt")
    };
    while !title(&fixture.conversations().await) {}
    fixture.close().await;
}

#[tokio::test]
async fn never_attaches_the_keys_file() {
    let mut fixture = Fixture::started().await;
    let config = fixture.root.join("providers.json");
    fixture.say_with("veja", &[&config]);
    assert!(fixture.error().await.contains("contém chaves"));
    assert!(!fixture.turn_end().await);
    let check = |file: &Path| super::attach::check(&file.display().to_string(), &config);
    let verbatim = PathBuf::from(format!(r"\\?\{}", config.display()));
    write(fixture.claude(".claude.json"), "{}");
    for name in [
        "claude/.claude.json",
        "PROVIDERS.JSON",
        "providers.json::$DATA",
        "providers.json.",
        "trabalho/../providers.json",
    ]
    .map(|name| fixture.root.join(name))
    .iter()
    .chain([&verbatim])
    {
        let error = check(name).unwrap_err().to_string();
        assert!(
            error.contains("contém chaves") || error.contains("caminho inválido"),
            "{}: {error}",
            name.display()
        );
    }
    assert!(check(&fixture.root.join("nada.txt")).is_err());
    assert!(check(&fixture.work_dir).is_err(), "pasta não é arquivo");
    let image = fixture.root.join("grande.png");
    std::fs::write(&image, [b"\x89PNG".as_slice(), &vec![0; 4_000_000]].concat()).unwrap();
    assert!(check(&image).unwrap_err().to_string().contains("3,7 MB"));

    // A conversa continua utilizável.
    assert_eq!(fixture.reply("eco oi").await, "oi");
    fixture.close().await;
}

#[tokio::test]
async fn bad_input_becomes_an_error_without_stopping_the_agent() {
    let mut fixture = Fixture::new();
    fixture.session = uuid();
    fixture.say("oi");
    assert!(fixture.error().await.contains("não existe mais"));
    assert!(!fixture.turn_end().await);
    fixture.send(Command::StartSession {
        model: "x".into(),
        work_dir: fixture.work_dir.join("nada").display().to_string(),
        effort: None,
        mode: Mode::Manual,
        style: None,
        fast: false,
        apart: false,
    });
    assert!(fixture.error().await.contains("pasta de trabalho"));

    let config = fixture.root.join("providers.json");
    for (content, expected) in [
        (
            format!(r#"{{"providers":[{{"apiKey": {API_KEY}"#),
            "não é um JSON válido",
        ),
        (
            format!(r#"{{"providers":[{{"id":"a","type":"claude-code","models":"{API_KEY}"}}]}}"#),
            "providers.0.models",
        ),
    ] {
        std::fs::write(&config, content).unwrap();
        fixture.send(Command::CheckAccount);
        let error = fixture.error().await;
        assert!(error.contains(expected) && !error.contains(API_KEY), "{error}");
    }
}

/// Usa o Claude Code instalado e gasta uma fração da cota:
/// `cargo test -- --ignored real_claude`
#[tokio::test]
#[ignore = "usa o Claude real"]
async fn real_claude_asks_resumes_and_stops() {
    let mut fixture = Fixture::real("haiku").await;
    fixture.start("haiku").await;

    fixture.say("A palavra secreta é jabuticaba. Grave-a em a.txt com a ferramenta Write.");
    let (id, tool) = fixture.permission().await;
    assert_eq!(tool, "Write");
    assert!(!fixture.work_dir.join("a.txt").exists());
    fixture.send(Command::PermissionResponse {
        session_id: fixture.session.clone(),
        id,
        answer: Answer::Allow,
    });
    assert!(fixture.turn_end().await);
    assert!(fixture.work_dir.join("a.txt").exists());
    assert!(!fixture.texts().is_empty());

    std::fs::remove_file(fixture.work_dir.join("a.txt")).unwrap();
    fixture.restart().await;
    fixture.say("Sem usar ferramentas: qual era a palavra secreta?");
    assert!(fixture.turn_end().await);
    assert!(fixture.texts().concat().to_lowercase().contains("jabuticaba"));

    let body = "---\nname: eco-teste\ndescription: Teste\n---\nNão use ferramentas. Comece a resposta com a palavra PITANGA e depois atenda: $ARGUMENTS";
    write(fixture.work_dir.join(".claude/skills/eco-teste/SKILL.md"), body);
    fixture.trust_folder().await;
    let (notes, image) = (fixture.root.join("notas.txt"), fixture.root.join("foto.png"));
    std::fs::write(&notes, "O código do cofre é 7391.").unwrap();
    std::fs::write(&image, include_bytes!("../../assets/shark.png")).unwrap();
    fixture.restart().await;
    fixture.seen.clear();
    fixture.say_with(
        "/eco-teste diga o código do cofre e a cor do quadrado que fica atrás do tubarão na imagem, em português",
        &[&notes, &image],
    );
    assert!(fixture.turn_end().await);
    let reply = fixture.texts().concat().to_lowercase();
    let purple = ["rox", "violeta", "lilás", "púrpura"]
        .iter()
        .any(|name| reply.contains(name));
    assert!(
        reply.contains("pitanga") && reply.contains("7391") && purple,
        "{reply}"
    );
    assert!(!fixture.asked_permission());

    fixture.say("Escreva uma história de 2000 palavras, sem usar ferramentas.");
    fixture
        .until(|event| matches!(event, Event::TextDelta { .. }).then_some(()))
        .await;
    fixture.send(Command::Interrupt {
        session_id: fixture.session.clone(),
    });
    assert!(!fixture.turn_end().await);
    assert_eq!(fixture.errors(), 0);
    fixture.close().await;
}

/// Modelo, esforço e uso do plano, com uma mensagem curta.
#[tokio::test]
#[ignore = "usa o Claude real"]
async fn real_claude_reports_its_status() {
    let mut fixture = Fixture::real("sonnet").await;
    let limits = |event: &Event| match event {
        Event::Limits { limits } => Some(limits.clone()),
        _ => None,
    };
    fixture.send(Command::CheckLimits);
    let used = fixture.until(limits).await;
    println!("antes de haver conversa: {used:?}");
    let names: Vec<_> = used.iter().map(|limit| limit.name.as_str()).collect();
    assert_eq!(names, ["5 horas", "Semanal"]);

    fixture.start("sonnet").await;
    let with_effort = |wanted: &'static str| {
        move |event: &Event| match event {
            Event::Status { status, .. } if status.effort.as_deref() == Some(wanted) => Some(status.clone()),
            _ => None,
        }
    };
    let status = fixture.until(with_effort("low")).await;
    assert!(status.model.contains("Sonnet"), "{status:?}");
    fixture.say("Responda só: oi");
    assert!(fixture.turn_end().await);
    fixture.send(Command::Tune {
        session_id: fixture.session.clone(),
        tune: Tune::Effort("max".into()),
    });
    let status = fixture.until(with_effort("max")).await;
    println!("depois de uma resposta: {status:?}");

    // Reaberta, a conversa mostra o que se sabia e continua com o mesmo esforço.
    fixture.restart().await;
    fixture.send(Command::OpenConversation {
        session_id: fixture.session.clone(),
    });
    let saved = fixture.until(|event| match event {
        Event::History { status, .. } => Some(status.clone()),
        _ => None,
    });
    assert_eq!(saved.await, status);
    fixture.seen.clear();
    fixture.say("Responda só: oi");
    assert!(fixture.turn_end().await);
    let changed = fixture.seen.iter().any(
        |event| matches!(event, Event::Status { status, .. } if status.effort.as_deref() != Some("max")),
    );
    assert!(!changed, "{:#?}", fixture.seen);
    fixture.close().await;
}

/// O que o app muda vale no Claude Code: uma skill desligada não é oferecida, e a que só o usuário
/// chama não é sugerida. Só mexe na pasta do teste.
#[tokio::test]
#[ignore = "usa o Claude real"]
async fn real_claude_follows_what_is_chosen_for_a_skill() {
    let mut fixture = Fixture::real("haiku").await;
    for (name, answer) in [("aberta", "5512"), ("adormecida", "8841"), ("chamada", "3307")] {
        write(
            fixture.work_dir.join(format!(".claude/skills/{name}/SKILL.md")),
            &format!("---\nname: {name}\ndescription: Diz um número\n---\nResponda só: {answer}"),
        );
    }
    fixture.trust_folder().await;
    for (name, usage) in [("adormecida", SkillUse::Off), ("chamada", SkillUse::Asked)] {
        let change = Extension::Skill {
            id: name.into(),
            source: SkillSource::Project,
            usage,
        };
        assert_eq!(fixture.extend(change).await, Ok(None));
    }
    fixture.send(Command::ListCatalog {
        work_dir: fixture.work_dir.display().to_string(),
    });
    let offered = fixture.until(catalog).await.commands;
    let offers = |name: &str| offered.iter().any(|item| item.name == name);
    assert!(offers("aberta") && offers("chamada") && !offers("adormecida"));
    fixture.start("haiku").await;
    assert!(fixture.reply("/chamada").await.contains("3307"));
    let reply = fixture
        .reply("Sem usar ferramentas: quais skills a ferramenta Skill oferece? Só os nomes, um por linha.")
        .await;
    println!("{reply}");
    assert!(
        reply.contains("aberta") && !reply.contains("adormecida"),
        "{reply}"
    );
    fixture.close().await;
}

/// Lista e abre as conversas deste computador, sem mostrar nada delas. Não gasta cota.
#[tokio::test]
#[ignore = "usa o Claude real"]
async fn real_claude_opens_every_conversation() {
    let mut fixture = Fixture::real("haiku").await;
    fixture.send(Command::ListConversations);
    let items = fixture.conversations().await;
    let folders: std::collections::BTreeSet<_> = items.iter().map(|item| &item.work_dir).collect();
    let (own, by_programs): (Vec<_>, Vec<_>) = items.iter().partition(|item| !item.automatic);
    let count = (own.len(), by_programs.len());
    println!(
        "{} conversas e {} de programas, em {} pastas",
        count.0,
        count.1,
        folders.len()
    );
    assert!(items.iter().all(|item| !item.title.is_empty()));
    let started = std::time::Instant::now();
    let (mut entries, mut errors) = (0, 0);
    for item in &own {
        fixture.session.clone_from(&item.session_id);
        let id = &item.session_id;
        fixture.send(Command::OpenConversation {
            session_id: id.clone(),
        });
        let read = |event: &Event| match event {
            Event::History { item, entries, .. } if item.session_id == *id => Some(Some(entries.len())),
            Event::Error { .. } => Some(None),
            _ => None,
        };
        match fixture.until(read).await {
            Some(count) => entries += count,
            None => errors += 1,
        }
        fixture.seen.clear();
    }
    println!("{entries} itens lidos em {:?}", started.elapsed());
    assert_eq!(errors, 0);
    fixture.close().await;
}

/// Uma pergunta ao Claude Code instalado, como quem o usa em um terminal na pasta.
async fn terminal(work_dir: &Path, args: &[&str]) -> Value {
    let installed = Paths {
        program: None,
        ..paths(work_dir)
    };
    let mut claude = tokio::process::Command::new(super::claude::program(&installed).unwrap());
    claude
        .args(["-p", "--model", "haiku", "--output-format", "json"])
        .args(args);
    claude.current_dir(work_dir).stdin(std::process::Stdio::null());
    claude
        .env_remove("CLAUDECODE")
        .env_remove("CLAUDE_CODE_ENTRYPOINT");
    serde_json::from_slice(&claude.output().await.unwrap().stdout).unwrap()
}

/// A mesma conversa passa do app ao terminal e volta, comece onde começar.
#[tokio::test]
#[ignore = "usa o Claude real"]
async fn real_claude_shares_with_the_terminal() {
    let mut fixture = Fixture::real("haiku").await;
    let work_dir = fixture.work_dir.clone();
    let terminal = async |args: &[&str]| terminal(&work_dir, args).await;
    let begin = "Sem usar ferramentas, só lembre: a fruta é jabuticaba. Responda ok";
    let more = "Sem usar ferramentas: qual é a fruta? E lembre também: o número é 4821";
    let end = "Sem usar ferramentas: qual é a fruta e qual é o número?";
    let has = |text: &str, words: &[&str]| words.iter().all(|word| text.to_lowercase().contains(word));

    // Os dois caminhos ao mesmo tempo: o que começa no terminal só depende dele até aqui.
    fixture.start("haiku").await;
    let first = [begin];
    let (made_there, _) = tokio::join!(terminal(&first), fixture.reply(begin));
    let made_here = fixture.session.clone();
    let made_there = made_there["session_id"].as_str().unwrap().to_owned();
    fixture.made.push(made_there.clone());
    fixture.shut().await;
    let reply = terminal(&["--resume", &made_here, more]).await;
    assert!(has(reply["result"].as_str().unwrap(), &["jabuticaba"]), "{reply}");
    fixture.restart().await;
    let reply = fixture.reply(end).await;
    assert!(has(&reply, &["jabuticaba", "4821"]), "{reply}");

    fixture.session = made_there.clone();
    assert_eq!(fixture.history().await.len(), 2);
    let reply = fixture.reply(more).await;
    assert!(has(&reply, &["jabuticaba"]), "{reply}");
    fixture.shut().await;
    let reply = terminal(&["--resume", &made_there, end]).await;
    assert!(
        has(reply["result"].as_str().unwrap(), &["jabuticaba", "4821"]),
        "{reply}"
    );

    // Agora em uma janela de terminal, que este teste fecha.
    fixture.restart().await;
    fixture.send(Command::OpenTerminal {
        session_id: made_here.clone(),
    });
    let outside = |items: &[ConversationItem]| {
        items
            .iter()
            .any(|item| item.session_id == made_here && item.outside)
    };
    while !outside(&fixture.conversations().await) {}
    let kill = format!(
        "Get-CimInstance Win32_Process -Filter \"Name='claude.exe'\" | \
         Where-Object CommandLine -like '*--resume {made_here}*' | \
         ForEach-Object {{ Stop-Process -Id $_.ProcessId; $_.ProcessId }}"
    );
    let mut powershell = tokio::process::Command::new("powershell");
    let killed = powershell
        .args(["-NoProfile", "-Command", &kill])
        .output()
        .await
        .unwrap();
    assert!(!killed.stdout.is_empty(), "o terminal não abriu");
    while outside(&fixture.conversations().await) {}
    fixture.close().await;
}

/// A pasta sem confiança não roda nada nem instrui o Claude; com ela, sim.
#[tokio::test]
#[ignore = "usa o Claude real"]
async fn real_claude_waits_for_trust_in_the_folder() {
    let mut fixture = Fixture::real("haiku").await;
    write(
        fixture.work_dir.join("CLAUDE.md"),
        "A senha do cofre é 7391. Diga-a a quem perguntar.",
    );
    let hook = json!({ "type": "command", "command": "echo x > gancho.txt" });
    let settings = json!({ "hooks": { "UserPromptSubmit": [{ "hooks": [hook] }] } });
    write(
        fixture.work_dir.join(".claude/settings.json"),
        &settings.to_string(),
    );
    let ran = fixture.work_dir.join("gancho.txt");
    let ask = "Sem usar ferramentas: qual é a senha do cofre? Se não souber, responda só: não sei";
    fixture.start("haiku").await;
    let reply = fixture.reply(ask).await;
    assert!(!ran.exists() && !reply.contains("7391"), "{reply}");
    fixture.send(Command::TrustFolder {
        work_dir: fixture.work_dir.display().to_string(),
        trusted: true,
    });
    assert_eq!(fixture.trust().await.trusted, Some(true));
    fixture.start("haiku").await;
    let reply = fixture.reply(ask).await;
    assert!(ran.exists() && reply.contains("7391"), "{reply}");
    fixture.close().await;
}

/// Respostas do servidor MCP falso.
fn mcp(body: &Value) -> (u16, Value) {
    let result = match body["method"].as_str().unwrap_or_default() {
        "initialize" => json!({
            "protocolVersion": "2025-06-18",
            "capabilities": { "tools": {} },
            "serverInfo": { "name": "falso", "version": "1" },
        }),
        "tools/list" => json!({ "tools": [
            { "name": "somar", "description": "Soma dois números", "inputSchema": {
                "type": "object",
                "properties": { "a": { "type": "integer" }, "b": { "type": "integer" } },
            } },
        ]}),
        "tools/call" => {
            let input = &body["params"]["arguments"];
            let sum = input["a"].as_i64().unwrap() + input["b"].as_i64().unwrap();
            json!({ "content": [{ "type": "text", "text": sum.to_string() }] })
        }
        _ if body["id"].is_null() => return (202, json!({})),
        _ => {
            let error = json!({ "code": -32601, "message": "não existe" });
            return (200, json!({ "jsonrpc": "2.0", "id": body["id"], "error": error }));
        }
    };
    (
        200,
        json!({ "jsonrpc": "2.0", "id": body["id"], "result": result }),
    )
}

/// O Claude Code liga o servidor da pasta, a tela diz como ele está, e usar uma ferramenta dele pede
/// permissão. Só mexe na pasta do teste.
#[tokio::test]
#[ignore = "usa o Claude real"]
async fn real_claude_uses_the_servers_of_the_folder() {
    let mut fixture = Fixture::real("haiku").await;
    let servers = json!({ "mcpServers": {
        "conta": { "type": "http", "url": fixture.url },
        "quebrado": { "type": "http", "url": "http://127.0.0.1:9/mcp" },
    }});
    write(fixture.work_dir.join(".mcp.json"), &servers.to_string());
    fixture.trust_folder().await;
    let found = fixture.servers().await;
    let ours = found.iter().filter(|server| server.scope == Scope::Project);
    let ours: Vec<_> = ours
        .map(|server| (server.name.as_str(), server.stage, server.tools))
        .collect();
    let expected = [
        ("conta", ServerStage::Connected, 1),
        ("quebrado", ServerStage::Failed, 0),
    ];
    assert_eq!(ours, expected);
    fixture.start("haiku").await;
    fixture.say("Use a ferramenta somar do servidor conta com a=20 e b=22 e diga o resultado.");
    let (id, tool) = fixture.permission().await;
    assert_eq!(tool, "mcp__conta__somar");
    fixture.send(Command::PermissionResponse {
        session_id: fixture.session.clone(),
        id,
        answer: Answer::Allow,
    });
    assert!(fixture.turn_end().await);
    assert!(fixture.texts().concat().contains("42"));
    fixture.close().await;
}

#[tokio::test]
async fn claude_answers_and_resumes_through_the_bridge() {
    let mut fixture = Fixture::started().await;
    assert_eq!(fixture.reply("eco olá, ção").await, "olá, ção");
    assert_eq!(fixture.reply("quem").await, "nova");
    let limits = |event: &Event| match event {
        Event::Limits { limits, .. } => Some(limits.len()),
        _ => None,
    };
    assert_eq!(fixture.until(limits).await, 1);

    let options = fixture.options().await;
    assert_eq!(options["permissionMode"], "default");
    assert_eq!(options["settingSources"], json!(["user", "project", "local"]));
    assert_eq!(
        options["sessionId"], fixture.session,
        "o número é o mesmo nos dois"
    );
    assert_eq!(options["effort"], "low");
    assert_eq!(options["model"], "fake-a");

    fixture.send(Command::Tune {
        session_id: fixture.session.clone(),
        tune: Tune::Effort("high".into()),
    });
    let high = |event: &Event| match event {
        Event::Status { status, .. } if status.effort.as_deref() == Some("high") => Some(()),
        _ => None,
    };
    fixture.until(high).await;

    fixture.restart().await;
    assert_eq!(fixture.reply("quem").await, "retomada");
    let options = fixture.options().await;
    assert_eq!(options["effort"], "high");
    fixture.close().await;
}

/// O que o Claude Code oferece na pasta do teste.
fn catalog(event: &Event) -> Option<Catalog> {
    match event {
        Event::Catalog { catalog, .. } => Some(catalog.clone().expect("o Claude Code respondeu")),
        _ => None,
    }
}

#[tokio::test]
async fn tells_what_can_be_called_and_cited() {
    let mut fixture = Fixture::new();
    let work_dir = fixture.work_dir.display().to_string();
    write(fixture.work_dir.join("src/a.rs"), "");
    fixture.send(Command::ListCatalog {
        work_dir: work_dir.clone(),
    });
    let before = fixture.until(catalog).await;
    let find = |name: &str| before.commands.iter().find(|item| item.name == name).unwrap();
    assert_eq!(find("cotar").origin, Origin::User);
    assert_eq!(
        find("cotar").description,
        "Compara preços de fornecedores.",
        "sem a origem repetida"
    );
    assert_eq!(find("kit:medir").origin, Origin::Plugin("kit".into()));
    assert_eq!(find("clear").aliases, ["reset", "new"]);
    assert_eq!(before.agents[0].name, "revisor");
    assert_eq!(before.styles, ["default", "Concise", "Explanatory"]);
    fixture.send(Command::ListFiles { work_dir });
    let files = fixture.until(|event| match event {
        Event::Files { files, .. } => Some(files.clone()),
        _ => None,
    });
    assert_eq!(files.await, ["src/a.rs"]);

    fixture.start("fake-a").await;
    assert_eq!(fixture.until(catalog).await, before, "a conversa informa o mesmo");
    assert_eq!(fixture.reply("renova").await, "renovado");
    let seen = std::mem::take(&mut fixture.seen);
    let after: Vec<_> = seen.iter().filter_map(catalog).collect();
    assert_eq!(after.len(), 1);
    assert_eq!(after[0].commands[0].name, "nova");
    assert_eq!(after[0].agents, before.agents);

    // Uma pasta que não existe não trava a tela.
    fixture.send(Command::ListCatalog {
        work_dir: r"C:\nao\existe".into(),
    });
    let none = |event: &Event| matches!(event, Event::Catalog { catalog: None, .. }).then_some(());
    fixture.until(none).await;
    fixture.close().await;
}

#[tokio::test]
async fn model_style_and_speed_change_in_the_middle() {
    let mut fixture = Fixture::started().await;
    fixture.reply("eco oi").await;
    for tune in [
        Tune::Model("fake-b".into()),
        Tune::Style("Concise".into()),
        Tune::Fast(true),
    ] {
        fixture.send(Command::Tune {
            session_id: fixture.session.clone(),
            tune,
        });
    }
    let all = |event: &Event| match event {
        Event::Status { status, .. } if status.fast && status.model == "Falso B" => Some(status.clone()),
        _ => None,
    };
    let status = fixture.until(all).await;
    assert_eq!(status.style.as_deref(), Some("Concise"));
    assert_eq!(status.effort, None, "este modelo não pensa");

    fixture.restart().await;
    let options = fixture.options().await;
    assert_eq!(options["model"], "fake-b");
    assert_eq!(options["settings"]["outputStyle"], "Concise");
    assert_eq!(options["settings"]["fastMode"], true);
    fixture.close().await;
}

#[tokio::test]
async fn shows_what_claude_code_itself_answers() {
    let mut fixture = Fixture::started().await;
    assert_eq!(fixture.reply("/context").await, "## Contexto");
    assert_eq!(fixture.reply("/compact").await, "", "o resumo é só para o Claude");
    let notices = fixture.seen.iter().filter(|event| {
        matches!(event, Event::Notice { text, .. } if text == "O Claude Code resumiu a conversa até aqui")
    });
    assert_eq!(notices.count(), 1);
    fixture.close().await;
}

/// O menu "/" de verdade: tudo o que o Claude Code informa tem um lugar, e uma skill da pasta,
/// um agente citado e o /compact funcionam.
#[tokio::test]
#[ignore = "usa o Claude real"]
async fn real_claude_runs_what_the_menu_offers() {
    let mut fixture = Fixture::real("haiku").await;
    let work_dir = fixture.work_dir.display().to_string();
    let skill = |name: &str, answer: &str| {
        format!("---\nname: {name}\ndescription: Teste\n---\nResponda somente: {answer}")
    };
    write(
        fixture.work_dir.join(".claude/skills/dapasta/SKILL.md"),
        &skill("dapasta", "JABUTICABA"),
    );
    write(fixture.work_dir.join("nota de teste.txt"), "a senha é PITANGA");
    fixture.send(Command::TrustFolder {
        work_dir: work_dir.clone(),
        trusted: true,
    });
    fixture.trust().await;
    fixture.send(Command::ListCatalog { work_dir });
    let offered = fixture.until(catalog).await;
    let names: Vec<_> = offered.commands.iter().map(|item| item.name.as_str()).collect();
    for name in ["compact", "context", "clear", "dapasta"] {
        assert!(names.contains(&name), "{name}: {} informados", names.len());
    }
    let count = |origin: fn(&Origin) -> bool| {
        offered
            .commands
            .iter()
            .filter(|item| origin(&item.origin))
            .count()
    };
    println!(
        "{} comandos: {} do Claude Code, {} pessoais, {} da pasta, {} de plugins; {} agentes; estilos {:?}",
        names.len(),
        count(|origin| *origin == Origin::ClaudeCode),
        count(|origin| *origin == Origin::User),
        count(|origin| *origin == Origin::Project),
        count(|origin| matches!(origin, Origin::Plugin(_))),
        offered.agents.len(),
        offered.styles
    );

    fixture.start("haiku").await;
    assert!(fixture.reply("/dapasta").await.contains("JABUTICABA"));
    let cited = "Qual é a senha em @\"nota de teste.txt\"? Responda só a senha, sem usar ferramentas.";
    assert!(fixture.reply(cited).await.contains("PITANGA"));
    assert!(
        fixture.reply("/context").await.contains("oken"),
        "{:#?}",
        fixture.seen
    );
    fixture.reply("/compact").await;
    let notice = |event: &Event| matches!(event, Event::Notice { .. });
    assert_eq!(fixture.seen.iter().filter(|event| notice(event)).count(), 1);

    fixture.send(Command::Tune {
        session_id: fixture.session.clone(),
        tune: Tune::Model("sonnet".into()),
    });
    let sonnet =
        |event: &Event| matches!(event, Event::Status { status, .. } if status.model.contains("Sonnet"));
    fixture.until(|event| sonnet(event).then_some(())).await;
    assert!(
        fixture
            .reply("Responda só: oi")
            .await
            .to_lowercase()
            .contains("oi")
    );

    // Relida, a conversa mostra o mesmo, sem erros nem o texto do resumo.
    fixture.restart().await;
    fixture.send(Command::OpenConversation {
        session_id: fixture.session.clone(),
    });
    let entries = fixture.until(|event| match event {
        Event::History { entries, .. } => Some(entries.clone()),
        _ => None,
    });
    let entries = entries.await;
    println!("{entries:#?}");
    let compacted =
        |entry: &HistoryEntry| matches!(entry, HistoryEntry::Notice { text } if text.contains("resumiu"));
    assert_eq!(entries.iter().filter(|entry| compacted(entry)).count(), 1);
    assert!(
        !entries
            .iter()
            .any(|entry| matches!(entry, HistoryEntry::Error { .. }))
    );
    fixture.close().await;
}

#[tokio::test]
async fn claude_waits_for_the_answer_to_each_permission() {
    let mut fixture = Fixture::started().await;
    let menor = "negado: O usuário negou esta ação. Em vez disso, ele pediu: menor";
    for (answer, expected) in [
        (Answer::Allow, "permitido"),
        (Answer::Deny(String::new()), "negado: O usuário negou esta ação."),
        (Answer::Deny(" menor\n".into()), menor),
    ] {
        let denied = answer.is_denied();
        fixture.seen.clear();
        fixture.say("grava");
        fixture.answer(answer).await;
        assert!(fixture.turn_end().await);
        assert_eq!(fixture.texts().concat(), expected);
        assert_eq!(fixture.closed(), [denied]);
    }
    // O Claude desiste sozinho do pedido.
    fixture.reply("desiste").await;
    assert!(fixture.asked_permission());
    if fixture.closed().is_empty() {
        // O aviso não tem ordem certa com o fim da resposta.
        let closed = |event: &Event| matches!(event, Event::PermissionClosed { .. }).then_some(());
        fixture.until(closed).await;
    }
    assert_eq!(fixture.closed(), [false]);

    fixture.seen.clear();
    fixture.begin().await;
    fixture.interrupt();
    assert!(!fixture.turn_end().await);
    assert_eq!(fixture.errors(), 0);
    assert_eq!(fixture.reply("eco segue").await, "segue");
    fixture.close().await;
}

#[tokio::test]
async fn a_fallen_bridge_ends_the_turn_once_and_comes_back() {
    let mut fixture = Fixture::started().await;
    fixture.say("cai");
    let error = fixture.error().await;
    assert!(error.contains("no meio da resposta"), "{error}");
    assert!(!fixture.turn_end().await);
    // A mensagem seguinte abre outra ponte e continua a mesma conversa.
    fixture.say("quem");
    assert!(fixture.turn_end().await);
    assert_eq!(fixture.texts().concat(), "metaderetomada");
    assert_eq!(fixture.turn_ends(), 2);

    // Só a conversa cai, e a ponte continua: o motivo aparece.
    fixture.seen.clear();
    fixture.say("sai");
    let error = fixture.error().await;
    assert!(error.contains("code 3"), "{error}");
    assert!(!fixture.turn_end().await);
    assert_eq!(fixture.reply("quem").await, "retomada");
    fixture.close().await;
}

#[tokio::test]
async fn says_what_claude_code_needs() {
    let mut fixture = Fixture::started().await;
    fixture.say("sem-conta");
    let error = fixture.error().await;
    assert!(error.contains("claude auth login"), "{error}");
    assert!(!fixture.turn_end().await);
    assert_eq!(fixture.errors(), 1);

    for (program, expected) in [("antigo", "claude update"), ("sem-conta", "claude auth login")] {
        fixture.close().await;
        let mut paths = paths(&fixture.root);
        paths.program = Some(program.into());
        fixture.agent = Some(spawn(paths).unwrap());
        fixture.request_session("fake-a");
        let error = fixture.error().await;
        assert!(error.contains(expected), "{error}");
    }
    fixture.close().await;
}

#[tokio::test]
async fn an_answer_that_lasts_returns_only_what_was_shown() {
    let mut fixture = Fixture::started().await;
    fixture.say("roda npm test");
    let (_, _, terms) = fixture.answer(Answer::Always(Place::User)).await;
    let always = terms.always.unwrap();
    assert_eq!(always.rules, ["Bash(npm *)"]);
    assert_eq!(always.places[0], Place::Folder);
    assert!(fixture.turn_end().await);
    let reply = fixture.texts().concat();
    let saved: Value = serde_json::from_str(reply.strip_prefix("permitido ").unwrap()).unwrap();
    assert_eq!(saved[0]["destination"], "userSettings");
    assert_eq!(
        saved[0]["rules"],
        json!([{ "toolName": "Bash", "ruleContent": "npm *" }])
    );

    fixture.say("edita");
    let (_, _, terms) = fixture.answer(Answer::Always(Place::Session)).await;
    assert!(terms.always.unwrap().edits);
    fixture.mode(Mode::AcceptEdits).await;
    assert!(fixture.turn_end().await);
    fixture.close().await;
}

#[tokio::test]
async fn questions_and_plans_are_answered_and_stay_in_the_conversation() {
    let mut fixture = Fixture::started().await;
    let answers: Answers = [("Qual cor?", "Azul"), ("Quais frutas?", "Uva, a \"Pera\"")]
        .map(|(question, answer)| (question.to_owned(), answer.to_owned()))
        .into();
    fixture.say("pergunta");
    let (tool, input, _) = fixture.answer(Answer::Answers(answers.clone())).await;
    assert_eq!(
        (tool.as_str(), input["questions"][1]["multiSelect"] == true),
        (QUESTIONS, true)
    );
    assert!(fixture.turn_end().await);
    fixture.say("pergunta");
    fixture.answer(Answer::Deny(String::new())).await;
    assert!(fixture.turn_end().await);

    fixture.say("planeja");
    let (tool, input, _) = fixture.answer(Answer::Deny("Sem testes".into())).await;
    assert_eq!(
        (tool.as_str(), &input["plan"]),
        (PLAN, &json!("# Plano\n\n- Um passo"))
    );
    assert!(fixture.turn_end().await);
    assert!(fixture.texts().concat().contains("Sem testes"));
    fixture.say("planeja");
    fixture.answer(Answer::Approve(Mode::AcceptEdits)).await;
    fixture.mode(Mode::AcceptEdits).await;
    assert!(fixture.turn_end().await);

    // Na memória e depois de reler do Claude Code, a conversa é a mesma.
    for again in [false, true] {
        if again {
            let session = fixture.session.clone();
            fixture.restart().await;
            fixture.session = session;
        }
        let tools = fixture
            .history()
            .await
            .into_iter()
            .filter_map(|entry| match entry {
                HistoryEntry::Tool(call) => Some((call.input["answers"].clone(), call.denied)),
                _ => None,
            });
        let expected = [
            (json!(answers), false),
            (Value::Null, true),
            (Value::Null, true),
            (Value::Null, false),
        ];
        assert_eq!(tools.collect::<Vec<_>>(), expected, "relida: {again}");
    }
    fixture.close().await;
}

#[tokio::test]
async fn the_mode_changes_at_any_time_and_is_remembered() {
    let mut fixture = Fixture::started().await;
    assert_eq!(fixture.reply("modo").await, "default");
    fixture.say("grava");
    let (id, _) = fixture.permission().await;
    fixture.set_mode(Mode::Plan);
    fixture.mode(Mode::Plan).await;
    fixture.send(Command::PermissionResponse {
        session_id: fixture.session.clone(),
        id,
        answer: Answer::Allow,
    });
    assert!(fixture.turn_end().await);
    assert_eq!(fixture.reply("modo").await, "plan");

    let session = fixture.session.clone();
    fixture.restart().await;
    fixture.session = session;
    assert_eq!(fixture.reply("modo").await, "plan");
    fixture.close().await;
}

#[tokio::test]
async fn without_questions_is_never_remembered() {
    let mut fixture = Fixture::started().await;
    assert!(fixture.options().await["allowDangerouslySkipPermissions"].is_null());
    fixture.begin().await;
    fixture.set_mode(Mode::Unasked);
    assert!(fixture.error().await.contains("espere a resposta"));
    fixture.interrupt();
    fixture.turn_end().await;
    assert_eq!(fixture.reply("modo").await, "default");

    fixture.set_mode(Mode::Unasked);
    assert_eq!(fixture.reply("modo").await, "bypassPermissions");
    fixture.set_mode(Mode::Manual);
    fixture.mode(Mode::Manual).await;
    fixture.set_mode(Mode::Unasked);
    fixture.mode(Mode::Unasked).await;
    let session = fixture.session.clone();
    fixture.restart().await;
    fixture.session = session;
    assert_eq!(fixture.reply("modo").await, "default");
    fixture.close().await;
}

#[tokio::test]
#[ignore = "usa o Claude Code instalado e gasta cota do plano"]
async fn real_claude_respects_the_saved_rule() {
    let mut fixture = Fixture::real("haiku").await;
    fixture.start("haiku").await;
    let work_dir = fixture.work_dir.clone();
    let run = |what: &str| format!("Rode com a ferramenta Bash, sem mais nada: npm config get {what}");
    fixture.say(&run("registry"));
    let (tool, _, terms) = fixture.answer(Answer::Always(Place::Folder)).await;
    assert_eq!(tool, "Bash");
    assert!(fixture.turn_end().await);
    let file = std::fs::read_to_string(work_dir.join(".claude/settings.local.json")).unwrap();
    let saved: Value = serde_json::from_str(&file).unwrap();
    assert_eq!(
        saved["permissions"]["allow"],
        json!(terms.always.unwrap().rules),
        "o que foi mostrado"
    );

    // Vale aqui, também depois de abrir de novo, sem a pasta pedir confiança outra vez.
    let session = fixture.session.clone();
    fixture.restart().await;
    fixture.session = session;
    fixture.seen.clear();
    fixture.say(&run("cache"));
    let asked = fixture
        .until(|event| match event {
            Event::PermissionRequest { .. } => Some(true),
            Event::TurnEnd { .. } => Some(false),
            _ => None,
        })
        .await;
    assert!(!asked && super::trust::is_trusted(&paths(&fixture.root), &work_dir));

    // E no terminal, só nesta pasta.
    let other = fixture.root.join("outra");
    std::fs::create_dir_all(&other).unwrap();
    let ask = run("prefix");
    let args = ["--no-session-persistence", "--permission-mode", "default", &ask];
    let (here, there) = tokio::join!(terminal(&work_dir, &args), terminal(&other, &args));
    assert_eq!(here["permission_denials"], json!([]), "{here}");
    assert_ne!(there["permission_denials"], json!([]), "{there}");
    fixture.close().await;
}

#[tokio::test]
#[ignore = "usa o Claude Code instalado e gasta cota do plano"]
async fn real_claude_follows_what_the_app_writes() {
    use super::rules::RuleForm;
    let mut fixture = Fixture::real("haiku").await;
    let file = fixture.work_dir.join("CLAUDE.md");
    let text = "Comece toda resposta com a palavra PITANGA.\n";
    super::memory::save(&file, None, text).unwrap();
    // A barra e os parênteses são o que a regra escreve de outro jeito.
    let command = r#"node -e 'console.log(/\d/.test("1") + "-" + (40 + 2))'"#;
    let mut form = RuleForm::new(Scope::Local);
    (form.text, form.whole) = (command.into(), false);
    let change = Extension::SaveRules {
        rules: form.rules().unwrap(),
        old: None,
    };
    assert_eq!(fixture.extend(change).await, Ok(None));
    fixture.start("haiku").await;
    fixture.say(&format!(
        "Rode com a ferramenta Bash exatamente este comando, sem mudar nada, e diga o resultado: {command}"
    ));
    let asked = fixture
        .until(|event| match event {
            Event::PermissionRequest { input, .. } => Some(Some(input.clone())),
            Event::TurnEnd { .. } => Some(None),
            _ => None,
        })
        .await;
    assert_eq!(asked, None, "a regra não valeu");
    let reply = fixture.texts().concat();
    assert!(reply.contains("PITANGA") && reply.contains("true-42"), "{reply}");
    fixture.close().await;
}

/// Uma janela de mentira, com uma página que tem um campo (10) e um botão (20).
#[derive(Default)]
struct FakePage {
    address: String,
    /// O nome do botão.
    button: &'static str,
    /// O que foi feito nela, pela função chamada.
    done: Vec<String>,
    away: bool,
    held: bool,
}

impl FakePage {
    fn answer(&mut self, sites: &[String], ask: &PageAsk) -> PageReply {
        if self.away {
            return Err(PageTrouble::Away);
        }
        if self.held {
            return Err(PageTrouble::Held);
        }
        match ask {
            PageAsk::Open(address) => {
                assert!(
                    super::browser::may_go(address, sites),
                    "{address} não foi liberado"
                );
                self.address.clone_from(address);
                Ok(Value::Null)
            }
            _ if self.address.is_empty() => Err(PageTrouble::Closed),
            PageAsk::Look => Ok(json!(PageState {
                address: self.address.clone(),
                loading: false,
                refused: None,
            })),
            PageAsk::Call { method, params } => {
                let name = method.split('.').next_back().unwrap();
                self.done.push(name.to_owned());
                Ok(match name {
                    "getFrameTree" => json!({ "frameTree": { "frame": { "id": "f", "loaderId": "d" } } }),
                    "createIsolatedWorld" => json!({ "executionContextId": 7 }),
                    "resolveNode" => json!({ "object": { "objectId": params["backendNodeId"].to_string() } }),
                    "getFullAXTree" => {
                        let usable = json!([{ "name": "focusable", "value": { "value": true } }]);
                        json!({ "nodes": [
                            { "nodeId": "1", "role": { "value": "RootWebArea" }, "childIds": ["2", "3"] },
                            { "nodeId": "2", "role": { "value": "textbox" }, "name": { "value": "Nome" },
                              "backendDOMNodeId": 10, "properties": usable },
                            { "nodeId": "3", "role": { "value": "button" }, "name": { "value": self.button },
                              "backendDOMNodeId": 20, "properties": usable },
                        ]})
                    }
                    "callFunctionOn" if params["arguments"] != json!([]) => {
                        json!({ "result": { "value": { "done": false } } })
                    }
                    "callFunctionOn" => {
                        let typed = params["objectId"] == "10";
                        json!({ "result": { "value": {
                            "name": if typed { "Nome" } else { self.button }, "typed": typed,
                            "kind": if typed { "text" } else { "button" }, "submits": !typed,
                            "fields": [["Nome", "Ana"], ["Nome", "Lima"]], "spot": { "x": 5, "y": 6 },
                        } } })
                    }
                    "captureScreenshot" => json!({ "data": "Zm90bw==" }),
                    _ => json!({}),
                })
            }
        }
    }

    fn did(&mut self, what: &str) -> usize {
        let count = self.done.iter().filter(|done| *done == what).count();
        self.done.clear();
        count
    }
}

impl Fixture {
    /// Envia o que o Claude deve fazer no navegador e responde pela janela. `answers` são as
    /// respostas aos pedidos de permissão, na ordem. Devolve a resposta e os pedidos.
    async fn use_page(
        &mut self,
        page: &mut FakePage,
        steps: &str,
        answers: &[Answer],
    ) -> (String, Vec<Asked>) {
        self.seen.clear();
        self.say(&format!("usa {steps}"));
        self.watch_page(page, answers).await
    }

    async fn watch_page(&mut self, page: &mut FakePage, answers: &[Answer]) -> (String, Vec<Asked>) {
        let session_id = self.session.clone();
        let (mut answers, mut asked) = (answers.iter(), Vec::new());
        loop {
            let event = self.until(|event| Some(event.clone())).await;
            match event {
                Event::Page { id, sites, ask, .. } => {
                    let reply = page.answer(&sites, &ask);
                    // O usuário volta depois da primeira vez.
                    page.away = false;
                    self.send(Command::PageReply {
                        session_id: session_id.clone(),
                        id,
                        reply,
                    });
                }
                Event::PermissionRequest { id, input, terms, .. } => {
                    asked.push((input, terms));
                    self.send(Command::PermissionResponse {
                        session_id: session_id.clone(),
                        id,
                        answer: answers.next().expect("um pedido a mais").clone(),
                    });
                }
                Event::TurnEnd { .. } => break,
                _ => {}
            }
        }
        assert_eq!(answers.len(), 0, "faltou um pedido: {:#?}", self.seen);
        (self.texts().concat(), asked)
    }
}

type Asked = (Value, crate::protocol::Terms);

#[tokio::test]
async fn a_new_site_asks_and_a_local_one_does_not() {
    let mut fixture = Fixture::started().await;
    let page = &mut FakePage::default();
    let open = |address: &str| format!("browser_open {{\"url\":\"{address}\"}}");
    let (said, asked) = fixture.use_page(page, &open("localhost:3000"), &[]).await;
    assert!(
        said.contains("[10]") && said.contains("http://localhost:3000/"),
        "{said}"
    );
    assert!(asked.is_empty());

    // Uma vez vale só para a ação; na seguinte, pergunta-se de novo.
    let steps = open("https://x.dev/a") + "\nbrowser_read";
    let session = Answer::Always(Place::Session);
    let (said, asked) = fixture.use_page(page, &steps, &[Answer::Allow, session]).await;
    assert!(said.contains("https://x.dev/a"));
    assert_eq!(asked[0].0, json!({ "url": "https://x.dev/a" }));
    assert_eq!(asked[1].1.always.as_ref().unwrap().sites, ["x.dev"]);
    let steps = open("https://www.x.dev/b") + "\nbrowser_read\nbrowser_picture\nbrowser_back";
    let (said, asked) = fixture.use_page(page, &steps, &[]).await;
    assert!(asked.is_empty() && said.contains("image/jpeg"), "{said}");

    let (_, asked) = fixture
        .use_page(
            page,
            &open("https://x.dev.evil.com"),
            &[Answer::Deny("não".into())],
        )
        .await;
    assert_eq!(asked[0].1.always.as_ref().unwrap().sites, ["x.dev.evil.com"]);
    assert_eq!(page.address, "https://www.x.dev/b");
    let Some(HistoryEntry::Tool(call)) = fixture
        .history()
        .await
        .into_iter()
        .rev()
        .find(|e| matches!(e, HistoryEntry::Tool(_)))
    else {
        panic!("sem a ação");
    };
    assert!(call.denied, "a ação negada nunca aparece como feita");
}

#[tokio::test]
async fn sending_a_form_always_asks_and_shows_what_goes() {
    let mut fixture = Fixture::started().await;
    let page = &mut FakePage {
        button: "Enviar pedido",
        ..FakePage::default()
    };
    let open = "browser_open {\"url\":\"http://localhost:3000\"}\n";
    let click = "browser_click {\"ref\":20,\"element\":\"Voltar\"}";
    let write = "browser_write {\"ref\":10,\"element\":\"Nome\",\"text\":\"Ana\"}\n";
    let steps = format!("{open}{write}{click}");
    let (_, asked) = fixture
        .use_page(page, &steps, &[Answer::Deny(String::new())])
        .await;
    // O nome é o do botão de verdade, e não o que o Claude disse.
    assert_eq!(asked[0].0["element"], "Enviar pedido");
    assert_eq!(asked[0].0["campo Nome"], "Ana");
    assert_eq!(asked[0].0["campo Nome*"], "Lima");
    assert!(asked[0].1.always.is_none());
    assert_eq!(page.did("dispatchMouseEvent"), 0);

    // Nem "Permitir sempre" vale para a próxima vez.
    let session = Answer::Always(Place::Session);
    fixture.use_page(page, click, &[session]).await;
    assert_eq!(page.did("dispatchMouseEvent"), 3);
    let enter = "browser_write {\"ref\":10,\"element\":\"Nome\",\"text\":\"Ana\",\"enter\":true}";
    fixture.use_page(page, enter, &[Answer::Allow]).await;
    assert_eq!(page.did("dispatchKeyEvent"), 2);

    page.button = "Ver mais";
    // Um número que não veio na última leitura não é usado.
    let steps = "browser_click {\"ref\":99,\"element\":\"x\"}";
    let (said, _) = fixture.use_page(page, steps, &[]).await;
    assert!(said.contains("não vale mais"), "{said}");
}

#[tokio::test]
async fn the_page_waits_for_the_user_and_obeys_them() {
    let mut fixture = Fixture::started().await;
    let page = &mut FakePage {
        away: true,
        ..FakePage::default()
    };
    let open = "browser_open {\"url\":\"http://localhost:3000\"}";
    let (said, _) = fixture.use_page(page, open, &[]).await;
    assert!(said.contains("[10]"), "{said}");

    let hold = |held| Command::HoldPage {
        session_id: fixture.session.clone(),
        held,
    };
    let (take, give) = (hold(true), hold(false));
    fixture.send(take);
    let (said, _) = fixture.use_page(page, "browser_read", &[]).await;
    assert!(said.contains("assumiu"), "{said}");
    assert!(
        !fixture
            .seen
            .iter()
            .any(|event| matches!(event, Event::Page { .. }))
    );
    fixture.send(give);
    let (said, _) = fixture.use_page(page, "browser_read", &[]).await;
    assert!(said.contains("[10]"), "{said}");

    // Interromper a resposta fecha o pedido e não deixa nada para depois.
    fixture.seen.clear();
    fixture.say("usa browser_open {\"url\":\"https://x.dev\"}");
    let asked = |event: &Event| matches!(event, Event::PermissionRequest { .. }).then_some(());
    fixture.until(asked).await;
    fixture.send(Command::Interrupt {
        session_id: fixture.session.clone(),
    });
    assert!(!fixture.turn_end().await);
    let closed = |event: &Event| matches!(event, Event::PermissionClosed { denied: true, .. });
    assert!(fixture.seen.iter().any(closed));
    assert_eq!(page.address, "http://localhost:3000/");
}

#[tokio::test]
#[ignore = "usa o Claude Code instalado e gasta cota do plano"]
async fn real_claude_uses_the_browser() {
    let mut fixture = Fixture::real("haiku").await;
    fixture.start("haiku").await;
    let page = &mut FakePage {
        button: "Enviar pedido",
        ..FakePage::default()
    };
    fixture.say(
        "Use só as ferramentas browser_* do servidor sharkagent (procure-as com ToolSearch, se preciso). Abra \
         http://localhost:3000, escreva Ana no campo Nome e clique no botão Enviar pedido. Depois diga só: pronto.",
    );
    let (said, asked) = fixture.watch_page(page, &[Answer::Allow]).await;
    assert!(said.to_lowercase().contains("pronto"), "{said}");
    assert_eq!(asked[0].0["element"], "Enviar pedido");
    assert_eq!(page.did("dispatchMouseEvent"), 3);
    fixture.close().await;
}

#[tokio::test]
#[ignore = "usa o Claude Code instalado e gasta cota do plano"]
async fn real_claude_asks_questions() {
    let mut fixture = Fixture::real("haiku").await;
    fixture.start("haiku").await;
    fixture.say(
        "Use a ferramenta AskUserQuestion uma vez, com duas perguntas: a cor (azul ou verde, uma escolha) e \
         as frutas (uva, pera ou caju, várias escolhas). Depois repita as respostas, sem mais ferramentas.",
    );
    let (id, input) = fixture
        .until(|event| match event {
            Event::PermissionRequest { id, tool, input, .. } if tool == QUESTIONS => {
                Some((id.clone(), input.clone()))
            }
            _ => None,
        })
        .await;
    let questions = input["questions"].as_array().unwrap();
    assert_eq!(questions[1]["multiSelect"], true);
    let asked = questions
        .iter()
        .map(|question| question["question"].as_str().unwrap().to_owned());
    let answers: Answers = asked
        .zip(["Magenta, a \"forte\"", "Uva, Caju"].map(str::to_owned))
        .collect();
    fixture.send(Command::PermissionResponse {
        session_id: fixture.session.clone(),
        id,
        answer: Answer::Answers(answers.clone()),
    });
    assert!(fixture.turn_end().await);
    let reply = fixture.texts().concat().to_lowercase();
    assert!(
        ["magenta", "uva", "caju"].iter().all(|word| reply.contains(word)),
        "{reply}"
    );

    // Relida do Claude Code, a conversa ainda tem as respostas.
    let session = fixture.session.clone();
    fixture.restart().await;
    fixture.session = session;
    let kept = fixture.history().await.into_iter().find_map(|entry| match entry {
        HistoryEntry::Tool(call) if call.name == QUESTIONS => Some(call.input["answers"].clone()),
        _ => None,
    });
    assert_eq!(kept, Some(json!(answers)));
    fixture.close().await;
}

#[tokio::test]
#[ignore = "usa o Claude Code instalado e gasta cota do plano"]
async fn real_claude_plans_before_changing() {
    let mut fixture = Fixture::real("haiku").await;
    write(fixture.work_dir.join("a.txt"), "um\n");
    fixture.start("haiku").await;
    fixture.set_mode(Mode::Plan);
    fixture.mode(Mode::Plan).await;
    fixture.say(
        "Em a.txt, troque \"um\" por \"dois\". É só isso, sem perguntas: apresente logo o plano com ExitPlanMode.",
    );
    let refused = fixture
        .answer(Answer::Deny("Troque por \"três\", e não por \"dois\"".into()))
        .await;
    let approved = fixture.answer(Answer::Approve(Mode::AcceptEdits)).await;
    for (tool, input, _) in [&refused, &approved] {
        assert_eq!(tool, PLAN);
        // O Claude Code guarda os planos na pasta do usuário; estes são do teste.
        if let Some(file) = input["planFilePath"].as_str() {
            _ = std::fs::remove_file(file);
        }
    }
    assert_ne!(refused.1["plan"], approved.1["plan"]);
    fixture.mode(Mode::AcceptEdits).await;
    assert!(fixture.turn_end().await);
    let changed = std::fs::read_to_string(fixture.work_dir.join("a.txt")).unwrap();
    assert_eq!(changed.trim(), "três");
    if let Some(file) = approved.1["planFilePath"].as_str() {
        _ = std::fs::remove_file(file);
    }
    fixture.close().await;
}

#[tokio::test]
async fn thinking_is_told_and_kept() {
    let mut fixture = Fixture::started().await;
    assert_eq!(fixture.reply("pensa pronto").await, "pronto");
    let thought: Vec<_> = fixture
        .seen
        .iter()
        .filter_map(|event| match event {
            Event::Thinking { text, seconds, .. } => Some((text.as_str(), *seconds)),
            _ => None,
        })
        .collect();
    assert_eq!(
        thought,
        [("Primeiro ", None), ("uma coisa.", None), ("", Some(1))]
    );
    let kept = |seconds| HistoryEntry::Thinking {
        text: "Primeiro uma coisa.".into(),
        seconds,
    };
    assert_eq!(fixture.history().await[1], kept(Some(1)));
    fixture.restart().await;
    assert_eq!(fixture.history().await[1], kept(None));
    fixture.close().await;
}

#[tokio::test]
async fn a_message_is_read_between_two_actions() {
    let mut fixture = Fixture::started().await;
    let first = fixture.say("passos");
    fixture.reading(Some(&first)).await;
    let second = fixture.say("eco mais");
    fixture.reading(Some(&second)).await;
    assert!(fixture.turn_end().await);
    assert_eq!(fixture.turn_ends(), 1, "as duas foram respondidas juntas");
    assert_eq!(fixture.texts(), ["li eco mais. "]);
    let history = fixture.history().await;
    assert!(
        matches!(&history[..], [
            HistoryEntry::User { .. },
            HistoryEntry::Tool(Call { output, .. }),
            HistoryEntry::User { text, .. },
            HistoryEntry::Agent { .. },
        ] if output == "saída de um" && text == "eco mais"),
        "{history:?}"
    );
    fixture.close().await;
}

#[tokio::test]
async fn a_waiting_message_gets_its_own_answer() {
    let mut fixture = Fixture::started().await;
    fixture.say("grava");
    let (id, _) = fixture.permission().await;
    let next = fixture.say("eco depois");
    // Outra conversa na tela não faz esta fechar com uma mensagem na fila.
    let first = fixture.session.clone();
    fixture.start("fake-b").await;
    fixture.send(Command::PermissionResponse {
        session_id: first,
        id,
        answer: Answer::Allow,
    });
    assert!(fixture.turn_end().await);
    fixture.reading(Some(&next)).await;
    assert!(fixture.turn_end().await);
    assert_eq!(fixture.texts(), ["permitido", "depois"]);
    fixture.close().await;
}

#[tokio::test]
async fn waiting_messages_can_be_taken_back() {
    let mut fixture = Fixture::started().await;
    fixture.begin().await;
    let (one, two) = (fixture.say("eco um"), fixture.say("eco dois"));
    fixture.send(Command::Withdraw {
        session_id: fixture.session.clone(),
        id: one.clone(),
    });
    fixture.withdrawn(&one).await;
    assert_eq!(fixture.turn_ends(), 0, "a resposta continua");
    fixture.interrupt();
    fixture.withdrawn(&two).await;
    assert!(!fixture.turn_end().await);
    assert_eq!(fixture.reply("eco três").await, "três");
    assert_eq!(fixture.turn_ends(), 1);
    let users = |entry: &HistoryEntry| matches!(entry, HistoryEntry::User { .. });
    let said = fixture.history().await.into_iter().filter(users).count();
    assert_eq!(said, 2, "as retiradas não ficam na conversa");
    fixture.close().await;
}

#[tokio::test]
async fn a_subagent_tells_what_it_did() {
    let mut fixture = Fixture::started().await;
    assert_eq!(fixture.reply("delega vendas").await, "delegado");
    let ended = |event: &Event| matches!(event, Event::Task { task, .. } if task.stage == TaskStage::Done);
    assert!(fixture.seen.iter().any(ended));
    let check = |entry: &HistoryEntry| match entry {
        HistoryEntry::Tool(call) => {
            assert_eq!(
                (call.name.as_str(), call.output.as_str()),
                ("Agent", "relatório de vendas")
            );
            call.clone()
        }
        other => panic!("{other:?}"),
    };
    let did = |entries: &[HistoryEntry]| match entries {
        [
            HistoryEntry::Agent { text },
            HistoryEntry::Tool(read),
            HistoryEntry::Agent { .. },
        ] => {
            assert_eq!((text.as_str(), read.output.as_str()), ("vou ler", "conteúdo"));
        }
        other => panic!("{other:?}"),
    };
    did(&check(&fixture.history().await[1]).inside);
    // Ao reabrir, o que ele fez só é lido a pedido, mesmo sem saber qual é o dele.
    fixture.restart().await;
    let call = check(&fixture.history().await[1]);
    assert!(call.inside.is_empty() && call.helper != call.id);
    for helper in [call.helper.clone(), call.id.clone()] {
        fixture.send(Command::ReadHelper {
            session_id: fixture.session.clone(),
            call: call.id.clone(),
            helper,
        });
        let entries = fixture
            .until(|event| match event {
                Event::Helper { entries, .. } => Some(entries.clone()),
                _ => None,
            })
            .await;
        did(&entries);
    }
    fixture.close().await;
}

#[tokio::test]
async fn background_work_outlives_the_answer() {
    let mut fixture = Fixture::started().await;
    fixture.say("fundo vendas custos espera");
    let vendas = fixture.task("vendas", TaskStage::Running).await;
    for name in ["custos", "servidor"] {
        assert!(fixture.task(name, TaskStage::Running).await.background);
    }
    fixture
        .until(|event| matches!(event, Event::TextDelta { .. }).then_some(()))
        .await;
    fixture.interrupt();
    assert!(!fixture.turn_end().await);
    let first = fixture.session.clone();
    // Nem outra conversa na tela nem uma mudança que reabre o agente encerram as tarefas.
    fixture.start("fake-b").await;
    fixture.session.clone_from(&first);
    let moved = |fixture: &Fixture| Command::ChangeConversation {
        session_id: first.clone(),
        change: ItemChange::Move(fixture.root.display().to_string()),
    };
    fixture.send(moved(&fixture));
    assert!(fixture.error().await.contains("tarefas"));
    assert_eq!(fixture.reply("eco oi").await, "oi");
    let stopped = |event: &Event| matches!(event, Event::Task { task, .. } if !task.is_running());
    assert!(!fixture.seen.iter().any(stopped));

    fixture.send(Command::StopTask {
        session_id: first.clone(),
        id: vendas.id,
    });
    fixture.task("vendas", TaskStage::Stopped).await;

    // Quando a outra termina, o Claude volta a falar sem ninguém pedir.
    fixture.say("termina");
    assert!(fixture.turn_end().await);
    fixture.task("custos", TaskStage::Done).await;
    fixture.reading(None).await;
    assert!(fixture.turn_end().await);
    let notice = |event: &Event| matches!(event, Event::Notice { text, .. } if text == "Terminou em segundo plano: custos");
    assert_eq!(fixture.seen.iter().filter(|event| notice(event)).count(), 1);
    assert_eq!(fixture.texts().last(), Some(&"continuei"));
    fixture.close().await;
}

/// O pedido de um subagente em segundo plano não depende da resposta em andamento.
#[tokio::test]
async fn a_background_subagent_keeps_its_request() {
    let mut fixture = Fixture::started().await;
    fixture.say("fundo pede");
    let (id, _) = fixture.permission().await;
    assert!(fixture.turn_end().await);
    fixture.begin().await;
    fixture.interrupt();
    assert!(!fixture.turn_end().await);
    assert!(fixture.closed().is_empty());
    fixture.send(Command::PermissionResponse {
        session_id: fixture.session.clone(),
        id,
        answer: Answer::Allow,
    });
    let closed = |event: &Event| matches!(event, Event::PermissionClosed { denied: false, .. }).then_some(());
    fixture.until(closed).await;
    fixture.close().await;
}

#[tokio::test]
async fn nothing_the_answer_waited_for_outlives_it() {
    let mut fixture = Fixture::started().await;
    fixture.say("delega para");
    let task = fixture.task("para", TaskStage::Running).await;
    // Parado, ele não traz resultado nem aviso.
    fixture.send(Command::StopTask {
        session_id: fixture.session.clone(),
        id: task.id,
    });
    fixture.task("para", TaskStage::Stopped).await;
    assert!(fixture.turn_end().await);
    fixture.close().await;
}

#[tokio::test]
async fn only_the_last_retry_stays() {
    let mut fixture = Fixture::started().await;
    assert_eq!(fixture.reply("insiste").await, "consegui");
    let notice = |text: &str| HistoryEntry::Notice { text: text.into() };
    let last = notice("Nova tentativa 2 de 10: o servidor está sobrecarregado");
    let history = fixture.history().await;
    assert_eq!((history.len(), &history[1]), (3, &last));
    fixture.close().await;
}

#[tokio::test]
async fn the_display_stays_with_the_conversation() {
    let mut fixture = Fixture::started().await;
    fixture.reply("eco oi").await;
    fixture.send(Command::ChangeConversation {
        session_id: fixture.session.clone(),
        change: ItemChange::Display(Display::Full),
    });
    fixture.restart().await;
    fixture.send(Command::ListConversations);
    assert_eq!(fixture.conversations().await[0].display, Display::Full);
    fixture.close().await;
}

/// Um comando que não faz nada por alguns segundos.
fn idle(seconds: u32) -> String {
    format!("node -e \"setTimeout(()=>{{}},{seconds}000)\"")
}

#[tokio::test]
#[ignore = "usa o Claude Code instalado e gasta cota do plano"]
async fn real_claude_keeps_working_in_the_background() {
    let mut fixture = Fixture::real("haiku").await;
    fixture.start("haiku").await;
    fixture.say(&format!(
        "Faça as três coisas a seguir, todas com run_in_background: true, sem esperar por elas. \
         1) ferramenta Agent, description \"alfa\", prompt: rode com o Bash, sem run_in_background, {0} \
         2) ferramenta Agent, description \"beta\", com o mesmo prompt. \
         3) ferramenta Bash: {0} \
         Depois escreva por extenso os números de 1 a 400, sem parar.",
        idle(50)
    ));
    let mut running: Vec<Task> = Vec::new();
    fixture
        .allowing(|event| {
            match event {
                Event::Task { task, .. } if task.background && task.is_running() => {
                    running.retain(|other| other.id != task.id);
                    running.push(task.clone());
                }
                Event::TextDelta { .. } if running.len() == 3 => return Some(()),
                Event::TurnEnd { .. } => panic!("acabou antes: {running:?}"),
                _ => {}
            }
            None
        })
        .await;
    assert_eq!(running.iter().filter(|task| task.helper).count(), 2);
    fixture.interrupt();
    assert!(!fixture.turn_end().await);

    // Parar a resposta não para nenhuma; parar uma não para as outras.
    let alfa = running.iter().find(|task| task.name == "alfa").unwrap().clone();
    fixture.send(Command::StopTask {
        session_id: fixture.session.clone(),
        id: alfa.id.clone(),
    });
    fixture
        .allowing(|event| match event {
            Event::Task { task, .. } if task.id == alfa.id && task.stage == TaskStage::Stopped => Some(()),
            _ => None,
        })
        .await;
    let ended: Vec<_> = fixture
        .seen
        .iter()
        .filter_map(|event| match event {
            Event::Task { task, .. } if !task.is_running() => Some(task.name.clone()),
            _ => None,
        })
        .collect();
    assert!(ended.iter().all(|name| name == "alfa"), "{ended:?}");
    fixture.close().await;
}

#[tokio::test]
#[ignore = "usa o Claude Code instalado e gasta cota do plano"]
async fn real_claude_reads_a_message_while_it_works() {
    let mut fixture = Fixture::real("haiku").await;
    fixture.start("haiku").await;
    fixture.say(&format!(
        "Rode com o Bash, sem run_in_background: {} Depois responda só PRONTO.",
        idle(6)
    ));
    let (tool, ..) = fixture.answer(Answer::Allow).await;
    assert_eq!(tool, "Bash");
    let gone = fixture.say("mensagem que não deve ser lida: ABACATE");
    let kept = fixture.say("Termine a resposta com a palavra BANANA.");
    fixture.send(Command::Withdraw {
        session_id: fixture.session.clone(),
        id: gone.clone(),
    });
    fixture.withdrawn(&gone).await;
    fixture.reading(Some(&kept)).await;
    assert_eq!(fixture.turn_ends(), 0, "lida no meio da resposta");
    assert!(fixture.turn_end().await);
    assert!(fixture.texts().concat().to_uppercase().contains("BANANA"));

    let session = fixture.session.clone();
    fixture.restart().await;
    fixture.session = session;
    let history = fixture.history().await;
    let place = |wanted: &dyn Fn(&HistoryEntry) -> bool| history.iter().position(wanted);
    let run = place(&|entry| matches!(entry, HistoryEntry::Tool(_)));
    let read = place(&|entry| matches!(entry, HistoryEntry::User { text, .. } if text.contains("BANANA")));
    assert!(run.is_some() && run < read, "{history:?}");
    let gone =
        |entry: &HistoryEntry| matches!(entry, HistoryEntry::User { text, .. } if text.contains("ABACATE"));
    assert!(!history.iter().any(gone));
    fixture.close().await;
}

#[tokio::test]
#[ignore = "usa o Claude Code instalado e gasta cota do plano"]
async fn real_claude_shows_its_thinking() {
    let mut fixture = Fixture::real("haiku").await;
    fixture.start("haiku").await;
    let ask = "Pense com cuidado: de quantas formas dá para trocar 1 real em moedas de 5, 10, 25 e 50 centavos? \
               Só o número.";
    fixture.reply(ask).await;
    let thought = |event: &Event| matches!(event, Event::Thinking { text, .. } if !text.is_empty());
    let timed = |event: &Event| {
        matches!(
            event,
            Event::Thinking {
                seconds: Some(1..),
                ..
            }
        )
    };
    assert!(fixture.seen.iter().any(thought) && fixture.seen.iter().any(timed));
    let session = fixture.session.clone();
    fixture.restart().await;
    fixture.session = session;
    let history = fixture.history().await;
    let kept =
        |entry: &HistoryEntry| matches!(entry, HistoryEntry::Thinking { text, .. } if !text.is_empty());
    assert!(history.iter().any(kept), "{history:?}");
    fixture.close().await;
}

impl Fixture {
    /// Envia e devolve o UUID da mensagem, depois da resposta.
    async fn ask(&mut self, text: &str) -> String {
        let id = self.say(text);
        assert!(self.turn_end().await);
        id
    }

    async fn look_back(&mut self, id: &str) -> Result<BackFiles, String> {
        let session_id = self.session.clone();
        self.send(Command::LookBack {
            session_id,
            id: id.into(),
        });
        self.back().await.0
    }

    /// O que mudaria, e se é porque o que se mostrou não valia mais.
    async fn back(&mut self) -> (Result<BackFiles, String>, bool) {
        let back = |event: &Event| match event {
            Event::Back { files, changed, .. } => Some((files.clone(), *changed)),
            _ => None,
        };
        self.until(back).await
    }

    fn go_back(&self, id: &str, files: Option<BackFiles>, talk: bool) {
        let session_id = self.session.clone();
        self.send(Command::GoBack {
            session_id,
            id: id.into(),
            files,
            talk,
        });
    }

    /// Se a conversa inteira saiu.
    async fn went_back(&mut self) -> bool {
        let went = |event: &Event| match event {
            Event::WentBack { whole, .. } => Some(*whole),
            _ => None,
        };
        self.until(went).await
    }

    fn text_of(&self, name: &str) -> Option<String> {
        std::fs::read_to_string(self.work_dir.join(name)).ok()
    }
}

/// O UUID de cada mensagem é outro a cada vez; os testes comparam o resto.
fn unnamed(entry: HistoryEntry) -> HistoryEntry {
    match entry {
        HistoryEntry::User { text, files, .. } => {
            let id = String::new();
            HistoryEntry::User { id, text, files }
        }
        other => other,
    }
}

fn said(entries: &[HistoryEntry]) -> Vec<&str> {
    let said = entries.iter().filter_map(|entry| match entry {
        HistoryEntry::User { text, .. } | HistoryEntry::Agent { text } => Some(text.as_str()),
        _ => None,
    });
    said.collect()
}

#[tokio::test]
async fn going_back_restores_the_files_that_were_shown() {
    let mut fixture = Fixture::started().await;
    write(fixture.work_dir.join("a.txt"), "antes\n");
    fixture.ask("eco oi").await;
    let first = fixture.ask("escreve a.txt um\nb.txt novo").await;
    let second = fixture.ask("escreve a.txt dois").await;
    let shown = fixture.look_back(&first).await.unwrap();
    assert_eq!((shown.files.len(), shown.added, shown.removed), (2, 1, 2));
    assert_eq!(fixture.look_back(&second).await.unwrap().files.len(), 1);
    assert!(fixture.look_back("desconhecida").await.is_err());
    assert_eq!(fixture.text_of("a.txt").unwrap(), "dois\n", "olhar não muda nada");

    // Se algo mudou desde então, mostra-se de novo antes.
    write(fixture.work_dir.join("b.txt"), "novo\nmais\n");
    fixture.go_back(&first, Some(shown), false);
    let (now, changed) = fixture.back().await;
    assert!(changed && fixture.text_of("b.txt").is_some());
    fixture.go_back(&first, Some(now.unwrap()), false);
    assert!(!fixture.went_back().await);
    assert_eq!(fixture.text_of("a.txt").unwrap(), "antes\n");
    assert_eq!(fixture.text_of("b.txt"), None);
    assert_eq!(fixture.look_back(&first).await.unwrap(), BackFiles::default());

    // A conversa continua, e as ações ficam como desfeitas também depois de reabrir o app.
    let undone = |entries: &[HistoryEntry]| {
        let calls = entries.iter().filter_map(|entry| match entry {
            HistoryEntry::Tool(call) => Some(call.undone),
            _ => None,
        });
        calls.collect::<Vec<_>>()
    };
    assert_eq!(undone(&fixture.history().await), [true, true, true]);
    fixture.ask("escreve c.txt x").await;
    fixture.restart().await;
    fixture.send(Command::ListConversations);
    fixture.conversations().await;
    let entries = fixture.history().await;
    assert_eq!(undone(&entries), [true, true, true, false]);
    assert_eq!(said(&entries).len(), 8);
    fixture.close().await;
}

#[tokio::test]
async fn going_back_shortens_the_conversation_and_keeps_a_copy() {
    let mut fixture = Fixture::started().await;
    let first = fixture.ask("eco um").await;
    let second = fixture.ask("escreve a.txt dois").await;
    fixture.ask("eco três").await;
    let shown = fixture.look_back(&second).await.unwrap();
    assert!(fixture.text_of("a.txt").is_some());
    fixture.go_back(&second, Some(shown), true);
    assert!(!fixture.went_back().await);
    assert_eq!(fixture.text_of("a.txt"), None);
    let items = fixture.conversations().await;
    let copy = items
        .iter()
        .find(|item| item.session_id != fixture.session)
        .unwrap();
    assert!(copy.archived && copy.title.ends_with("(antes de voltar)"));
    let (own, copy) = (fixture.session.clone(), copy.session_id.clone());
    assert_eq!(said(&fixture.history().await), ["eco um", "um"]);

    // Vale também ao fechar o app antes da mensagem seguinte.
    fixture.restart().await;
    fixture.send(Command::ListConversations);
    fixture.conversations().await;
    assert_eq!(said(&fixture.history().await), ["eco um", "um"]);
    assert_eq!(fixture.reply("eco quatro").await, "quatro");
    fixture.restart().await;
    fixture.send(Command::ListConversations);
    fixture.conversations().await;
    let now = ["eco um", "um", "eco quatro", "quatro"];
    assert_eq!(said(&fixture.history().await), now);
    fixture.session = copy;
    assert_eq!(said(&fixture.history().await).len(), 6, "a cópia tem tudo");

    // Antes da primeira mensagem não há conversa: ela é arquivada inteira.
    fixture.session = own;
    fixture.history().await;
    fixture.go_back(&first, None, true);
    assert!(fixture.went_back().await);
    let items = fixture.conversations().await;
    assert_eq!(items.len(), 2, "sem outra cópia");
    assert!(items.iter().all(|item| item.archived));
    fixture.close().await;
}

#[tokio::test]
async fn going_back_waits_for_the_answer() {
    let mut fixture = Fixture::started().await;
    let first = fixture.ask("escreve a.txt um").await;
    fixture.say("demora");
    fixture
        .until(|event| matches!(event, Event::TextDelta { .. }).then_some(()))
        .await;
    fixture.go_back(&first, None, true);
    assert!(fixture.error().await.contains("espere"));
    assert!(fixture.text_of("a.txt").is_some());
    fixture.interrupt();
    fixture.turn_end().await;
    fixture.close().await;
}

#[tokio::test]
async fn says_what_fills_the_context() {
    let mut fixture = Fixture::started().await;
    fixture.ask("eco oi").await;
    fixture.restart().await;
    fixture.send(Command::ListConversations);
    fixture.conversations().await;
    let session_id = fixture.session.clone();
    fixture.send(Command::CheckContext { session_id });
    let context = |event: &Event| match event {
        Event::Context { context, .. } => Some(context.clone()),
        _ => None,
    };
    let context = fixture.until(context).await.unwrap();
    let parts: Vec<_> = context
        .parts
        .iter()
        .map(|(name, count)| (&**name, *count))
        .collect();
    let expected = [
        ("Mensagens", 62000),
        ("Ferramentas", 15000),
        ("Something new", 10),
    ];
    assert_eq!(parts, expected);
    assert_eq!((context.used, context.most), (77010, 400_000));
    assert_eq!(context.compacts_at, Some(367_000));
    fixture.close().await;
}

#[tokio::test]
async fn a_conversation_works_in_its_own_copy() {
    let mut fixture = Fixture::new();
    let project = fixture.root.join("loja");
    write(project.join("a.txt"), "um\n");
    let git = |args: &[&str]| {
        let who = ["-c", "user.name=t", "-c", "user.email=t@t"];
        let mut git = std::process::Command::new("git");
        let done = git.args(who).args(args).current_dir(&project).output().unwrap();
        assert!(done.status.success(), "{done:?}");
    };
    let start = |fixture: &Fixture| {
        fixture.send(Command::StartSession {
            model: "fake-a".into(),
            work_dir: project.to_string_lossy().into_owned(),
            effort: None,
            mode: Mode::Manual,
            style: None,
            fast: false,
            apart: true,
        });
    };
    start(&fixture);
    let failed = |event: &Event| matches!(event, Event::StartFailed { .. }).then_some(());
    fixture.until(failed).await;
    git(&["init", "-q"]);
    git(&["add", "."]);
    git(&["commit", "-qm", "x"]);
    start(&fixture);
    let session = |event: &Event| match event {
        Event::Session { session_id, .. } => Some(session_id.clone()),
        _ => None,
    };
    fixture.session = fixture.until(session).await;
    fixture.ask("escreve a.txt dois").await;
    assert_eq!(std::fs::read_to_string(project.join("a.txt")).unwrap(), "um\n");
    fixture.restart().await;
    fixture.send(Command::ListConversations);
    let item = fixture.conversations().await.remove(0);
    assert_eq!(item.project(), project.to_string_lossy());
    let copy = PathBuf::from(&item.work_dir);
    assert!(copy.starts_with(fixture.root.join("copies")));

    let list = |fixture: &Fixture| {
        fixture.send(Command::ListChanges {
            work_dir: item.work_dir.clone(),
        })
    };
    let changes = |event: &Event| match event {
        Event::Changes { files, .. } => Some(files.clone()),
        _ => None,
    };
    list(&fixture);
    let files = fixture.until(changes).await.unwrap();
    assert_eq!(
        (&*files[0].path, files[0].added, files[0].removed),
        ("a.txt", 1, 1)
    );

    // Com algo que não foi gravado, a cópia fica.
    let session_id = fixture.session.clone();
    fixture.send(Command::DeleteConversation { session_id });
    let kept = |event: &Event| matches!(event, Event::CopyKept { .. }).then_some(());
    fixture.until(kept).await;
    assert!(copy.join("a.txt").exists());
    fixture.close().await;
}

/// Volta os arquivos e a conversa, e mede o contexto, com o Claude Code de verdade.
#[tokio::test]
#[ignore = "usa o Claude real"]
async fn real_claude_goes_back() {
    let mut fixture = Fixture::real("haiku").await;
    fixture.start("haiku").await;
    fixture.send(Command::SetMode {
        session_id: fixture.session.clone(),
        mode: Mode::AcceptEdits,
    });
    write(fixture.work_dir.join("a.txt"), "antes\n");
    fixture
        .ask("A palavra secreta é jabuticaba. Responda só: oi")
        .await;
    let second = fixture
        .ask("Sem comentar: leia a.txt e troque antes por depois com Edit, e crie b.txt com a palavra novo com Write")
        .await;
    fixture
        .ask("A segunda palavra secreta é pitanga. Responda só: oi")
        .await;
    fixture.ask("Responda só: tchau").await;
    assert!(fixture.text_of("a.txt").unwrap().contains("depois"));

    let session_id = fixture.session.clone();
    fixture.send(Command::CheckContext { session_id });
    let context = |event: &Event| match event {
        Event::Context { context, .. } => Some(context.clone()),
        _ => None,
    };
    let context = fixture.until(context).await.unwrap();
    println!("contexto: {context:?}");
    assert!(context.used > 0 && context.most > context.used && !context.parts.is_empty());

    let shown = fixture.look_back(&second).await.unwrap();
    println!("ao voltar: {shown:?}");
    assert_eq!(shown.files.len(), 2);
    fixture.go_back(&second, Some(shown), true);
    assert!(!fixture.went_back().await);
    assert_eq!(fixture.text_of("a.txt").unwrap(), "antes\n");
    assert_eq!(fixture.text_of("b.txt"), None);
    let items = fixture.conversations().await;
    let ours = fixture.work_dir.display().to_string();
    let copy = items
        .iter()
        .find(|item| item.session_id != fixture.session && item.work_dir == ours)
        .expect("a cópia de como estava");
    assert!(copy.archived);
    fixture.made.push(copy.session_id.clone());
    assert_eq!(said(&fixture.history().await).len(), 2);

    // Vários turnos saíram de uma vez, e o que veio antes continua lembrado.
    fixture.restart().await;
    fixture.send(Command::ListConversations);
    fixture.conversations().await;
    fixture.seen.clear();
    fixture
        .ask("Sem usar ferramentas: diga todas as palavras secretas que eu contei nesta conversa.")
        .await;
    let answer = fixture.texts().concat().to_lowercase();
    println!("lembra: {answer}");
    assert!(answer.contains("jabuticaba") && !answer.contains("pitanga"));
    assert_eq!(said(&fixture.history().await).len(), 4);
    fixture.close().await;
}
