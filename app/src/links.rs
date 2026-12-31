//! Endereços clicáveis: os dos sites e os dos arquivos citados, que ganham um só do app. Quem os
//! abre é a janela, avisada por aqui, porque um link no meio de um texto não tem outro caminho.

use crate::viewer::Shown;
use std::cell::RefCell;

/// Só o app entende; se chegasse ao Windows, nada abriria.
const FILE: &str = "sharkagent:";

/// O que foi clicado.
#[derive(Debug, Clone, PartialEq)]
pub enum Target {
    /// De um site ou feito por `file`.
    Address(String),
    /// Um trecho da própria conversa.
    Content(Shown),
}

type Listener = Box<dyn Fn(Target)>;

thread_local!(static LISTENER: RefCell<Option<Listener>> = const { RefCell::new(None) });

/// Quem recebe os cliques. Só na thread da janela, como `open` e `show`.
pub fn listen(listener: impl Fn(Target) + 'static) {
    LISTENER.replace(Some(Box::new(listener)));
}

pub fn open(address: &str) {
    tell(Target::Address(address.to_owned()));
}

pub fn show(content: Shown) {
    tell(Target::Content(content));
}

fn tell(target: Target) {
    LISTENER.with_borrow(|listener| {
        if let Some(listener) = listener {
            listener(target);
        }
    });
}

/// O endereço de um arquivo, com a linha citada.
pub fn file(path: &str, line: Option<u32>) -> String {
    let line = line.map(|line| format!("#{line}")).unwrap_or_default();
    format!("{FILE}{}{line}", encode(path))
}

/// O arquivo e a linha de um endereço feito por `file`.
pub fn read_file(address: &str) -> Option<(String, Option<u32>)> {
    let rest = address.strip_prefix(FILE)?;
    let (path, line) = rest.split_once('#').unwrap_or((rest, ""));
    Some((decode(path), line.parse().ok()))
}

/// Troca por `%XX` tudo o que não for letra sem acento, número ou `-._~`.
pub fn encode(text: &str) -> String {
    let mut encoded = String::with_capacity(text.len());
    for byte in text.bytes() {
        if byte.is_ascii_alphanumeric() || b"-._~".contains(&byte) {
            encoded.push(char::from(byte));
        } else {
            encoded.push_str(&format!("%{byte:02X}"));
        }
    }
    encoded
}

pub fn decode(text: &str) -> String {
    let bytes = text.as_bytes();
    let mut decoded = Vec::with_capacity(bytes.len());
    let mut at = 0;
    while at < bytes.len() {
        let code = text
            .get(at + 1..at + 3)
            .filter(|code| bytes[at] == b'%' && code.bytes().all(|digit| digit.is_ascii_hexdigit()))
            .and_then(|code| u8::from_str_radix(code, 16).ok());
        decoded.push(code.unwrap_or(bytes[at]));
        at += if code.is_some() { 3 } else { 1 };
    }
    String::from_utf8_lossy(&decoded).into_owned()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_file_survives_the_address() {
        for (path, line) in [(r"C:\loja\Relatório 100% #1.pdf", None), ("src/a.rs", Some(42))] {
            assert_eq!(read_file(&file(path, line)), Some((path.to_owned(), line)));
        }
        assert_eq!(read_file("https://x.dev"), None);
        assert_eq!(decode("50%"), "50%");
        assert_eq!(decode("%zz%é"), "%zz%é");
    }
}
