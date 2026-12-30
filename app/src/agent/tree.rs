//! Um processo filho e tudo o que ele abrir, para encerrar de uma vez.

use tokio::process::Child;

/// No Windows, um Job Object: quem está nele não escapa quando o processo do meio termina, o
/// que aconteceria procurando os filhos um a um. Descartar a árvore a encerra.
pub struct Tree {
    #[cfg(windows)]
    job: windows::Job,
    #[cfg(not(windows))]
    pid: Option<u32>,
    released: bool,
}

impl Tree {
    /// Chame logo depois de abrir o processo: o que ele tiver aberto antes fica de fora.
    pub fn of(child: &Child) -> Self {
        Self {
            #[cfg(windows)]
            job: windows::Job::with(child),
            #[cfg(not(windows))]
            pid: child.id(),
            released: false,
        }
    }

    pub fn kill(&self) {
        #[cfg(windows)]
        self.job.terminate();
        #[cfg(not(windows))]
        if let Some(pid) = self.pid {
            _ = std::process::Command::new("kill")
                .args(["-9", &pid.to_string()])
                .status();
        }
    }

    /// O processo terminou por conta própria; o que ele deixou aberto, como um servidor ou um
    /// programa, continua.
    pub fn release(mut self) {
        #[cfg(windows)]
        self.job.limit(windows::BREAKAWAY_OK);
        self.released = true;
    }
}

impl Drop for Tree {
    fn drop(&mut self) {
        if !self.released {
            self.kill();
        }
    }
}

#[cfg(windows)]
mod windows {
    use crate::agent::log::log;
    use std::ffi::c_void;
    use std::os::windows::io::{AsRawHandle, FromRawHandle, OwnedHandle, RawHandle};
    use std::ptr::null;
    use tokio::process::Child;

    const EXTENDED_LIMITS: i32 = 9;
    /// Alguns programas, como os navegadores, exigem poder sair do grupo de quem os abriu.
    pub const BREAKAWAY_OK: u32 = 0x800;
    /// Se o app cair, o Windows fecha o grupo e encerra quem está nele.
    const KILL_ON_CLOSE: u32 = 0x2000;

    /// `JOBOBJECT_EXTENDED_LIMIT_INFORMATION`.
    #[derive(Default)]
    #[repr(C)]
    struct Limits {
        times: [i64; 2],
        flags: u32,
        working_set: [usize; 2],
        processes: u32,
        affinity: usize,
        classes: [u32; 2],
        io: [u64; 6],
        memory: [usize; 4],
    }

    #[link(name = "kernel32")]
    unsafe extern "system" {
        fn CreateJobObjectW(security: *const c_void, name: *const u16) -> RawHandle;
        fn SetInformationJobObject(job: RawHandle, class: i32, data: *const c_void, size: u32) -> i32;
        fn AssignProcessToJobObject(job: RawHandle, process: RawHandle) -> i32;
        fn TerminateJobObject(job: RawHandle, code: u32) -> i32;
    }

    /// Vazio se o processo já terminou ou o Windows recusou.
    pub struct Job(Option<OwnedHandle>);

    impl Job {
        pub fn with(child: &Child) -> Self {
            let job = child.raw_handle().and_then(|process| {
                // SAFETY: `process` vale enquanto `child` existir, e o grupo criado passa a ter
                // um só dono.
                unsafe {
                    let job = CreateJobObjectW(null(), null());
                    if job.is_null() {
                        return None;
                    }
                    let job = OwnedHandle::from_raw_handle(job);
                    (AssignProcessToJobObject(job.as_raw_handle(), process) != 0).then_some(job)
                }
            });
            if job.is_none() {
                log("um processo ficou fora do grupo e só ele será encerrado");
            }
            let job = Self(job);
            job.limit(BREAKAWAY_OK | KILL_ON_CLOSE);
            job
        }

        pub fn limit(&self, flags: u32) {
            let limits = Limits {
                flags,
                ..Limits::default()
            };
            let (data, size) = (std::ptr::from_ref(&limits).cast(), size_of::<Limits>() as u32);
            if let Some(job) = &self.0 {
                // SAFETY: `limits` tem o formato e o tamanho que a classe pede.
                unsafe { SetInformationJobObject(job.as_raw_handle(), EXTENDED_LIMITS, data, size) };
            }
        }

        pub fn terminate(&self) {
            if let Some(job) = &self.0 {
                // SAFETY: o grupo está aberto enquanto `self` existir.
                unsafe { TerminateJobObject(job.as_raw_handle(), 1) };
            }
        }
    }

    #[cfg(target_pointer_width = "64")]
    const _: () = assert!(size_of::<Limits>() == 144);

    #[cfg(test)]
    mod tests {
        use super::super::Tree;
        use super::*;
        use std::time::Duration;

        fn sleeper() -> Child {
            let mut command = crate::agent::shell::hidden("powershell.exe");
            command
                .args(["-NoProfile", "-Command", "Start-Sleep 60"])
                .spawn()
                .unwrap()
        }

        async fn ended(child: &mut Child) -> bool {
            let wait = tokio::time::timeout(Duration::from_secs(2), child.wait());
            wait.await.is_ok()
        }

        #[tokio::test]
        async fn closing_the_group_ends_it_unless_released() {
            // É o que o Windows faz com o grupo quando o app cai.
            let mut child = sleeper();
            drop(Job::with(&child).0);
            assert!(ended(&mut child).await);

            let mut child = sleeper();
            Tree::of(&child).release();
            assert!(!ended(&mut child).await);
            child.kill().await.unwrap();
        }

        /// O neto continua vivo se só o filho for encerrado.
        #[tokio::test]
        async fn ending_the_group_reaches_the_grandchildren() {
            let folder = std::env::temp_dir().join(format!("sharkagent-arvore-{}", std::process::id()));
            std::fs::create_dir_all(&folder).unwrap();
            let script = "Start-Process -WindowStyle Hidden powershell.exe -ArgumentList '-NoProfile','-Command','while (1) { Add-Content vivo.txt 1; Start-Sleep -Milliseconds 50 }'; Start-Sleep 60";
            let mut command = crate::agent::shell::hidden("powershell.exe");
            command
                .args(["-NoProfile", "-Command", script])
                .current_dir(&folder);
            let mut child = command.spawn().unwrap();
            let tree = Tree::of(&child);
            let alive = folder.join("vivo.txt");
            let size = || std::fs::metadata(&alive).map_or(0, |data| data.len());
            while size() == 0 {
                tokio::time::sleep(Duration::from_millis(50)).await;
            }
            drop(tree);
            child.wait().await.unwrap();
            tokio::time::sleep(Duration::from_millis(300)).await;
            let before = size();
            tokio::time::sleep(Duration::from_millis(500)).await;
            assert_eq!(size(), before, "o neto continuou trabalhando");
            std::fs::remove_dir_all(&folder).unwrap();
        }
    }
}
