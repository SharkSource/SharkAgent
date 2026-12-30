//! Execução de comandos, sempre sem janela e com a árvore de processos sob controle.

use super::adapter::Cancel;
use super::tree::Tree;
use anyhow::{Context, Result};
use std::collections::VecDeque;
use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::sync::{Arc, Mutex, PoisonError};
use std::time::Duration;
use tokio::io::{AsyncBufRead, AsyncBufReadExt, AsyncRead, AsyncReadExt, BufReader};
use tokio::process::Command;

/// Bytes guardados do começo e, outro tanto, do fim da saída: é no fim que ficam os erros.
const KEPT: usize = 500_000;
/// Uma linha maior que isto é guardada em partes.
const MAX_LINE: usize = 64 * 1024;
/// Quanto esperar a saída fechar depois de encerrar os processos.
const KILL_GRACE: Duration = Duration::from_secs(3);

pub const NAME: &str = if cfg!(windows) {
    "Windows PowerShell 5.1"
} else {
    "sh"
};

pub struct Output {
    pub text: String,
    /// Bytes do meio da saída que não estão em `text`.
    pub omitted: usize,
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
    let tree = Tree::of(&child);
    let output = Arc::new(Mutex::new(Capture::default()));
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
        Some(status) => {
            tree.release();
            Some(status)
        }
        None => {
            tree.kill();
            tokio::time::timeout(KILL_GRACE, finish).await.ok().transpose()?
        }
    };
    let output = std::mem::take(&mut *output.lock().unwrap_or_else(PoisonError::into_inner));
    Ok(Output {
        omitted: output.omitted,
        text: output.text(),
        exit_code: status.and_then(|status| status.code()),
        timed_out,
    })
}

/// Junta as duas saídas linha a linha, para não misturar caracteres.
async fn collect(stream: impl AsyncRead + Unpin, output: Arc<Mutex<Capture>>) {
    let mut stream = BufReader::new(stream);
    let mut line = Vec::new();
    loop {
        let mut part = (&mut stream).take(MAX_LINE as u64);
        if !matches!(part.read_until(b'\n', &mut line).await, Ok(count) if count > 0) {
            return;
        }
        let mut output = output.lock().unwrap_or_else(PoisonError::into_inner);
        output.add(&line);
        line.clear();
    }
}

/// O começo e o fim de uma saída que pode não caber na memória.
#[derive(Default)]
struct Capture {
    start: Vec<u8>,
    end: VecDeque<u8>,
    omitted: usize,
}

impl Capture {
    fn add(&mut self, bytes: &[u8]) {
        let room = KEPT - self.start.len();
        // Depois da primeira parte que não couber, tudo vai para o fim, na ordem.
        let (start, end) = bytes.split_at(if self.end.is_empty() {
            room.min(bytes.len())
        } else {
            0
        });
        self.start.extend_from_slice(start);
        self.end.extend(end);
        let extra = self.end.len().saturating_sub(KEPT);
        self.end.drain(..extra);
        self.omitted += extra;
    }

    fn text(mut self) -> String {
        self.start.extend(self.end);
        String::from_utf8_lossy(&self.start).into_owned()
    }
}

/// A próxima linha, ou nada no fim. O que não for UTF-8 é trocado, e não encerra a leitura.
pub async fn next_line(stream: &mut (impl AsyncBufRead + Unpin)) -> Option<String> {
    let mut line = Vec::new();
    match stream.read_until(b'\n', &mut line).await {
        Ok(count) if count > 0 => Some(String::from_utf8_lossy(&line).trim_end().to_owned()),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn long_output_keeps_the_start_and_the_end() {
        let mut capture = Capture::default();
        capture.add(b"inicio\n");
        for _ in 0..40 {
            capture.add(&[b'x'; MAX_LINE]);
        }
        capture.add("\nerro: não compilou".as_bytes());
        let total = 7 + 40 * MAX_LINE + "\nerro: não compilou".len();
        let omitted = capture.omitted;
        let text = capture.text();
        assert!(text.starts_with("inicio\nx"));
        assert!(text.ends_with("\nerro: não compilou"));
        assert_eq!(text.len() + omitted, total);
        assert!(text.len() <= 2 * KEPT);
    }

    #[tokio::test]
    async fn text_in_another_encoding_does_not_stop_the_reading() {
        let mut stream: &[u8] = b"a\xE7\xE3o\r\nfim";
        assert_eq!(
            next_line(&mut stream).await.as_deref(),
            Some("a\u{FFFD}\u{FFFD}o")
        );
        assert_eq!(next_line(&mut stream).await.as_deref(), Some("fim"));
        assert_eq!(next_line(&mut stream).await, None);
    }

    /// O neto continua vivo se só o filho for encerrado.
    #[cfg(windows)]
    #[tokio::test]
    async fn stopping_reaches_the_grandchildren() {
        let folder = std::env::temp_dir().join(format!("sharkagent-arvore-{}", std::process::id()));
        std::fs::create_dir_all(&folder).unwrap();
        let command = "Start-Process -WindowStyle Hidden powershell.exe -ArgumentList '-NoProfile','-Command','while (1) { Add-Content vivo.txt 1; Start-Sleep -Milliseconds 50 }'; Start-Sleep 60";
        let (stop, cancel) = Cancel::new();
        let alive = folder.join("vivo.txt");
        let size = || std::fs::metadata(&alive).map_or(0, |data| data.len());
        let running = run(command, &folder, Duration::from_secs(60), &cancel);
        let stopping = async {
            while size() == 0 {
                tokio::time::sleep(Duration::from_millis(50)).await;
            }
            stop.send_replace(true);
        };
        let (output, ()) = tokio::join!(running, stopping);
        assert!(!output.unwrap().timed_out);
        tokio::time::sleep(Duration::from_millis(300)).await;
        let before = size();
        tokio::time::sleep(Duration::from_millis(500)).await;
        assert_eq!(size(), before, "o neto continuou trabalhando");
        std::fs::remove_dir_all(&folder).unwrap();
    }

    #[test]
    fn encodes_base64_with_padding() {
        // Exemplos da RFC 4648.
        assert_eq!(
            ["", "f", "fo", "foo", "foob", "foobar"].map(|text| base64(text.as_bytes())),
            ["", "Zg==", "Zm8=", "Zm9v", "Zm9vYg==", "Zm9vYmFy"]
        );
        assert_eq!(
            [base64(&[0xff, 0xfe, 0xfd]), base64(&[0xfb, 0xff])],
            ["//79", "+/8="]
        );
    }
}
