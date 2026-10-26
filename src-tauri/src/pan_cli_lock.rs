//! Kernel-owned locks: never unlink these files (including after a crash).
//! A short admission lock prevents a stream of readers from starving a writer.
use fs2::FileExt;
use std::{
    fs::File,
    path::Path,
    time::{Duration, Instant},
};

pub(crate) const TIMEOUT: Duration = Duration::from_secs(10);

pub(crate) struct Guard {
    _file: File,
}

fn open(path: &Path) -> Result<File, String> {
    std::fs::OpenOptions::new()
        .create(true)
        .truncate(false)
        .read(true)
        .write(true)
        .open(path)
        .map_err(|_| "Cannot open GUI/CLI command lock".into())
}

fn acquire(file: File, shared: bool, until: Instant) -> Result<Guard, String> {
    loop {
        let result = if shared {
            FileExt::try_lock_shared(&file)
        } else {
            file.try_lock_exclusive()
        };
        match result {
            Ok(()) => return Ok(Guard { _file: file }),
            Err(error)
                if error.kind() == std::io::ErrorKind::WouldBlock
                    || error.raw_os_error() == fs2::lock_contended_error().raw_os_error() => {}
            Err(_) => return Err("Cannot acquire GUI/CLI command lock".into()),
        }
        if Instant::now() >= until {
            return Err("GUI/CLI lock timed out; command was not executed".into());
        }
        std::thread::sleep(Duration::from_millis(10));
    }
}

pub(crate) fn owner(root: &Path, shared: bool, timeout: Duration) -> Result<Guard, String> {
    acquire(
        open(&root.join(".gui-cli-owner.lock"))?,
        shared,
        Instant::now() + timeout,
    )
}

