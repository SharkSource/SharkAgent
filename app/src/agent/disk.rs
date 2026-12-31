//! Gravação segura dos arquivos do app.

use std::ffi::OsString;
use std::fs::File;
use std::io::{Result, Write};
use std::path::{Path, PathBuf};
use std::time::Duration;

/// Quantas vezes insistir quando outro programa segura o arquivo, e o intervalo.
const TRIES: u32 = 8;
const PAUSE: Duration = Duration::from_millis(50);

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
    // Um antivírus ou outro programa pode estar lendo o arquivo neste instante.
    let mut tries = 0;
    loop {
        match std::fs::rename(&temporary, path) {
            Err(error) if tries < TRIES && matches!(error.raw_os_error(), Some(5 | 32)) => {
                tries += 1;
                std::thread::sleep(PAUSE);
            }
            done => return done,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn waits_for_who_is_reading() {
        use std::os::windows::fs::OpenOptionsExt;
        let file = std::env::temp_dir().join(format!("sharkagent-lido-{}.txt", std::process::id()));
        std::fs::write(&file, "antes").unwrap();
        // Sem permitir que o arquivo seja trocado, como faz quase todo programa.
        let reader = File::options().read(true).share_mode(1).open(&file).unwrap();
        let reading = std::thread::spawn(move || {
            std::thread::sleep(PAUSE);
            drop(reader);
        });
        replace(&file, "depois").unwrap();
        reading.join().unwrap();
        assert_eq!(std::fs::read_to_string(&file).unwrap(), "depois");
        std::fs::remove_file(file).unwrap();
    }
}
