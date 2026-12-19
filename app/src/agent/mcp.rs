//! Cliente do Model Context Protocol: fala com os servidores que os plugins trazem,
//! por um processo local ou por HTTP, e usa as ferramentas deles.

use super::models::{Events, http_error, network_error};
use super::secrets;
use super::shell::{find_program, hidden, kill_tree};
use anyhow::{Context, Result, anyhow, bail};
use reqwest::{Client, header};
use serde_json::{Value, json};
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::time::Duration;
use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};
use tokio::process::{Child, ChildStdin, ChildStdout};
use tokio::sync::{mpsc, oneshot};

const VERSION: &str = "2025-06-18";
/// O `npx` pode precisar baixar o servidor na primeira vez.
const CONNECT_TIMEOUT: Duration = Duration::from_secs(90);
const CALL_TIMEOUT: Duration = Duration::from_secs(300);

/// Como o plugin declara o servidor.
pub struct Spec {
    pub name: String,
    pub config: Value,
    /// Pasta do plugin.
    pub root: PathBuf,
}

pub struct Tool {
    pub name: String,
    pub description: String,
    pub schema: Value,
}

pub struct Server {
    wire: Wire,
    next_id: AtomicU64,
    pub tools: Vec<Tool>,
}

enum Wire {
    Process(Box<Process>),
    Http(Http),
}

impl Server {
    pub async fn connect(spec: &Spec, work_dir: &Path, client: &Client) -> Result<Self> {
        let connected = tokio::time::timeout(CONNECT_TIMEOUT, async {
            let mut server = Self {
                wire: open(spec, work_dir, client)?,
                next_id: AtomicU64::new(1),
                tools: Vec::new(),
            };
            let client = json!({ "name": "SharkAgent", "version": env!("CARGO_PKG_VERSION") });
            let hello = json!({ "protocolVersion": VERSION, "capabilities": {}, "clientInfo": client });
            server.request("initialize", hello).await?;
            server.notify("notifications/initialized").await?;
            server.tools = server.list_tools().await?;
            anyhow::Ok(server)
        });
        connected.await.context("o servidor demorou demais para ligar")?
    }

    pub fn is_alive(&self) -> bool {
        match &self.wire {
            Wire::Process(process) => lock(&process.waiting).is_some(),
            Wire::Http(_) => true,
        }
    }

    async fn list_tools(&self) -> Result<Vec<Tool>> {
        let mut tools = Vec::new();
        let mut params = json!({});
        loop {
            let mut page = self.request("tools/list", params).await?;
            for tool in page["tools"].as_array_mut().into_iter().flatten() {
                let text = |value: &Value| value.as_str().unwrap_or_default().to_owned();
                tools.push(Tool {
                    name: text(&tool["name"]),
                    description: text(&tool["description"]),
                    schema: tool["inputSchema"].take(),
                });
            }
            match page["nextCursor"].as_str() {
                Some(cursor) if !cursor.is_empty() => params = json!({ "cursor": cursor }),
                _ => return Ok(tools),
            }
        }
    }

    /// Usa uma ferramenta e devolve o resultado em texto.
    pub async fn call(&self, tool: &str, input: &Value) -> Result<String> {
        let params = json!({ "name": tool, "arguments": input });
        let call = tokio::time::timeout(CALL_TIMEOUT, self.request("tools/call", params));
        let result = call.await.context("a ferramenta demorou demais")??;
        let text = |value: &Value| value.as_str().unwrap_or_default().to_owned();
        let parts = result["content"].as_array().into_iter().flatten();
        let parts: Vec<String> = parts
            .map(|part| match part["type"].as_str().unwrap_or_default() {
                "text" => text(&part["text"]),
                "resource" if part["resource"]["text"].is_string() => text(&part["resource"]["text"]),
                "resource_link" => text(&part["uri"]),
                other => format!("[conteúdo do tipo {other} omitido]"),
            })
            .collect();
        let text = if !parts.is_empty() {
            parts.join("\n")
        } else if result["structuredContent"].is_null() {
            "(sem conteúdo)".to_owned()
        } else {
            result["structuredContent"].to_string()
        };
        if result["isError"] == true {
            bail!(text);
        }
        Ok(text)
    }

