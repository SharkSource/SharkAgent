//! Gera os arquivos de uma versão em `target/packages`: zip, instalador e somas.
//! `cargo run --example package`.
//!
//! O instalador exige o Inno Setup 6. Sem ele, só o zip é gerado.

use anyhow::{Context, Result, bail, ensure};
use serde_json::Value;
use std::env;
use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;

/// O ONNX Runtime usa as bibliotecas do Visual C++, que nem todo Windows tem.
const VISUAL_CPP: [&str; 4] = [
    "msvcp140.dll",
    "msvcp140_1.dll",
    "vcruntime140.dll",
    "vcruntime140_1.dll",
];
const NEEDED: [&str; 6] = [
    "SharkAgent.exe",
    "DirectML.dll",
    "Microsoft.WindowsAppRuntime.dll",
    "Microsoft.ui.xaml.dll",
    "Microsoft.Web.WebView2.Core.dll",
    "resources.pri",
];
/// Pastas do cargo, que não são do programa.
const CARGO: [&str; 5] = ["build", "deps", "examples", "incremental", ".fingerprint"];

fn main() -> Result<()> {
    let app = Path::new(env!("CARGO_MANIFEST_DIR"));
    env::set_current_dir(app)?;
    let data = run(Command::new("cargo").args(["metadata", "--format-version=1", "--no-deps", "--locked"]))?;
    let data: Value = serde_json::from_str(&data)?;
    let version = data["packages"][0]["version"].as_str().context("versão")?;
    let output = app.join("target").join("packages");
    if output.exists() {
        fs::remove_dir_all(&output)?;
    }
    let folder = output.join("x64");
    fs::create_dir_all(&folder)?;

    let built = build(app, &output)?;
    for entry in fs::read_dir(&built)? {
        let path = entry?.path();
        let name = path.file_name().context("nome")?.to_string_lossy().into_owned();
        if path.is_dir() {
            if !CARGO.contains(&name.as_str()) {
                copy(&path, &folder.join(name))?;
            }
        } else if name == "SharkAgent.exe" || name.ends_with(".dll") || name.ends_with(".pri") {
            fs::copy(&path, folder.join(name))?;
        }
    }
    let redist = visual_cpp()?;
    for name in VISUAL_CPP {
        fs::copy(redist.join(name), folder.join(name)).with_context(|| format!("falta {name}"))?;
    }
    for name in NEEDED {
        ensure!(folder.join(name).exists(), "falta {name} no pacote");
    }
    tells_nothing_about_this_machine(&folder.join("SharkAgent.exe"), app)?;

    let licenses = folder.join("LICENCAS-DE-TERCEIROS.txt");
    let arguments = ["run", "--quiet", "--locked", "--example", "licenses", "--"];
    run(Command::new("cargo").args(arguments).arg(licenses))?;
    zip(&folder, &output.join(format!("sharkagent-{version}-x64.zip")))?;

    match inno_setup() {
        Some(inno) => {
            let script = Path::new("..").join("installer").join("sharkagent.iss");
            let version = format!("/DVersion={version}");
            let packages = format!("/DPackages={}", output.display());
            run(Command::new(inno).args(["/Qp", &version, &packages]).arg(script))?;
        }
        None if env::var_os("CI").is_some() => bail!("o Inno Setup não foi encontrado"),
        None => eprintln!("O Inno Setup não foi encontrado; o instalador não foi gerado."),
    }

    let mut names = Vec::new();
    for entry in fs::read_dir(&output)? {
        let name = entry?.file_name().to_string_lossy().into_owned();
        if name.starts_with(&format!("sharkagent-{version}")) {
            names.push(name);
        }
    }
    names.sort();
    let mut sums = String::new();
    for name in names {
        sums += &format!("{}  {name}\n", sha256(&output.join(&name))?);
    }
    fs::write(output.join("SHA256SUMS.txt"), &sums)?;
    print!("{sums}");
    Ok(())
}

