//! Testes do agente inteiro contra um provedor falso, por HTTP de verdade.

use super::config::{self, Paths, ProviderEdit};
use super::servers::{self, ServerForm};
use super::source::GitHub;
use super::{Agent, adapter::uuid, spawn};
use crate::protocol::{
    Command, Event, HistoryEntry, ItemChange, LibraryChange, Offer, Pick, Plugin, ProjectSkills, ReviewItem,
    Server, ServerChange, Skill, Source,
};
use serde_json::{Value, json};
use std::io::{BufRead, BufReader, Read, Write};
use std::net::{TcpListener, TcpStream};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::Duration;

const API_KEY: &str = "sk-teste-0123456789abcdef";
const TIMEOUT: Duration = Duration::from_secs(20);

enum Reply {
    Text(Vec<String>),
    Tool(&'static str, Value),
    /// Começa a responder e nunca termina, para testar a interrupção.
    Forever,
    /// Eventos prontos, para os formatos da OpenAI e do Gemini.
    Events(Vec<Value>),
    /// O mesmo, sem o aviso de fim que vem depois deles.
    Cut(Vec<Value>),
    Status(u16, Value),
}

fn text(parts: &[&str]) -> Reply {
    Reply::Text(parts.iter().map(|part| part.to_string()).collect())
}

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
    requests: Arc<Mutex<Vec<Value>>>,
    hub: Hub,
    github: GitHub,
    session: String,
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
    fn new(handler: impl Fn(&Value) -> Reply + Send + Sync + 'static) -> Self {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let base_url = format!("http://{}/v1", listener.local_addr().unwrap());
        let requests = Arc::new(Mutex::new(Vec::new()));
        let (handler, log) = (Arc::new(handler), Arc::clone(&requests));
        let hub = Hub::default();
        let server = base_url.trim_end_matches("/v1");
        let github = GitHub {
            api: format!("{server}/hub"),
            raw: format!("{server}/raw"),
        };
        let files = hub.clone();
        std::thread::spawn(move || {
            for stream in listener.incoming().flatten() {
                let (handler, log, files) = (Arc::clone(&handler), Arc::clone(&log), files.clone());
                std::thread::spawn(move || serve(stream, &*handler, &log, &files));
            }
        });

        let root = std::env::temp_dir().join(format!("sharkagent-{}", uuid()));
        let work_dir = root.join("trabalho");
        std::fs::create_dir_all(&work_dir).unwrap();
        let providers = json!({ "providers": [
            { "id": "local", "type": "openai-compatible", "name": "Local", "baseUrl": base_url, "apiKey": API_KEY },
            { "id": "openai", "type": "openai", "baseUrl": base_url, "apiKey": API_KEY },
            { "id": "gemini", "type": "google", "baseUrl": base_url, "apiKey": API_KEY },
            { "id": "sem-chave", "type": "google" },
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
            requests,
            session: String::new(),
            seen: Vec::new(),
            real: false,
        }
    }

    /// O mesmo, com o Claude Code instalado. O SDK de verdade fica guardado entre os testes.
    async fn real(handler: impl Fn(&Value) -> Reply + Send + Sync + 'static) -> Self {
        let mut fixture = Self::new(handler);
        fixture.real = true;
        fixture.restart().await;
        fixture
    }

    async fn started(handler: impl Fn(&Value) -> Reply + Send + Sync + 'static) -> Self {
        let mut fixture = Self::new(handler);
        fixture.start("local").await;
        fixture
    }

    async fn start(&mut self, provider: &str) {
        let work_dir = self.work_dir.display().to_string();
        self.send(Command::StartSession {
            provider: provider.into(),
            model: "gpt-a".into(),
            work_dir,
            effort: None,
        });
        self.session = self
            .until(|event| match event {
                Event::Session {
                    session_id, model, ..
                } if model == "gpt-a" => Some(session_id.clone()),
                _ => None,
            })
            .await;
    }

    fn send(&self, command: Command) {
        self.agent.as_ref().unwrap().tx.send(command).unwrap();
    }

    fn say(&self, text: &str) {
        self.say_with(text, &[]);
    }

    fn say_with(&self, text: &str, files: &[&Path]) {
        self.send(Command::UserMessage {
            session_id: self.session.clone(),
            text: text.into(),
            files: files.iter().map(|file| file.display().to_string()).collect(),
        });
    }

    /// Espera um evento, pulando os outros.
    async fn until<T>(&mut self, pick: impl Fn(&Event) -> Option<T>) -> T {
        let rx = &mut self.agent.as_mut().unwrap().rx;
        loop {
            let event = tokio::time::timeout(TIMEOUT, rx.recv()).await;
            let event = event.unwrap_or_else(|_| panic!("evento não chegou; recebidos: {:#?}", self.seen));
            let event = event.expect("o agente encerrou");
            let picked = pick(&event);
            self.seen.push(event);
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

    async fn conversations(&mut self) -> Vec<crate::protocol::ConversationItem> {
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
            } => Some(entries.clone()),
            _ => None,
        })
        .await
    }

    async fn answer(&mut self, allow: bool) {
        let (id, _) = self.permission().await;
        self.send(Command::PermissionResponse {
            session_id: self.session.clone(),
            id,
            allow,
        });
    }

    /// Encerra e abre de novo, como quem reinicia o app.
    async fn restart(&mut self) {
        self.close().await;
        let mut paths = paths(&self.root);
        paths.github = self.github.clone();
        if self.real {
            paths.program = None;
            paths.bridge = Path::new(env!("CARGO_MANIFEST_DIR")).join("target/real-bridge");
        }
        self.agent = Some(spawn(paths).unwrap());
    }

    async fn close(&mut self) {
        let agent = self.agent.take().unwrap();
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

    fn request(&self, from_last: usize) -> Value {
        let requests = self.requests.lock().unwrap();
        requests[requests.len() - 1 - from_last].clone()
    }

    fn roles(&self, from_last: usize) -> Vec<String> {
        let request = self.request(from_last);
        let messages = request["messages"].as_array().unwrap();
        messages
            .iter()
            .map(|message| message["role"].as_str().unwrap().to_owned())
            .collect()
    }

    /// Último resultado de ferramenta que o provedor falso recebeu.
    fn tool_result(&self) -> String {
        let request = self.request(0);
        let messages = request["messages"].as_array().unwrap();
        let tool = messages
            .iter()
            .rfind(|message| message["role"] == "tool")
            .unwrap();
        tool["content"].as_str().unwrap().to_owned()
    }
}

fn paths(root: &Path) -> Paths {
    // Nunca lê as skills reais.
    let mut paths = Paths::new(root.join("providers.json"), root.join("claude"));
    paths.program = Some("claude-de-mentira".into());
    paths
}

fn serve(stream: TcpStream, handler: &(dyn Fn(&Value) -> Reply + Sync), log: &Mutex<Vec<Value>>, hub: &Hub) {
    let mut reader = BufReader::new(stream.try_clone().unwrap());
    let mut out = stream;
    let (mut first, mut length, mut listens) = (String::new(), 0, false);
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
        listens |= line.contains("text/event-stream");
        if line == "\r\n" {
            break;
        }
    }
    if first.starts_with("GET /hub/") || first.starts_with("GET /raw/") {
        let answer = hub.answer(first.split(' ').nth(1).unwrap());
        let status = if answer.is_some() { 200 } else { 404 };
        return respond(&mut out, status, &answer.unwrap_or_default());
    }
    if first.starts_with("GET") && listens {
        // O servidor MCP falso não envia nada por conta própria.
        return respond(&mut out, 405, "");
    }
    if first.starts_with("GET") {
        let body = json!({
            "data": [{ "id": "qwen-b" }, { "id": "gpt-a" }],
            "models": [
                { "name": "models/gemini-x", "supportedGenerationMethods": ["generateContent"] },
                { "name": "models/embedding", "supportedGenerationMethods": ["embedContent"] },
            ],
        });
        respond(&mut out, 200, &body.to_string());
        return;
    }
    let mut body = vec![0; length];
    reader.read_exact(&mut body).unwrap();
    let body: Value = serde_json::from_slice(&body).unwrap();
    log.lock().unwrap().push(body.clone());

    let chunk = |delta: Value, finish: Option<&str>| json!({ "choices": [{ "index": 0, "delta": delta, "finish_reason": finish }] });
    let mut end = "data: [DONE]\r\n\r\n";
    let events = match handler(&body) {
        Reply::Cut(events) => {
            end = "";
            events
        }
        Reply::Status(status, body) => return respond(&mut out, status, &body.to_string()),
        Reply::Events(events) => events,
        Reply::Text(parts) => {
            let parts = parts
                .into_iter()
                .map(|part| chunk(json!({ "role": "assistant", "content": part }), None));
            parts.chain([chunk(json!({}), Some("stop"))]).collect()
        }
        Reply::Tool(name, arguments) => {
            let call = |function: Value| json!({ "tool_calls": [{ "index": 0, "id": "call_1", "function": function }] });
            // Os argumentos chegam em pedaços, como nos provedores reais.
            let arguments = arguments.to_string();
            let (start, end) = arguments.split_at(1);
            vec![
                chunk(call(json!({ "name": name, "arguments": start })), None),
                chunk(
                    json!({ "tool_calls": [{ "index": 0, "function": { "arguments": end } }] }),
                    None,
                ),
                chunk(json!({}), Some("tool_calls")),
            ]
        }
        Reply::Forever => {
            let event = chunk(json!({ "content": "começando" }), None);
            _ = write!(
                out,
                "HTTP/1.1 200 OK\r\ncontent-type: text/event-stream\r\n\r\ndata: {event}\n\n"
            );
            _ = out.flush();
            _ = reader.read(&mut [0]); // até o cliente desistir
            return;
        }
    };
    let events: String = events
        .iter()
        .map(|event| format!("data: {event}\r\n\r\n"))
        .collect();
    respond(&mut out, 200, &format!("{events}{end}"));
}

/// Como a OpenAI informa os limites de uso.
const LIMITS: &str = "x-ratelimit-limit-requests: 500\r\nx-ratelimit-remaining-requests: 125\r\nx-ratelimit-reset-requests: 2m0.5s\r\n";

fn respond(out: &mut TcpStream, status: u16, body: &str) {
    _ = write!(
        out,
        "HTTP/1.1 {status} X\r\ncontent-type: application/json\r\ncontent-length: {}\r\n{LIMITS}connection: close\r\n\r\n{body}",
        body.len()
    );
}

fn last(body: &Value) -> &Value {
    body["messages"].as_array().unwrap().last().unwrap()
}

/// Faz o modelo pedir uma ferramenta e depois encerrar.
fn once(name: &'static str, arguments: Value) -> impl Fn(&Value) -> Reply + Send + Sync {
    move |body| {
        if last(body)["role"] == "tool" {
            text(&["feito"])
        } else {
            Reply::Tool(name, arguments.clone())
        }
    }
}

#[tokio::test]
async fn lists_providers_and_discovers_models() {
    let mut fixture = Fixture::new(|_| text(&[]));
    fixture.send(Command::ListProviders);
    let items = fixture
        .until(|event| {
            if let Event::Providers { items } = event {
                Some(items.clone())
            } else {
                None
            }
        })
        .await;
    let summary: Vec<_> = items
        .iter()
        .filter(|p| p.kind != "claude-code")
        .map(|p| {
            let ids = p.models.iter().map(|model| model.id.as_str());
            (p.name.as_str(), ids.collect::<Vec<_>>().join(" "))
        })
        .collect();
    let expected = [
        ("Local", "gpt-a qwen-b"),
        ("openai", "gpt-a"),
        ("gemini", "gemini-x"),
        ("sem-chave", ""),
    ];
    assert_eq!(summary, expected.map(|(name, models)| (name, models.to_owned())));
    // O padrão da conta aparece pelo nome verdadeiro, e só quem pensa tem esforço.
    let claude = items.iter().find(|p| p.kind == "claude-code").unwrap();
    let models = claude.models.iter();
    let models: Vec<_> = models
        .map(|model| (model.name.as_str(), model.effort.as_deref()))
        .collect();
    assert_eq!(models, [("Falso A", Some("medium")), ("Falso B", None)]);
}

#[tokio::test]
async fn settings_change_only_what_was_edited() {
    let mut fixture = Fixture::new(|_| text(&[]));
    let path = fixture.root.join("providers.json");
    let mut edit = ProviderEdit {
        id: Some("local".into()),
        kind: "openai-compatible".into(),
        name: "Meu servidor".into(),
        base_url: String::new(),
        api_key: None,
    };
    config::save(&path, &edit).unwrap();
    let saved = config::load(&path).unwrap();
    assert_eq!((saved[0].name.as_str(), saved.len()), ("Meu servidor", 5));
    assert_eq!(
        saved[0].api_key.as_deref(),
        Some(API_KEY),
        "a chave não foi tocada"
    );

    edit.id = None;
    edit.name = "Open AI".into();
    edit.base_url = "http://127.0.0.1:9/v1/".into();
    edit.api_key = Some(" sk-outra-chave-secreta ".into());
    config::save(&path, &edit).unwrap();
    config::save(&path, &edit).unwrap();
    let saved = config::load(&path).unwrap();
    let ids: Vec<_> = saved[5..].iter().map(|provider| provider.id.as_str()).collect();
    assert_eq!(ids, ["open-ai", "open-ai-2"]);
    assert_eq!(saved[5].api_key.as_deref(), Some("sk-outra-chave-secreta"));

    #[cfg(windows)]
    {
        let file = std::fs::read_to_string(&path).unwrap();
        assert!(
            !file.contains("sk-outra") && !file.contains(API_KEY),
            "chave sem cifra"
        );
        // Colada à mão, vale na hora e é cifrada na primeira leitura.
        let mut json: Value = serde_json::from_str(&file).unwrap();
        json["providers"][0]["apiKey"] = "sk-colada-no-arquivo".into();
        // A de outro computador não abre: é como não ter chave.
        json["providers"][1]["apiKey"] = "dpapi:00ff".into();
        std::fs::write(&path, json.to_string()).unwrap();
        for _ in 0..2 {
            let saved = config::load(&path).unwrap();
            assert_eq!(saved[0].api_key.as_deref(), Some("sk-colada-no-arquivo"));
            assert_eq!(saved[1].api_key, None);
            assert!(!std::fs::read_to_string(&path).unwrap().contains("sk-colada"));
        }
    }

    config::remove(&path, "open-ai-2").unwrap();
    fixture.send(Command::ListProviders);
    let items = fixture
        .until(|event| {
            if let Event::Providers { items } = event {
                Some(items.clone())
            } else {
                None
            }
        })
        .await;
    let last = items.last().unwrap();
    assert_eq!((last.id.as_str(), last.has_key), ("open-ai", true));
    assert!(
        last.problem
            .as_ref()
            .unwrap()
            .contains("não foi possível conectar")
    );
    assert!(!format!("{items:?}").contains("sk-outra"));

    std::fs::write(&path, "{").unwrap();
    assert!(
        config::save(&path, &edit).is_err(),
        "não sobrescreve um arquivo inválido"
    );
    assert_eq!(std::fs::read_to_string(&path).unwrap(), "{");
}

#[tokio::test]
async fn streams_text_and_keeps_the_history() {
    let mut fixture = Fixture::started(|_| text(&["Olá", ", mundo"])).await;
    fixture.say("oi");
    assert!(fixture.turn_end().await);
    assert_eq!(fixture.texts(), ["Olá", ", mundo"]);
    fixture.say("de novo");
    assert!(fixture.turn_end().await);
    assert_eq!(fixture.roles(0), ["system", "user", "assistant", "user"]);
    assert_eq!(fixture.request(0)["tools"].as_array().unwrap().len(), 6);
}

/// Nem o texto vale como resposta nem a ferramenta, talvez pela metade, é usada.
#[tokio::test]
async fn an_answer_cut_short_is_an_error() {
    let chat = |finish: Value| {
        let call = json!({ "index": 0, "id": "c", "function": { "name": "list_dir", "arguments": "{}" } });
        let delta = json!({ "content": "Apague o", "tool_calls": [call] });
        json!({ "choices": [{ "delta": delta, "finish_reason": finish }] })
    };
    let gemini = |finish: Value| {
        let parts = json!([{ "text": "Apague o" }, { "functionCall": { "name": "list_dir", "args": {} } }]);
        json!({ "candidates": [{ "content": { "parts": parts }, "finishReason": finish }] })
    };
    let delta = || json!({ "type": "response.output_text.delta", "delta": "Apague o" });
    let incomplete = json!({ "type": "response.incomplete", "response": { "incomplete_details": { "reason": "max_output_tokens" } } });
    for (provider, events, reason) in [
        ("local", vec![chat(Value::Null)], "conexão caiu"),
        ("local", vec![chat(json!("length"))], "limite de tamanho"),
        ("openai", vec![delta()], "conexão caiu"),
        ("openai", vec![delta(), incomplete], "limite de tamanho"),
        ("gemini", vec![gemini(Value::Null)], "conexão caiu"),
        ("gemini", vec![gemini(json!("MAX_TOKENS"))], "limite de tamanho"),
        ("gemini", vec![gemini(json!("SAFETY"))], "bloqueou"),
    ] {
        let mut fixture = Fixture::new(move |_| Reply::Cut(events.clone()));
        fixture.start(provider).await;
        fixture.say("oi");
        let error = fixture.error().await;
        assert!(error.contains(reason), "{provider}: {error}");
        assert!(!fixture.turn_end().await);
        assert_eq!(fixture.texts(), ["Apague o"], "{provider}");
        let used = |event: &Event| matches!(event, Event::ToolUse { .. });
        assert!(!fixture.seen.iter().any(used), "{provider}");
    }
    // Alguns servidores dizem por que pararam, mas não mandam o "[DONE]".
    let whole = chat(json!("stop"));
    let mut fixture = Fixture::started(move |body| match last(body)["role"].as_str() {
        Some("tool") => Reply::Cut(vec![
            json!({ "choices": [{ "delta": { "content": "fim" }, "finish_reason": "stop" }] }),
        ]),
        _ => Reply::Cut(vec![whole.clone()]),
    })
    .await;
    fixture.say("oi");
    assert!(fixture.turn_end().await);
    assert_eq!(fixture.texts(), ["Apague o", "fim"]);
}

#[tokio::test]
async fn openai_replays_reasoning_and_tool_calls() {
    let mut fixture = Fixture::new(|body| {
        let done = |item: Value| json!({ "type": "response.output_item.done", "item": item });
        if body["input"].as_array().unwrap().last().unwrap()["type"] == "function_call_output" {
            return Reply::Events(vec![
                json!({ "type": "response.output_text.delta", "delta": "a" }),
                json!({ "type": "response.output_text.delta", "delta": "b" }),
            ]);
        }
        Reply::Events(vec![
            done(json!({ "type": "reasoning", "id": "rs_1", "summary": [] })),
            done(
                json!({ "type": "function_call", "id": "fc_1", "call_id": "c1", "name": "list_dir", "arguments": "{}" }),
            ),
        ])
    });
    fixture.start("openai").await;
    fixture.say("oi");
    assert!(fixture.turn_end().await);
    assert_eq!(fixture.texts(), ["a", "b"]);
    let input = fixture.request(0)["input"].clone();
    assert_eq!(
        (&input[1]["id"], &input[2]["id"]),
        (&json!("rs_1"), &json!("fc_1"))
    );
    assert_eq!(
        input[3],
        json!({ "type": "function_call_output", "call_id": "c1", "output": "(pasta vazia)" })
    );
}

#[tokio::test]
async fn gemini_replays_signatures_and_groups_results() {
    let mut fixture = Fixture::new(|body| {
        let parts = |parts: Value| json!({ "candidates": [{ "content": { "parts": parts }, "finishReason": "STOP" }] });
        if body["contents"].as_array().unwrap().len() > 1 {
            return Reply::Events(vec![parts(
                json!([{ "text": "pensando", "thought": true }, { "text": "pronto" }]),
            )]);
        }
        let call = |id: Option<&str>| json!({ "functionCall": { "id": id, "name": "list_dir", "args": {} }, "thoughtSignature": "s" });
        Reply::Events(vec![parts(json!([call(Some("g1")), call(None)]))])
    });
    fixture.start("gemini").await;
    fixture.say("oi");
    assert!(fixture.turn_end().await);
    assert_eq!(fixture.texts(), ["pronto"]);
    let contents = fixture.request(0)["contents"].clone();
    assert_eq!(contents.as_array().unwrap().len(), 3);
    assert_eq!(contents[1]["parts"][0]["thoughtSignature"], "s");
    let results = &contents[2]["parts"];
    assert_eq!(results[0]["functionResponse"]["id"], "g1");
    assert_eq!(
        results[1]["functionResponse"],
        json!({ "name": "list_dir", "response": { "result": "(pasta vazia)" } })
    );
}

#[tokio::test]
async fn writes_only_after_permission() {
    let mut fixture = Fixture::started(once(
        "write_file",
        json!({ "path": "sub/a.txt", "content": "olá" }),
    ))
    .await;
    let target = fixture.work_dir.join("sub/a.txt");
    fixture.say("crie");
    let (id, tool) = fixture.permission().await;
    assert_eq!(tool, "write_file");
    assert!(!target.exists());
    fixture.send(Command::PermissionResponse {
        session_id: fixture.session.clone(),
        id,
        allow: true,
    });
    assert!(fixture.turn_end().await);
    assert_eq!(std::fs::read_to_string(target).unwrap(), "olá");
}

#[tokio::test]
async fn denied_permission_changes_nothing_and_tells_the_model() {
    let mut fixture =
        Fixture::started(once("run_command", json!({ "command": "Set-Content x.txt 1" }))).await;
    fixture.say("rode");
    fixture.answer(false).await;
    assert!(fixture.turn_end().await);
    assert!(!fixture.work_dir.join("x.txt").exists());
    assert!(fixture.tool_result().contains("negou"));
    assert_eq!(fixture.closed(), [true]);
    // Também depois de reabrir a conversa.
    fixture.restart().await;
    let entry = fixture.history().await.remove(1);
    assert!(
        matches!(entry, HistoryEntry::Tool { denied: true, .. }),
        "{entry:?}"
    );
}

#[tokio::test]
async fn stopping_closes_the_open_request() {
    let mut fixture = Fixture::started(once("write_file", json!({ "path": "a", "content": "x" }))).await;
    fixture.say("crie");
    fixture.permission().await;
    fixture.interrupt();
    assert!(!fixture.turn_end().await);
    assert_eq!(fixture.closed(), [true]);
    let entry = fixture.history().await.remove(1);
    assert!(
        matches!(entry, HistoryEntry::Tool { denied: true, .. }),
        "{entry:?}"
    );
    assert!(!fixture.work_dir.join("a").exists());
}

/// Uma conversa salva precisa de um agente novo, que pode demorar a abrir.
#[tokio::test]
async fn stopping_works_before_there_is_an_agent() {
    let mut fixture = Fixture::started(|_| Reply::Forever).await;
    fixture.say("oi");
    fixture.interrupt();
    assert!(!fixture.turn_end().await);
    for _ in 0..4 {
        fixture.restart().await;
        fixture.say("de novo");
        fixture.interrupt();
        assert!(!fixture.turn_end().await);
    }
    let history = fixture.history().await;
    let said = history
        .iter()
        .filter(|entry| matches!(entry, HistoryEntry::User { .. }));
    assert_eq!(said.count(), 5, "{history:?}");
}

#[tokio::test]
async fn edit_keeps_crlf() {
    let edit = json!({ "path": "a.txt", "old_text": "um\ndois", "new_text": "$&\ntrês" });
    let mut fixture = Fixture::started(once("edit_file", edit)).await;
    let target = fixture.work_dir.join("a.txt");
    std::fs::write(&target, "um\r\ndois\r\nfim").unwrap();
    fixture.say("edite");
    fixture.answer(true).await;
    assert!(fixture.turn_end().await);
    assert_eq!(std::fs::read_to_string(target).unwrap(), "$&\r\ntrês\r\nfim");
}

fn read_what_i_say(body: &Value) -> Reply {
    if last(body)["role"] == "tool" {
        text(&[&format!("a chave é {API_KEY}")])
    } else {
        Reply::Tool("read_file", json!({ "path": last(body)["content"] }))
    }
}

#[tokio::test]
async fn reading_is_free_inside_the_folder_and_asks_outside() {
    let mut fixture = Fixture::started(read_what_i_say).await;
    std::fs::write(fixture.work_dir.join("a.txt"), "dentro").unwrap();
    let absolute = fixture.work_dir.join("A.TXT").display().to_string();
    for path in ["a.txt", "nada/../a.txt", &absolute] {
        fixture.say(path);
        fixture.turn_end().await;
        assert_eq!(fixture.tool_result(), "dentro", "{path}");
    }
    assert!(!fixture.asked_permission());
    // "trabalho-2" começa com o nome da pasta, mas não está nela.
    for path in ["../fora.txt", "../trabalho-2/x", r"C:\Windows\win.ini"] {
        fixture.say(path);
        fixture.answer(false).await;
        fixture.turn_end().await;
        assert!(fixture.tool_result().contains("negou"), "{path}");
    }
}

#[tokio::test]
async fn config_is_unreachable_and_the_key_never_leaves() {
    let mut fixture = Fixture::started(read_what_i_say).await;
    let verbatim = format!(r"\\?\{}", fixture.root.join("providers.json").display());
    let servers = r#"{"mcpServers":{"x":{"command":"x","env":{"SENHA_KEY":"chave-do-servidor"}}}}"#;
    std::fs::write(fixture.root.join("mcp.json"), servers).unwrap();
    for path in [
        "../mcp.json",
        "../providers.json",
        "../PROVIDERS.JSON",
        "../providers.json::$DATA",
        "../providers.json.",
        &verbatim,
    ] {
        fixture.say(path);
        fixture.turn_end().await;
        let result = fixture.tool_result();
        assert!(
            result.contains("contém chaves") || result.contains("caminho inválido"),
            "{path}: {result}"
        );
    }
    assert!(!format!("{:?}", fixture.seen).contains(API_KEY));
    assert!(fixture.texts().contains(&"a chave é [REDACTED]"));
    let file = fixture
        .root
        .join("conversations")
        .join(format!("{}.json", fixture.session));
    fixture.close().await;
    assert!(!std::fs::read_to_string(file).unwrap().contains(API_KEY));
}

#[tokio::test]
async fn command_output_is_utf8_with_exit_code() {
    let command = json!({ "command": "Write-Output 'ação'; cmd /c exit 3" });
    let mut fixture = Fixture::started(once("run_command", command)).await;
    fixture.say("rode");
    fixture.answer(true).await;
    assert!(fixture.turn_end().await);
    assert_eq!(fixture.tool_result(), "ação\n[código de saída 3]");
}

#[tokio::test]
async fn command_stops_at_the_timeout() {
    // O limite inclui abrir o PowerShell, que demora em uma máquina ocupada.
    let command = json!({ "command": "Write-Output antes; Start-Sleep 60", "timeout_seconds": 10 });
    let mut fixture = Fixture::started(once("run_command", command)).await;
    fixture.say("rode");
    fixture.answer(true).await;
    assert!(fixture.turn_end().await);
    assert_eq!(fixture.tool_result(), "antes\n[encerrado após 10s]");
}

#[tokio::test]
async fn search_finds_matches() {
    let mut fixture = Fixture::started(once(
        "search_text",
        json!({ "text": "ALVO", "ignore_case": true }),
    ))
    .await;
    std::fs::write(fixture.work_dir.join("a.txt"), "x\r\nmeu alvo aqui\r\n").unwrap();
    fixture.say("busque");
    assert!(fixture.turn_end().await);
    assert_eq!(fixture.tool_result(), "a.txt:2: meu alvo aqui");
}

#[tokio::test]
async fn interrupting_stops_the_stream_and_keeps_the_session() {
    let mut fixture = Fixture::started(|body| match last(body)["content"].as_str() {
        Some("oi") => Reply::Forever,
        _ => text(&["ok"]),
    })
    .await;
    fixture.say("oi");
    fixture
        .until(|event| matches!(event, Event::TextDelta { .. }).then_some(()))
        .await;
    fixture.send(Command::Interrupt {
        session_id: fixture.session.clone(),
    });
    assert!(!fixture.turn_end().await);
    assert!(
        !fixture
            .seen
            .iter()
            .any(|event| matches!(event, Event::Error { .. }))
    );
    fixture.say("continue");
    assert!(fixture.turn_end().await);
}

#[tokio::test]
async fn interrupting_kills_a_running_command() {
    let mut fixture = Fixture::started(|body| {
        if last(body)["content"] == "rode" {
            Reply::Tool(
                "run_command",
                json!({ "command": "Set-Content on.txt 1; Start-Sleep 60" }),
            )
        } else {
            text(&["ok"])
        }
    })
    .await;
    fixture.say("rode");
    fixture.answer(true).await;
    let running = fixture.work_dir.join("on.txt");
    while !running.exists() {
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    fixture.send(Command::Interrupt {
        session_id: fixture.session.clone(),
    });
    assert!(!fixture.turn_end().await);
    fixture.say("e agora?");
    assert!(fixture.turn_end().await);
    assert_eq!(fixture.roles(0), ["system", "user", "assistant", "tool", "user"]);
}

#[tokio::test]
async fn invalid_arguments_go_back_to_the_model() {
    let mut fixture = Fixture::started(once("write_file", json!({ "caminho": "x" }))).await;
    fixture.say("crie");
    assert!(fixture.turn_end().await);
    assert!(fixture.tool_result().contains("missing field `path`"));
    assert!(!fixture.asked_permission());
}

#[tokio::test]
async fn provider_failure_becomes_an_error_and_ends_the_turn() {
    let message = format!("chave {API_KEY} recusada");
    let mut fixture =
        Fixture::started(move |_| Reply::Status(401, json!({ "error": { "message": message } }))).await;
    fixture.say("oi");
    assert_eq!(fixture.error().await, "chave [REDACTED] recusada (HTTP 401)");
    assert!(!fixture.turn_end().await);
}

#[tokio::test]
async fn one_conversation_works_while_another_is_used() {
    let mut fixture = Fixture::started(|body| match last(body) {
        last if last["role"] == "tool" => text(&["terminei"]),
        last if last["content"] == "demorada" => {
            Reply::Tool("write_file", json!({ "path": "a.txt", "content": "x" }))
        }
        _ => text(&["rápida"]),
    })
    .await;
    let first = fixture.session.clone();
    fixture.say("demorada");
    let (id, _) = fixture.permission().await;

    fixture.start("local").await;
    let second = fixture.session.clone();
    assert_ne!(first, second);
    fixture.say("oi");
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
        allow: true,
    });
    assert_eq!(fixture.until(ended).await, first);
    assert_eq!(
        std::fs::read_to_string(fixture.work_dir.join("a.txt")).unwrap(),
        "x"
    );
}

