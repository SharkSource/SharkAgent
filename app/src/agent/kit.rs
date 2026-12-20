//! O que os plugins e os servidores MCP ligados acrescentam ao agente próprio: agentes e
//! ferramentas. As ferramentas não vão todas para o modelo, porque são dezenas e
//! lotariam a memória dos menores: ele procura a que precisa e a chama pelo nome.

use super::adapter::BoxFuture;
use super::mcp::{Server, Spec, Tool};
use super::tools::Definition;
use crate::protocol::Skill;
use anyhow::{Context, Result};
use reqwest::Client;
use serde_json::{Value, json};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use tokio::sync::Mutex;

pub const FIND: &str = "find_plugin_tools";
pub const CALL: &str = "call_plugin_tool";
pub const DELEGATE: &str = "use_agent";
pub const SKILL: &str = "use_skill";

/// Quantas ferramentas a procura mostra por inteiro; das outras, só o nome.
const SHOWN: usize = 6;

/// Quantas letras da descrição de cada skill o modelo recebe.
const MAX_DESCRIPTION: usize = 200;

/// As nossas ferramentas que fazem o papel das do Claude Code, para o qual os
/// plugins foram escritos.
const CLAUDE_TOOLS: [(&str, &[&str]); 12] = [
    ("Read", &["read_file"]),
    ("Write", &["write_file"]),
    ("Edit", &["edit_file"]),
    ("MultiEdit", &["edit_file"]),
    ("Glob", &["list_dir"]),
    ("LS", &["list_dir"]),
    ("Grep", &["search_text"]),
    ("Bash", &["run_command"]),
    ("PowerShell", &["run_command"]),
    ("ToolSearch", &[FIND]),
    ("Skill", &[SKILL]),
    ("mcp", &[FIND, CALL]),
];

pub const HINT: &str = "Skills e agentes podem citar ferramentas do Claude Code: Read é read_file, Write é write_file, Edit é edit_file, Glob é list_dir, Grep é search_text, Bash é run_command, Task e Agent são use_agent, Skill é use_skill, e as mcp__ se acham com find_plugin_tools. Se uma não existir aqui, siga sem ela.";

/// Agente de um plugin: um ajudante com instruções próprias.
pub struct Helper {
    pub name: String,
    pub prompt: String,
    /// Campo "tools" do arquivo; sem ele, o ajudante pode usar todas.
    pub tools: Option<String>,
}

impl Helper {
    pub fn can_use(&self, tool: &str) -> bool {
        let Some(tools) = &self.tools else { return true };
        let mut names = tools.split(|c: char| !c.is_ascii_alphanumeric() && c != '_');
        names.any(|name| {
            let name = if name.starts_with("mcp__") { "mcp" } else { name };
            let same = CLAUDE_TOOLS.iter().find(|(claude, _)| *claude == name);
            same.is_some_and(|(_, ours)| ours.contains(&tool))
        })
    }
}

/// Ferramenta com que o modelo escolhe uma skill; nada, se não há nenhuma.
pub fn skill_tool(skills: &[Skill]) -> Option<Definition> {
    let line = |skill: &Skill| {
        let mut letters = skill.description.chars();
        let short: String = letters.by_ref().take(MAX_DESCRIPTION).collect();
        let end = if letters.next().is_some() { "…" } else { "" };
        format!("- {}: {short}{end}", skill.name)
    };
    let lines: Vec<_> = skills.iter().map(line).collect();
    let description = format!(
        "Carrega as instruções de uma skill. Use antes de começar, quando a descrição de uma combinar com o pedido. O usuário pode ser consultado; se ele negar, siga sem ela. Skills:\n{}",
        lines.join("\n")
    );
    let schema = json!({
        "type": "object",
        "properties": {
            "skill": { "type": "string", "description": "Nome da skill" },
            "request": { "type": "string", "description": "O que o usuário quer dela" },
        },
        "required": ["skill"],
    });
    (!skills.is_empty()).then_some((SKILL, description, schema))
}

