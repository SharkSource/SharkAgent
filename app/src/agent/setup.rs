//! O que falta para conversar, e o que o resolve: instalar e atualizar o Claude Code, entrar e sair
//! da conta. Quem faz tudo é ele ou o instalador oficial; o app nunca vê a senha nem a credencial.

use super::claude;
use super::cli::{Cli, FINISH_LOGIN};
use super::config::Paths;
use super::log::log;
use crate::protocol::{INSTALL, Login, Setup, Way};
use anyhow::{Context, Result, bail};
use serde_json::Value;
use std::path::{Path, PathBuf};
use std::time::Duration;

/// São uns 250 MB, e a rede pode ser lenta.
const DOWNLOAD: Duration = Duration::from_secs(30 * 60);

/// O Claude Code e a conta, sem abrir uma conversa. A ponte fica por conta de quem chama.
pub async fn look(paths: &Paths, has_key: bool) -> Setup {
    let mut setup = Setup {
        has_key,
        ..Setup::default()
    };
    let Ok(cli) = Cli::outside(paths) else {
        return setup;
    };
    // Se nem isto ele responde, o motivo aparece ao abrir a conversa.
    let version = version(&cli).await;
    setup.outdated = claude::is_outdated(&version);
    setup.version = Some(version);
    if !setup.outdated {
        match cli.read(&["auth", "status", "--json"]).await {
            Ok(status) if status["loggedIn"] == true => setup.login = Some(login(&status)),
            Ok(_) => {}
            Err(error) => {
                // Não quer dizer que falte uma: o motivo aparece ao abrir a conversa.
                log(format!("situação da conta não informada: {error:#}"));
                setup.login = Some(login(&Value::Null));
            }
        }
    }
    setup
}

/// "2.1.358 (Claude Code)"
async fn version(cli: &Cli) -> String {
    let said = cli.run(&["--version"], None).await.unwrap_or_default();
    said.split_whitespace().next().unwrap_or_default().to_owned()
}

/// Pelo que o `claude auth status` ou o SDK dizem da conta.
pub fn login(account: &Value) -> Login {
    let text = |name: &str| account[name].as_str().filter(|text| !text.is_empty());
    let outside = match text("apiProvider") {
        Some("bedrock") => Some("Amazon Bedrock"),
        Some("vertex") => Some("Google Cloud"),
        Some("foundry") => Some("Microsoft Foundry"),
        Some("anthropicAws" | "anthropicGoogleCloud" | "mantle" | "gateway") => Some("Conta da empresa"),
        _ => None,
    };
    if let Some(name) = outside.filter(|_| text("email").is_none()) {
        return Login {
            name: name.to_owned(),
            about: "Configurada no Claude Code".to_owned(),
        };
    }
    let plan = text("subscriptionType").map(|plan| {
        let plan = plan.to_lowercase();
        let plan = plan.trim_start_matches("claude ");
        let mut letters = plan.chars();
        let first = letters.next().map(|first| first.to_uppercase().to_string());
        match plan {
            "free" => "Plano gratuito, que não inclui o Claude Code".to_owned(),
            _ => format!("Plano {}{}", first.unwrap_or_default(), letters.as_str()),
        }
    });
    Login {
        name: text("email").unwrap_or("Conta conectada").to_owned(),
        about: plan.unwrap_or_else(|| "Cobrada por uso".to_owned()),
    }
}

/// Roda o instalador oficial, sem pedir administrador.
pub async fn install(paths: &Paths) -> Result<()> {
    let (program, args) = match &paths.installer {
        Some(program) => (program.clone(), Vec::new()),
        None => (
            powershell(),
            vec!["-NoProfile", "-NonInteractive", "-Command", INSTALL],
        ),
    };
    let said = Cli::with(program).start(DOWNLOAD, &args, None).await?;
    if !said.ok {
        let reason = complaint(&said.errors).unwrap_or_else(|| "sem dizer o motivo".to_owned());
        log(format!("o instalador do Claude Code falhou: {reason}"));
        bail!("o instalador do Claude Code falhou: {reason}");
    }
    claude::program(paths).context("o instalador terminou, mas o Claude Code não foi encontrado")?;
    Ok(())
}

