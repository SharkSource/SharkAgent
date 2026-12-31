// Em release não há janela de console; em debug ela mostra os logs.
#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]
#![allow(non_snake_case)] // o executável se chama SharkAgent

mod action;
mod adding;
mod agent;
#[cfg(windows)]
mod caret;
#[cfg(windows)]
mod clipboard;
mod console;
#[cfg(windows)]
mod content;
#[cfg(windows)]
mod dictation;
mod diff;
#[cfg(windows)]
mod dress;
#[cfg(windows)]
mod font;
#[cfg(windows)]
mod hearing;
#[cfg(windows)]
mod highlight;
#[cfg(windows)]
mod icon;
#[cfg(windows)]
mod links;
#[cfg(windows)]
mod markdown;
#[cfg(windows)]
mod media;
#[cfg(windows)]
mod menus;
#[cfg(windows)]
mod notify;
#[cfg(windows)]
mod onnx;
#[cfg(windows)]
mod paste;
#[cfg(windows)]
mod picker;
#[cfg(windows)]
mod picture;
mod protocol;
mod settings;
#[cfg(windows)]
mod state;
#[cfg(windows)]
mod terminal;
#[cfg(windows)]
mod ui;
#[cfg(windows)]
mod update;
#[cfg(windows)]
mod viewer;
#[cfg(windows)]
mod voice;
#[cfg(windows)]
mod winrt;

use anyhow::{Context, Result, bail};
use std::path::{Path, PathBuf};

const USAGE: &str = "\
Uso: SharkAgent [--console] [--model MODELO] [PASTA]

  PASTA        pasta de trabalho do agente; padrão: a última usada na janela
               ou, no modo console, a atual
  --console    modo texto, sem interface gráfica
  --model      modelo inicial, só no modo console";

#[derive(Default)]
struct Args {
    console: bool,
    help: bool,
    model: Option<String>,
    work_dir: Option<PathBuf>,
}

fn parse_args(mut args: impl Iterator<Item = String>) -> Result<Args> {
    let mut parsed = Args::default();
    while let Some(arg) = args.next() {
        match arg.as_str() {
            "--console" => parsed.console = true,
            "--help" | "-h" => parsed.help = true,
            "--model" => parsed.model = Some(args.next().context("falta o valor de --model")?),
            flag if flag.starts_with('-') => bail!("opção desconhecida: {flag}\n\n{USAGE}"),
            _ if parsed.work_dir.is_some() => bail!("informe só uma pasta de trabalho\n\n{USAGE}"),
            _ => parsed.work_dir = Some(arg.into()),
        }
    }
    Ok(parsed)
}

/// O Windows abre o app pelo menu Iniciar na pasta do sistema (versão da loja) ou na do próprio programa.
/// Nenhuma das duas é lugar de trabalhar: nesses casos, começa na pasta do usuário.
fn first_folder(current: PathBuf, console: bool) -> PathBuf {
    let env = |name| std::env::var_os(name).map(PathBuf::from);
    let program = std::env::current_exe()
        .ok()
        .and_then(|exe| exe.parent().map(Path::to_owned));
    let foreign = [env("SystemRoot"), program]
        .into_iter()
        .flatten()
        .any(|f| is_inside(&current, &f));
    match env("USERPROFILE") {
        Some(home) if !console && foreign && home.is_dir() => home,
        _ => current,
    }
}

/// Compara sem diferenciar maiúsculas, como o Windows.
fn is_inside(folder: &Path, parent: &Path) -> bool {
    let lower = |p: &Path| PathBuf::from(p.to_string_lossy().to_lowercase());
    lower(folder).starts_with(lower(parent))
}

fn main() -> Result<()> {
    #[cfg(windows)]
    if update::start() {
        return Ok(());
    }
    let args = parse_args(std::env::args().skip(1));
    let console = cfg!(not(windows)) || args.as_ref().map_or(true, |a| a.console || a.help);
    #[cfg(windows)]
    if console {
        terminal::ensure_console();
    }
    let args = args?;
    if args.help {
        println!("{USAGE}");
        return Ok(());
    }

    let mut paths = agent::config::Paths::from_env();
    paths.window = !console;
    if !console && !cfg!(debug_assertions) {
        // Sem console não há onde mostrar o diagnóstico.
        _ = agent::log::to_file(&paths.providers.with_file_name("sharkagent.log"));
    }
    // Antes de qualquer gravação desta versão.
    agent::migration::keep(&paths);
    let settings = settings::load();
    let last = Some(PathBuf::from(&settings.work_dir)).filter(|folder| !console && folder.is_dir());
    let work_dir = match args.work_dir.or(last) {
        Some(folder) => folder,
        None => first_folder(std::env::current_dir()?, console),
    };
    let work_dir = std::path::absolute(work_dir)?.to_string_lossy().into_owned();

    let runtime = tokio::runtime::Runtime::new()?;
    let agent = {
        let _guard = runtime.enter();
        agent::spawn(paths)?
    };
    if console {
        let options = console::Options {
            work_dir,
            model: args.model,
        };
        runtime.block_on(console::run(agent.tx, agent.rx, options));
    } else {
        #[cfg(windows)]
        update::watch();
        #[cfg(windows)]
        ui::run(agent.tx, agent.rx, work_dir, settings)?;
    }
    runtime.block_on(agent.handle.shutdown());
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn parse(args: &[&str]) -> Result<Args> {
        parse_args(args.iter().map(|a| a.to_string()))
    }

    #[test]
    fn parses_options_in_any_order() {
        let args = parse(&[r"C:\x", "--console", "--model", "opus"]).unwrap();
        assert!(args.console);
        assert_eq!(args.model.as_deref(), Some("opus"));
        assert_eq!(args.work_dir, Some(PathBuf::from(r"C:\x")));
    }

    #[test]
    #[cfg(windows)]
    fn starts_in_the_user_folder_when_windows_picks_the_system_one() {
        let system = PathBuf::from(std::env::var_os("SystemRoot").unwrap()).join("SYSTEM32");
        let home = PathBuf::from(std::env::var_os("USERPROFILE").unwrap());
        assert_eq!(first_folder(system.clone(), false), home);
        assert_eq!(first_folder(system.clone(), true), system);
        let program = std::env::current_exe().unwrap().parent().unwrap().to_owned();
        assert_eq!(first_folder(program, false), home);
        let project = PathBuf::from(r"C:\WindowsApp");
        assert_eq!(first_folder(project.clone(), false), project);
    }

    #[test]
    fn rejects_unknown_or_incomplete_options() {
        assert!(parse(&["--consol"]).is_err());
        assert!(parse(&["--model"]).is_err());
        assert!(parse(&["a", "b"]).is_err());
    }
}