struct Link {
    spec: Spec,
    /// Ligado no primeiro uso.
    server: Mutex<Option<Arc<Server>>>,
}

pub struct Kit {
    helpers: Vec<Helper>,
    links: Vec<Arc<Link>>,
    work_dir: PathBuf,
    client: Client,
}

impl Kit {
    pub fn new(helpers: Vec<Helper>, servers: Vec<Spec>, work_dir: &Path, client: &Client) -> Self {
        let link = |spec| {
            Arc::new(Link {
                spec,
                server: Mutex::default(),
            })
        };
        Self {
            helpers,
            links: servers.into_iter().map(link).collect(),
            work_dir: work_dir.to_owned(),
            client: client.clone(),
        }
    }

    pub fn definitions(&self) -> Vec<Definition> {
        let text = |description: &str| json!({ "type": "string", "description": description });
        let schema = |properties: Value, required: &[&str]| json!({ "type": "object", "properties": properties, "required": required });
        let mut definitions = Vec::new();
        if !self.links.is_empty() {
            let names: Vec<_> = self.links.iter().map(|link| link.spec.name.as_str()).collect();
            definitions.push((
                FIND,
                format!(
                    "Procura ferramentas dos servidores ligados ({}) e mostra os parâmetros delas.",
                    names.join(", ")
                ),
                schema(
                    json!({ "query": text("Palavras em inglês sobre o que precisa fazer") }),
                    &["query"],
                ),
            ));
            definitions.push((
                CALL,
                format!("Chama uma ferramenta encontrada com {FIND}."),
                schema(
                    json!({
                        "tool": text("Nome completo, como servidor:ferramenta"),
                        "input": { "type": "object", "description": "Parâmetros da ferramenta" },
                    }),
                    &["tool", "input"],
                ),
            ));
        }
        if !self.helpers.is_empty() {
            let names: Vec<_> = self.helpers.iter().map(|helper| helper.name.as_str()).collect();
            definitions.push((
                DELEGATE,
                format!(
                    "Entrega uma tarefa a um agente especializado, que não vê esta conversa e devolve um relatório. Use quando o usuário ou uma skill pedir. Agentes: {}.",
                    names.join(", ")
                ),
                schema(
                    json!({
                        "agent": text("Nome do agente"),
                        "task": text("Tarefa completa, com todo o contexto necessário"),
                    }),
                    &["agent", "task"],
                ),
            ));
        }
        definitions
    }

    /// Aceita também o nome sem o do plugin, como as skills costumam citar.
    pub fn helper(&self, name: &str) -> Result<&Helper> {
        let short = |helper: &&Helper| helper.name.rsplit(':').next() == Some(name);
        let exact = self.helpers.iter().find(|helper| helper.name == name);
        let found = exact.or_else(|| self.helpers.iter().find(short));
        found.with_context(|| format!("não existe um agente chamado {name}"))
    }

    async fn open(&self, link: &Link) -> Result<Arc<Server>> {
        let mut live = link.server.lock().await;
        if let Some(server) = live.as_ref().filter(|server| server.is_alive()) {
            return Ok(Arc::clone(server));
        }
        let server = Server::connect(&link.spec, &self.work_dir, &self.client).await;
        let server = server.with_context(|| format!("o servidor {} não ligou", link.spec.name))?;
        let server = Arc::new(server);
        *live = Some(Arc::clone(&server));
        Ok(server)
    }

    pub async fn find(self: &Arc<Self>, query: &str) -> String {
        let mut opening = tokio::task::JoinSet::new();
        for link in &self.links {
            let (kit, link) = (Arc::clone(self), Arc::clone(link));
            opening.spawn(async move { (link.spec.name.clone(), kit.open(&link).await) });
        }
        let (mut servers, mut problems) = (Vec::new(), Vec::new());
        for (name, server) in opening.join_all().await {
            match server {
                Ok(server) => servers.push((name, server)),
                Err(error) => problems.push(format!("Erro: {error:#}")),
            }
        }
        servers.sort_by(|a, b| a.0.cmp(&b.0));
        let tools = servers
            .iter()
            .flat_map(|(name, server)| server.tools.iter().map(move |tool| (name.as_str(), tool)));
        let mut answer = search(query, tools);
        answer.extend(problems);
        answer.join("\n\n")
    }