pub(crate) fn command(root: &Path, shared: bool, timeout: Duration) -> Result<Guard, String> {
    let until = Instant::now() + timeout;
    // Serialize admission only while waiting for the command lock. Releasing
    // it after acquisition lets readers overlap while a writer that already
    // entered admission prevents later readers from bypassing it.
    let admission = acquire(open(&root.join(".gui-cli-admission.lock"))?, false, until)?;
    let command = acquire(open(&root.join(".gui-cli-command.lock"))?, shared, until);
    drop(admission);
    command
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::{
        process::{Child, Command, Stdio},
        sync::{
            atomic::{AtomicUsize, Ordering},
            Barrier,
        },
    };

    #[test]
    fn readers_overlap_and_block_a_writer() {
        let root = tempfile::tempdir().unwrap();
        std::thread::scope(|scope| {
            let (ready_tx, ready_rx) = std::sync::mpsc::channel();
            let mut releases = Vec::new();
            for _ in 0..8 {
                let (release_tx, release_rx) = std::sync::mpsc::channel();
                releases.push(release_tx);
                let ready_tx = ready_tx.clone();
                let root = root.path();
                scope.spawn(move || {
                    let _guard = command(root, true, TIMEOUT).unwrap();
                    ready_tx.send(()).unwrap();
                    release_rx.recv_timeout(TIMEOUT).unwrap();
                });
            }
            for _ in 0..8 {
                ready_rx.recv_timeout(TIMEOUT).unwrap();
            }
            assert!(command(root.path(), false, Duration::from_millis(60))
                .err()
                .expect("writer must wait for readers")
                .contains("timed out"));
            for release in releases {
                release.send(()).unwrap();
            }
        });
        assert!(command(root.path(), false, TIMEOUT).is_ok());
    }

    #[test]
    fn mixed_readers_and_writers_complete_without_overlap() {
        let root = tempfile::tempdir().unwrap();
        let readers = AtomicUsize::new(0);
        let writers = AtomicUsize::new(0);
        let barrier = Barrier::new(24);
        std::thread::scope(|scope| {
            for index in 0..24 {
                let (root, readers, writers, barrier) = (root.path(), &readers, &writers, &barrier);
                scope.spawn(move || {
                    barrier.wait();
                    let shared = index % 3 != 0;
                    let _guard = command(root, shared, TIMEOUT).unwrap();
                    if shared {
                        readers.fetch_add(1, Ordering::SeqCst);
                        assert_eq!(writers.load(Ordering::SeqCst), 0);
                        std::thread::sleep(Duration::from_millis(5));
                        readers.fetch_sub(1, Ordering::SeqCst);
                    } else {
                        assert_eq!(writers.fetch_add(1, Ordering::SeqCst), 0);
                        assert_eq!(readers.load(Ordering::SeqCst), 0);
                        std::thread::sleep(Duration::from_millis(5));
                        writers.fetch_sub(1, Ordering::SeqCst);
                    }
                });
            }
        });
    }

    #[test]
    fn legacy_exclusive_owner_reproduces_immediate_failure_but_shared_owners_coexist() {
        let root = tempfile::tempdir().unwrap();
        let _first = owner(root.path(), true, TIMEOUT).unwrap();
        let _second = owner(root.path(), true, TIMEOUT).unwrap();
        assert!(owner(root.path(), false, Duration::ZERO).is_err());
        // This is the pre-fix CLI's unconditional try_lock_exclusive path.
        assert!(open(&root.path().join(".gui-cli-owner.lock"))
            .unwrap()
            .try_lock_exclusive()
            .is_err());
    }

    #[test]
    fn waiting_writer_prevents_new_readers_from_bypassing_admission() {
        let root = tempfile::tempdir().unwrap();
        let reader = command(root.path(), true, TIMEOUT).unwrap();
        std::thread::scope(|scope| {
            let writer = scope.spawn(|| command(root.path(), false, TIMEOUT).unwrap());
            let until = Instant::now() + TIMEOUT;
            loop {
                let file = open(&root.path().join(".gui-cli-admission.lock")).unwrap();
                if file.try_lock_exclusive().is_err() {
                    break;
                }
                assert!(Instant::now() < until, "writer did not enter admission");
                drop(file);
                std::thread::sleep(Duration::from_millis(10));
            }
            assert!(command(root.path(), true, Duration::from_millis(60)).is_err());
            drop(reader);
            drop(writer.join().unwrap());
        });
        assert!(command(root.path(), true, TIMEOUT).is_ok());
    }

    #[test]
    fn lock_process_helper() {
        let Some(root) = std::env::var_os("CC_SWITCH_LOCK_TEST_ROOT") else {
            return;
        };
        let root = std::path::PathBuf::from(root);
        let _owner = owner(&root, true, TIMEOUT).unwrap();
        let _guard = command(&root, false, TIMEOUT).unwrap();
        std::fs::write(root.join("ready"), b"ready").unwrap();
        loop {
            std::thread::sleep(Duration::from_millis(20));
        }
    }

    struct KillOnDrop(Child);
    impl Drop for KillOnDrop {
        fn drop(&mut self) {
            let _ = self.0.kill();
            let _ = self.0.wait();
        }
    }

    #[test]
    fn timeout_then_killed_process_recovers_without_removing_lock_files() {
        let root = tempfile::tempdir().unwrap();
        let mut child = KillOnDrop(
            Command::new(std::env::current_exe().unwrap())
                .args([
                    "--exact",
                    "pan_cli_lock::tests::lock_process_helper",
                    "--nocapture",
                ])
                .env("CC_SWITCH_LOCK_TEST_ROOT", root.path())
                .stdout(Stdio::null())
                .stderr(Stdio::null())
                .spawn()
                .unwrap(),
        );
        let until = Instant::now() + TIMEOUT;
        while !root.path().join("ready").exists() {
            assert!(
                child.0.try_wait().unwrap().is_none(),
                "lock child exited early"
            );
            assert!(Instant::now() < until, "lock child never became ready");
            std::thread::sleep(Duration::from_millis(10));
        }
        let started = Instant::now();
        assert!(command(root.path(), true, Duration::from_millis(80)).is_err());
        assert!(started.elapsed() < Duration::from_secs(2));
        drop(child);
        let _owner = owner(root.path(), false, TIMEOUT).unwrap();
        let _guard = command(root.path(), false, TIMEOUT).unwrap();
        assert!(root.path().join(".gui-cli-command.lock").exists());
        assert!(root.path().join(".gui-cli-admission.lock").exists());
    }
}