/// Compila e devolve a pasta com o resultado.
fn build(app: &Path, output: &Path) -> Result<PathBuf> {
    // O Rust embute no executável os caminhos de quem compila, inclusive o nome do usuário.
    let home = || env::home_dir().map(|home| home.join(".cargo"));
    let cargo = env::var_os("CARGO_HOME").map(PathBuf::from).or_else(home);
    let rust = run(Command::new("rustc").args(["--print", "sysroot"]))?;
    let paths = [
        (cargo.context("pasta do cargo")?.display().to_string(), "cargo"),
        (app.display().to_string(), "sharkagent"),
        (rust.trim().to_owned(), "rust"),
    ];
    let flags = paths.map(|(path, name)| format!("'--remap-path-prefix', '{path}={name}'"));
    let config = output.join("paths.toml");
    let text = format!(
        "[target.'cfg(all(windows, target_env = \"msvc\"))']\nrustflags = [{}]\n",
        flags.join(", ")
    );
    fs::write(&config, text)?;
    let target = Path::new("target").join("package");
    let status = Command::new("cargo")
        .args(["build", "--release", "--locked", "--target-dir"])
        .arg(&target)
        .arg("--config")
        .arg(&config)
        // Com esta variável, o build.rs põe o Windows App Runtime ao lado do executável.
        .env("SHARKAGENT_PACKAGE", "1")
        .status()?;
    ensure!(status.success(), "a compilação falhou");
    Ok(target.join("release"))
}

fn visual_cpp() -> Result<PathBuf> {
    let vswhere = program_files()?.join(r"Microsoft Visual Studio\Installer\vswhere.exe");
    let pattern = r"VC\Redist\MSVC\*\x64\Microsoft.VC*.CRT";
    let found = run(Command::new(vswhere).args(["-products", "*", "-latest", "-find", pattern]))?;
    let last = found.lines().rfind(|line| !line.trim().is_empty());
    Ok(last
        .context("as bibliotecas do Visual C++ não foram encontradas")?
        .trim()
        .into())
}

fn program_files() -> Result<PathBuf> {
    let folder = env::var_os("ProgramFiles(x86)");
    Ok(folder.context("ProgramFiles(x86)")?.into())
}

fn inno_setup() -> Option<PathBuf> {
    let path = env::var_os("PATH").unwrap_or_default();
    let mut folders: Vec<PathBuf> = env::split_paths(&path).collect();
    folders.extend(program_files().ok().map(|folder| folder.join("Inno Setup 6")));
    folders.extend(env::var_os("LOCALAPPDATA").map(|data| Path::new(&data).join(r"Programs\Inno Setup 6")));
    let mut programs = folders.into_iter().map(|folder| folder.join("ISCC.exe"));
    programs.find(|program| program.is_file())
}

fn tells_nothing_about_this_machine(program: &Path, app: &Path) -> Result<()> {
    let content = fs::read(program)?.to_ascii_lowercase();
    for forbidden in [r":\Users\".to_owned(), format!(r"{}\", app.display())] {
        let forbidden = forbidden.to_ascii_lowercase().into_bytes();
        let found = content.windows(forbidden.len()).any(|part| part == forbidden);
        ensure!(!found, "o executável contém um caminho da máquina que o compilou");
    }
    Ok(())
}

fn copy(from: &Path, to: &Path) -> Result<()> {
    fs::create_dir_all(to)?;
    for entry in fs::read_dir(from)? {
        let entry = entry?;
        let to = to.join(entry.file_name());
        if entry.file_type()?.is_dir() {
            copy(&entry.path(), &to)?;
        } else {
            fs::copy(entry.path(), to)?;
        }
    }
    Ok(())
}

/// Pelo `tar` do próprio Windows, que também faz zip.
fn zip(folder: &Path, file: &Path) -> Result<()> {
    let windows = env::var_os("SystemRoot").context("SystemRoot")?;
    let mut tar = Command::new(Path::new(&windows).join("System32").join("tar.exe"));
    tar.args(["-a", "-c", "-f"]).arg(file).arg("-C").arg(folder);
    for entry in fs::read_dir(folder)? {
        tar.arg(entry?.file_name());
    }
    run(&mut tar).map(drop)
}

fn sha256(file: &Path) -> Result<String> {
    let report = run(Command::new("certutil").arg("-hashfile").arg(file).arg("SHA256"))?;
    let sum = report
        .lines()
        .map(|line| line.trim().to_ascii_lowercase())
        .find(|line| line.len() == 64 && line.bytes().all(|byte| byte.is_ascii_hexdigit()));
    sum.context("o certutil não informou a soma")
}

/// Roda até o fim e devolve o que o programa escreveu.
fn run(command: &mut Command) -> Result<String> {
    let name = command.get_program().to_string_lossy().into_owned();
    let output = command.output().with_context(|| format!("{name} não rodou"))?;
    let text = String::from_utf8_lossy(&output.stdout).into_owned();
    ensure!(
        output.status.success(),
        "{name} falhou:\n{text}{}",
        String::from_utf8_lossy(&output.stderr)
    );
    Ok(text)
}