    async fn request(&self, method: &str, params: Value) -> Result<Value> {
        let id = self.next_id.fetch_add(1, Ordering::Relaxed);
        let message = json!({ "jsonrpc": "2.0", "id": id, "method": method, "params": params });
        let mut reply = match &self.wire {
            Wire::Process(process) => process.request(id, &message).await?,
            Wire::Http(http) => http.request(id, &message).await?,
        };
        if !reply["error"].is_null() {
            let reason = reply["error"]["message"].as_str();
            bail!(reason.unwrap_or("o servidor recusou o pedido").to_owned());
        }
        Ok(reply["result"].take())
    }

    async fn notify(&self, method: &str) -> Result<()> {
        let message = json!({ "jsonrpc": "2.0", "method": method });
        match &self.wire {
            Wire::Process(process) => process.write(&message),
            Wire::Http(http) => http.post(&message).await.map(drop),
        }
    }

    pub async fn stop(&self) {
        if let Wire::Process(process) = &self.wire {
            let child = lock(&process.child).take();
            if let Some(child) = child {
                end(child).await;
            }
        }
    }
}

fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(PoisonError::into_inner)
}

fn open(spec: &Spec, work_dir: &Path, client: &Client) -> Result<Wire> {
    let config = &spec.config;
    let fill = |value: &Value| expand(value.as_str().unwrap_or_default(), &spec.root);
    // Valores de ambiente e cabeçalhos costumam ser chaves: nunca aparecem em texto.
    let private = |field: &str| -> Result<Vec<(String, String)>> {
        let fields = config[field].as_object().into_iter().flatten();
        let fields = fields.map(|(name, value)| {
            let value = fill(value)?;
            secrets::register(&value);
            if let Some((_, token)) = value.split_once(' ') {
                secrets::register(token);
            }
            Ok((name.clone(), value))
        });
        fields.collect()
    };
    if config["command"].is_string() {
        let args = config["args"].as_array().into_iter().flatten();
        let args = args.map(fill).collect::<Result<Vec<_>>>()?;
        let program = fill(&config["command"])?;
        let file = find_program(&program).with_context(|| format!("{program} não foi encontrado"))?;
        let mut command = hidden(file);
        command
            .args(args)
            .envs(private("env")?)
            .current_dir(work_dir)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::null());
        let child = command.spawn();
        let child = child.with_context(|| format!("não foi possível iniciar {program}"))?;
        return Ok(Wire::Process(Box::new(Process::new(child))));
    }
    if config["url"].is_string() && config["type"] != "sse" {
        return Ok(Wire::Http(Http {
            client: client.clone(),
            url: fill(&config["url"])?,
            headers: private("headers")?,
            session: Mutex::default(),
        }));
    }
    bail!("tipo de servidor não suportado")
}

/// Troca `${VARIAVEL}` e `${VARIAVEL:-padrão}` pelo valor no ambiente.
fn expand(text: &str, root: &Path) -> Result<String> {
    let (mut result, mut rest) = (String::new(), text);
    while let Some((before, after)) = rest.split_once("${") {
        let (name, next) = after.split_once('}').context("variável sem fim")?;
        let (name, default) = match name.split_once(":-") {
            Some((name, default)) => (name, Some(default.to_owned())),
            None => (name, None),
        };
        let value = if name == "CLAUDE_PLUGIN_ROOT" {
            Some(root.display().to_string())
        } else {
            std::env::var(name).ok().filter(|value| !value.is_empty())
        };
        result.push_str(before);
        result.push_str(
            &value
                .or(default)
                .with_context(|| format!("falta a variável de ambiente {name}"))?,
        );
        rest = next;
    }
    Ok(result + rest)
}

/// Quem espera cada resposta; `None` depois que o processo termina.
type Waiting = Arc<Mutex<Option<HashMap<u64, oneshot::Sender<Value>>>>>;

/// Servidor local: uma mensagem JSON por linha.
struct Process {
    child: Mutex<Option<Child>>,
    input: mpsc::UnboundedSender<String>,
    waiting: Waiting,
}

impl Process {
    fn new(mut child: Child) -> Self {
        let (input, lines) = mpsc::unbounded_channel();
        let waiting: Waiting = Arc::new(Mutex::new(Some(HashMap::new())));
        tokio::spawn(write_lines(child.stdin.take().expect("pipe"), lines));
        let output = child.stdout.take().expect("pipe");
        tokio::spawn(read_lines(output, Arc::clone(&waiting), input.clone()));
        Self {
            child: Mutex::new(Some(child)),
            input,
            waiting,
        }
    }