    /// O servidor e o nome da ferramenta, a partir de "servidor:ferramenta".
    fn target<'a>(&self, tool: &'a str) -> Result<(&Arc<Link>, &'a str)> {
        let target = self.links.iter().find_map(|link| {
            let name = tool.strip_prefix(link.spec.name.as_str())?.strip_prefix(':')?;
            Some((link, name))
        });
        target.with_context(|| format!("ferramenta {tool} desconhecida; procure com {FIND}"))
    }

    pub fn knows(&self, tool: &str) -> Result<()> {
        self.target(tool).map(drop)
    }

    pub async fn call(&self, tool: &str, input: &Value) -> Result<String> {
        let (link, name) = self.target(tool)?;
        self.open(link).await?.call(name, input).await
    }

    /// Encerra os servidores que foram ligados.
    pub fn stop(&self) -> BoxFuture<'_, ()> {
        Box::pin(async {
            for link in &self.links {
                if let Some(server) = link.server.lock().await.take() {
                    server.stop().await;
                }
            }
        })
    }
}

fn search<'a>(query: &str, tools: impl Iterator<Item = (&'a str, &'a Tool)>) -> Vec<String> {
    let query = query.to_lowercase();
    let words: Vec<_> = query
        .split(|c: char| !c.is_alphanumeric())
        .filter(|word| word.len() > 1)
        .collect();
    let mut found: Vec<_> = tools
        .map(|(server, tool)| {
            let (name, description) = (tool.name.to_lowercase(), tool.description.to_lowercase());
            let score = |word: &&str| {
                3 * usize::from(name.contains(*word)) + usize::from(description.contains(*word))
            };
            (words.iter().map(score).sum::<usize>(), server, tool)
        })
        .collect();
    if found.is_empty() {
        return vec!["Nenhuma ferramenta disponível.".into()];
    }
    found.sort_by_key(|(score, ..)| std::cmp::Reverse(*score));
    let matching = found.iter().take(SHOWN).take_while(|(score, ..)| *score > 0);
    let (shown, others) = found.split_at(matching.count());
    let mut answer: Vec<String> = shown
        .iter()
        .map(|(_, server, tool)| {
            format!(
                "{server}:{}\n{}\nParâmetros: {}",
                tool.name, tool.description, tool.schema
            )
        })
        .collect();
    if !others.is_empty() {
        let names: Vec<_> = others
            .iter()
            .map(|(_, server, tool)| format!("{server}:{}", tool.name))
            .collect();
        answer.push(format!("Outras ferramentas: {}", names.join(", ")));
    }
    answer
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn helpers_keep_the_tools_they_were_given() {
        let helper = |tools: Option<&str>| Helper {
            name: "x".into(),
            prompt: String::new(),
            tools: tools.map(str::to_owned),
        };
        let reader = helper(Some("Glob, Grep, Read, WebFetch"));
        assert!(reader.can_use("read_file") && reader.can_use("search_text"));
        assert!(!reader.can_use("write_file") && !reader.can_use("run_command") && !reader.can_use(CALL));
        assert!(helper(Some("[Bash(git:*), mcp__github__get_me]")).can_use(CALL));
        assert!(helper(None).can_use("run_command"));
    }

    #[test]
    fn search_puts_the_best_match_first() {
        let tool = |name: &str, description: &str| Tool {
            name: name.into(),
            description: description.into(),
            schema: json!({ "type": "object" }),
        };
        let tools = [
            tool("get_me", "Current user"),
            tool("create_issue", "Opens an issue"),
        ];
        let found = search("issue create", tools.iter().map(|tool| ("github", tool)));
        assert!(found[0].starts_with("github:create_issue\nOpens an issue\nParâmetros: {"));
        assert_eq!(found[1], "Outras ferramentas: github:get_me");
    }
}
