//! Peças para abrir outros programas, sempre sem janela.

use std::path::{Path, PathBuf};
use tokio::io::{AsyncBufRead, AsyncBufReadExt};
use tokio::process::Command;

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