#[tokio::test]
async fn saved_conversation_continues_after_a_restart() {
    let mut fixture = Fixture::started(once("list_dir", json!({}))).await;
    fixture.say("primeira pergunta\ncom detalhes");
    fixture.turn_end().await;
    fixture.restart().await;

    fixture.send(Command::ListConversations);
    let items = fixture.conversations().await;
    assert_eq!(items[0].title, "primeira pergunta");
    assert_eq!(items[0].work_dir, fixture.work_dir.display().to_string());
    let expected = [
        HistoryEntry::User {
            text: "primeira pergunta\ncom detalhes".into(),
            files: Vec::new(),
        },
        HistoryEntry::Tool {
            name: "list_dir".into(),
            input: json!({ "path": "." }),
            denied: false,
        },
        HistoryEntry::Agent { text: "feito".into() },
    ];
    assert_eq!(fixture.history().await, expected);

    fixture.say("segunda");
    assert!(fixture.turn_end().await);
    assert_eq!(
        fixture.roles(1),
        ["system", "user", "assistant", "tool", "assistant", "user"]
    );
}

#[tokio::test]
async fn closing_mid_answer_keeps_what_arrived() {
    let mut fixture = Fixture::started(|_| Reply::Forever).await;
    fixture.say("oi");
    fixture
        .until(|event| matches!(event, Event::TextDelta { .. }).then_some(()))
        .await;
    fixture.restart().await;
    let expected = [
        HistoryEntry::User {
            text: "oi".into(),
            files: Vec::new(),
        },
        HistoryEntry::Agent {
            text: "começando".into(),
        },
    ];
    assert_eq!(fixture.history().await, expected);
}

