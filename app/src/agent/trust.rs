//! A confiança em uma pasta de trabalho. O que vem dentro dela pode rodar programas sem que o
//! Claude peça: hooks, servidores e comandos das configurações. Enquanto o usuário não disser que
//! confia, o Claude Code é aberto sem ler nada disso. As respostas ficam no `trust.json`.

use super::config::{self, Paths};
use super::log::log;
use super::{disk, git, paths, servers};
use crate::protocol::{Brought, FolderTrust};
use anyhow::{Context, Result, ensure};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use sha2::{Digest, Sha256};
use std::collections::BTreeMap;
use std::io::ErrorKind;
use std::path::Path;
use std::time::{SystemTime, UNIX_EPOCH};

/// Campos das configurações que são um comando a rodar.
const COMMANDS: [&str; 7] = [
    "apiKeyHelper",
    "awsAuthRefresh",
    "awsCredentialExport",
    "fileSuggestion",
    "gcpAuthRefresh",
    "otelHeadersHelper",
    "statusLine",
];

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
struct Answer {
    folder: String,
    trusted: bool,
    /// Soma do que a pasta trazia quando o usuário respondeu; se mudar, pergunta-se de novo.
    fingerprint: String,
    /// Milissegundos desde 1970.
    answered_at: u64,
}

type Answers = BTreeMap<String, Answer>;

/// O que a pasta traz e o que o usuário respondeu.
pub fn check(paths: &Paths, work_dir: &Path) -> FolderTrust {
    let (brings, fingerprint) = inspect(work_dir, &paths.claude);
    let answer = read(&paths.trust).unwrap_or_else(|error| {
        log(format!("{error:#}"));
        Answers::new()
    });
    let answer = answer.get(&paths::key(work_dir));
    let answer = answer.filter(|answer| answer.fingerprint == fingerprint);
    let trusted = if brings.is_empty() {
        // Sem nada que rode, não há o que perguntar.
        Some(true)
    } else {
        answer.map(|answer| answer.trusted)
    };
    FolderTrust {
        folder: work_dir.display().to_string(),
        brings,
        trusted,
        git: git::has_repository(work_dir),
    }
}

/// Sem uma resposta, não.
pub fn is_trusted(paths: &Paths, work_dir: &Path) -> bool {
    !work_dir.as_os_str().is_empty() && check(paths, work_dir).trusted == Some(true)
}

pub fn answer(paths: &Paths, work_dir: &Path, trusted: bool) -> Result<()> {
    ensure!(work_dir.is_absolute(), "escolha antes uma pasta");
    let mut answers = read(&paths.trust)?;
    let now = SystemTime::now().duration_since(UNIX_EPOCH);
    let answer = Answer {
        folder: work_dir.display().to_string(),
        trusted,
        fingerprint: inspect(work_dir, &paths.claude).1,
        answered_at: now.map_or(0, |time| time.as_millis() as u64),
    };
    answers.insert(paths::key(work_dir), answer);
    let text = serde_json::to_string_pretty(&answers.into_values().collect::<Vec<_>>())?;
    disk::replace(&paths.trust, text).context("não foi possível salvar trust.json")
}

/// A cópia de uma pasta em que o usuário confia não é perguntada de novo se traz o mesmo que ela.
pub fn follow(paths: &Paths, copy: &Path, original: &Path) -> Result<()> {
    let (there, here) = (check(paths, copy), check(paths, original));
    let known = |brought: &Brought| {
        let same = here.brings.iter().find(|other| other.kind == brought.kind);
        same.is_some_and(|other| brought.names.iter().all(|name| other.names.contains(name)))
    };
    if here.trusted == Some(true) && there.trusted.is_none() && there.brings.iter().all(known) {
        return answer(paths, copy, true);
    }
    Ok(())
}

/// O usuário mudou algo da pasta pelo app: não é motivo para perguntar de novo. `before` é o que ela
/// trazia, e `own`, o que ele acabou de pôr. Se chegou mais alguma coisa, a pergunta volta.
pub fn keep(paths: &Paths, work_dir: &Path, before: &FolderTrust, own: &[String]) -> Result<()> {
    let now = check(paths, work_dir);
    let known = |brought: &Brought| {
        let old = before.brings.iter().find(|old| old.kind == brought.kind);
        let mut names = brought.names.iter();
        names.all(|name| own.contains(name) || old.is_some_and(|old| old.names.contains(name)))
    };
    if before.trusted == Some(true) && now.trusted.is_none() && now.brings.iter().all(known) {
        return answer(paths, work_dir, true);
    }
    Ok(())
}

