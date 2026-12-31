//! A ponte com o Claude Code: um processo Node com o Agent SDK, que abre um `claude` para cada
//! conversa. O código dela fica em `bridge/` e vai dentro do executável; o SDK, que tem licença
//! própria, é baixado do npm no primeiro uso. As mensagens são uma linha de JSON cada.

use super::disk;
use super::log::log;
use super::shell::{base64, find_program, hidden, next_line};
use super::tree::Tree;
use anyhow::{Context, Result, anyhow, bail, ensure};
use reqwest::Client;
use serde_json::{Value, json};
use sha2::{Digest, Sha512};
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::sync::atomic::{AtomicU64, Ordering::Relaxed};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::time::Duration;
use tokio::io::{AsyncWriteExt, BufReader};
use tokio::process::{Child, ChildStdout};
use tokio::sync::{mpsc, oneshot, watch};

/// Muda junto com a soma, que o npm publica em `dist.integrity`.
pub const SDK: &str = "0.3.358";
const SDK_SUM: &str =
    "rvQrBEsWvsh0fBhu0v9gUTtub2UPiw6cJxkrclM8MZrSc9Xzh+7yd9aI1+330vPDDdxZpk65GYoGyCnWIMnKJQ==";
const SDK_LIMIT: usize = 30_000_000;
const DOWNLOAD_TIMEOUT: Duration = Duration::from_secs(120);

const SCRIPTS: [(&str, &str); 4] = [
    ("main.mts", include_str!("../../../bridge/main.mts")),
    ("chat.mts", include_str!("../../../bridge/chat.mts")),
    ("sessions.mts", include_str!("../../../bridge/sessions.mts")),
    ("tools.mts", include_str!("../../../bridge/tools.mts")),
];
const START_TIMEOUT: Duration = Duration::from_secs(20);
/// Um pouco mais do que a ponte espera pelas conversas antes de sair.
const EXIT_TIMEOUT: Duration = Duration::from_millis(2500);

/// O que a ponte diz de uma conversa.
#[derive(Debug, PartialEq)]
pub enum Incoming {
    /// Uma mensagem do SDK, como veio.
    Message(Value),
    /// O Claude quer usar uma ferramenta e espera `Chat::answer`.
    /// `details` traz o motivo e a regra que o Claude Code sugere gravar.
    Ask {
        id: String,
        tool: String,
        input: Value,
        details: Value,
    },
    /// O pedido não precisa mais de resposta.
    AskClosed(String),
    /// O Claude está usando uma ferramenta do app, que espera `Chat::finish`.
    Use {
        id: String,
        name: String,
        input: Value,
        /// O identificador da ação na conversa.
        action: String,
    },
    /// Ele desistiu da ferramenta.
    UseClosed(String),
    /// Não haverá mais nada. Traz o motivo, se for conhecido.
    Closed(Option<String>),
}

type Reply = std::result::Result<Value, String>;

/// Dá acesso à ponte, que só é aberta no primeiro uso e volta a ser aberta se cair.
pub struct Link {
    folder: PathBuf,
    client: Client,
    current: tokio::sync::Mutex<Option<Arc<Bridge>>>,
}

impl Link {
    pub fn new(folder: PathBuf, client: Client) -> Arc<Self> {
        Arc::new(Self {
            folder,
            client,
            current: tokio::sync::Mutex::default(),
        })
    }

    async fn bridge(&self) -> Result<Arc<Bridge>> {
        let mut current = self.current.lock().await;
        if let Some(bridge) = current.as_ref().filter(|bridge| bridge.is_open()) {
            return Ok(Arc::clone(bridge));
        }
        let sdk = install(&self.folder, &self.client).await?;
        let bridge = Bridge::start(&self.folder, &sdk).await?;
        *current = Some(Arc::clone(&bridge));
        Ok(bridge)
    }

    /// O componente já foi baixado. Se ele abre, só `prepare` diz.
    pub fn is_installed(&self) -> bool {
        entry(&self.folder).is_file()
    }