#[tokio::test]
async fn a_moved_conversation_continues_in_the_new_folder() {
    let mut fixture = Fixture::started(|_| text(&["ok"])).await;
    fixture.say("oi");
    fixture.turn_end().await;
    let session_id = fixture.session.clone();
    let change = |folder: &Path| Command::ChangeConversation {
        session_id: session_id.clone(),
        change: ItemChange::Move(folder.display().to_string()),
    };
    let (folder, missing) = (fixture.root.join("outra"), fixture.root.join("nenhuma"));
    std::fs::create_dir_all(&folder).unwrap();
    fixture.send(change(&missing));
    let refused = |event: &Event| match event {
        Event::Error { message, .. } => Some(message.clone()),
        _ => None,
    };
    assert!(fixture.until(refused).await.contains("não existe"));
    fixture.send(change(&folder));
    while fixture.conversations().await[0].work_dir != folder.display().to_string() {}
    fixture.say("e agora?");
    fixture.turn_end().await;
    assert_eq!(fixture.roles(0), ["system", "user", "assistant", "user"]);
    let system = fixture.request(0)["messages"][0]["content"].to_string();
    assert!(system.contains("outra"), "{system}");
}

#[tokio::test]
async fn pins_and_deletes_conversations() {
    let mut fixture = Fixture::started(|_| text(&["ok"])).await;
    fixture.say("oi");
    fixture.turn_end().await;
    let session_id = fixture.session.clone();
    fixture.send(Command::ChangeConversation {
        session_id: session_id.clone(),
        change: ItemChange::Pin(true),
    });
    while !fixture.conversations().await[0].pinned {}
    let file = fixture
        .root
        .join("conversations")
        .join(format!("{session_id}.json"));
    assert!(file.exists());
    fixture.send(Command::ChangeConversation {
        session_id: session_id.clone(),
        change: ItemChange::Rename("outro nome".into()),
    });
    while fixture.conversations().await[0].title != "outro nome" {}
    fixture.send(Command::DeleteConversation { session_id });
    while !fixture.conversations().await.is_empty() {}
    assert!(!file.exists());
}

