//! As conversas abertas em um terminal: quais são, e como abrir uma lá. Escrever na mesma conversa
//! nos dois lugares a dividiria em duas.

use super::claude;
use super::config::Paths;
use anyhow::{Context, Result};
use serde_json::Value;
use std::collections::BTreeSet;
use std::path::Path;
use std::process::Child;

/// As conversas com um Claude Code aberto por fora do app. Ele anota cada processo em um arquivo,
/// na pasta `sessions`. Isso não tem documentação: se mudar, nenhuma aparece como aberta.
pub fn running(claude: &Path) -> BTreeSet<String> {
    let files = std::fs::read_dir(claude.join("sessions"));
    let files = files.into_iter().flatten().flatten().map(|entry| entry.path());
    let files = files.filter(|file| file.extension().is_some_and(|end| end == "json"));
    let session = |file| {
        let note: Value = serde_json::from_slice(&std::fs::read(file).ok()?).ok()?;
        // As que um programa abriu pelo SDK, como este app, não são de um terminal.
        let by_program = note["entrypoint"].as_str()?.starts_with("sdk-");
        let started = note["startedAt"].as_f64()? as u64;
        let alive = !by_program && is_alive(note["pid"].as_u64()? as u32, started);
        alive.then(|| note["sessionId"].as_str().map(str::to_owned))?
    };
    files.filter_map(session).collect()
}

/// Se o processo ainda existe. Um que nasceu depois da anotação só herdou o número.
#[cfg(windows)]
fn is_alive(pid: u32, noted_at: u64) -> bool {
    use windows::Win32::Foundation::{CloseHandle, FILETIME, WAIT_TIMEOUT};
    use windows::Win32::System::Threading::{
        GetProcessTimes, OpenProcess, PROCESS_QUERY_LIMITED_INFORMATION, PROCESS_SYNCHRONIZE,
        WaitForSingleObject,
    };
    /// De 1601, como conta o Windows, a 1970, em milissegundos.
    const EPOCH: u64 = 11_644_473_600_000;
    let access = PROCESS_QUERY_LIMITED_INFORMATION | PROCESS_SYNCHRONIZE;
    // SAFETY: o processo é aberto só para leitura e fechado no fim; os horários são locais.
    unsafe {
        let Ok(process) = OpenProcess(access, false, pid) else {
            return false;
        };
        let [mut created, mut exited, mut kernel, mut user] = [FILETIME::default(); 4];
        let times = GetProcessTimes(process, &mut created, &mut exited, &mut kernel, &mut user);
        let running = WaitForSingleObject(process, 0) == WAIT_TIMEOUT;
        _ = CloseHandle(process);
        let created = (u64::from(created.dwHighDateTime) << 32 | u64::from(created.dwLowDateTime)) / 10_000;
        running && times.is_ok() && created <= noted_at + EPOCH
    }
}

#[cfg(not(windows))]
fn is_alive(pid: u32, _: u64) -> bool {
    Path::new("/proc").join(pid.to_string()).exists()
}

/// Abre a conversa no Claude Code, em uma janela de terminal que continua se o app fechar.
pub fn open(paths: &Paths, work_dir: &Path, session_id: &str) -> Result<Child> {
    let mut command = std::process::Command::new(claude::program(paths)?);
    command
        .args(["--resume", session_id])
        .current_dir(work_dir)
        .env_remove("CLAUDECODE")
        .env_remove("CLAUDE_CODE_ENTRYPOINT");
    #[cfg(windows)]
    std::os::windows::process::CommandExt::creation_flags(&mut command, 0x10); // CREATE_NEW_CONSOLE
    command.spawn().context("não foi possível abrir o terminal")
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn only_a_living_terminal_counts() {
        let folder = std::env::temp_dir().join(format!("sharkagent-{}", super::super::events::uuid()));
        let notes = folder.join("sessions");
        std::fs::create_dir_all(&notes).unwrap();
        let now = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH);
        let now = now.unwrap().as_millis() as u64;
        let own = std::process::id();
        for (name, pid, entry, started) in [
            ("aberta", own, "cli", now),
            ("programa", own, "sdk-ts", now),
            ("numero-herdado", own, "cli", 1),
            ("fechada", u32::MAX - 1, "cli", now),
        ] {
            let note = json!({ "pid": pid, "sessionId": name, "entrypoint": entry, "startedAt": started });
            std::fs::write(notes.join(format!("{name}.json")), note.to_string()).unwrap();
        }
        std::fs::write(notes.join("ruim.json"), "{").unwrap();
        assert_eq!(running(&folder), BTreeSet::from(["aberta".to_owned()]));
        std::fs::remove_dir_all(&folder).unwrap();
    }
}