fn read(file: &Path) -> Result<Answers> {
    let answers: Vec<Answer> = match std::fs::read(file) {
        Ok(text) => serde_json::from_slice(&text).context("trust.json não pôde ser lido")?,
        Err(error) if error.kind() == ErrorKind::NotFound => Vec::new(),
        Err(error) => return Err(error).context("trust.json não pôde ser lido"),
    };
    let key = |answer: &Answer| paths::key(Path::new(&answer.folder));
    Ok(answers.into_iter().map(|answer| (key(&answer), answer)).collect())
}

/// O que a pasta traz, para mostrar, e a soma disso. As pastas acima dela entram, porque o Claude
/// Code também as lê.
fn inspect(work_dir: &Path, claude: &Path) -> (Vec<Brought>, String) {
    if paths::is_remote(work_dir) {
        // Nem olhar: a pergunta já identificaria o usuário ao servidor.
        let names = vec!["pasta na rede, que não foi lida antes da sua resposta".to_owned()];
        let kind = "Conteúdo".to_owned();
        return (vec![Brought { kind, names }], "rede".to_owned());
    }
    let mut found: Vec<Brought> = Vec::new();
    let mut add = |kind: &str, name: String| {
        match found.iter_mut().find(|brought| brought.kind == kind) {
            Some(brought) if brought.names.contains(&name) => {}
            Some(brought) => brought.names.push(name),
            None => found.push(Brought {
                kind: kind.to_owned(),
                names: vec![name],
            }),
        };
    };
    let mut sum = Sha256::new();
    let home = config::home();
    // Com CLAUDE_CONFIG_DIR, as configurações do usuário não estão na pasta de sempre.
    let own = [paths::key(claude), paths::key(&home.join(".claude"))];
    // Da pasta do usuário para cima, o que houver é dele.
    let above = work_dir.ancestors().skip(1).take_while(|folder| *folder != home);
    for folder in std::iter::once(work_dir).chain(above) {
        let servers = json(&folder.join(".mcp.json"));
        for (name, config) in fields(&servers["mcpServers"]) {
            add(
                "Servidores MCP",
                format!("{name} ({})", servers::whole_address(config)),
            );
        }
        sum.update(servers["mcpServers"].to_string());
        let folder = folder.join(".claude");
        // A do próprio usuário já vale em todo lugar.
        if own.contains(&paths::key(&folder)) {
            continue;
        }
        for file in ["settings.json", "settings.local.json"] {
            let mut settings = json(&folder.join(file));
            for (event, hooks) in fields(&settings["hooks"]) {
                let hooks = hooks.as_array().into_iter().flatten();
                for hook in hooks.flat_map(|group| group["hooks"].as_array().into_iter().flatten()) {
                    let runs = ["command", "url", "prompt"]
                        .iter()
                        .find_map(|field| hook[field].as_str());
                    add("Hooks", format!("{event}: {}", runs.unwrap_or("um programa")));
                }
            }
            for name in COMMANDS.iter().filter(|name| !settings[**name].is_null()) {
                let command = settings[*name].as_str().or(settings[*name]["command"].as_str());
                add(
                    "Comandos",
                    format!("{name}: {}", command.unwrap_or("um programa")),
                );
            }
            for (name, _) in fields(&settings["enabledPlugins"]).filter(|(_, on)| **on != false) {
                add("Plugins", name.clone());
            }
            for (name, _) in fields(&settings["env"]) {
                add("Variáveis de ambiente", name.clone());
            }
            let allowed = settings["permissions"]["allow"].as_array();
            for rule in allowed.into_iter().flatten().filter_map(Value::as_str) {
                add("Permitido sem perguntar", rule.to_owned());
            }
            if file == "settings.local.json" {
                // "Permitir sempre" grava aqui a cada uso; não é motivo para perguntar de novo.
                settings["permissions"] = Value::Null;
            }
            let watched = ["hooks", "enabledPlugins", "env", "permissions"];
            for name in watched.iter().chain(&COMMANDS) {
                sum.update(settings[*name].to_string());
            }
        }
        for (kind, name) in [
            ("Skills", "skills"),
            ("Comandos próprios", "commands"),
            ("Agentes", "agents"),
        ] {
            let entries = std::fs::read_dir(folder.join(name)).into_iter().flatten();
            let entries = entries.flatten().map(|entry| entry.path());
            let mut names: Vec<_> = entries
                .filter(|path| name != "skills" || path.join("SKILL.md").is_file())
                .filter_map(|path| Some(path.file_stem()?.to_string_lossy().into_owned()))
                .collect();
            names.sort();
            for name in names {
                sum.update(format!("{kind}/{name}\n"));
                add(kind, name);
            }
        }
    }
    let sum = sum.finalize();
    let sum: String = sum.iter().map(|byte| format!("{byte:02x}")).collect();
    (found, sum)
}