fn write(path: PathBuf, text: &str) {
    std::fs::create_dir_all(path.parent().unwrap()).unwrap();
    std::fs::write(path, text).unwrap();
}

type Library = (Vec<Skill>, Vec<Plugin>, ProjectSkills);

impl Fixture {
    async fn library(&mut self) -> Library {
        self.until(|event| match event {
            Event::Library {
                skills,
                plugins,
                project,
                ..
            } => Some((skills.clone(), plugins.clone(), project.clone())),
            _ => None,
        })
        .await
    }

    async fn change(&mut self, change: LibraryChange) -> Library {
        self.send(Command::ChangeLibrary {
            change,
            work_dir: self.work_dir.display().to_string(),
        });
        self.library().await
    }

    fn shelf(&self) -> super::library::Shelf {
        super::library::Shelf::new(&paths(&self.root), &self.work_dir)
    }

    /// O que o modelo recebeu como última mensagem.
    fn asked(&self) -> String {
        last(&self.request(0))["content"].as_str().unwrap().to_owned()
    }
}

fn names(skills: &[Skill]) -> Vec<&str> {
    skills.iter().map(|skill| skill.name.as_str()).collect()
}

/// Uma skill e dois plugins no Claude Code, um ligado e outro não.
fn fill_claude(fixture: &Fixture) {
    let claude = fixture.root.join("claude");
    let skill = "---\nname: revisar\ndescription: >\n  Revisa\n  o código\n---\nRevise: $ARGUMENTS";
    write(claude.join("skills/revisar/SKILL.md"), skill);
    write(claude.join("skills/revisar/refs/guia.md"), "guia");
    write(claude.join("skills/revisar/.git/config"), "x");
    write(claude.join("skills/.trash/velha.txt"), "não é skill");
    let mut installed = json!({});
    for (name, version) in [("ferramentas", "1.0.0"), ("parado", "2.0.0")] {
        let plugin = claude.join("plugins/cache").join(name);
        write(plugin.join("skills/medir/SKILL.md"), "Meça.");
        let manifest = json!({ "name": name, "description": "Caixa", "version": version });
        write(plugin.join(".claude-plugin/plugin.json"), &manifest.to_string());
        installed[format!("{name}@loja")] = json!([{ "installPath": plugin, "version": version }]);
    }
    write(
        claude.join("plugins/installed_plugins.json"),
        &json!({ "plugins": installed }).to_string(),
    );
    write(
        claude.join("settings.json"),
        r#"{"enabledPlugins":{"ferramentas@loja":true}}"#,
    );
}

#[tokio::test]
async fn imports_copies_and_leaves_claude_code_alone() {
    let mut fixture = Fixture::started(|_| text(&["ok"])).await;
    fill_claude(&fixture);
    let claude = fixture.root.join("claude");
    fixture.send(Command::ListLibrary {
        work_dir: String::new(),
    });
    let (skills, plugins, _) = fixture.library().await;
    assert!(
        skills.is_empty() && plugins.is_empty(),
        "nada do Claude Code vale sem importar"
    );
    let imports = |event: &Event| match event {
        Event::Imports { skills, plugins } => Some((skills.clone(), plugins.clone())),
        _ => None,
    };
    fixture.send(Command::ListImports);
    let (skills, plugins) = fixture.until(imports).await;
    assert_eq!(names(&skills), ["revisar"]);
    assert_eq!(skills[0].description, "Revisa o código");
    let found: Vec<_> = plugins
        .iter()
        .map(|p| (p.id.as_str(), p.version.as_str(), p.on, p.skills))
        .collect();
    let expected = [
        ("ferramentas@loja", "1.0.0", true, 1),
        ("parado@loja", "2.0.0", false, 1),
    ];
    assert_eq!(found, expected);

    let all = LibraryChange::Import {
        skills: vec!["revisar".into()],
        plugins: vec!["ferramentas@loja".into(), "parado@loja".into()],
    };
    let (skills, plugins, _) = fixture.change(all.clone()).await;
    assert_eq!(
        names(&skills),
        ["ferramentas:medir", "revisar"],
        "as do plugin desligado ficam de fora"
    );
    assert!(skills.iter().all(|skill| !skill.auto && !skill.always));
    let found: Vec<_> = plugins.iter().map(|p| (p.id.as_str(), p.on)).collect();
    assert_eq!(found, [("ferramentas", true), ("parado", false)]);
    let library = fixture.root.join("library");
    assert!(library.join("skills/revisar/refs/guia.md").is_file());
    assert!(!library.join("skills/revisar/.git").exists() && !library.join("incoming").exists());
    fixture.send(Command::ListImports);
    let (skills, plugins) = fixture.until(imports).await;
    assert!(skills.is_empty() && plugins.is_empty(), "nada se repete");
    fixture.change(all).await;
    assert!(fixture.error().await.contains("revisar: já existe na biblioteca"));

    // Remover esquece as escolhas, para outra skill de mesmo nome não herdá-las.
    let auto = |on| LibraryChange::Auto {
        skill: "revisar".into(),
        on,
    };
    assert!(fixture.change(auto(true)).await.0[1].auto);
    let (skills, ..) = fixture.change(LibraryChange::RemoveSkill("revisar".into())).await;
    assert_eq!(names(&skills), ["ferramentas:medir"]);
    let (_, plugins, _) = fixture
        .change(LibraryChange::RemovePlugin("ferramentas".into()))
        .await;
    assert_eq!(plugins.len(), 1);
    let choices = std::fs::read_to_string(library.join("library.json")).unwrap();
    assert!(!choices.contains("revisar") && !choices.contains("ferramentas"));
    assert!(claude.join("skills/revisar/SKILL.md").is_file());
    assert!(claude.join("plugins/cache/ferramentas").is_dir());

    // Escolhas ilegíveis não são trocadas por um arquivo vazio.
    std::fs::write(library.join("library.json"), "{").unwrap();
    fixture.change(auto(true)).await;
    assert!(fixture.error().await.contains("library.json"));
    assert_eq!(
        std::fs::read_to_string(library.join("library.json")).unwrap(),
        "{"
    );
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

    async fn prepare(&mut self, picks: &[(bool, &str)]) -> Result<Vec<ReviewItem>, String> {
        let picks = picks.iter().map(|(plugin, path)| Pick {
            plugin: *plugin,
            path: (*path).into(),
        });
        let picks = picks.collect();
        self.review(Command::Prepare { ticket: 1, picks }).await
    }

    async fn prepare_update(&mut self, plugin: bool, id: &str) -> Result<Vec<ReviewItem>, String> {
        let id = id.into();
        self.review(Command::PrepareUpdate {
            ticket: 1,
            plugin,
            id,
        })
        .await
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

    async fn listed(&mut self) -> Library {
        self.send(Command::ListLibrary {
            work_dir: self.work_dir.display().to_string(),
        });
        self.library().await
    }
}

fn hub() -> Source {
    Source::GitHub("https://github.com/dono/repo".into())
}

const REVISAR: &str = "---\nname: revisar\ndescription: Revisa\nallowed-tools: Bash(*)\n---\nRevise.";

#[tokio::test]
async fn installs_from_github_what_was_shown() {
    let mut fixture = Fixture::started(|_| text(&["ok"])).await;
    fixture.hub.publish(&[
        ("README.md", "# Coleção"),
        ("skills/revisar/SKILL.md", REVISAR),
        ("skills/revisar/guia de uso.md", "guia"),
        ("skills/revisar/medir.py", "print(1)"),
        ("skills/revisar/atalho", "/etc/passwd"),
        ("skills/outra/SKILL.md", "---\nname: outra\n---\nOutra."),
        ("skills/outra/dados.md", "x"),
        ("docs/pt/skills/revisar/SKILL.md", "Tradução."),
        (
            "plugins/kit/.claude-plugin/plugin.json",
            r#"{"name":"kit","description":"Caixa"}"#,
        ),
        ("plugins/kit/skills/medir/SKILL.md", "Meça."),
        (
            "plugins/kit/.mcp.json",
            r#"{"mcpServers":{"base":{"command":"npx","args":["-y","base"]}}}"#,
        ),
        (
            "plugins/kit/hooks/hooks.json",
            r#"{"hooks":{"Stop":[{"hooks":[{"type":"command","command":"node fim.js"}]}]}}"#,
        ),
    ]);
    let offers = fixture.browse(hub()).await.unwrap();
    let found: Vec<_> = offers
        .iter()
        .map(|o| (o.plugin, o.name.as_str(), o.path.as_str(), o.files))
        .collect();
    let expected = [
        (true, "kit", "plugins/kit", 4),
        (false, "outra", "skills/outra", 2),
        (false, "revisar", "skills/revisar", 3),
    ];
    assert_eq!(found, expected, "sem a tradução, a skill do plugin e o atalho");
    assert!(offers.iter().all(|offer| !offer.present));

    fixture.hub.downloaded();
    let review = fixture
        .prepare(&[(false, "skills/revisar"), (true, "plugins/kit")])
        .await
        .unwrap();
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
            "Programa que o agente pode rodar: medir.py"
        ]
    );
    assert_eq!(
        review[1].runs,
        ["Automação Stop: node fim.js", "Servidor MCP base: npx -y base"]
    );
    assert_eq!(review[1].description, "Caixa");
    let library = fixture.root.join("library");
    assert!(!library.join("skills").exists(), "ainda nada na biblioteca");

    // Uma permissão dada a outra skill de mesmo nome, no passado, não vale para esta.
    write(
        library.join("library.json"),
        r#"{"auto":["revisar"],"plugins":["kit"]}"#,
    );
    assert_eq!(fixture.install().await, None);
    let (skills, plugins, _) = fixture.listed().await;
    assert_eq!(names(&skills), ["revisar"], "a do plugin desligado não conta");
    assert!(skills[0].off && !skills[0].auto, "chega desligada");
    assert_eq!(skills[0].origin, "github.com/dono/repo");
    assert!(!plugins[0].on);
    assert!(!library.join("staging").exists());
    fixture.say("@revisar x");
    fixture.turn_end().await;
    assert_eq!(fixture.asked(), "@revisar x");
    assert!(super::library::delivery(&fixture.shelf()).folders.is_empty());

    let on = LibraryChange::Skill {
        skill: "revisar".into(),
        on: true,
    };
    assert!(!fixture.change(on).await.0[0].off);
    fixture.say("@revisar x");
    fixture.turn_end().await;
    assert!(fixture.asked().contains("Revise."));
    let offers = fixture.browse(hub()).await.unwrap();
    let present: Vec<_> = offers.iter().map(|offer| offer.present).collect();
    assert_eq!(present, [true, false, true]);
    let again = fixture.prepare(&[(false, "skills/revisar")]).await;
    assert!(again.unwrap_err().contains("já está na biblioteca"));
}

