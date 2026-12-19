//! Diagnóstico do agente. Nunca contém chaves: todo texto passa por `redact`.

use super::secrets::redact;
use std::fs::File;
use std::io::Write;
use std::path::Path;
use std::sync::{Mutex, OnceLock, PoisonError};

static FILE: OnceLock<Mutex<File>> = OnceLock::new();

/// Passa a gravar em um arquivo, refeito a cada execução. Sem isto, vai para o
/// stderr, que não existe quando o app não tem console.
pub fn to_file(path: &Path) -> std::io::Result<()> {
    if let Some(folder) = path.parent() {
        std::fs::create_dir_all(folder)?;
    }
    _ = FILE.set(Mutex::new(File::create(path)?));
    Ok(())
}

pub fn log(text: impl AsRef<str>) {
    let line = redact(text.as_ref());
    match FILE.get() {
        Some(file) => _ = writeln!(file.lock().unwrap_or_else(PoisonError::into_inner), "{line}"),
        None => eprintln!("[agente] {line}"),
    }
}
