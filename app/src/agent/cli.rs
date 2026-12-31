//! Os comandos do Claude Code que não são uma conversa: `claude plugin …`, `claude mcp …` e `claude auth …`. É ele
//! quem muda as próprias configurações; o app só pede e mostra a resposta.

use super::claude;
use super::config::Paths;
use super::log::log;
use super::shell::hidden;
use super::tree::Tree;
use anyhow::{Context, Result, bail, ensure};
use serde_json::Value;
use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::time::Duration;
use tokio::io::AsyncWriteExt;

/// Uma loja pode ser um repositório grande.
const LIMIT: Duration = Duration::from_secs(180);
/// O usuário entra no navegador, sem pressa.
pub const FINISH_LOGIN: Duration = Duration::from_secs(600);

pub struct Cli {
    program: PathBuf,
    folder: PathBuf,
}

impl Cli {
    /// `folder` é a pasta de trabalho, da qual dependem o que é do projeto e o que é só dela. O que
    /// vem nela só pode ser lido se o usuário confia.
    pub fn new(paths: &Paths, folder: &Path) -> Result<Self> {
        Ok(Self {
            program: claude::program(paths)?,
            folder: folder.to_owned(),
        })
    }

    /// Fora de qualquer projeto.
    pub fn outside(paths: &Paths) -> Result<Self> {
        Self::new(paths, &std::env::temp_dir())
    }

    /// Outro programa, também fora de qualquer projeto.
    pub fn with(program: PathBuf) -> Self {
        Self {
            program,
            folder: std::env::temp_dir(),
        }
    }

    /// O que ele escreveu. `input` vai pela entrada: na linha de comando, uma chave ficaria à vista
    /// de outros programas.
    pub async fn run(&self, args: &[&str], input: Option<&str>) -> Result<String> {
        self.start(LIMIT, args, input).await?.checked()
    }

    pub async fn start(&self, limit: Duration, args: &[&str], input: Option<&str>) -> Result<Said> {
        let mut command = hidden(&self.program);
        command
            .args(args)
            .current_dir(&self.folder)
            // A de um PowerShell novo impede o do Windows de achar os próprios comandos.
            .env_remove("PSModulePath")
            .stdin(if input.is_some() {
                Stdio::piped()
            } else {
                Stdio::null()
            })
            .stdout(Stdio::piped())
            .stderr(Stdio::piped());
        let mut child = command.spawn().context("o Claude Code não abriu")?;
        let tree = Tree::of(&child);
        if let (Some(input), Some(mut stdin)) = (input, child.stdin.take()) {
            // Se ele fechou a entrada, o motivo vem na resposta.
            _ = stdin.write_all(input.as_bytes()).await;
        }
        // Passado o tempo, a árvore é encerrada ao ser descartada.
        let output = tokio::time::timeout(limit, child.wait_with_output())
            .await
            .context("o Claude Code demorou demais para responder")?
            .context("o Claude Code parou no meio")?;
        tree.release();
        Ok(Said {
            ok: output.status.success(),
            text: String::from_utf8_lossy(&output.stdout).into_owned(),
            errors: String::from_utf8_lossy(&output.stderr).into_owned(),
        })
    }

    /// Um comando que responde em JSON.
    pub async fn ask(&self, args: &[&str]) -> Result<Value> {
        let said = self.start(LIMIT, args, None).await?;
        let answer = read(&said.text);
        // Já estava como se pediu: não é um erro.
        if let Some(answer) = answer
            .as_ref()
            .filter(|answer| answer["alreadyInGoalState"] == true)
        {
            return Ok(answer.clone());
        }
        said.checked()?;
        answer.context("o Claude Code respondeu algo inesperado")
    }

    /// O mesmo, para uma pergunta em que o código de saída faz parte da resposta.
    pub async fn read(&self, args: &[&str]) -> Result<Value> {
        let said = self.start(LIMIT, args, None).await?;
        match read(&said.text) {
            Some(answer) => Ok(answer),
            None => bail!(reason(&said.text, &said.errors)),
        }
    }

    /// Espera o usuário entrar pelo navegador.
    pub async fn login(&self, server: &str) -> Result<()> {
        let args = ["mcp", "login", "--", server];
        self.start(FINISH_LOGIN, &args, None).await?.checked().map(|_| ())
    }
}

pub struct Said {
    pub ok: bool,
    pub text: String,
    pub errors: String,
}

impl Said {
    pub fn checked(self) -> Result<String> {
        ensure!(self.ok, reason(&self.text, &self.errors));
        Ok(self.text)
    }
}

/// O JSON da resposta, que pode vir depois de avisos.
fn read(text: &str) -> Option<Value> {
    let text = text.trim();
    serde_json::from_str(text).ok().or_else(|| {
        let mut lines = text.lines().rev();
        lines.find_map(|line| serde_json::from_str(line.trim()).ok().filter(Value::is_object))
    })
}

/// Por que ele recusou, sem os enfeites do terminal. Vem em inglês.
fn reason(text: &str, errors: &str) -> String {
    let said = read(text).and_then(|answer| Some(answer["message"].as_str()?.to_owned()));
    let last = |text: &str| {
        let mut lines = text
            .lines()
            .rev()
            .map(|line| line.trim_start_matches(['✘', '✖', '×', ' ']));
        lines.find(|line| !line.is_empty()).map(str::to_owned)
    };
    let said = said.or_else(|| last(errors)).or_else(|| last(text));
    let said = said.unwrap_or_else(|| "sem dizer o motivo".to_owned());
    log(format!("o Claude Code recusou: {said}"));
    format!("o Claude Code recusou: {said}")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_reason_comes_from_where_it_is() {
        let failed = "{\"command\":\"install\",\"outcome\":\"failed\",\"message\":\"no such plugin\"}";
        for (text, errors, expected) in [
            (failed, "✘ no such plugin", "no such plugin"),
            ("", "aviso\n  ✘ Failed to add\n\n", "Failed to add"),
            ("MCP server x already exists\n", "", "MCP server x already exists"),
            ("", "", "sem dizer o motivo"),
        ] {
            assert_eq!(reason(text, errors), format!("o Claude Code recusou: {expected}"));
        }
        assert_eq!(read("[1]"), Some(serde_json::json!([1])));
        assert_eq!(
            read("lendo a loja\n{\"a\":1}\n"),
            Some(serde_json::json!({ "a": 1 }))
        );
        assert_eq!(read("nada"), None);
    }
}