    fn write(&self, message: &Value) -> Result<()> {
        let sent = self.input.send(format!("{message}\n"));
        sent.map_err(|_| anyhow!("o servidor encerrou"))
    }

    async fn request(&self, id: u64, message: &Value) -> Result<Value> {
        let (sender, reply) = oneshot::channel();
        lock(&self.waiting)
            .as_mut()
            .context("o servidor encerrou")?
            .insert(id, sender);
        self.write(message)?;
        reply.await.context("o servidor encerrou antes de responder")
    }
}

impl Drop for Process {
    fn drop(&mut self) {
        // Só há processo aqui se a conexão falhou ou foi abandonada.
        if let Some(mut child) = lock(&self.child).take() {
            match tokio::runtime::Handle::try_current() {
                Ok(runtime) => drop(runtime.spawn(end(child))),
                Err(_) => _ = child.start_kill(),
            }
        }
    }
}

async fn end(mut child: Child) {
    if let Some(pid) = child.id() {
        kill_tree(pid).await;
    }
    _ = child.wait().await;
}

async fn write_lines(mut input: ChildStdin, mut lines: mpsc::UnboundedReceiver<String>) {
    while let Some(line) = lines.recv().await {
        if input.write_all(line.as_bytes()).await.is_err() || input.flush().await.is_err() {
            return;
        }
    }
}

async fn read_lines(output: ChildStdout, waiting: Waiting, input: mpsc::UnboundedSender<String>) {
    let mut lines = BufReader::new(output);
    let mut line = Vec::new();
    while matches!(lines.read_until(b'\n', &mut line).await, Ok(count) if count > 0) {
        // O que não for JSON é aviso do programa.
        let message: Value = serde_json::from_slice(&line).unwrap_or_default();
        line.clear();
        if message["method"].is_string() {
            if !message["id"].is_null() {
                let mut reply = json!({ "jsonrpc": "2.0", "id": message["id"] });
                if message["method"] == "ping" {
                    reply["result"] = json!({});
                } else {
                    reply["error"] = json!({ "code": -32601, "message": "não suportado" });
                }
                _ = input.send(format!("{reply}\n"));
            }
        } else if let Some(id) = message["id"].as_u64() {
            let sender = lock(&waiting).as_mut().and_then(|waiting| waiting.remove(&id));
            if let Some(sender) = sender {
                _ = sender.send(message);
            }
        }
    }
    *lock(&waiting) = None;
}

struct Http {
    client: Client,
    url: String,
    headers: Vec<(String, String)>,
    session: Mutex<Option<String>>,
}

impl Http {
    async fn post(&self, message: &Value) -> Result<reqwest::Response> {
        let mut request = self
            .client
            .post(&self.url)
            .header(header::ACCEPT, "application/json, text/event-stream")
            .header("MCP-Protocol-Version", VERSION)
            .json(message);
        for (name, value) in &self.headers {
            request = request.header(name, value);
        }
        if let Some(session) = &*lock(&self.session) {
            request = request.header("Mcp-Session-Id", session);
        }
        let response = request.send().await.map_err(network_error)?;
        if !response.status().is_success() {
            return Err(http_error(response).await);
        }
        if let Some(session) = response.headers().get("mcp-session-id") {
            *lock(&self.session) = session.to_str().ok().map(str::to_owned);
        }
        Ok(response)
    }

    async fn request(&self, id: u64, message: &Value) -> Result<Value> {
        let response = self.post(message).await?;
        let kind = response.headers().get(header::CONTENT_TYPE);
        let streams = kind.is_some_and(|kind| kind.as_bytes().starts_with(b"text/event-stream"));
        if !streams {
            let reply = response.json().await;
            return reply.context("o servidor enviou uma resposta ilegível");
        }
        let mut events = Events::new(response);
        while let Some(event) = events.next().await? {
            if event["id"] == id && event["method"].is_null() {
                return Ok(event);
            }
        }
        bail!("o servidor encerrou sem responder")
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn expands_variables() {
        let expand = |text: &str| expand(text, Path::new("raiz"));
        assert_eq!(
            expand("${CLAUDE_PLUGIN_ROOT}/a ${NAO_EXISTE_X:-b}").unwrap(),
            "raiz/a b"
        );
        assert_eq!(expand("$HOME }").unwrap(), "$HOME }");
        let error = expand("Bearer ${NAO_EXISTE_X}").unwrap_err().to_string();
        assert_eq!(error, "falta a variável de ambiente NAO_EXISTE_X");
    }
}