    /// Baixa o componente, se for preciso, e abre a ponte.
    pub async fn prepare(&self) -> Result<()> {
        self.bridge().await.map(|_| ())
    }

    /// Abre uma conversa. `options` são as do SDK, e `tools`, as ferramentas do app. Devolve também o que o Claude Code informa ao
    /// começar: a conta, a versão e os modelos.
    pub async fn open(
        &self,
        options: Value,
        api_key: Option<&str>,
        tools: Option<Value>,
    ) -> Result<(Chat, mpsc::UnboundedReceiver<Incoming>, Value)> {
        let bridge = self.bridge().await?;
        let (route, incoming) = mpsc::unbounded_channel();
        let id = super::events::uuid();
        bridge.routes().insert(id.clone(), route);
        // Se quem pediu desistir no meio, o descarte de `chat` encerra a conversa.
        let chat = Chat { bridge, id };
        let mut request = json!({ "type": "start", "options": options });
        if let Some(key) = api_key {
            request["apiKey"] = key.into();
        }
        if let Some(tools) = tools {
            request["tools"] = tools;
        }
        let started = chat.request(request).await?;
        Ok((chat, incoming, started))
    }

    /// Chama uma das funções que `bridge/sessions.mts` libera, sobre as conversas guardadas.
    pub async fn sessions(&self, method: &str, args: Value) -> Result<Value> {
        let request = json!({ "type": "sessions", "method": method, "args": args });
        self.bridge().await?.request(request).await
    }

    pub async fn close(&self) {
        let bridge = self.current.lock().await.take();
        if let Some(bridge) = bridge {
            bridge.close().await;
        }
    }
}

struct Bridge {
    /// Some enquanto a entrada do processo está aberta.
    input: Mutex<Option<mpsc::UnboundedSender<Value>>>,
    routes: Mutex<HashMap<String, mpsc::UnboundedSender<Incoming>>>,
    replies: Mutex<HashMap<u64, oneshot::Sender<Reply>>>,
    count: AtomicU64,
    /// Vazio depois que o processo termina.
    tree: Mutex<Option<Tree>>,
    exited: watch::Receiver<bool>,
}

fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(PoisonError::into_inner)
}

impl Bridge {
    async fn start(folder: &Path, sdk: &Path) -> Result<Arc<Self>> {
        for (name, text) in SCRIPTS {
            write_script(&folder.join(name), text)?;
        }
        let mut child = hidden(find_node()?)
            .arg(folder.join(SCRIPTS[0].0))
            .arg(sdk)
            // Presente quando o próprio SharkAgent foi aberto de dentro do Claude Code.
            .env_remove("CLAUDECODE")
            .env_remove("CLAUDE_CODE_ENTRYPOINT")
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .kill_on_drop(true)
            .spawn()
            .context("não foi possível iniciar a ponte com o Claude Code")?;
        let tree = Tree::of(&child);

        let mut stdin = child.stdin.take().expect("pipe");
        let (input, mut lines) = mpsc::unbounded_channel::<Value>();
        // Termina, fechando a entrada, quando `Bridge::input` é descartado.
        tokio::spawn(async move {
            while let Some(message) = lines.recv().await {
                if stdin.write_all(format!("{message}\n").as_bytes()).await.is_err() {
                    break;
                }
            }
        });
        let (exit, exited) = watch::channel(false);
        let this = Arc::new(Self {
            input: Mutex::new(Some(input)),
            routes: Mutex::default(),
            replies: Mutex::default(),
            count: AtomicU64::new(0),
            tree: Mutex::new(Some(tree)),
            exited,
        });
        let (ready, started) = oneshot::channel();
        let stdout = child.stdout.take().expect("pipe");
        tokio::spawn(Arc::clone(&this).read(child, stdout, ready, exit));
        match tokio::time::timeout(START_TIMEOUT, started).await {
            Ok(Ok(Ok(node))) => log(format!("ponte aberta: Node {node}, SDK {SDK}")),
            Ok(Ok(Err(complaint))) => bail!("a ponte com o Claude Code não abriu: {complaint}"),
            Ok(Err(_)) => bail!("a ponte com o Claude Code não abriu"),
            Err(_) => {
                lock(&this.tree).take();
                bail!("a ponte com o Claude Code não respondeu ao abrir");
            }
        }
        Ok(this)
    }