/// O do Windows, que todos têm.
fn powershell() -> PathBuf {
    let windows = std::env::var_os("SystemRoot").unwrap_or_else(|| "C:\\Windows".into());
    Path::new(&windows).join("System32/WindowsPowerShell/v1.0/powershell.exe")
}

/// O PowerShell quebra a mensagem em linhas e põe depois dela onde foi: "comando : mensagem\n + …".
fn complaint(errors: &str) -> Option<String> {
    let lines = errors.lines().map(str::trim);
    let lines: Vec<_> = lines.take_while(|line| !line.starts_with('+')).collect();
    let all = lines.join(" ");
    let said = all
        .rsplit_once("iex : ")
        .map_or(all.as_str(), |(_, said)| said)
        .trim();
    (!said.is_empty()).then(|| said.to_owned())
}

/// Diz ao usuário como ficou.
pub async fn update(paths: &Paths) -> Result<String> {
    let cli = Cli::outside(paths)?;
    let before = version(&cli).await;
    cli.start(DOWNLOAD, &["update"], None).await?.checked()?;
    let now = version(&Cli::outside(paths)?).await;
    Ok(if now == before {
        "Já é a versão mais recente do Claude Code".to_owned()
    } else {
        format!("Claude Code atualizado para a versão {now}")
    })
}

/// Abre o navegador e espera o usuário entrar.
pub async fn sign_in(paths: &Paths, way: Way) -> Result<()> {
    let way = match way {
        Way::Plan => "--claudeai",
        Way::Console => "--console",
        Way::Company => "--sso",
    };
    let cli = Cli::outside(paths)?;
    let said = cli.start(FINISH_LOGIN, &["auth", "login", way], None).await?;
    said.checked().map(|_| ())
}

pub async fn sign_out(paths: &Paths) -> Result<()> {
    let cli = Cli::outside(paths)?;
    cli.run(&["auth", "logout"], None).await.map(|_| ())
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn describes_each_kind_of_account() {
        let shown = |account: Value| {
            let login = login(&account);
            (login.name, login.about)
        };
        let pair = |name: &str, about: &str| (name.to_owned(), about.to_owned());
        let plan =
            json!({ "email": "ana@exemplo.test", "subscriptionType": "pro", "apiProvider": "firstParty" });
        assert_eq!(shown(plan), pair("ana@exemplo.test", "Plano Pro"));
        // O SDK dá o nome por inteiro.
        let sdk = json!({ "email": "ana@exemplo.test", "subscriptionType": "Claude Max" });
        assert_eq!(shown(sdk), pair("ana@exemplo.test", "Plano Max"));
        let console = json!({ "email": "ana@exemplo.test", "subscriptionType": null });
        assert_eq!(shown(console), pair("ana@exemplo.test", "Cobrada por uso"));
        let company = json!({ "apiProvider": "bedrock" });
        assert_eq!(
            shown(company),
            pair("Amazon Bedrock", "Configurada no Claude Code")
        );
    }

    #[test]
    fn finds_the_reason_in_what_powershell_writes() {
        let errors = "irm https://claude.ai/install.ps1 | iex : Failed to get latest\r\nversion: sem rede\r\n    + CategoryInfo          : NotSpecified\r\n    + FullyQualifiedErrorId : x\r\n";
        assert_eq!(
            complaint(errors).as_deref(),
            Some("Failed to get latest version: sem rede")
        );
        assert_eq!(complaint(""), None);
    }

    /// O PowerShell de verdade, com um erro no lugar do instalador.
    #[cfg(windows)]
    #[tokio::test]
    async fn powershell_reports_a_failure() {
        let cli = Cli::with(powershell());
        let script = "'Write-Error \"Failed to download binary: sem rede\"; exit 1' | iex";
        let args = ["-NoProfile", "-NonInteractive", "-Command", script];
        let said = cli.start(DOWNLOAD, &args, None).await.unwrap();
        assert!(!said.ok);
        let reason = complaint(&said.errors).unwrap();
        assert!(
            reason.ends_with("Failed to download binary: sem rede"),
            "{reason}"
        );
    }
}