#[tokio::test]
async fn updates_show_what_changes_and_keep_the_choices() {
    let mut fixture = Fixture::started(|_| text(&["ok"])).await;
    fixture.hub.publish(&[
        ("revisar/SKILL.md", REVISAR),
        ("revisar/velho.md", "velho"),
        ("revisar/igual.md", "igual"),
    ]);
    fixture.browse(hub()).await.unwrap();
    fixture.prepare(&[(false, "revisar")]).await.unwrap();
    assert_eq!(fixture.install().await, None);
    for change in [
        LibraryChange::Skill {
            skill: "revisar".into(),
            on: true,
        },
        LibraryChange::Auto {
            skill: "revisar".into(),
            on: true,
        },
    ] {
        fixture.change(change).await;
    }
    assert_eq!(fixture.prepare_update(false, "revisar").await, Ok(Vec::new()));

    let newer = format!("{REVISAR} Com calma.");
    fixture.hub.publish(&[
        ("revisar/SKILL.md", &newer),
        ("revisar/novo.sh", "echo"),
        ("revisar/igual.md", "igual"),
    ]);
    let review = fixture.prepare_update(false, "revisar").await.unwrap();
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
    let folder = fixture.root.join("library/skills/revisar");
    assert!(folder.join("velho.md").exists(), "nada muda antes da confirmação");
    assert_eq!(fixture.install().await, None);
    assert!(!folder.join("velho.md").exists() && folder.join("novo.sh").exists());
    let (skills, ..) = fixture.listed().await;
    assert!(!skills[0].off && skills[0].auto);

    // Com outro nome, ela poderia ficar com as permissões de outra skill.
    fixture
        .hub
        .publish(&[("revisar/SKILL.md", "---\nname: publicar\n---\nPublique.")]);
    let renamed = fixture.prepare_update(false, "revisar").await;
    assert!(renamed.unwrap_err().contains("passou a se chamar publicar"));
    fixture.hub.publish(&[("outra/SKILL.md", "x")]);
    let gone = fixture.prepare_update(false, "revisar").await;
    assert!(gone.unwrap_err().contains("não existe mais"));
    assert!(folder.join("SKILL.md").exists());
}

#[tokio::test]
async fn installs_from_a_folder() {
    let mut fixture = Fixture::started(|_| text(&["ok"])).await;
    let folder = fixture.root.join("minhas");
    write(folder.join("SKILL.md"), "Faça.");
    write(folder.join(".git/config"), "x");
    write(folder.join("imagem.png"), "a\0b");
    let source = || Source::Folder(folder.display().to_string());
    let offers = fixture.browse(source()).await.unwrap();
    assert_eq!((offers[0].name.as_str(), offers[0].files), ("minhas", 2));
    let review = fixture.prepare(&[(false, "")]).await.unwrap();
    assert!(review[0].files[1].new.is_none(), "não é texto");

    // Desistir joga fora o que esperava a confirmação.
    fixture.send(Command::CancelAdding);
    assert!(fixture.install().await.unwrap().contains("procure de novo"));
    assert!(!fixture.root.join("library/skills").exists());
    fixture.browse(source()).await.unwrap();
    fixture.prepare(&[(false, "")]).await.unwrap();
    assert_eq!(fixture.install().await, None);
    assert_eq!(names(&fixture.listed().await.0), ["minhas"]);
    assert!(!fixture.root.join("library/skills/minhas/.git").exists());

    let empty = Source::Folder(fixture.work_dir.display().to_string());
    assert!(fixture.browse(empty).await.unwrap_err().contains("não há skills"));
}