    fn routes(&self) -> MutexGuard<'_, HashMap<String, mpsc::UnboundedSender<Incoming>>> {
        lock(&self.routes)
    }

    fn is_open(&self) -> bool {
        !*self.exited.borrow() && lock(&self.input).is_some()
    }

    fn write(&self, message: Value) -> bool {
        lock(&self.input)
            .as_ref()
            .is_some_and(|input| input.send(message).is_ok())
    }

    /// Escreve e espera a resposta.
    async fn request(&self, mut message: Value) -> Result<Value> {
        let (sender, reply) = oneshot::channel();
        let id = self.count.fetch_add(1, Relaxed);
        lock(&self.replies).insert(id, sender);
        message["id"] = id.into();
        ensure!(self.write(message), "a ponte com o Claude Code fechou");
        match reply.await {
            Ok(reply) => reply.map_err(|error| anyhow!(error)),
            Err(_) => bail!("a ponte com o Claude Code fechou"),
        }
    }

    async fn read(
        self: Arc<Self>,
        mut child: Child,
        stdout: ChildStdout,
        ready: oneshot::Sender<Reply>,
        exit: watch::Sender<bool>,
    ) {
        let mut stderr = BufReader::new(child.stderr.take().expect("pipe"));
        let complaints = tokio::spawn(async move {
            let mut reason = String::new();
            while let Some(line) = next_line(&mut stderr).await {
                log(format!("ponte: {line}"));
                // O Node mostra a pilha depois do erro: a linha que explica é a que o cita.
                if line.contains("Error") || reason.is_empty() {
                    reason = line;
                }
            }
            reason
        });
        let mut ready = Some(ready);
        let mut lines = BufReader::new(stdout);
        while let Some(line) = next_line(&mut lines).await {
            match serde_json::from_str::<Value>(&line) {
                Ok(message) if message["type"] == "ready" => {
                    if let Some(ready) = ready.take() {
                        _ = ready.send(Ok(message["node"].clone()));
                    }
                }
                Ok(message) => self.handle(message),
                Err(error) => log(format!("linha da ponte ignorada: {error}")),
            }
        }
        _ = child.wait().await;
        // Saiu por conta própria: o que uma conversa deixou aberto, como um servidor, continua.
        let left = lock(&self.input).take().is_none();
        if let Some(tree) = lock(&self.tree).take()
            && left
        {
            tree.release();
        }
        exit.send_replace(true);
        let complaint = complaints.await.unwrap_or_default();
        if let Some(ready) = ready {
            _ = ready.send(Err(complaint));
        }
        lock(&self.replies).clear();
        for (_, route) in self.routes().drain() {
            _ = route.send(Incoming::Closed(None));
        }
    }

    fn handle(&self, mut message: Value) {
        let text = |field: &str| message[field].as_str().unwrap_or_default().to_owned();
        let chat = text("chat");
        let incoming = match text("type").as_str() {
            "reply" => {
                let waiting = message["id"]
                    .as_u64()
                    .and_then(|id| lock(&self.replies).remove(&id));
                if let Some(waiting) = waiting {
                    _ = waiting.send(match message["error"].as_str() {
                        Some(error) => Err(error.to_owned()),
                        None => Ok(message["result"].take()),
                    });
                }
                return;
            }
            "message" => Incoming::Message(message["message"].take()),
            "ask" => Incoming::Ask {
                id: text("ask"),
                tool: text("tool"),
                input: message["input"].take(),
                details: message["details"].take(),
            },
            "ask_closed" => Incoming::AskClosed(text("ask")),
            "use" => Incoming::Use {
                id: text("use"),
                name: text("name"),
                action: text("action"),
                input: message["input"].take(),
            },
            "use_closed" => Incoming::UseClosed(text("use")),
            "closed" => {
                let reason = message["error"].as_str().map(str::to_owned);
                if let Some(route) = self.routes().remove(&chat) {
                    _ = route.send(Incoming::Closed(reason));
                }
                return;
            }
            _ => return,
        };
        if let Some(route) = self.routes().get(&chat) {
            _ = route.send(incoming);
        }
    }

    async fn close(&self) {
        lock(&self.input).take();
        let mut exited = self.exited.clone();
        let exit = exited.wait_for(|exited| *exited);
        if tokio::time::timeout(EXIT_TIMEOUT, exit).await.is_err() {
            lock(&self.tree).take();
        }
    }
}

