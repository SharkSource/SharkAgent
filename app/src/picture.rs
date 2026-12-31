//! Busca uma imagem da internet que o usuário mandou carregar, para mostrá-la na conversa.

use crate::agent::{disk, http};
use crate::content::{Found, Kind};
use crate::viewer::web;
use anyhow::{Context, Result, bail};
use sha2::{Digest, Sha256};
use std::time::Duration;

const MAX: usize = 20_000_000;
const TIME: Duration = Duration::from_secs(30);

/// Baixa a imagem para a pasta do Visor. Espera a rede: só fora da thread da janela.
pub fn fetch(address: &str) -> Result<Found> {
    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()?;
    let bytes = runtime.block_on(async {
        // Este cliente não vai a outro site do que o que a tela mostrou.
        let request = http::client()?.get(address).timeout(TIME);
        let request = request
            .header("User-Agent", "SharkAgent")
            .header("Accept", "image/*");
        let mut response = request.send().await.map_err(http::network_error)?;
        if !response.status().is_success() {
            bail!("o site respondeu com o erro {}", response.status().as_u16());
        }
        let mut bytes = Vec::new();
        while let Some(part) = response.chunk().await.map_err(http::network_error)? {
            if bytes.len() + part.len() > MAX {
                bail!("a imagem é grande demais");
            }
            bytes.extend_from_slice(&part);
        }
        Ok(bytes)
    })?;
    let extension = extension(&bytes).context("o endereço não é de uma imagem conhecida")?;
    let sum = Sha256::digest(address);
    let folder: String = sum.iter().take(12).map(|byte| format!("{byte:02x}")).collect();
    let name = format!("{}.{extension}", name(address));
    let path = web::root().join("images").join(folder).join(name);
    let size = bytes.len() as u64;
    disk::replace(&path, bytes)?;
    Ok(Found {
        path: path.to_string_lossy().into_owned(),
        kind: Kind::Image,
        size,
        plays: false,
    })
}

/// O nome no fim do endereço, só com o que serve em qualquer arquivo do Windows.
fn name(address: &str) -> String {
    let path = address.split(['?', '#']).next().unwrap_or_default();
    let name = path.rsplit('/').next().unwrap_or_default();
    let stem = name.rsplit_once('.').map_or(name, |(stem, _)| stem);
    let safe = stem
        .chars()
        .filter(|c| c.is_ascii_alphanumeric() || "-_".contains(*c));
    let safe: String = safe.take(60).collect();
    // Alguns nomes, como "con" e "nul", são do Windows.
    if safe.len() > 4 {
        safe
    } else {
        format!("imagem{safe}")
    }
}

/// O formato pelo conteúdo: o que o site diz não importa.
fn extension(bytes: &[u8]) -> Option<&'static str> {
    let start = String::from_utf8_lossy(&bytes[..bytes.len().min(1000)]).to_lowercase();
    match bytes {
        [0x89, b'P', b'N', b'G', ..] => Some("png"),
        [0xff, 0xd8, 0xff, ..] => Some("jpg"),
        [b'G', b'I', b'F', b'8', ..] => Some("gif"),
        [b'B', b'M', ..] => Some("bmp"),
        [b'R', b'I', b'F', b'F', _, _, _, _, b'W', b'E', b'B', b'P', ..] => Some("webp"),
        [
            _,
            _,
            _,
            _,
            b'f',
            b't',
            b'y',
            b'p',
            b'a',
            b'v',
            b'i',
            b'f' | b's',
            ..,
        ] => Some("avif"),
        _ if start.contains("<svg") && !start.contains("<html") => Some("svg"),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_name_never_leaves_the_folder() {
        assert_eq!(name("https://x.dev/a/grafico-1.png?b=/c"), "grafico-1");
        assert_eq!(name("https://x.dev/..%5C..%5Cinicio.exe"), "5C5Cinicio");
        assert_eq!(name("https://x.dev/con.png"), "imagemcon");
        assert_eq!(name("https://x.dev/"), "imagem");
    }

    #[test]
    fn only_a_picture_is_accepted() {
        assert_eq!(extension(b"\x89PNG\r\n\x1a\n"), Some("png"));
        assert_eq!(extension(b"RIFF\0\0\0\0WEBPVP8 "), Some("webp"));
        assert_eq!(
            extension(b"<?xml version=\"1.0\"?><svg xmlns=\"x\">"),
            Some("svg")
        );
        assert_eq!(extension(b"<html><body><svg></svg>"), None);
        assert_eq!(extension(b"MZ\x90"), None);
        assert_eq!(extension(b""), None);
    }
}
