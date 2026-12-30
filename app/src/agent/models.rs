//! Os três formatos de API que os provedores falam, reduzidos a uma operação:
//! enviar o histórico e receber texto e pedidos de ferramenta em streaming.

use super::adapter::uuid;
use super::attach::Image;
use super::tools::Definition;
use crate::protocol::Limit;
use anyhow::{Context, Result, anyhow, bail};
use reqwest::header::{HeaderMap, RETRY_AFTER};
use reqwest::{Client, RequestBuilder, Response, StatusCode};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::sync::{Mutex, PoisonError};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

const MAX_RETRIES: u32 = 2;
const MAX_RETRY_WAIT: Duration = Duration::from_secs(60);
/// Marca ids criados aqui, para provedores que não mandam um.
const LOCAL_ID: &str = "local-";

#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Api {
    /// Chat Completions, o formato que Ollama, LM Studio e OpenRouter imitam.
    Chat,
    /// Responses API, da OpenAI.
    Responses,
    Gemini,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "role", rename_all = "snake_case")]
pub enum Message {
    User {
        text: String,
        #[serde(default, skip_serializing_if = "Vec::is_empty")]
        images: Vec<Image>,
    },
    Assistant(Reply),
    Tool {
        call_id: String,
        name: String,
        text: String,
        ok: bool,
    },
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct Reply {
    pub text: String,
    #[serde(default)]
    pub calls: Vec<ToolCall>,
    /// A resposta como o provedor mandou. OpenAI e Gemini incluem nela o estado
    /// do raciocínio, que precisa voltar intacto na próxima chamada.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub raw: Option<Raw>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "api", content = "items", rename_all = "snake_case")]
pub enum Raw {
    Responses(Vec<Value>),
    Gemini(Vec<Value>),
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ToolCall {
    pub id: String,
    pub name: String,
    /// Um texto, em vez de um objeto, quando o modelo mandou JSON inválido.
    pub input: Value,
}

impl ToolCall {
    fn new(id: Option<&str>, name: &str, arguments: &str) -> Self {
        let input = match arguments.trim() {
            "" => json!({}),
            text => serde_json::from_str(text).unwrap_or_else(|_| text.into()),
        };
        Self {
            id: id
                .filter(|id| !id.is_empty())
                .map_or_else(local_id, str::to_owned),
            name: name.to_owned(),
            input,
        }
    }

    fn arguments(&self) -> Value {
        if self.input.is_object() {
            self.input.clone()
        } else {
            json!({})
        }
    }
}

fn local_id() -> String {
    format!("{LOCAL_ID}{}", uuid())
}

pub struct Model {
    pub api: Api,
    pub base_url: String,
    pub api_key: Option<String>,
    pub name: String,
    pub client: Client,
    /// Os informados na última resposta.
    pub limits: Mutex<Vec<Limit>>,
}

impl Model {
    /// Faz uma chamada. `reply` vai sendo preenchido, então guarda o que já
    /// chegou mesmo se a chamada falhar ou for abandonada.
    pub async fn step(
        &self,
        instructions: &str,
        history: &[Message],
        tools: &[Definition],
        reply: &mut Reply,
        on_text: &(dyn Fn(&str) + Send + Sync),
    ) -> Result<()> {
        let (path, body) = match self.api {
            Api::Chat => (
                "/chat/completions".to_owned(),
                chat_body(&self.name, instructions, history, tools),
            ),
            Api::Responses => (
                "/responses".to_owned(),
                responses_body(&self.name, instructions, history, tools),
            ),
            Api::Gemini => (
                format!("/models/{}:streamGenerateContent?alt=sse", self.name),
                gemini_body(instructions, history, tools),
            ),
        };
        let request = self.client.post(format!("{}{path}", self.base_url)).json(&body);
        let response = send(self.authorize(request)).await?;
        *self.limits.lock().unwrap_or_else(PoisonError::into_inner) = read_limits(response.headers());
        let mut events = Events::new(response);
        let mut add = |reply: &mut Reply, text: &str| {
            if !text.is_empty() {
                reply.text.push_str(text);
                on_text(text);
            }
        };
        match self.api {
            Api::Chat => read_chat(&mut events, reply, &mut add).await,
            Api::Responses => read_responses(&mut events, reply, &mut add).await,
            Api::Gemini => read_gemini(&mut events, reply, &mut add).await,
        }
    }

    pub fn authorize(&self, request: RequestBuilder) -> RequestBuilder {
        match &self.api_key {
            Some(key) if self.api == Api::Gemini => request.header("x-goog-api-key", key),
            Some(key) => request.bearer_auth(key),
            None => request,
        }
    }
}

type Add<'a> = dyn FnMut(&mut Reply, &str) + Send + 'a;

// Transporte

/// Envia, repetindo falhas passageiras (limite de uso, servidor fora do ar).
async fn send(request: RequestBuilder) -> Result<Response> {
    let mut attempt = 0;
    loop {
        let request = request.try_clone().context("requisição não pode ser repetida")?;
        let wait = Duration::from_secs(2 << attempt);
        let wait = match request.send().await {
            Ok(response) if response.status().is_success() => return Ok(response),
            Ok(response) => {
                let status = response.status();
                let passing = status == StatusCode::TOO_MANY_REQUESTS || status.is_server_error();
                if !passing || attempt == MAX_RETRIES {
                    return Err(http_error(response).await);
                }
                let header = response
                    .headers()
                    .get(RETRY_AFTER)
                    .and_then(|value| value.to_str().ok());
                let asked = header
                    .and_then(|seconds| seconds.parse().ok())
                    .map(Duration::from_secs);
                if asked.is_some_and(|asked| asked > MAX_RETRY_WAIT) {
                    return Err(http_error(response).await);
                }
                asked.unwrap_or(wait)
            }
            Err(error) if attempt == MAX_RETRIES || !error.is_connect() => return Err(network_error(error)),
            Err(_) => wait,
        };
        tokio::time::sleep(wait).await;
        attempt += 1;
    }
}

/// Limites que a OpenAI e os compatíveis com ela põem no cabeçalho das respostas.
fn read_limits(headers: &HeaderMap) -> Vec<Limit> {
    let now = SystemTime::now().duration_since(UNIX_EPOCH);
    let now = now.map_or(0, |time| time.as_secs());
    let limits = [("requests", "Pedidos"), ("tokens", "Tokens")];
    let limits = limits.into_iter().filter_map(|(id, name)| {
        let header = |part: &str| headers.get(format!("x-ratelimit-{part}-{id}"))?.to_str().ok();
        let total = header("limit")?.parse::<u64>().ok().filter(|total| *total > 0)?;
        let left = header("remaining")?.parse::<u64>().ok()?.min(total);
        Some(Limit {
            name: name.to_owned(),
            used: ((total - left) * 100).div_ceil(total) as u8,
            resets_at: header("reset").and_then(duration).map(|wait| now + wait),
        })
    });
    limits.collect()
}

/// Segundos, arredondados para cima, de uma duração como "1h2m3.5s" ou "17ms".
fn duration(text: &str) -> Option<u64> {
    let (mut total, mut rest) = (0.0, text.trim());
    while !rest.is_empty() {
        let (number, after) = rest.split_at(rest.find(|c: char| c.is_ascii_alphabetic())?);
        let (unit, after) = after.split_at(
            after
                .find(|c: char| !c.is_ascii_alphabetic())
                .unwrap_or(after.len()),
        );
        let size = match unit {
            "d" => 86_400.0,
            "h" => 3600.0,
            "m" => 60.0,
            "s" => 1.0,
            "ms" => 0.001,
            _ => return None,
        };
        total += number.parse::<f64>().ok()? * size;
        rest = after;
    }
    Some(total.ceil() as u64)
}

pub fn network_error(error: reqwest::Error) -> anyhow::Error {
    let host = error
        .url()
        .and_then(|url| url.host_str())
        .unwrap_or("o provedor")
        .to_owned();
    // A causa mais interna é a que diz algo útil, ex.: "conexão recusada".
    if error.is_connect() {
        return anyhow!("não foi possível conectar a {host}; confira se o serviço está ligado");
    }
    if error.is_timeout() {
        return anyhow!("{host} demorou demais para responder");
    }
    let error = error.without_url();
    let mut cause: &dyn std::error::Error = &error;
    while let Some(source) = cause.source() {
        cause = source;
    }
    anyhow!("falha na comunicação com {host}: {cause}")
}

pub async fn http_error(response: Response) -> anyhow::Error {
    let status = response.status();
    let body: Value = response.json().await.unwrap_or_default();
    let body = if body.is_array() { &body[0] } else { &body };
    let message =
        error_message(body).unwrap_or_else(|| status.canonical_reason().unwrap_or("erro").to_owned());
    anyhow!("{message} (HTTP {})", status.as_u16())
}

fn error_message(body: &Value) -> Option<String> {
    let error = &body["error"];
    let text = error["message"]
        .as_str()
        .or(error.as_str())
        .or(body["message"].as_str());
    text.map(str::to_owned)
}

/// Lê um corpo `text/event-stream`, devolvendo o JSON de cada evento.
pub struct Events {
    response: Response,
    buffer: Vec<u8>,
    data: String,
    ended: bool,
    /// O servidor disse que terminou; sem isso, a conexão pode ter caído no meio.
    pub complete: bool,
}

/// A resposta parou antes do fim: o que chegou fica na tela, mas não vale como resposta nem
/// autoriza as ações pedidas nela.
fn cut(reason: &str) -> anyhow::Error {
    match reason {
        "" => anyhow!("a conexão caiu antes do fim da resposta; envie outra mensagem para continuar"),
        "length" | "max_output_tokens" | "MAX_TOKENS" => anyhow!(
            "a resposta chegou ao limite de tamanho do modelo e foi cortada; envie outra mensagem para continuar"
        ),
        "content_filter" | "SAFETY" | "PROHIBITED_CONTENT" | "BLOCKLIST" | "SPII" | "RECITATION" => {
            anyhow!("o provedor bloqueou o resto da resposta ({reason})")
        }
        reason => anyhow!("o provedor parou antes do fim da resposta ({reason})"),
    }
}

impl Events {
    pub fn new(response: Response) -> Self {
        Self {
            response,
            buffer: Vec::new(),
            data: String::new(),
            ended: false,
            complete: false,
        }
    }

    pub async fn next(&mut self) -> Result<Option<Value>> {
        loop {
            while let Some(end) = self.buffer.iter().position(|byte| *byte == b'\n') {
                let line: Vec<u8> = self.buffer.drain(..=end).collect();
                if let Some(event) = self.line(String::from_utf8_lossy(&line).trim_end())? {
                    return Ok(Some(event));
                }
            }
            if self.ended {
                return Ok(None);
            }
            match self.response.chunk().await.map_err(network_error)? {
                Some(chunk) => self.buffer.extend_from_slice(&chunk),
                None => {
                    self.ended = true;
                    // Fecha um último evento que tenha vindo sem a linha em branco.
                    self.buffer.extend_from_slice(b"\n\n");
                }
            }
        }
    }

    fn line(&mut self, line: &str) -> Result<Option<Value>> {
        if let Some(data) = line.strip_prefix("data:") {
            self.data.push_str(data.trim_start());
            return Ok(None);
        }
        if !line.is_empty() || self.data.is_empty() {
            return Ok(None);
        }
        let data = std::mem::take(&mut self.data);
        if data == "[DONE]" {
            self.complete = true;
            return Ok(None);
        }
        let event: Value = serde_json::from_str(&data).context("o provedor enviou uma resposta ilegível")?;
        if !event["error"].is_null()
            && let Some(message) = error_message(&event)
        {
            bail!(message);
        }
        Ok(Some(event))
    }
}

/// Mensagem do usuário nos formatos da OpenAI: só texto ou, com imagens, uma lista.
fn user(text: &str, text_type: &str, images: impl ExactSizeIterator<Item = Value>) -> Value {
    let content = if images.len() == 0 {
        json!(text)
    } else {
        images
            .chain([json!({ "type": text_type, "text": text })])
            .collect()
    };
    json!({ "role": "user", "content": content })
}

// Chat Completions

fn chat_body(model: &str, instructions: &str, history: &[Message], tools: &[Definition]) -> Value {
    let mut messages = vec![json!({ "role": "system", "content": instructions })];
    messages.extend(history.iter().map(|message| match message {
        Message::User { text, images } => {
            let image = |image: &Image| json!({ "type": "image_url", "image_url": { "url": image.url() } });
            user(text, "text", images.iter().map(image))
        }
        Message::Assistant(reply) if reply.calls.is_empty() => {
            json!({ "role": "assistant", "content": reply.text })
        }
        Message::Assistant(reply) => {
            let calls = reply.calls.iter().map(|call| {
                let function = json!({ "name": call.name, "arguments": call.arguments().to_string() });
                json!({ "id": call.id, "type": "function", "function": function })
            });
            let content = Some(&reply.text).filter(|text| !text.is_empty());
            json!({ "role": "assistant", "content": content, "tool_calls": calls.collect::<Vec<_>>() })
        }
        Message::Tool { call_id, text, .. } => {
            json!({ "role": "tool", "tool_call_id": call_id, "content": text })
        }
    }));
    let tools = tools.iter().map(|(name, description, parameters)| {
        json!({ "type": "function", "function": { "name": name, "description": description, "parameters": parameters } })
    });
    json!({ "model": model, "messages": messages, "tools": tools.collect::<Vec<_>>(), "stream": true })
}

async fn read_chat(events: &mut Events, reply: &mut Reply, add: &mut Add<'_>) -> Result<()> {
    #[derive(Default)]
    struct Partial {
        id: String,
        name: String,
        arguments: String,
    }
    // (índice informado pelo provedor, pedido em montagem)
    let mut calls: Vec<(u64, Partial)> = Vec::new();
    while let Some(event) = events.next().await? {
        match event["choices"][0]["finish_reason"].as_str() {
            Some(reason @ ("length" | "content_filter")) => {
                add(
                    reply,
                    event["choices"][0]["delta"]["content"]
                        .as_str()
                        .unwrap_or_default(),
                );
                return Err(cut(reason));
            }
            Some(_) => events.complete = true,
            None => {}
        }
        let delta = &event["choices"][0]["delta"];
        add(reply, delta["content"].as_str().unwrap_or_default());
        for part in delta["tool_calls"].as_array().into_iter().flatten() {
            let id = part["id"].as_str().unwrap_or_default();
            let last = calls.last().map(|(index, _)| *index);
            // Alguns servidores omitem o índice: um id novo indica outro pedido.
            let index = part["index"].as_u64().unwrap_or_else(|| match last {
                Some(last) if id.is_empty() => last,
                Some(last) => last + 1,
                None => 0,
            });
            let position = calls
                .iter()
                .position(|(other, _)| *other == index)
                .unwrap_or_else(|| {
                    calls.push((index, Partial::default()));
                    calls.len() - 1
                });
            let call = &mut calls[position].1;
            if call.id.is_empty() {
                call.id = id.to_owned();
            }
            if call.name.is_empty() {
                call.name = part["function"]["name"].as_str().unwrap_or_default().to_owned();
            }
            match &part["function"]["arguments"] {
                Value::String(text) => call.arguments.push_str(text),
                Value::Null => {}
                object => call.arguments.push_str(&object.to_string()),
            }
        }
    }
    if !events.complete {
        return Err(cut(""));
    }
    let calls = calls
        .iter()
        .map(|(_, call)| ToolCall::new(Some(&call.id), &call.name, &call.arguments));
    reply.calls = calls.collect();
    Ok(())
}

// Responses API

fn responses_body(model: &str, instructions: &str, history: &[Message], tools: &[Definition]) -> Value {
    let mut input = Vec::new();
    for message in history {
        match message {
            Message::User { text, images } => {
                let image = |image: &Image| json!({ "type": "input_image", "image_url": image.url() });
                input.push(user(text, "input_text", images.iter().map(image)));
            }
            Message::Assistant(Reply {
                raw: Some(Raw::Responses(items)),
                ..
            }) => input.extend(items.iter().cloned()),
            Message::Assistant(reply) => {
                if !reply.text.is_empty() {
                    input.push(json!({ "role": "assistant", "content": reply.text }));
                }
                input.extend(reply.calls.iter().map(|call| {
                    let arguments = call.arguments().to_string();
                    json!({ "type": "function_call", "call_id": call.id, "name": call.name, "arguments": arguments })
                }));
            }
            Message::Tool { call_id, text, .. } => {
                input.push(json!({ "type": "function_call_output", "call_id": call_id, "output": text }));
            }
        }
    }
    let tools = tools.iter().map(|(name, description, parameters)| {
        json!({ "type": "function", "name": name, "description": description, "parameters": parameters, "strict": false })
    });
    json!({
        "model": model, "instructions": instructions, "input": input,
        "tools": tools.collect::<Vec<_>>(), "stream": true,
    })
}

async fn read_responses(events: &mut Events, reply: &mut Reply, add: &mut Add<'_>) -> Result<()> {
    let mut items = Vec::new();
    while let Some(mut event) = events.next().await? {
        match event["type"].as_str().unwrap_or_default() {
            "response.output_text.delta" | "response.refusal.delta" => {
                add(reply, event["delta"].as_str().unwrap_or_default());
            }
            "response.output_item.done" => items.push(event["item"].take()),
            "response.completed" => events.complete = true,
            "response.incomplete" => {
                let reason = event["response"]["incomplete_details"]["reason"].as_str();
                return Err(cut(reason.unwrap_or("sem motivo")));
            }
            "response.failed" => {
                bail!(
                    error_message(&event["response"])
                        .unwrap_or_else(|| "a OpenAI não concluiu a resposta".into())
                )
            }
            "error" => bail!(error_message(&event).unwrap_or_else(|| "erro da OpenAI".into())),
            _ => {}
        }
    }
    if !events.complete {
        return Err(cut(""));
    }
    let text = |item: &Value, field: &str| item[field].as_str().unwrap_or_default().to_owned();
    let calls = items.iter().filter(|item| item["type"] == "function_call");
    reply.calls = calls
        .map(|item| {
            ToolCall::new(
                item["call_id"].as_str(),
                &text(item, "name"),
                &text(item, "arguments"),
            )
        })
        .collect();
    reply.raw = Some(Raw::Responses(items));
    Ok(())
}

// Gemini

fn gemini_body(instructions: &str, history: &[Message], tools: &[Definition]) -> Value {
    let mut contents: Vec<(&str, Vec<Value>)> = Vec::new();
    for message in history {
        let (role, parts) = match message {
            Message::User { text, images } => {
                let images = images.iter().map(
                    |image| json!({ "inlineData": { "mimeType": image.media_type, "data": image.data } }),
                );
                ("user", images.chain([json!({ "text": text })]).collect())
            }
            Message::Assistant(Reply {
                raw: Some(Raw::Gemini(parts)),
                ..
            }) => ("model", parts.clone()),
            Message::Assistant(reply) => {
                let text = Some(&reply.text).filter(|text| !text.is_empty());
                let calls = reply.calls.iter();
                let calls = calls
                    .map(|call| json!({ "functionCall": { "name": call.name, "args": call.arguments() } }));
                (
                    "model",
                    text.map(|text| json!({ "text": text }))
                        .into_iter()
                        .chain(calls)
                        .collect(),
                )
            }
            Message::Tool {
                call_id,
                name,
                text,
                ok,
            } => {
                let field = if *ok { "result" } else { "error" };
                let mut response = json!({ "name": name, "response": { field: text } });
                if !call_id.starts_with(LOCAL_ID) {
                    response["id"] = call_id.as_str().into();
                }
                ("user", vec![json!({ "functionResponse": response })])
            }
        };
        // O Gemini exige papéis alternados e os resultados de um passo juntos.
        match contents.last_mut() {
            Some((last, existing)) if *last == role => existing.extend(parts),
            _ => contents.push((role, parts)),
        }
    }
    let contents = contents
        .into_iter()
        .map(|(role, parts)| json!({ "role": role, "parts": parts }));
    let tools = tools.iter().map(|(name, description, parameters)| {
        json!({ "name": name, "description": description, "parameters": parameters })
    });
    json!({
        "systemInstruction": { "parts": [{ "text": instructions }] },
        "contents": contents.collect::<Vec<_>>(),
        "tools": [{ "functionDeclarations": tools.collect::<Vec<_>>() }],
    })
}

async fn read_gemini(events: &mut Events, reply: &mut Reply, add: &mut Add<'_>) -> Result<()> {
    let mut parts = Vec::new();
    let mut finish = String::new();
    while let Some(mut event) = events.next().await? {
        if let Some(reason) = event["promptFeedback"]["blockReason"].as_str() {
            bail!("o Gemini bloqueou o pedido ({reason})");
        }
        let candidate = &mut event["candidates"][0];
        if let Some(reason) = candidate["finishReason"].as_str() {
            finish = reason.to_owned();
        }
        let Value::Array(received) = candidate["content"]["parts"].take() else {
            continue;
        };
        for part in received {
            if part["thought"] != true {
                add(reply, part["text"].as_str().unwrap_or_default());
            }
            let call = &part["functionCall"];
            if let Some(name) = call["name"].as_str() {
                let arguments = if call["args"].is_null() {
                    String::new()
                } else {
                    call["args"].to_string()
                };
                reply
                    .calls
                    .push(ToolCall::new(call["id"].as_str(), name, &arguments));
            }
            parts.push(part);
        }
    }
    if finish != "STOP" && !(finish.is_empty() && events.complete) {
        // Os pedidos de ferramenta podem ter chegado pela metade.
        reply.calls.clear();
        return Err(cut(&finish));
    }
    if !parts.is_empty() {
        reply.raw = Some(Raw::Gemini(parts));
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::duration;

    #[test]
    fn reads_how_long_a_limit_takes_to_reset() {
        for (text, seconds) in [
            ("17ms", 1),
            ("1s", 1),
            ("6m0s", 360),
            ("1h2m3.5s", 3724),
            ("2d", 172_800),
        ] {
            assert_eq!(duration(text), Some(seconds), "{text}");
        }
        assert_eq!((duration("12"), duration("3 dias")), (None, None));
    }
}