/// Uma conversa na ponte. Descartá-la encerra o Claude Code dela.
pub struct Chat {
    bridge: Arc<Bridge>,
    id: String,
}

impl Drop for Chat {
    fn drop(&mut self) {
        self.close();
    }
}

impl Chat {
    fn write(&self, mut message: Value) -> bool {
        message["chat"] = self.id.as_str().into();
        self.bridge.write(message)
    }

    async fn request(&self, mut message: Value) -> Result<Value> {
        message["chat"] = self.id.as_str().into();
        self.bridge.request(message).await
    }

    /// Entrega uma mensagem do usuário; falso se a conversa já terminou.
    pub fn send(&self, content: Value, uuid: &str) -> bool {
        self.bridge.routes().contains_key(&self.id)
            && self.write(json!({ "type": "send", "content": content, "uuid": uuid }))
    }

    /// Responde a um `Incoming::Ask`, no formato `PermissionResult` do SDK.
    pub fn answer(&self, ask: &str, result: Value) {
        self.write(json!({ "type": "answer", "ask": ask, "result": result }));
    }

    /// O resultado de um `Incoming::Use`, no formato do MCP.
    pub fn finish(&self, id: &str, result: Value) {
        self.write(json!({ "type": "finish", "use": id, "result": result }));
    }

    /// Chama uma das funções que `bridge/chat.mts` libera.
    pub async fn call(&self, method: &str, args: Value) -> Result<Value> {
        self.request(json!({ "type": "call", "method": method, "args": args }))
            .await
    }

    /// O mesmo, sem querer saber o resultado.
    pub fn tell(&self, method: &str, args: Value) {
        self.write(json!({ "type": "call", "method": method, "args": args }));
    }

    pub fn close(&self) {
        self.write(json!({ "type": "close" }));
    }
}

/// Ao lado do programa, no pacote; ao desenvolver, o do PATH.
fn find_node() -> Result<PathBuf> {
    let program = std::env::current_exe().ok();
    let own = program.map(|program| program.with_file_name("node.exe"));
    own.filter(|node| node.is_file())
        .or_else(|| find_program("node"))
        .context("o Node não foi encontrado; reinstale o SharkAgent")
}

fn write_script(path: &Path, text: &str) -> Result<()> {
    let current = || std::fs::read(path).is_ok_and(|content| content == text.as_bytes());
    if current() {
        return Ok(());
    }
    // Outro SharkAgent pode estar gravando o mesmo arquivo.
    let written = disk::replace(path, text);
    if current() {
        return Ok(());
    }
    written.context("não foi possível preparar a ponte com o Claude Code")
}

fn entry(folder: &Path) -> PathBuf {
    folder.join(format!("sdk-{SDK}")).join("sdk.mjs")
}

