//! Gravação segura dos arquivos do app.

use std::ffi::OsString;
use std::fs::File;
use std::io::{Result, Write};
use std::path::{Path, PathBuf};

/// Onde fica a cópia enquanto é gravada.
pub fn temporary(path: &Path) -> PathBuf {
    let mut name = path.file_name().map(OsString::from).unwrap_or_default();
    name.push(".tmp");
    path.with_file_name(name)
}

/// Grava ao lado e renomeia: uma queda no meio deixa o arquivo de antes, e não metade do novo.
pub fn replace(path: &Path, content: impl AsRef<[u8]>) -> Result<()> {
    if let Some(folder) = path.parent() {
        std::fs::create_dir_all(folder)?;
    }
    let temporary = temporary(path);
    let mut file = File::create(&temporary)?;
    file.write_all(content.as_ref())?;
    // Sem isto, o Windows pode trocar o nome antes de o conteúdo chegar ao disco.
    file.sync_all()?;
    drop(file);
    std::fs::rename(&temporary, path)
}
