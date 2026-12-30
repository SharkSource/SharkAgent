//! Resolve os caminhos pedidos pelo modelo e diz se estão na pasta de trabalho.

use super::config::servers_file;
use super::disk::temporary;
use anyhow::{Context, Result, bail};
use std::ffi::OsString;
use std::io::ErrorKind;
use std::path::{Component, Path, PathBuf, Prefix};

pub struct Resolved {
    pub path: PathBuf,
    /// Fora da pasta de trabalho: até a leitura exige permissão.
    pub outside: bool,
}

/// Os arquivos com chaves: o providers.json e o mcp.json, ao lado dele, e a cópia que existe
/// enquanto cada um é gravado.
pub struct Protected([String; 4]);

impl Protected {
    pub fn new(providers: &Path) -> Result<Self> {
        let files = [providers.to_owned(), servers_file(providers)];
        let [providers, servers] = files.map(|file| canonical(&file));
        let (providers, servers) = (providers?, servers?);
        let copies = (temporary(&providers), temporary(&servers));
        Ok(Self(
            [providers, servers, copies.0, copies.1].map(|file| key(&file)),
        ))
    }

    /// `path` precisa vir de `canonical`.
    pub fn has(&self, path: &Path) -> bool {
        let target = key(path);
        // Pela rede, o mesmo arquivo tem outro começo, ex.: `\\localhost\C$\...`.
        let tail = |file: &str| {
            let start = file.rmatch_indices(['\\', '/']).nth(1);
            start.is_some_and(|(at, _)| target.ends_with(&file[at..]))
        };
        self.0
            .iter()
            .any(|file| *file == target || is_remote(path) && tail(file))
    }
}

/// O caminho sai deste computador. Basta perguntar se um arquivo de rede existe para o Windows
/// entregar ao servidor o nome e a senha cifrada do usuário; por isso se decide pelo texto.
pub fn is_remote(path: &Path) -> bool {
    match path.components().next() {
        Some(Component::Prefix(prefix)) => {
            !matches!(prefix.kind(), Prefix::Disk(_) | Prefix::VerbatimDisk(_))
        }
        _ => false,
    }
}

fn is_inside(root: &Path, path: &Path) -> bool {
    let (root, path) = (key(root), key(path));
    path.strip_prefix(&root)
        .is_some_and(|rest| rest.is_empty() || rest.starts_with(['\\', '/']))
}

/// O acesso exige permissão? Não toca na rede para descobrir.
pub fn needs_permission(work_dir: &Path, input: &str, providers: &Path) -> Result<bool> {
    let absolute = absolute(work_dir, input)?;
    if is_remote(&absolute) && !is_inside(&std::path::absolute(work_dir)?, &absolute) {
        return Ok(true);
    }
    Ok(resolve(work_dir, input, providers)?.outside)
}

fn absolute(work_dir: &Path, input: &str) -> Result<PathBuf> {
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
    Ok(absolute)
}

/// Só depois da permissão, quando `needs_permission` pedir uma.
pub fn resolve(work_dir: &Path, input: &str, providers: &Path) -> Result<Resolved> {
    let path = canonical(&absolute(work_dir, input)?)?;
    if Protected::new(providers)?.has(&path) {
        bail!("o arquivo de configuração do SharkAgent contém chaves e não pode ser acessado");
    }
    let outside = !is_inside(&canonical(work_dir)?, &path);
    Ok(Resolved { path, outside })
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

#[cfg(all(test, windows))]
mod tests {
    use super::*;
    use std::time::{Duration, Instant};

    #[test]
    fn a_network_address_asks_before_it_is_touched() {
        let work_dir = std::env::temp_dir();
        let providers = work_dir.join("SharkAgent").join("providers.json");
        let started = Instant::now();
        // Endereço reservado a exemplos: ninguém responde, e procurá-lo levaria segundos.
        for input in [
            r"\\192.0.2.1\pasta\a.txt",
            "//192.0.2.1/pasta/a.txt",
            r"\\?\UNC\192.0.2.1\pasta\a.txt",
            r"\\.\UNC\192.0.2.1\pasta\a.txt",
        ] {
            assert!(needs_permission(&work_dir, input, &providers).unwrap(), "{input}");
        }
        assert!(started.elapsed() < Duration::from_secs(1), "tocou na rede");
        assert!(!needs_permission(&work_dir, "a.txt", &providers).unwrap());
        assert!(needs_permission(&work_dir, r"C:\Windows\win.ini", &providers).unwrap());
    }

    #[test]
    fn the_keys_are_protected_by_any_name() {
        let protected = Protected::new(Path::new(r"C:\dados\SharkAgent\providers.json")).unwrap();
        for path in [
            r"C:\Dados\sharkagent\PROVIDERS.json",
            r"C:\dados\SharkAgent\mcp.json",
            r"C:\dados\SharkAgent\mcp.json.tmp",
            r"\\localhost\C$\dados\SharkAgent\providers.json",
        ] {
            assert!(protected.has(Path::new(path)), "{path}");
        }
        for path in [
            r"C:\proj\providers.json",
            r"\\servidor\proj\providers.json",
            r"C:\dados\SharkAgent\settings.json",
        ] {
            assert!(!protected.has(Path::new(path)), "{path}");
        }
    }
}