/// O SDK, baixado se ainda não estiver aqui.
async fn install(folder: &Path, client: &Client) -> Result<PathBuf> {
    let home = folder.join(format!("sdk-{SDK}"));
    let entry = entry(folder);
    if entry.is_file() {
        return Ok(entry);
    }
    let address =
        format!("https://registry.npmjs.org/@anthropic-ai/claude-agent-sdk/-/claude-agent-sdk-{SDK}.tgz");
    log(format!("baixando o Agent SDK {SDK}"));
    let package = download(client, &address).await.map_err(|error| {
        // É o que alguém sem rede vê no primeiro uso: o motivo técnico fica no registro.
        log(format!("Agent SDK não baixado: {error:#}"));
        anyhow!("não foi possível baixar o componente que fala com o Claude Code; confira a internet")
    })?;
    ensure!(
        matches(&package, SDK_SUM),
        "o componente baixado para falar com o Claude Code não confere com o publicado"
    );
    let staging = folder.join(format!("baixando-{}", super::events::uuid()));
    let unpacked = unpack(&package, &staging).await.and_then(|()| {
        // Se outro SharkAgent chegou antes, vale o dele.
        match std::fs::rename(staging.join("package"), &home) {
            Err(_) if entry.is_file() => Ok(()),
            result => result.context("não foi possível guardar o Agent SDK"),
        }
    });
    _ = std::fs::remove_dir_all(&staging);
    unpacked?;
    remove_old(folder, &home);
    Ok(entry)
}

async fn download(client: &Client, address: &str) -> Result<Vec<u8>> {
    let request = client.get(address).timeout(DOWNLOAD_TIMEOUT);
    let mut response = request.send().await?.error_for_status()?;
    let mut content = Vec::new();
    while let Some(part) = response.chunk().await? {
        content.extend_from_slice(&part);
        ensure!(content.len() <= SDK_LIMIT, "o arquivo é grande demais");
    }
    Ok(content)
}

fn matches(content: &[u8], sum: &str) -> bool {
    base64(&Sha512::digest(content)) == sum
}

/// Pelo `tar`, que o Windows 10 já traz.
async fn unpack(package: &[u8], folder: &Path) -> Result<()> {
    std::fs::create_dir_all(folder)?;
    let file = folder.join("sdk.tgz");
    std::fs::write(&file, package)?;
    let windows = std::env::var_os("SystemRoot").filter(|_| cfg!(windows));
    let tar = windows.map_or("tar".into(), |windows| {
        Path::new(&windows).join("System32").join("tar.exe")
    });
    let output = hidden(tar).arg("-xzf").arg(&file).arg("-C").arg(folder).output();
    let output = output.await.context("o tar não rodou")?;
    ensure!(
        output.status.success(),
        "não foi possível abrir o Agent SDK: {}",
        String::from_utf8_lossy(&output.stderr).trim()
    );
    Ok(())
}

/// Versões de antes de uma atualização do app.
fn remove_old(folder: &Path, current: &Path) {
    for entry in std::fs::read_dir(folder).into_iter().flatten().flatten() {
        let is_sdk = entry.file_name().to_string_lossy().starts_with("sdk-");
        if is_sdk && entry.path() != current {
            _ = std::fs::remove_dir_all(entry.path());
        }
    }
}

/// Põe um SDK de mentira no lugar do verdadeiro.
#[cfg(test)]
pub fn fake(folder: &Path) {
    let home = folder.join(format!("sdk-{SDK}"));
    std::fs::create_dir_all(&home).unwrap();
    let sdk = include_str!("../../../bridge/test/fake-sdk.mjs");
    std::fs::write(home.join("sdk.mjs"), sdk).unwrap();
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_the_published_package_is_accepted() {
        // `openssl dgst -sha512 -binary | base64` de "abc".
        let sum = "3a81oZNherrMQXNJriBBMRLm+k6JqX6iCp7u5ktV05ohkpkqJ0/BqDa6PCOj/uu9RU1EI2Q86A4qmslPpUyknw==";
        assert!(matches(b"abc", sum));
        assert!(!matches(b"abd", sum));
    }

    #[test]
    fn an_update_removes_the_old_sdk() {
        let folder = std::env::temp_dir().join(format!("sharkagent-ponte-{}", std::process::id()));
        let current = folder.join("sdk-2");
        for name in ["sdk-1", "sdk-2", "outra"] {
            std::fs::create_dir_all(folder.join(name)).unwrap();
        }
        remove_old(&folder, &current);
        let has = |name: &str| folder.join(name).exists();
        assert_eq!((has("sdk-1"), has("sdk-2"), has("outra")), (false, true, true));
        std::fs::remove_dir_all(&folder).unwrap();
    }
}