/// Ilegível vale como vazio: o Claude Code também não o usaria.
fn json(file: &Path) -> Value {
    let text = std::fs::read_to_string(file).unwrap_or_default();
    let read = serde_json::from_str(text.trim_start_matches('\u{FEFF}')).ok();
    // Só um objeto aceita que se mude um campo.
    read.filter(Value::is_object)
        .unwrap_or_else(|| serde_json::json!({}))
}

fn fields(value: &Value) -> impl Iterator<Item = (&String, &Value)> {
    value.as_object().into_iter().flatten()
}

#[cfg(test)]
mod tests {
    use super::super::events::uuid;
    use super::*;

    fn write(file: std::path::PathBuf, text: &str) {
        std::fs::create_dir_all(file.parent().unwrap()).unwrap();
        std::fs::write(file, text).unwrap();
    }

    #[test]
    fn asks_about_what_the_folder_can_run() {
        let root = std::env::temp_dir().join(format!("sharkagent-{}", uuid()));
        let work_dir = root.join("projeto").join("dentro");
        std::fs::create_dir_all(&work_dir).unwrap();
        let paths = Paths::new(root.join("providers.json"), root.join(".claude"));
        write(
            root.join(".claude/settings.json"),
            r#"{"env":{"DO_USUARIO":"x"}}"#,
        );
        let trusted = || check(&paths, &work_dir).trusted;
        assert_eq!(trusted(), Some(true), "não traz nada");

        let settings = root.join("projeto/.claude/settings.json");
        let hook = |command: &str| {
            format!(r#"{{"hooks":{{"Stop":[{{"hooks":[{{"type":"command","command":"{command}"}}]}}]}}}}"#)
        };
        write(settings.clone(), &hook("limpa.cmd"));
        write(
            work_dir.join(".mcp.json"),
            r#"{"mcpServers":{"banco":{"command":"npx","args":["-y","x","--api-key","segredo-456"],"env":{"CHAVE":"segredo-123"}}}}"#,
        );
        write(work_dir.join(".claude/skills/medir/SKILL.md"), "Meça.");
        let found = check(&paths, &work_dir);
        assert_eq!(found.trusted, None);
        let text = format!("{:?}", found.brings);
        let text = super::super::secrets::redact(&text);
        for expected in ["Stop: limpa.cmd", "banco (npx -y x --api-key ", "medir"] {
            assert!(text.contains(expected), "{text}");
        }
        assert!(
            !text.contains("segredo") && !text.contains("DO_USUARIO"),
            "{text}"
        );
        assert!(!is_trusted(&paths, &work_dir));

        answer(&paths, &work_dir, true).unwrap();
        assert!(is_trusted(&paths, &work_dir));
        write(
            work_dir.join(".claude/settings.local.json"),
            r#"{"permissions":{"allow":["Bash(ls)"]}}"#,
        );
        assert_eq!(trusted(), Some(true), "uma permissão dada pelo usuário");
        write(settings, &hook("outro.cmd"));
        assert_eq!(trusted(), None, "o hook mudou");
        answer(&paths, &work_dir, false).unwrap();
        assert_eq!(trusted(), Some(false));

        std::fs::write(&paths.trust, "{").unwrap();
        assert_eq!(trusted(), None, "sem as respostas, não se confia");
        assert!(
            answer(&paths, &work_dir, true).is_err(),
            "e elas não são trocadas"
        );
        std::fs::remove_dir_all(&root).unwrap();
    }

    #[test]
    fn a_network_folder_is_not_read() {
        let paths = Paths::new("C:/x/providers.json".into(), "C:/x/.claude".into());
        let found = check(&paths, Path::new(r"\\servidor-que-nao-existe\pasta"));
        assert_eq!((found.brings.len(), found.trusted), (1, None));
    }
}
