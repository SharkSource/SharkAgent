//! Resolve caminhos de arquivos e protege os que têm chaves.

use super::config::servers_file;
use super::disk::temporary;
use super::migration::backup;
use anyhow::{Context, Result, bail};
use std::ffi::OsString;
use std::io::ErrorKind;
use std::path::{Component, Path, PathBuf, Prefix};

/// O começo do nome dos arquivos do Claude Code com chaves, onde estiverem: há cópias deles.
const CLAUDE: [&str; 2] = [".claude.json", ".credentials.json"];

/// Os arquivos com chaves: o providers.json e o mcp.json das versões 1.x, ao lado dele, a cópia que
/// existe enquanto cada um é gravado, a que a 2.0 guardou, e os do Claude Code.
pub struct Protected([String; 5]);

impl Protected {
    pub fn new(providers: &Path) -> Result<Self> {
        let files = [providers.to_owned(), servers_file(providers)];
        let [providers, servers] = files.map(|file| canonical(&file));
        let (providers, servers) = (providers?, servers?);
        let copies = (temporary(&providers), temporary(&servers));
        let kept = backup(&providers).join(providers.file_name().unwrap_or_default());
        Ok(Self(
            [providers, servers, copies.0, copies.1, kept].map(|file| key(&file)),
        ))
    }

    /// `path` precisa vir de `canonical`.
    pub fn has(&self, path: &Path) -> bool {
        let target = key(path);
        let name = target.rsplit(['\\', '/']).next().unwrap_or_default();
        if CLAUDE.iter().any(|start| name.starts_with(start)) {
            return true;
        }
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

/// O caminho real de um arquivo que o app vai abrir; nunca o de um com chaves.
pub fn resolve(work_dir: &Path, input: &str, providers: &Path) -> Result<PathBuf> {
    let path = canonical(&absolute(work_dir, input)?)?;
    if Protected::new(providers)?.has(&path) {
        bail!("este arquivo de configuração contém chaves e não pode ser aberto aqui");
    }
    Ok(path)
}

/// O caminho real de um arquivo citado por outra pessoa ou pelo agente, sem nunca perguntar nada à
/// rede: os links do caminho são seguidos um a um, e um que leve para fora do computador encerra a
/// procura. Dentro de um projeto que já está na rede, vale o que estiver nele.
pub fn local(work_dir: &Path, input: &str) -> Option<PathBuf> {
    let mut path = absolute(work_dir, input).ok()?;
    let home = is_remote(work_dir).then_some(work_dir);
    for _ in 0..MAX_LINKS {
        if is_remote(&path) && !home.is_some_and(|home| path.starts_with(home)) {
            return None;
        }
        let Some((link, target)) = first_link(&path) else {
            return Some(path);
        };
        let rest = path.strip_prefix(&link).ok()?.to_owned();
        path = std::path::absolute(link.parent()?.join(without_prefix(target))).ok()?;
        if !rest.as_os_str().is_empty() {
            path.push(rest);
        }
    }
    None
}

const MAX_LINKS: usize = 32;

/// O primeiro link do caminho e para onde ele leva.
fn first_link(path: &Path) -> Option<(PathBuf, PathBuf)> {
    let mut steps: Vec<_> = path.ancestors().collect();
    steps.reverse();
    steps.into_iter().find_map(|step| {
        let about = std::fs::symlink_metadata(step).ok()?;
        let target = about.is_symlink().then(|| std::fs::read_link(step))?;
        Some((step.to_owned(), target.ok()?))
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

/// Se os dois textos são a mesma pasta.
pub fn same(a: &str, b: &str) -> bool {
    let plain = |path: &str| key(Path::new(&path.replace('/', "\\")));
    plain(a) == plain(b)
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

    #[test]
    fn only_the_text_tells_a_network_address() {
        for path in [
            r"\\192.0.2.1\pasta\a.txt",
            "//192.0.2.1/pasta/a.txt",
            r"\\?\UNC\192.0.2.1\pasta\a.txt",
            r"\\.\UNC\192.0.2.1\pasta\a.txt",
        ] {
            assert!(is_remote(Path::new(path)), "{path}");
        }
        assert!(!is_remote(Path::new("a.txt")) && !is_remote(Path::new(r"C:\a.txt")));
    }

    #[test]
    fn follows_links_only_inside_this_computer() {
        let folder = std::env::temp_dir().join(format!("sharkagent-links-{}", std::process::id()));
        std::fs::create_dir_all(folder.join("real")).unwrap();
        std::fs::write(folder.join("real").join("a.txt"), "a").unwrap();
        let junction = |name: &str, target: &str| {
            let link = folder.join(name);
            let made = std::process::Command::new("cmd")
                .args(["/c", "mklink", "/j"])
                .args([link.as_path(), Path::new(target)])
                .output();
            assert!(made.unwrap().status.success(), "{name}");
        };
        junction("perto", folder.join("real").to_str().unwrap());
        let real = local(&folder, "perto/a.txt").unwrap();
        assert_eq!(key(&real), key(&folder.join("real").join("a.txt")));
        assert_eq!(local(&folder, r"\\192.0.2.1\pasta\a.txt"), None);
        assert_eq!(local(&folder, "a.txt:oculto"), None);
        std::fs::remove_dir(folder.join("perto")).unwrap();
        std::fs::remove_dir_all(folder).unwrap();
    }

    #[test]
    fn the_keys_are_protected_by_any_name() {
        let protected = Protected::new(Path::new(r"C:\dados\SharkAgent\providers.json")).unwrap();
        for path in [
            r"C:\Dados\sharkagent\PROVIDERS.json",
            r"C:\dados\SharkAgent\mcp.json",
            r"C:\dados\SharkAgent\backup-1.x\providers.json",
            r"C:\dados\SharkAgent\mcp.json.tmp",
            r"C:\Users\a\.claude.json",
            r"C:\Users\a\.claude\backups\.claude.json.backup.1",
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
