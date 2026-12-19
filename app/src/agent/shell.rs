//! Execução de comandos, sempre sem janela e com a árvore de processos sob controle.

use super::adapter::Cancel;
use anyhow::{Context, Result};
use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::sync::{Arc, Mutex, PoisonError};
use std::time::Duration;
use tokio::io::{AsyncBufReadExt, AsyncRead, BufReader};
use tokio::process::Command;

const MAX_CAPTURE: usize = 1_000_000;
/// Quanto esperar a saída fechar depois de encerrar os processos.
const KILL_GRACE: Duration = Duration::from_secs(3);

pub const NAME: &str = if cfg!(windows) {
    "Windows PowerShell 5.1"
} else {
    "sh"
};

pub struct Output {
    pub text: String,
    pub exit_code: Option<i32>,
    pub timed_out: bool,
}

/// Comando que não abre uma janela de console.
pub fn hidden(program: impl AsRef<std::ffi::OsStr>) -> Command {
    #[cfg_attr(not(windows), expect(unused_mut))]
    let mut command = Command::new(program);
    #[cfg(windows)]
    command.creation_flags(0x0800_0000); // CREATE_NO_WINDOW
    command
}

/// Procura um programa no PATH. No Windows, muitos, como o `npx`, são arquivos .cmd,
/// que não seriam achados só pelo nome.
pub fn find_program(name: &str) -> Option<PathBuf> {
    if !cfg!(windows) || name.contains(['/', '\\']) {
        return Some(name.into());
    }
    let path = std::env::var_os("PATH").unwrap_or_default();
    let names: Vec<String> = match Path::new(name).extension() {
        Some(_) => vec![name.to_owned()],
        None => ["exe", "cmd", "bat"].map(|end| format!("{name}.{end}")).to_vec(),
    };
    std::env::split_paths(&path).find_map(|folder| {
        let mut files = names.iter().map(|name| folder.join(name));
        files.find(|file| file.is_file())
    })
}

fn shell(command: &str) -> Command {
    if !cfg!(windows) {
        let mut shell = hidden("/bin/sh");
        shell.args(["-c", command]);
        return shell;
    }
    let script = [
        "$ProgressPreference = 'SilentlyContinue'",
        "[Console]::OutputEncoding = [Text.Encoding]::UTF8",
        "$global:LASTEXITCODE = $null",
        command,
        "$ok = $?",
        "if ($null -ne $LASTEXITCODE) { exit $LASTEXITCODE }",
        "if (-not $ok) { exit 1 }",
    ]
    .join("\n");
    // Codificado para não depender das regras de aspas da linha de comando.
    let bytes: Vec<u8> = script.encode_utf16().flat_map(u16::to_le_bytes).collect();
    let mut shell = hidden("powershell.exe");
    shell.args([
        "-NoLogo",
        "-NoProfile",
        "-NonInteractive",
        "-OutputFormat",
        "Text",
        "-EncodedCommand",
    ]);
    shell.arg(base64(&bytes));
    shell
}

pub fn base64(bytes: &[u8]) -> String {
    const ALPHABET: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let mut text = String::with_capacity(bytes.len().div_ceil(3) * 4);
    for chunk in bytes.chunks(3) {
        let group = chunk
            .iter()
            .fold(0u32, |group, byte| group << 8 | u32::from(*byte))
            << (8 * (3 - chunk.len()));
        for index in 0..4 {
            let digit = ALPHABET[(group >> (18 - 6 * index) & 63) as usize];
            text.push(if index <= chunk.len() { digit as char } else { '=' });
        }
    }
    text
}

pub async fn run(command: &str, work_dir: &Path, timeout: Duration, cancel: &Cancel) -> Result<Output> {
    let mut child = shell(command)
        .current_dir(work_dir)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .kill_on_drop(true)
        .spawn()
        .context("não foi possível iniciar o terminal")?;
    let pid = child.id();
    let output = Arc::new(Mutex::new(Vec::new()));
    let readers = (
        tokio::spawn(collect(child.stdout.take().expect("pipe"), Arc::clone(&output))),
        tokio::spawn(collect(child.stderr.take().expect("pipe"), Arc::clone(&output))),
    );
    let mut finish = std::pin::pin!(async move {
        _ = readers.0.await;
        _ = readers.1.await;
        child.wait().await
    });

    let mut timed_out = false;
    let status = tokio::select! {
        status = &mut finish => Some(status?),
        () = tokio::time::sleep(timeout) => { timed_out = true; None }
        () = cancel.wait() => None,
    };
    let status = match status {
        Some(status) => Some(status),
        None => {
            if let Some(pid) = pid {
                kill_tree(pid).await;
            }
            tokio::time::timeout(KILL_GRACE, finish).await.ok().transpose()?
        }
    };
    let bytes = output.lock().unwrap_or_else(PoisonError::into_inner);
    Ok(Output {
        text: String::from_utf8_lossy(&bytes).into_owned(),
        exit_code: status.and_then(|status| status.code()),
        timed_out,
    })
}

/// Junta as duas saídas linha a linha, para não misturar caracteres.
async fn collect(stream: impl AsyncRead + Unpin, output: Arc<Mutex<Vec<u8>>>) {
    let mut stream = BufReader::new(stream);
    let mut line = Vec::new();
    while matches!(stream.read_until(b'\n', &mut line).await, Ok(count) if count > 0) {
        let mut output = output.lock().unwrap_or_else(PoisonError::into_inner);
        if output.len() < MAX_CAPTURE {
            output.append(&mut line);
        }
        line.clear();
    }
}

/// Encerra um processo e os que ele abriu.
pub async fn kill_tree(pid: u32) {
    let mut kill = if cfg!(windows) {
        let mut kill = hidden("taskkill");
        kill.args(["/pid", &pid.to_string(), "/T", "/F"]);
        kill
    } else {
        let mut kill = hidden("kill");
        kill.args(["-9", &pid.to_string()]);
        kill
    };
    _ = kill
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .status()
        .await;
}

#[cfg(test)]
mod tests {
    use super::base64;

    #[test]
    fn encodes_base64_with_padding() {
        assert_eq!(
            ["", "f", "fo", "foo", "foob"].map(|text| base64(text.as_bytes())),
            ["", "Zg==", "Zm8=", "Zm9v", "Zm9vYg=="]
        );
        assert_eq!(base64(&[0xff, 0xfe, 0xfd]), "//79");
    }
}
