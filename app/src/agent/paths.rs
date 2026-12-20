//! Resolve os caminhos pedidos pelo modelo e diz se estão na pasta de trabalho.

use super::config::servers_file;
use anyhow::{Context, Result, bail};
use std::ffi::OsString;
use std::io::ErrorKind;
use std::path::{Component, Path, PathBuf};

pub struct Resolved {
    pub path: PathBuf,
    /// Fora da pasta de trabalho: até a leitura exige permissão.
    pub outside: bool,
}

/// Os arquivos com chaves, na forma de `key`: o providers.json e o mcp.json, ao lado dele.
pub fn protected(providers: &Path) -> Result<[String; 2]> {
    let files = [canonical(providers)?, canonical(&servers_file(providers))?];
    Ok(files.map(|file| key(&file)))
}

pub fn resolve(work_dir: &Path, input: &str, providers: &Path) -> Result<Resolved> {
    let absolute = std::path::absolute(work_dir.join(input))?;
    let suspicious = absolute.components().any(|part| match part {
        // "arquivo::$DATA" abre o mesmo arquivo por outro nome e burlaria as checagens.
        Component::Normal(name) => cfg!(windows) && name.to_string_lossy().contains(':'),
        Component::ParentDir => true,
        _ => false,
    });
    if suspicious {
        bail!("caminho inválido: {input}");
    }
    let path = canonical(&absolute)?;
    if protected(providers)?.contains(&key(&path)) {
        bail!("o arquivo de configuração do SharkAgent contém chaves e não pode ser acessado");
    }
    let (root, target) = (key(&canonical(work_dir)?), key(&path));
    let inside = target
        .strip_prefix(&root)
        .is_some_and(|rest| rest.is_empty() || rest.starts_with(['\\', '/']));
    Ok(Resolved {
        path,
        outside: !inside,
    })
}

/// Caminho real, resolvendo links mesmo quando o final ainda não existe.
pub fn canonical(path: &Path) -> Result<PathBuf> {
    let mut missing: Vec<OsString> = Vec::new();
    let mut current = path.to_path_buf();
    loop {
        match std::fs::canonicalize(&current) {
            Ok(mut real) => {
                real = without_prefix(real);
                real.extend(missing.iter().rev());
                return Ok(real);
            }
            Err(error) if error.kind() == ErrorKind::NotFound => {
                let name = current.file_name().map(OsString::from);
                let (Some(name), true) = (name, current.pop()) else {
                    return Err(error).context(format!("caminho não encontrado: {}", path.display()));
                };
                missing.push(name);
            }
            Err(error) => return Err(error).context(format!("caminho inacessível: {}", path.display())),
        }
    }
}

/// O `canonicalize` do Windows devolve `\\?\C:\...`, que muitos programas não entendem.
fn without_prefix(path: PathBuf) -> PathBuf {
    let text = path.to_string_lossy();
    if let Some(share) = text.strip_prefix(r"\\?\UNC\") {
        return PathBuf::from(format!(r"\\{share}"));
    }
    match text.strip_prefix(r"\\?\") {
        Some(rest) if rest.as_bytes().get(1) == Some(&b':') => PathBuf::from(rest),
        _ => path,
    }
}

/// Forma de comparação: o Windows não diferencia maiúsculas.
pub fn key(path: &Path) -> String {
    let text = path.to_string_lossy();
    let text = text.trim_end_matches(['\\', '/']);
    if cfg!(windows) {
        text.to_lowercase()
    } else {
        text.to_owned()
    }
}