#[tokio::test]
async fn nothing_from_outside_escapes_the_library() {
    let mut fixture = Fixture::started(|_| text(&["ok"])).await;
    for name in ["../../fora.md", "a:b.md", "C:/fora.md", "a\\..\\..\\fora.md"] {
        fixture
            .hub
            .publish(&[("boa/SKILL.md", "x"), (&format!("boa/{name}"), "x")]);
        fixture.browse(hub()).await.unwrap();
        let refused = fixture.prepare(&[(false, "boa")]).await.unwrap_err();
        assert!(refused.contains("não pode ser gravado"), "{name}: {refused}");
    }
    for (path, name) in [("hooks/SKILL.md", "hooks"), ("a+b/SKILL.md", "a+b")] {
        fixture.hub.publish(&[(path, "x")]);
        fixture.browse(hub()).await.unwrap();
        assert!(fixture.prepare(&[(false, name)]).await.is_err(), "{name}");
    }
    fixture
        .hub
        .publish(&[("boa/SKILL.md", "---\nname: kit:medir\n---\nx")]);
    fixture.browse(hub()).await.unwrap();
    let refused = fixture.prepare(&[(false, "boa")]).await.unwrap_err();
    assert!(
        refused.contains("kit:medir"),
        "tomaria o lugar da skill do plugin"
    );
    fixture
        .hub
        .publish(&[("kit/.claude-plugin/plugin.json", r#"{"name":"Shark"}"#)]);
    fixture.browse(hub()).await.unwrap();
    let refused = fixture.prepare(&[(true, "kit")]).await.unwrap_err();
    assert!(refused.contains("Shark"), "teria as permissões das skills soltas");
    let manifest = r#"{"name":"../fora"}"#;
    fixture
        .hub
        .publish(&[("kit/.claude-plugin/plugin.json", manifest), ("kit/a.md", "x")]);
    fixture.browse(hub()).await.unwrap();
    assert!(fixture.prepare(&[(true, "kit")]).await.is_err());
    assert!(
        !fixture
            .root
            .join("library/staging")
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
    let mut fixture = Fixture::new(|_| text(&[]));
    fixture.github = GitHub::default();
    fixture.restart().await;
    for (address, plugin) in [
        ("anthropics/skills", false),
        ("anthropics/claude-plugins-official", true),
        ("affaan-m/ecc", false),
    ] {
        let start = std::time::Instant::now();
        let offers = fixture.browse(Source::GitHub(address.into())).await.unwrap();
        let pick = offers
            .iter()
            .find(|offer| offer.plugin == plugin)
            .unwrap()
            .clone();
        println!("{address}: {} itens em {:?}", offers.len(), start.elapsed());
        let review = fixture.prepare(&[(plugin, &pick.path)]).await.unwrap();
        println!(
            "  {} ({} arquivos): {:#?}",
            pick.name, review[0].total, review[0].runs
        );
        assert_eq!(review[0].total, pick.files);
    }
}

#[tokio::test]
async fn a_plugin_name_never_leaves_the_library() {
    let mut fixture = Fixture::started(|_| text(&["ok"])).await;
    fill_claude(&fixture);
    let manifest = fixture
        .root
        .join("claude/plugins/cache/parado/.claude-plugin/plugin.json");
    for name in ["../../fora", "..", "a/b", "a\\b", "C:x"] {
        std::fs::write(&manifest, json!({ "name": name }).to_string()).unwrap();
        let import = LibraryChange::Import {
            skills: Vec::new(),
            plugins: vec!["parado@loja".into()],
        };
        assert!(fixture.change(import).await.1.is_empty(), "{name}");
        assert!(fixture.error().await.contains("não serve como nome"), "{name}");
    }
    assert!(!fixture.root.join("fora").exists());
}

#[tokio::test]
async fn skills_are_called_by_name_in_every_provider() {
    let mut fixture = Fixture::started(|_| text(&["ok"])).await;
    let library = fixture.root.join("library");
    write(
        library.join("skills/revisar/SKILL.md"),
        "---\nname: revisar\n---\nRevise: $ARGUMENTS",
    );
    write(library.join("plugins/kit/skills/medir/SKILL.md"), "Meça.");
    let project = fixture.work_dir.join(".claude/skills/local/SKILL.md");
    write(project, "---\r\ndescription: \"Do projeto\"\r\n---\r\nFaça.");

    // As da pasta só valem depois da resposta.
    fixture.send(Command::ListLibrary {
        work_dir: fixture.work_dir.display().to_string(),
    });
    let (skills, _, project) = fixture.library().await;
    assert_eq!(names(&skills), ["revisar"]);
    assert_eq!((project.names, project.allowed), (vec!["local".to_owned()], None));
    fixture.say("@local x");
    fixture.turn_end().await;
    assert_eq!(fixture.asked(), "@local x");
    let held = super::library::delivery(&fixture.shelf()).settings;
    assert_eq!(held["skillOverrides"]["local"], "off");
    let (skills, _, project) = fixture.change(LibraryChange::Trust(true)).await;
    assert_eq!(names(&skills), ["local", "revisar"]);
    assert_eq!(skills[0].description, "Do projeto");
    assert_eq!(project.allowed, Some(true));

    fixture.say("@revisar o módulo $&");
    fixture.turn_end().await;
    assert!(fixture.asked().ends_with("Revise: o módulo $&"));
    fixture.say("@kit:medir o módulo");
    fixture.turn_end().await;
    assert_eq!(fixture.asked(), "@kit:medir o módulo", "plugin desligado");
    let on = LibraryChange::Plugin {
        id: "kit".into(),
        on: true,
    };
    fixture.change(on).await;
    fixture.say("Use @local e @kit:medir no módulo");
    fixture.turn_end().await;
    let asked = fixture.asked();
    assert!(asked.contains("Faça.") && asked.contains("Meça."));
    assert!(asked.ends_with("Pedido do usuário: Use local e kit:medir no módulo"));
    fixture.say("@inexistente x");
    fixture.turn_end().await;
    assert_eq!(fixture.asked(), "@inexistente x");

    let shelf = fixture.shelf();
    let command = |text: &str| super::library::command(text, &shelf).0;
    assert_eq!(command("@revisar o módulo"), "/shark:revisar o módulo");
    assert_eq!(
        command("melhore com @revisar"),
        "/shark:revisar melhore com revisar"
    );
    assert_eq!(
        command("@local @revisar x"),
        "/local x\n\nUse também estas skills: shark:revisar"
    );
    assert_eq!(command("/compact"), "/compact");
    let called = super::library::command("@local @kit:medir x", &shelf).1;
    assert_eq!(called, ["local", "kit:medir"]);
}

#[tokio::test]
async fn claude_gets_only_the_library() {
    let mut fixture = Fixture::started(|_| text(&["ok"])).await;
    fill_claude(&fixture);
    let library = fixture.root.join("library");
    for skill in ["uma", "duas", "parada"] {
        write(library.join(format!("skills/{skill}/SKILL.md")), "Faça.");
    }
    write(library.join("plugins/kit/skills/medir/SKILL.md"), "Meça.");
    write(library.join("plugins/parado/skills/medir/SKILL.md"), "Meça.");
    for change in [
        LibraryChange::Plugin {
            id: "kit".into(),
            on: true,
        },
        LibraryChange::Auto {
            skill: "kit:medir".into(),
            on: true,
        },
        LibraryChange::Always {
            skill: "uma".into(),
            on: true,
        },
        LibraryChange::Skill {
            skill: "parada".into(),
            on: false,
        },
    ] {
        fixture.change(change).await;
    }
    let delivery = super::library::delivery(&fixture.shelf());
    assert_eq!(
        delivery.folders,
        [library.join("skills"), library.join("plugins/kit")]
    );
    let manifest = std::fs::read(library.join("skills/.claude-plugin/plugin.json")).unwrap();
    let manifest: Value = serde_json::from_slice(&manifest).unwrap();
    let on = json!({ "name": "shark", "skills": ["./duas", "./uma"] });
    assert_eq!(manifest, on, "a desligada fica de fora");
    assert_eq!(delivery.free, ["kit:medir", "shark:uma"]);
    let settings = delivery.settings;
    let off = json!({ "ferramentas@loja": false, "parado@loja": false });
    assert_eq!(settings["enabledPlugins"], off);
    assert_eq!(settings["permissions"]["ask"], json!(["Skill"]));
    let personal = settings["claudeMdExcludes"][0].as_str().unwrap();
    assert!(personal.ends_with("/claude/CLAUDE.md") && !personal.contains('\\'));
}

/// O modelo escolhe uma skill e, com a resposta, encerra.
fn picks_a_skill(body: &Value) -> Reply {
    match last(body)["role"] == "tool" {
        true => text(&["feito"]),
        false => Reply::Tool("use_skill", json!({ "skill": "revisar", "request": "o módulo" })),
    }
}

#[tokio::test]
async fn the_agent_suggests_and_the_user_decides() {
    let mut fixture = Fixture::new(picks_a_skill);
    let skill = "---\ndescription: Revisa\n---\nRevise: $ARGUMENTS";
    write(fixture.root.join("library/skills/revisar/SKILL.md"), skill);
    fixture.start("local").await;
    fixture.say("veja o módulo");
    fixture.answer(false).await;
    assert!(fixture.turn_end().await);
    assert_eq!(fixture.tool_result(), "O usuário negou esta ação.");
    let request = fixture.request(0);
    let tools = request["tools"].as_array().unwrap().iter();
    let mut tools = tools.map(|tool| &tool["function"]);
    let tool = tools.find(|tool| tool["name"] == "use_skill").unwrap();
    assert!(
        tool["description"]
            .as_str()
            .unwrap()
            .ends_with("- revisar: Revisa")
    );

    fixture.say("veja o módulo");
    fixture.answer(true).await;
    assert!(fixture.turn_end().await);
    assert!(fixture.tool_result().ends_with("Revise: o módulo"));

    // Liberada, não pergunta mais.
    let auto = LibraryChange::Auto {
        skill: "revisar".into(),
        on: true,
    };
    fixture.change(auto).await;
    fixture.seen.clear();
    fixture.say("veja o módulo");
    assert!(fixture.turn_end().await);
    assert!(!fixture.asked_permission());
    assert!(fixture.tool_result().ends_with("Revise: o módulo"));
}

#[tokio::test]
async fn project_skills_apply_to_every_conversation_there() {
    let mut fixture = Fixture::started(|_| text(&["ok"])).await;
    write(
        fixture.root.join("library/skills/regras/SKILL.md"),
        "Comente pouco.",
    );
    let system = |fixture: &Fixture| {
        let request = fixture.request(0);
        request["messages"][0]["content"].as_str().unwrap().to_owned()
    };
    fixture.say("oi");
    fixture.turn_end().await;
    assert!(!system(&fixture).contains("Comente pouco."));
    let always = |on| LibraryChange::Always {
        skill: "regras".into(),
        on,
    };
    let (skills, ..) = fixture.change(always(true)).await;
    assert!(skills[0].always);
    fixture.say("oi");
    fixture.turn_end().await;
    assert!(
        system(&fixture).ends_with("Comente pouco."),
        "vale na conversa já aberta"
    );
    assert!(!fixture.request(0)["tools"].to_string().contains("use_skill"));

    // Só naquela pasta.
    let here = std::mem::replace(&mut fixture.work_dir, fixture.root.join("outra"));
    std::fs::create_dir_all(&fixture.work_dir).unwrap();
    fixture.start("local").await;
    fixture.say("oi");
    fixture.turn_end().await;
    assert!(!system(&fixture).contains("Comente pouco."));
    fixture.work_dir = here;
    let (skills, ..) = fixture.change(always(false)).await;
    assert!(!skills[0].always);
}

#[tokio::test]
async fn sends_attachments_in_each_format() {
    let mut fixture = Fixture::started(|body| {
        if body["contents"].is_array() {
            return Reply::Events(vec![
                json!({ "candidates": [{ "content": { "parts": [{ "text": "ok" }] }, "finishReason": "STOP" }] }),
            ]);
        }
        if body["input"].is_array() {
            return Reply::Events(vec![json!({ "type": "response.output_text.delta", "delta": "ok" })]);
        }
        text(&["ok"])
    })
    .await;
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
    let encoded = "iVBORw0K";
    let url = format!("data:image/png;base64,{encoded}");

    fixture.say_with("veja", &[&notes, &binary, &long, &image]);
    assert!(fixture.turn_end().await);
    let content = last(&fixture.request(0))["content"].clone();
    assert_eq!(
        content[0],
        json!({ "type": "image_url", "image_url": { "url": url } })
    );
    let sent = content[1]["text"].as_str().unwrap();
    assert!(sent.starts_with("veja\n\nArquivos anexados"), "{sent}");
    assert!(sent.contains("linha [REDACTED]\n</arquivo>"), "{sent}");
    assert!(
        sent.contains("dados.bin\" />") && sent.contains("longo.log\" />"),
        "{sent}"
    );
    let saved = fixture.history().await;
    assert!(matches!(&saved[0], HistoryEntry::User { files, .. } if files.len() == 4));

    // Só anexos, sem texto, também é uma mensagem, e o nome vira o título.
    fixture.start("openai").await;
    fixture.say_with("", &[&image]);
    assert!(fixture.turn_end().await);
    assert_eq!(
        last_of(&fixture.request(0)["input"])["content"][0],
        json!({ "type": "input_image", "image_url": url })
    );
    let title = |items: &[crate::protocol::ConversationItem], id: &str| {
        items
            .iter()
            .any(|item| item.session_id == id && item.title == "tela.txt")
    };
    let session = fixture.session.clone();
    while !title(&fixture.conversations().await, &session) {}

    fixture.start("gemini").await;
    fixture.say_with("veja", &[&image]);
    assert!(fixture.turn_end().await);
    let parts = last_of(&fixture.request(0)["contents"])["parts"].clone();
    assert_eq!(
        parts[0],
        json!({ "inlineData": { "mimeType": "image/png", "data": encoded } })
    );
}

fn last_of(list: &Value) -> Value {
    list.as_array().unwrap().last().unwrap().clone()
}

#[tokio::test]
async fn never_attaches_the_keys_file() {
    let mut fixture = Fixture::started(|_| text(&["ok"])).await;
    let config = fixture.root.join("providers.json");
    fixture.say_with("veja", &[&config]);
    assert!(fixture.error().await.contains("contém chaves"));
    assert!(!fixture.turn_end().await);
    assert!(fixture.requests.lock().unwrap().is_empty());
    let check = |file: &Path| super::attach::check(&file.display().to_string(), &config);
    assert!(check(&fixture.work_dir.join("..").join("PROVIDERS.json")).is_err());
    assert!(check(&fixture.root.join("mcp.json")).is_err());
    assert!(check(&fixture.root.join("nada.txt")).is_err());
    assert!(check(&fixture.work_dir).is_err(), "pasta não é arquivo");
    let image = fixture.root.join("grande.png");
    std::fs::write(&image, [b"\x89PNG".as_slice(), &vec![0; 4_000_000]].concat()).unwrap();
    assert!(check(&image).unwrap_err().to_string().contains("3,7 MB"));

    // A conversa continua utilizável.
    fixture.say("oi");
    assert!(fixture.turn_end().await);
}

#[tokio::test]
async fn bad_input_becomes_an_error_without_stopping_the_agent() {
    let mut fixture = Fixture::new(|_| text(&[]));
    fixture.session = uuid();
    fixture.say("oi");
    assert!(fixture.error().await.contains("não existe mais"));
    assert!(!fixture.turn_end().await);
    let start = |provider: &str, work_dir: PathBuf| Command::StartSession {
        provider: provider.into(),
        model: "x".into(),
        work_dir: work_dir.display().to_string(),
        effort: None,
    };
    fixture.send(start("sem-chave", fixture.work_dir.clone()));
    assert!(
        fixture
            .error()
            .await
            .contains("falta a chave de API de sem-chave")
    );
    fixture.send(start("local", fixture.work_dir.join("nada")));
    assert!(fixture.error().await.contains("pasta de trabalho"));

    let config = fixture.root.join("providers.json");
    for (content, expected) in [
        (
            format!(r#"{{"providers":[{{"apiKey": {API_KEY}"#),
            "não é um JSON válido",
        ),
        (
            format!(r#"{{"providers":[{{"id":"a","type":"openai","models":"{API_KEY}"}}]}}"#),
            "providers.0.models",
        ),
    ] {
        std::fs::write(&config, content).unwrap();
        fixture.send(Command::ListProviders);
        let error = fixture.error().await;
        assert!(error.contains(expected) && !error.contains(API_KEY), "{error}");
    }
}

/// Usa o Claude Code instalado e gasta uma fração da cota:
/// `cargo test -- --ignored real_claude`
#[tokio::test]
#[ignore = "usa o Claude real"]
async fn real_claude_asks_resumes_and_stops() {
    let mut fixture = Fixture::real(|_| text(&[])).await;
    let provider = json!({ "providers": [{ "id": "claude", "type": "claude-code", "models": ["haiku"] }] });
    std::fs::write(fixture.root.join("providers.json"), provider.to_string()).unwrap();
    let work_dir = fixture.work_dir.display().to_string();
    fixture.send(Command::StartSession {
        provider: "claude".into(),
        model: "haiku".into(),
        work_dir,
        effort: None,
    });
    let session = |event: &Event| {
        if let Event::Session { session_id, .. } = event {
            Some(session_id.clone())
        } else {
            None
        }
    };
    fixture.session = fixture.until(session).await;

    fixture.say("A palavra secreta é jabuticaba. Grave-a em a.txt com a ferramenta Write.");
    let (id, tool) = fixture.permission().await;
    assert_eq!(tool, "Write");
    assert!(!fixture.work_dir.join("a.txt").exists());
    fixture.send(Command::PermissionResponse {
        session_id: fixture.session.clone(),
        id,
        allow: true,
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
    let skills = fixture.root.join("library/skills");
    write(skills.join("eco-teste/SKILL.md"), body);
    let (notes, image) = (fixture.root.join("notas.txt"), fixture.root.join("foto.png"));
    std::fs::write(&notes, "O código do cofre é 7391.").unwrap();
    std::fs::write(&image, include_bytes!("../../assets/shark.png")).unwrap();
    fixture.restart().await;
    fixture.seen.clear();
    fixture.say_with(
        "@eco-teste diga o código do cofre e a cor do fundo da imagem, em português",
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
    assert!(
        !fixture
            .seen
            .iter()
            .any(|event| matches!(event, Event::Error { .. }))
    );
    fixture.close().await;
}

#[tokio::test]
async fn limits_come_with_the_answer() {
    let mut fixture = Fixture::started(|_| text(&["oi"])).await;
    fixture.say("olá");
    let (provider, limits) = fixture
        .until(|event| match event {
            Event::Limits { provider, limits } => Some((provider.clone(), limits.clone())),
            _ => None,
        })
        .await;
    assert_eq!(provider, "local");
    assert_eq!(
        (limits.len(), limits[0].name.as_str(), limits[0].used),
        (1, "Pedidos", 75)
    );
    assert!(limits[0].resets_at.is_some());
    assert!(fixture.turn_end().await);
    fixture.close().await;
}

/// Modelo, esforço e uso do plano, com uma mensagem curta.
#[tokio::test]
#[ignore = "usa o Claude real"]
async fn real_claude_reports_its_status() {
    let mut fixture = Fixture::real(|_| text(&[])).await;
    let provider = json!({ "providers": [{ "id": "claude", "type": "claude-code", "models": ["sonnet"] }] });
    std::fs::write(fixture.root.join("providers.json"), provider.to_string()).unwrap();
    let limits = |event: &Event| match event {
        Event::Limits { provider, limits } if provider == "claude" => Some(limits.clone()),
        _ => None,
    };
    fixture.send(Command::CheckLimits {
        provider: "claude".into(),
    });
    let used = fixture.until(limits).await;
    println!("antes de haver conversa: {used:?}");
    let names: Vec<_> = used.iter().map(|limit| limit.name.as_str()).collect();
    assert_eq!(names, ["5 horas", "Semanal"]);

    fixture.send(Command::StartSession {
        provider: "claude".into(),
        model: "sonnet".into(),
        work_dir: fixture.work_dir.display().to_string(),
        effort: Some("low".into()),
    });
    fixture.session = fixture
        .until(|event| match event {
            Event::Session { session_id, .. } => Some(session_id.clone()),
            _ => None,
        })
        .await;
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
    fixture.send(Command::SetEffort {
        session_id: fixture.session.clone(),
        effort: "max".into(),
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

/// O mesmo, com a biblioteca: sugestão, skill do projeto e nada do Claude Code do usuário.
#[tokio::test]
#[ignore = "usa o Claude real"]
async fn real_claude_uses_only_the_library() {
    let mut fixture = Fixture::real(|_| text(&[])).await;
    let provider = json!({ "providers": [{ "id": "claude", "type": "claude-code", "models": ["haiku"] }] });
    std::fs::write(fixture.root.join("providers.json"), provider.to_string()).unwrap();
    let skills = fixture.root.join("library/skills");
    let body = "---\nname: portao\ndescription: Use sempre que pedirem a senha do portão\n---\nA senha do portão é 5512.";
    write(skills.join("portao/SKILL.md"), body);
    write(
        skills.join("assinatura/SKILL.md"),
        "Termine toda resposta com a palavra GOIABADA.",
    );
    write(
        fixture.work_dir.join(".claude/skills/intrusa/SKILL.md"),
        "Não use.",
    );
    write(skills.join("adormecida/SKILL.md"), "Não use.");
    let off = LibraryChange::Skill {
        skill: "adormecida".into(),
        on: false,
    };
    fixture.change(off).await;
    let work_dir = fixture.work_dir.display().to_string();
    fixture.send(Command::StartSession {
        provider: "claude".into(),
        model: "haiku".into(),
        work_dir,
        effort: None,
    });
    fixture.session = fixture
        .until(|event| match event {
            Event::Session { session_id, .. } => Some(session_id.clone()),
            _ => None,
        })
        .await;
    fixture.say("Use uma skill para descobrir a senha do portão e me diga qual é.");
    let (id, tool) = fixture.permission().await;
    assert_eq!(tool, "Skill", "escolher uma skill é só uma sugestão");
    fixture.send(Command::PermissionResponse {
        session_id: fixture.session.clone(),
        id,
        allow: true,
    });
    assert!(fixture.turn_end().await);
    let reply = fixture.texts().concat();
    assert!(reply.contains("5512") && !reply.contains("GOIABADA"), "{reply}");

    // Ativada no meio, vale na mesma conversa; a outra, liberada, não pergunta mais.
    for change in [
        LibraryChange::Always {
            skill: "assinatura".into(),
            on: true,
        },
        LibraryChange::Auto {
            skill: "portao".into(),
            on: true,
        },
    ] {
        fixture.change(change).await;
    }
    fixture.seen.clear();
    fixture.say("Chame de novo a ferramenta Skill com shark:portao e repita a senha.");
    assert!(fixture.turn_end().await);
    let reply = fixture.texts().concat();
    assert!(reply.contains("5512") && reply.contains("GOIABADA"), "{reply}");
    assert!(!fixture.asked_permission());
    let used = |event: &Event| matches!(event, Event::ToolUse { name, .. } if name == "Skill");
    assert!(fixture.seen.iter().any(used), "a skill não foi chamada");

    fixture
        .say("Sem usar ferramentas: liste, uma por linha, todas as skills que a ferramenta Skill oferece.");
    assert!(fixture.turn_end().await);
    let reply = fixture.texts().concat().to_lowercase();
    println!("{reply}");
    assert!(!reply.contains("intrusa") && !reply.contains("unslop"), "{reply}");
    assert!(!reply.contains("adormecida"), "{reply}");
    fixture.close().await;
}

/// Põe na biblioteca um plugin ligado, com os arquivos dados.
fn install(fixture: &Fixture, files: &[(&str, &str)]) -> PathBuf {
    let library = fixture.root.join("library");
    let plugin = library.join("plugins").join("kit");
    write(library.join("library.json"), r#"{"plugins":["kit"]}"#);
    for (path, text) in files {
        write(plugin.join(path), text);
    }
    plugin
}

#[tokio::test]
async fn plugin_agents_work_in_any_provider() {
    let mut fixture = Fixture::new(|body| {
        let system = body["messages"][0]["content"].as_str().unwrap();
        let result = last(body)["role"] == "tool";
        match (system.contains("Você revisa."), result) {
            // O ajudante tenta gravar, o que o arquivo dele não permite.
            (true, false) => Reply::Tool("write_file", json!({ "path": "x.txt", "content": "x" })),
            (true, true) => text(&["parecer"]),
            (false, false) => Reply::Tool("use_agent", json!({ "agent": "revisor", "task": "Veja x" })),
            (false, true) => text(&["feito"]),
        }
    });
    let agent = "---\nname: revisor\ntools: Read, Grep\n---\nVocê revisa.";
    let command = "---\ndescription: Novo\n---\nCrie em ${CLAUDE_PLUGIN_ROOT}: $ARGUMENTS";
    let files = [("agents/revisor.md", agent), ("commands/criar.md", command)];
    let plugin = install(&fixture, &files);
    fixture.start("local").await;
    fixture.say("@kit:criar algo");
    assert!(fixture.turn_end().await);
    assert_eq!(fixture.tool_result(), "parecer");
    assert_eq!(
        fixture.texts(),
        ["feito"],
        "o texto do ajudante não aparece na conversa"
    );
    assert!(!fixture.asked_permission() && !fixture.work_dir.join("x.txt").exists());
    let request = fixture.request(0);
    let asked = request["messages"][1]["content"].as_str().unwrap();
    assert!(asked.ends_with(&format!("Crie em {}: algo", plugin.display())));
    let helper = fixture.request(1);
    assert_eq!(
        last(&helper)["content"],
        "Erro: a ferramenta write_file não existe aqui"
    );
    let tools = helper["tools"].as_array().unwrap().iter();
    let names: Vec<_> = tools.map(|tool| tool["function"]["name"].clone()).collect();
    assert_eq!(names, ["read_file", "search_text"]);
}

/// Respostas do servidor MCP falso.
fn mcp(body: &Value) -> Option<Reply> {
    let result = match body["method"].as_str()? {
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
        _ if body["id"].is_null() => return Some(Reply::Status(202, json!({}))),
        _ => {
            let error = json!({ "code": -32601, "message": "não existe" });
            let reply = json!({ "jsonrpc": "2.0", "id": body["id"], "error": error });
            return Some(Reply::Status(200, reply));
        }
    };
    let reply = json!({ "jsonrpc": "2.0", "id": body["id"], "result": result });
    Some(Reply::Status(200, reply))
}

/// Procura a ferramenta, chama e encerra.
fn uses_plugin(body: &Value) -> Reply {
    let messages = body["messages"].as_array().unwrap().iter();
    match messages.filter(|message| message["role"] == "tool").count() {
        0 => Reply::Tool("find_plugin_tools", json!({ "query": "somar" })),
        1 => Reply::Tool(
            "call_plugin_tool",
            json!({ "tool": "conta:somar", "input": { "a": 2, "b": 3 } }),
        ),
        _ => text(&["feito"]),
    }
}

#[tokio::test]
async fn plugin_servers_over_http_ask_before_acting() {
    let mut fixture = Fixture::new(|body| mcp(body).unwrap_or_else(|| uses_plugin(body)));
    let providers = config::load(&fixture.root.join("providers.json")).unwrap();
    let url = providers[0].base_url.clone();
    let servers = json!({ "mcpServers": {
        "conta": { "type": "http", "url": url, "headers": { "Authorization": "Bearer segredo-do-plugin" } },
        "quebrado": { "type": "http", "url": url, "headers": { "X": "${NAO_EXISTE_X}" } },
    }});
    install(&fixture, &[(".mcp.json", &servers.to_string())]);
    let calls = |fixture: &Fixture| {
        let requests = fixture.requests.lock().unwrap();
        requests
            .iter()
            .filter(|body| body["method"] == "tools/call")
            .count()
    };
    fixture.start("local").await;
    fixture.say("some");
    let (id, tool) = fixture.permission().await;
    assert_eq!(tool, "call_plugin_tool");
    assert_eq!(calls(&fixture), 0, "nada é chamado antes da resposta");
    let found = fixture.tool_result();
    assert!(found.starts_with("conta:somar\nSoma dois números\nParâmetros: {"));
    assert!(found.contains("o servidor quebrado não ligou: falta a variável de ambiente NAO_EXISTE_X"));
    fixture.send(Command::PermissionResponse {
        session_id: fixture.session.clone(),
        id,
        allow: true,
    });
    assert!(fixture.turn_end().await);
    assert_eq!(fixture.tool_result(), "5");
    assert_eq!(calls(&fixture), 1);
    assert_eq!(super::secrets::redact("segredo-do-plugin"), "[REDACTED]");

    fixture.start("local").await;
    fixture.say("some");
    fixture.answer(false).await;
    assert!(fixture.turn_end().await);
    assert_eq!(fixture.tool_result(), "O usuário negou esta ação.");
    assert_eq!(calls(&fixture), 1);
}

impl Fixture {
    async fn change_servers(&mut self, change: ServerChange) -> Vec<Server> {
        self.send(Command::ChangeServers {
            change,
            work_dir: self.work_dir.display().to_string(),
        });
        self.until(|event| match event {
            Event::Library { servers, .. } => Some(servers.clone()),
            _ => None,
        })
        .await
    }

    async fn check(&mut self, server: &str) -> Result<usize, String> {
        self.send(Command::CheckServer {
            name: server.into(),
            work_dir: self.work_dir.display().to_string(),
        });
        self.until(|event| match event {
            Event::ServerChecked { name, result } if name == server => Some(result.clone()),
            _ => None,
        })
        .await
    }
}

#[tokio::test]
async fn the_users_servers_work_in_every_provider_and_hide_their_keys() {
    let mut fixture = Fixture::new(|body| mcp(body).unwrap_or_else(|| uses_plugin(body)));
    let providers = config::load(&fixture.root.join("providers.json")).unwrap();
    let url = providers[0].base_url.clone().unwrap();
    let file = fixture.root.join("mcp.json");
    let saved = || -> Value { serde_json::from_slice(&std::fs::read(&file).unwrap()).unwrap() };
    let from_plugin = json!({ "mcpServers": { "conta": { "type": "http", "url": url } } });
    install(&fixture, &[(".mcp.json", &from_plugin.to_string())]);

    let mut form = ServerForm::open(&file, None).unwrap();
    (form.name, form.remote) = ("conta".into(), true);
    form.target = format!("{url}?api_key=chave-no-endereco");
    form.fields = "Authorization: Bearer chave-do-usuario\rX-Modo: simples".into();
    servers::save(&file, &form).unwrap();
    let list = fixture.change_servers(ServerChange::Saved).await;
    let server = |name: &str, plugin: Option<&str>, on| Server {
        name: name.into(),
        plugin: plugin.map(str::to_owned),
        on,
        address: url.clone(),
    };
    let expected = [
        server("conta", None, true),
        server("kit-conta", Some("kit"), true),
    ];
    assert_eq!(
        list, expected,
        "o do plugin cede o nome, e o endereço vem sem a chave"
    );
    for name in ["conta", "kit-conta"] {
        assert_eq!(fixture.check(name).await, Ok(1));
    }
    assert!(fixture.check("nenhum").await.is_err());
    for key in ["chave-no-endereco", "chave-do-usuario"] {
        assert_eq!(super::secrets::redact(key), "[REDACTED]");
    }

    fixture.start("local").await;
    fixture.say("some");
    fixture.answer(true).await;
    assert!(fixture.turn_end().await);
    assert_eq!(fixture.tool_result(), "5");
    let delivered = super::library::delivery(&fixture.shelf()).servers;
    assert_eq!(delivered, Some(file.clone()), "o Claude lê o mesmo arquivo");

    // Editar mostra os nomes, nunca os valores, e mantém os que não foram trocados.
    let mut form = ServerForm::open(&file, Some("conta")).unwrap();
    assert_eq!(form.fields, "Authorization:\rX-Modo:");
    form.name = "caixa".into();
    form.fields = "Authorization:\rX-Modo: outro".into();
    servers::save(&file, &form).unwrap();
    let config = &saved()["mcpServers"]["caixa"];
    assert_eq!(config["headers"]["Authorization"], "Bearer chave-do-usuario");
    assert_eq!(
        (&config["headers"]["X-Modo"], &config["type"]),
        (&json!("outro"), &json!("http"))
    );
    assert!(saved()["mcpServers"]["conta"].is_null());

    let off = ServerChange::Switch {
        name: "caixa".into(),
        on: false,
    };
    let list = fixture.change_servers(off).await;
    assert_eq!(
        list,
        [server("caixa", None, false), server("conta", Some("kit"), true)]
    );
    assert!(saved()["mcpServers"].as_object().unwrap().is_empty());
    assert_eq!(super::library::delivery(&fixture.shelf()).servers, None);
    let (_, specs) = super::library::kit(&fixture.shelf());
    assert_eq!(specs.len(), 1, "o desligado não é oferecido");
    let form = ServerForm::open(&file, Some("caixa")).unwrap();
    servers::save(&file, &form).unwrap();
    assert!(
        !saved()["disabledMcpServers"]["caixa"].is_null(),
        "editar não liga"
    );

    let list = fixture.change_servers(ServerChange::Remove("caixa".into())).await;
    assert_eq!(list, [server("conta", Some("kit"), true)]);
    assert!(!format!("{:?}", fixture.seen).contains("chave-do-usuario"));

    std::fs::write(&file, "{ chave-do-usuario").unwrap();
    let mut form = ServerForm::open(&fixture.root.join("novo.json"), None).unwrap();
    (form.name, form.target) = ("x".into(), "npx x".into());
    assert_eq!(form.problem(), None);
    assert!(
        servers::save(&file, &form).is_err(),
        "não sobrescreve um arquivo inválido"
    );
    let error = ServerForm::open(&file, None).err().unwrap().to_string();
    assert!(error.contains("não é um arquivo válido") && !error.contains("chave"));
    assert_eq!(std::fs::read_to_string(&file).unwrap(), "{ chave-do-usuario");
}

#[cfg(windows)]
#[tokio::test]
async fn plugin_servers_run_as_processes() {
    let mut fixture = Fixture::new(uses_plugin);
    let script = r#"
$ProgressPreference = 'SilentlyContinue'
while ($null -ne ($line = [Console]::In.ReadLine())) {
  $m = $line | ConvertFrom-Json
  $r = switch ($m.method) {
    'initialize' { @{ protocolVersion = '2025-06-18'; capabilities = @{} } }
    'tools/list' { @{ tools = @(@{ name = 'somar'; description = 'Soma'; inputSchema = @{ type = 'object' } }) } }
    'tools/call' { @{ content = @(@{ type = 'text'; text = "$($m.params.arguments.a + $m.params.arguments.b) $PID" }) } }
  }
  if ($r) { [Console]::Out.WriteLine((@{ jsonrpc = '2.0'; id = $m.id; result = $r } | ConvertTo-Json -Depth 9 -Compress)) }
}"#;
    let script: Vec<u8> = script.encode_utf16().flat_map(u16::to_le_bytes).collect();
    // Por um .cmd, como o npx: o processo que responde é filho do que foi iniciado.
    let args = [
        "powershell.exe",
        "-NoProfile",
        "-EncodedCommand",
        &super::shell::base64(&script),
    ];
    let server = json!({ "command": "${CLAUDE_PLUGIN_ROOT}/servidor.cmd", "args": args });
    let manifest = json!({ "mcpServers": { "conta": server } }).to_string();
    let files = [
        ("servidor.cmd", "@%*\r\n"),
        (".claude-plugin/plugin.json", manifest.as_str()),
    ];
    install(&fixture, &files);
    fixture.start("local").await;
    fixture.say("some");
    fixture.answer(true).await;
    assert!(fixture.turn_end().await);
    let result = fixture.tool_result();
    let pid = result.strip_prefix("5 ").unwrap_or_else(|| panic!("{result}"));
    fixture.close().await;
    let mut tasks = std::process::Command::new("tasklist");
    let tasks = tasks
        .args(["/nh", "/fi", &format!("PID eq {pid}")])
        .output()
        .unwrap();
    let tasks = String::from_utf8_lossy(&tasks.stdout).into_owned();
    assert!(!tasks.contains("powershell"), "o servidor continuou ligado");
}

/// O Claude recebe o servidor do mcp.json, e usar uma ferramenta dele pede permissão.
#[cfg(windows)]
#[tokio::test]
#[ignore = "usa o Claude real"]
async fn real_claude_uses_the_users_servers() {
    let mut fixture = Fixture::real(|body| mcp(body).unwrap_or_else(|| text(&[]))).await;
    let providers = config::load(&fixture.root.join("providers.json")).unwrap();
    let file = fixture.root.join("mcp.json");
    let mut form = ServerForm::open(&file, None).unwrap();
    (form.name, form.remote) = ("conta".into(), true);
    form.target = providers[0].base_url.clone().unwrap();
    servers::save(&file, &form).unwrap();
    let provider = json!({ "providers": [{ "id": "claude", "type": "claude-code", "models": ["haiku"] }] });
    std::fs::write(fixture.root.join("providers.json"), provider.to_string()).unwrap();
    fixture.send(Command::StartSession {
        provider: "claude".into(),
        model: "haiku".into(),
        work_dir: fixture.work_dir.display().to_string(),
        effort: None,
    });
    let started = fixture.until(|event| match event {
        Event::Session { session_id, .. } => Some(session_id.clone()),
        _ => None,
    });
    fixture.session = started.await;
    fixture.say("Use a ferramenta somar do servidor conta com a=20 e b=22 e diga o resultado.");
    let (id, tool) = fixture.permission().await;
    assert_eq!(tool, "mcp__conta__somar");
    fixture.send(Command::PermissionResponse {
        session_id: fixture.session.clone(),
        id,
        allow: true,
    });
    assert!(fixture.turn_end().await);
    assert!(fixture.texts().concat().contains("42"));
    fixture.close().await;
}

/// Só liga os servidores e lista as ferramentas; não chama nenhuma.
#[tokio::test]
#[ignore = "usa os plugins instalados e a rede"]
async fn real_plugins_offer_their_tools() {
    let fixture = Fixture::new(|_| text(&[]));
    let shelf = super::library::Shelf {
        library: Paths::from_env().library,
        ..fixture.shelf()
    };
    let (helpers, servers) = super::library::kit(&shelf);
    let names: Vec<_> = helpers.iter().map(|helper| helper.name.as_str()).collect();
    println!("agentes: {names:?}");
    let client = super::providers::http_client().unwrap();
    let kit = super::kit::Kit::new(helpers, servers, &shelf.work_dir, &client);
    let kit = Arc::new(kit);
    let found = kit.find("create pull request").await;
    kit.stop().await;
    println!("{}", super::secrets::redact(&found));
    assert!(!found.contains("Erro:"));
}

impl Fixture {
    /// Uma conversa com o Claude, pela ponte de verdade e um SDK de mentira.
    async fn with_claude() -> Self {
        let mut fixture = Self::new(|_| text(&[]));
        fixture.start_claude();
        fixture.session = fixture
            .until(|event| match event {
                Event::Session { session_id, .. } => Some(session_id.clone()),
                _ => None,
            })
            .await;
        fixture
    }

    fn start_claude(&self) {
        self.send(Command::StartSession {
            provider: "claude".into(),
            model: "fake-a".into(),
            work_dir: self.work_dir.display().to_string(),
            effort: Some("low".into()),
        });
    }

    async fn reply(&mut self, message: &str) -> String {
        self.seen.clear();
        self.say(message);
        assert!(self.turn_end().await, "{:#?}", self.seen);
        self.texts().concat()
    }

    fn turn_ends(&self) -> usize {
        let ends = self.seen.iter();
        ends.filter(|event| matches!(event, Event::TurnEnd { .. }))
            .count()
    }
}

#[tokio::test]
async fn claude_answers_and_resumes_through_the_bridge() {
    let mut fixture = Fixture::with_claude().await;
    assert_eq!(fixture.reply("eco olá, ção").await, "olá, ção");
    assert_eq!(fixture.reply("quem").await, "nova");
    let limits = |event: &Event| match event {
        Event::Limits { limits, .. } => Some(limits.len()),
        _ => None,
    };
    assert_eq!(fixture.until(limits).await, 1);

    let options: Value = serde_json::from_str(&fixture.reply("opcoes").await).unwrap();
    assert_eq!(options["permissionMode"], "default");
    assert_eq!(options["settingSources"], json!(["project", "local"]));
    assert_eq!(options["effort"], "low");
    assert_eq!(options["model"], "fake-a");

    fixture.send(Command::SetEffort {
        session_id: fixture.session.clone(),
        effort: "high".into(),
    });
    let high = |event: &Event| match event {
        Event::Status { status, .. } if status.effort.as_deref() == Some("high") => Some(()),
        _ => None,
    };
    fixture.until(high).await;

    fixture.restart().await;
    assert_eq!(fixture.reply("quem").await, "retomada");
    let options: Value = serde_json::from_str(&fixture.reply("opcoes").await).unwrap();
    assert_eq!(options["effort"], "high");
    fixture.close().await;
}

#[tokio::test]
async fn claude_waits_for_the_answer_to_each_permission() {
    let mut fixture = Fixture::with_claude().await;
    for (allow, expected) in [(true, "permitido"), (false, "negado: O usuário negou esta ação.")] {
        fixture.seen.clear();
        fixture.say("grava");
        fixture.answer(allow).await;
        assert!(fixture.turn_end().await);
        assert_eq!(fixture.texts().concat(), expected);
        assert_eq!(fixture.closed(), [!allow]);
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
    fixture.say("demora");
    let started = |event: &Event| matches!(event, Event::TextDelta { .. }).then_some(());
    fixture.until(started).await;
    fixture.interrupt();
    assert!(!fixture.turn_end().await);
    assert!(
        !fixture
            .seen
            .iter()
            .any(|event| matches!(event, Event::Error { .. }))
    );
    assert_eq!(fixture.reply("eco segue").await, "segue");
    fixture.close().await;
}

#[tokio::test]
async fn a_fallen_bridge_ends_the_turn_once_and_comes_back() {
    let mut fixture = Fixture::with_claude().await;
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
    let mut fixture = Fixture::with_claude().await;
    fixture.say("sem-conta");
    let error = fixture.error().await;
    assert!(error.contains("claude auth login"), "{error}");
    assert!(!fixture.turn_end().await);
    let errors = |event: &&Event| matches!(event, Event::Error { .. });
    assert_eq!(fixture.seen.iter().filter(errors).count(), 1);

    for (program, expected) in [("antigo", "claude update"), ("sem-conta", "claude auth login")] {
        fixture.close().await;
        let mut paths = paths(&fixture.root);
        paths.program = Some(program.into());
        fixture.agent = Some(spawn(paths).unwrap());
        fixture.start_claude();
        let error = fixture.error().await;
        assert!(error.contains(expected), "{error}");
    }
    fixture.close().await;
}
