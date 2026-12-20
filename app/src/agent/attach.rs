//! Arquivos anexados a uma mensagem. Imagens vão como imagens e textos vão junto da
//! mensagem; os demais são só citados, e o agente os abre com as ferramentas dele.

use super::paths::resolve;
use super::secrets::redact;
use anyhow::{Context, Result, ensure};
use serde::{Deserialize, Serialize};
use std::fs::File;
use std::io::Read;
use std::path::{Path, PathBuf};

/// Soma dos textos de uma mensagem; o que passar disso é só citado.
const MAX_TEXT: u64 = 200_000;
/// Em base64 chega a 5 MB, o menor limite entre os provedores.
const MAX_IMAGE: u64 = 3_750_000;

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Image {
    pub media_type: String,
    /// Conteúdo em base64.
    pub data: String,
}

impl Image {
    pub fn url(&self) -> String {
        format!("data:{};base64,{}", self.media_type, self.data)
    }
}

#[derive(Debug, Default)]
pub struct Attachments {
    /// O que acrescentar ao texto da mensagem; vazio se não há anexos.
    pub text: String,
    pub images: Vec<Image>,
}

struct Found {
    path: PathBuf,
    size: u64,
    /// `None` se não for uma imagem que os provedores aceitem.
    image: Option<&'static str>,
}

/// Confere se o arquivo pode ser anexado. O providers.json (`protected`) e o
/// mcp.json nunca podem.
pub fn check(file: &str, protected: &Path) -> Result<()> {
    find(file, protected).map(|_| ())
}

fn find(file: &str, protected: &Path) -> Result<Found> {
    let path = resolve(Path::new("."), file, protected)?.path;
    let open = || -> std::io::Result<(u64, Vec<u8>)> {
        let mut start = Vec::new();
        let opened = File::open(&path)?;
        let size = opened.metadata()?.len();
        opened.take(12).read_to_end(&mut start)?;
        Ok((size, start))
    };
    let (size, start) = open().with_context(|| format!("não foi possível ler {}", path.display()))?;
    let image = image_type(&start);
    ensure!(
        image.is_none() || size <= MAX_IMAGE,
        "a imagem {} passa do limite de 3,7 MB",
        path.display()
    );
    Ok(Found { path, size, image })
}

pub fn load(files: &[String], protected: &Path) -> Result<Attachments> {
    let mut loaded = Attachments::default();
    let mut room = MAX_TEXT;
    let mut parts = Vec::new();
    for file in files {
        let Found { path, size, image } = find(file, protected)?;
        let name = path.display();
        let read = || std::fs::read(&path).with_context(|| format!("não foi possível ler {name}"));
        if let Some(media_type) = image {
            loaded.images.push(Image {
                media_type: media_type.to_owned(),
                data: base64(&read()?),
            });
            parts.push(format!("<imagem caminho=\"{name}\" />"));
            continue;
        }
        let text = if size <= room { as_text(read()?) } else { None };
        parts.push(match text {
            Some(text) => {
                room -= size;
                format!("<arquivo caminho=\"{name}\">\n{}\n</arquivo>", redact(&text))
            }
            None => format!("<arquivo caminho=\"{name}\" />"),
        });
    }
    if !parts.is_empty() {
        loaded.text = format!(
            "Arquivos anexados pelo usuário (abra com as ferramentas os que vierem sem conteúdo):\n\n{}",
            parts.join("\n\n")
        );
    }
    Ok(loaded)
}

fn as_text(bytes: Vec<u8>) -> Option<String> {
    let text = String::from_utf8(bytes).ok()?;
    (!text.contains('\0')).then(|| text.trim_start_matches('\u{FEFF}').to_owned())
}

/// Pelo conteúdo: a extensão pode não dizer a verdade.
fn image_type(start: &[u8]) -> Option<&'static str> {
    match start {
        [0x89, b'P', b'N', b'G', ..] => Some("image/png"),
        [0xff, 0xd8, 0xff, ..] => Some("image/jpeg"),
        [b'G', b'I', b'F', b'8', ..] => Some("image/gif"),
        [b'R', b'I', b'F', b'F', _, _, _, _, b'W', b'E', b'B', b'P', ..] => Some("image/webp"),
        _ => None,
    }
}

fn base64(bytes: &[u8]) -> String {
    const DIGITS: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let mut text = String::with_capacity(bytes.len().div_ceil(3) * 4);
    for group in bytes.chunks(3) {
        let byte = |index: usize| u32::from(group.get(index).copied().unwrap_or(0));
        let bits = byte(0) << 16 | byte(1) << 8 | byte(2);
        for digit in 0..4 {
            text.push(if digit <= group.len() {
                char::from(DIGITS[(bits >> (18 - 6 * digit)) as usize & 63])
            } else {
                '='
            });
        }
    }
    text
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn encodes_base64() {
        // Exemplos da RFC 4648.
        for (bytes, expected) in [
            ("", ""),
            ("f", "Zg=="),
            ("fo", "Zm8="),
            ("foo", "Zm9v"),
            ("foob", "Zm9vYg=="),
            ("foobar", "Zm9vYmFy"),
        ] {
            assert_eq!(base64(bytes.as_bytes()), expected);
        }
        assert_eq!(base64(&[0xfb, 0xff]), "+/8=");
    }
}
