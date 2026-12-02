//! Subprocess regressions run the real console entry, using only temporary data.
use crate::{AppType, Database, Provider};
use serde_json::{json, Value};
use std::{
    path::PathBuf,
    process::{Child, Command, Stdio},
    time::{Duration, Instant},
};

struct Fixture {
    _home: tempfile::TempDir,
    root: PathBuf,
}

impl Fixture {
    fn new() -> Self {
        let home = tempfile::tempdir().unwrap();
        std::env::set_var("CC_SWITCH_TEST_HOME", home.path());
        let root = home.path().join(".cc-switch");
        crate::app_store::update_cached_override(Some(root.clone()));
        let db = Database::init().unwrap();
        let provider = Provider::with_id("fixture".into(), "Fixture".into(), json!({}), None);
        db.save_provider(AppType::Codex.as_str(), &provider)
            .unwrap();
        let mut managed = Provider::with_id("managed".into(), "Managed".into(), json!({}), None);
        managed.meta = Some(
            serde_json::from_value(json!({"providerType": "codex_oauth", "authBinding": {
                "source": "managed_account", "authProvider": "codex_oauth", "accountId": "missing"
            }}))
            .unwrap(),
        );
        assert!(managed.is_codex_oauth());
        db.save_provider("codex", &managed).unwrap();
        std::fs::write(root.join("codex_oauth_auth.json"), json!({
            "version": 2, "default_account_id": "fixture-a",
            "accounts": {
                "fixture-a": {"account_id":"fixture-a", "refresh_token":"fake-a", "authenticated_at":1, "token_updated_at_ms":0},
                "fixture-b": {"account_id":"fixture-b", "refresh_token":"fake-b", "authenticated_at":2, "token_updated_at_ms":0}
            }
        }).to_string()).unwrap();
        Self { _home: home, root }
    }

    fn spawn(&self, args: &[&str]) -> Running {
        let child = Command::new(std::env::current_exe().unwrap())
            .args([
                "--exact",
                "pan_cli_regression::command_child",
                "--nocapture",
            ])
            .env(
                "CC_SWITCH_COMMAND_TEST_ARGS",
                serde_json::to_string(args).unwrap(),
            )
            .env("CC_SWITCH_TEST_HOME", self._home.path())
            .env("CC_SWITCH_CONFIG_DIR", &self.root)
            .env("TOKIO_WORKER_THREADS", "2")
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .unwrap();
        Running(Some(child))
    }
}

// A delayed loopback upstream makes real concurrent quota execution observable.
fn local_upstream(count: usize) -> (String, std::thread::JoinHandle<usize>) {
    use std::{
        io::{Read, Write},
        net::TcpListener,
        sync::{
            atomic::{AtomicUsize, Ordering},
            Arc,
        },
    };
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    listener.set_nonblocking(true).unwrap();
    let url = format!("http://{}/quota", listener.local_addr().unwrap());
    let server = std::thread::spawn(move || {
        let active = Arc::new(AtomicUsize::new(0));
        let maximum = Arc::new(AtomicUsize::new(0));
        let until = Instant::now() + Duration::from_secs(30);
        let mut workers = Vec::new();
        while workers.len() < count {
            match listener.accept() {
                Ok((mut stream, _)) => {
                    let (active, maximum) = (active.clone(), maximum.clone());
                    workers.push(std::thread::spawn(move || {
                        // Accepted sockets inherit nonblocking mode on Windows.
                        // This fixture uses bounded blocking reads in workers.
                        stream.set_nonblocking(false).unwrap();
                        stream.set_read_timeout(Some(Duration::from_secs(3))).unwrap();
                        let mut request = [0; 4096];
                        stream.read(&mut request).unwrap();
                        let current = active.fetch_add(1, Ordering::SeqCst) + 1;
                        maximum.fetch_max(current, Ordering::SeqCst);
                        std::thread::sleep(Duration::from_millis(250));
                        stream.write_all(b"HTTP/1.1 200 OK\r\nContent-Length: 2\r\nConnection: close\r\n\r\n{}").unwrap();
                        active.fetch_sub(1, Ordering::SeqCst);
                    }));
                }
                Err(e) if e.kind() == std::io::ErrorKind::WouldBlock => {
                    assert!(Instant::now() < until, "missing local quota requests");
                    std::thread::sleep(Duration::from_millis(10));
                }
                Err(e) => panic!("local quota listener: {e}"),
            }
        }
        for worker in workers {
            worker.join().unwrap();
        }
        maximum.load(Ordering::SeqCst)
    });
    (url, server)
}

impl Fixture {
    fn enable_local_quota(&self, url: &str) {
        let db = Database::init().unwrap();
        let mut provider = Provider::with_id("fixture".into(), "Fixture".into(), json!({}), None);
        provider.meta = Some(serde_json::from_value(json!({"usage_script": {
            "enabled": true, "language": "javascript", "timeout": 5,
            "code": format!("({{request:{{url:{url:?},method:'GET'}},extractor:()=>({{remaining:42,unit:'USD'}})}})")
        }})).unwrap());
        assert!(provider.has_usage_script_enabled());
        db.save_provider("codex", &provider).unwrap();
    }
}

impl Drop for Fixture {
    fn drop(&mut self) {
        crate::app_store::update_cached_override(None);
        std::env::remove_var("CC_SWITCH_TEST_HOME");
    }
}

struct Running(Option<Child>);
impl Drop for Running {
    fn drop(&mut self) {
        if let Some(child) = &mut self.0 {
            let _ = child.kill();
            let _ = child.wait();
        }
    }
}

impl Running {
    fn output(mut self) -> std::process::Output {
        let child = self.0.as_mut().unwrap();
        let until = Instant::now() + Duration::from_secs(35);
        while child.try_wait().unwrap().is_none() {
            assert!(Instant::now() < until, "CLI subprocess deadlocked");
            std::thread::sleep(Duration::from_millis(10));
        }
        self.0.take().unwrap().wait_with_output().unwrap()
    }

    fn success(self) -> Value {
        let output = self.output();
        assert!(
            output.status.success(),
            "CLI exit {:?}: {}",
            output.status.code(),
            String::from_utf8_lossy(&output.stderr)
        );
        String::from_utf8(output.stdout)
            .unwrap()
            .lines()
            .find_map(|line| serde_json::from_str::<Value>(line).ok())
            .expect("CLI must return JSON")
    }
}

#[test]
fn command_child() {
    let Ok(args) = std::env::var("CC_SWITCH_COMMAND_TEST_ARGS") else {
        return;
    };
    crate::pan_minimal_cli::main_entry_args(serde_json::from_str(&args).unwrap());
    std::process::exit(0);
}

#[test]
#[serial_test::serial]
fn simultaneous_list_quota_and_auth_commands_all_exit_zero_and_preserve_data() {
    let fixture = Fixture::new();
    let (url, upstream) = local_upstream(8);
    fixture.enable_local_quota(&url);
    let before_db = std::fs::read(fixture.root.join("cc-switch.db")).unwrap();
    let before_auth = std::fs::read(fixture.root.join("codex_oauth_auth.json")).unwrap();
    let mut children = Vec::new();
    for _ in 0..8 {
        children.push((
            "list",
            fixture.spawn(&["--app", "codex", "provider", "list", "--json"]),
        ));
        children.push((
            "quota",
            fixture.spawn(&["--app", "codex", "provider", "quota", "fixture", "--json"]),
        ));
        children.push(("auth", fixture.spawn(&["auth", "status", "--json"])));
    }
    for (kind, child) in children {
        let value = child.success();
        match kind {
            "list" => assert_eq!(value["total"], 2),
            "quota" => assert_eq!(value["status"], "ok"),
            _ => assert_eq!(value["accounts"].as_array().unwrap().len(), 2),
        }
    }
    assert!(
        upstream.join().unwrap() > 1,
        "read-only quotas must overlap"
    );
    assert_eq!(
        before_db,
        std::fs::read(fixture.root.join("cc-switch.db")).unwrap()
    );
    assert_eq!(
        before_auth,
        std::fs::read(fixture.root.join("codex_oauth_auth.json")).unwrap()
    );
}

#[test]
#[serial_test::serial]
fn mixed_writes_and_managed_quota_upgrades_finish_and_preserve_accounts() {
    let fixture = Fixture::new();
    let path = fixture.root.join("codex_oauth_auth.json");
    let before: Value = serde_json::from_slice(&std::fs::read(&path).unwrap()).unwrap();
    let mut children = Vec::new();
    for _ in 0..6 {
        children.push(fixture.spawn(&["auth", "default", "fixture-b"]));
        children.push(fixture.spawn(&["provider", "list", "--json"]));
        // Missing fixture binding fails inside the quota JSON, without network IO.
        children.push(fixture.spawn(&["provider", "quota", "managed", "--json"]));
    }
    for child in children {
        child.success();
    }
    let after: Value = serde_json::from_slice(&std::fs::read(&path).unwrap()).unwrap();
    assert_eq!(after["accounts"], before["accounts"]);
    assert_eq!(after["default_account_id"], "fixture-b");
    assert_eq!(
        fixture.spawn(&["auth", "status", "--json"]).success()["default_account_id"],
        "fixture-b"
    );
}

#[test]
#[serial_test::serial]
fn single_command_contract_and_error_exit_are_unchanged() {
    let fixture = Fixture::new();
    assert_eq!(
        fixture.spawn(&["--version"]).success()["contract"],
        "pan-cc-switch-gui/v1"
    );
    assert_eq!(
        fixture.spawn(&["provider", "list", "--json"]).success()["app"],
        "codex"
    );
    assert_eq!(
        fixture
            .spawn(&["provider", "quota", "fixture", "--json"])
            .success()["available"],
        false
    );
    let failed = fixture
        .spawn(&["provider", "quota", "unknown", "--json"])
        .output();
    assert_eq!(failed.status.code(), Some(1));
    let error: Value = serde_json::from_slice(&failed.stderr).unwrap();
    assert_eq!(error["error"], "Unknown provider ID");
}

#[test]
#[serial_test::serial]
fn cli_lock_timeout_is_bounded_and_does_not_execute_the_write() {
    let fixture = Fixture::new();
    let path = fixture.root.join("codex_oauth_auth.json");
    let before = std::fs::read(&path).unwrap();
    let guard = crate::pan_cli_lock::command(&fixture.root, true, Duration::from_secs(1)).unwrap();
    let started = Instant::now();
    let output = fixture.spawn(&["auth", "default", "fixture-b"]).output();
    assert_eq!(output.status.code(), Some(1));
    let error: Value = serde_json::from_slice(&output.stderr).unwrap();
    assert_eq!(
        error["error"],
        "GUI/CLI lock timed out; command was not executed"
    );
    assert!(started.elapsed() >= Duration::from_secs(10));
    assert!(started.elapsed() < Duration::from_secs(15));
    assert_eq!(before, std::fs::read(&path).unwrap());
    drop(guard);
    assert_eq!(
        fixture.spawn(&["auth", "default", "fixture-b"]).success()["ok"],
        true
    );
}

#[cfg(windows)]
#[test]
#[serial_test::serial]
fn named_pipe_parallel_reads_and_mixed_writes_use_the_gui_state() {
    use tokio::net::windows::named_pipe::ServerOptions;
    let fixture = Fixture::new();
    let (url, upstream) = local_upstream(8);
    fixture.enable_local_quota(&url);
    let owner = crate::pan_cli_ipc::claim_owner().unwrap();
    let state = crate::AppState::new(std::sync::Arc::new(Database::init().unwrap()));
    let path = crate::pan_cli_ipc::address();
    let (ready_tx, ready_rx) = std::sync::mpsc::channel();
    let server = std::thread::spawn(move || {
        let _owner = owner;
        tokio::runtime::Runtime::new()
            .unwrap()
            .block_on(async move {
                let mut pipe = ServerOptions::new()
                    .first_pipe_instance(true)
                    .reject_remote_clients(true)
                    .create(&path)
                    .unwrap();
                ready_tx.send(()).unwrap();
                let mut requests = Vec::new();
                for _ in 0..28 {
                    tokio::time::timeout(Duration::from_secs(30), pipe.connect())
                        .await
                        .unwrap()
                        .unwrap();
                    let connected = pipe;
                    pipe = ServerOptions::new()
                        .reject_remote_clients(true)
                        .create(&path)
                        .unwrap();
                    requests.push(tokio::spawn(crate::pan_cli_ipc::serve(
                        connected,
                        state.clone(),
                    )));
                }
                for request in requests {
                    assert!(request.await.unwrap());
                }
            });
    });
    ready_rx.recv_timeout(Duration::from_secs(5)).unwrap();
    let mut children = Vec::new();
    for _ in 0..8 {
        children.push(fixture.spawn(&["provider", "list", "--json"]));
        children.push(fixture.spawn(&["provider", "quota", "fixture", "--json"]));
    }
    for child in children {
        child.success();
    }
    assert!(
        upstream.join().unwrap() > 1,
        "pipe quotas must execute concurrently"
    );
    let mut children = Vec::new();
    for _ in 0..4 {
        children.push(fixture.spawn(&["auth", "default", "fixture-b"]));
        children.push(fixture.spawn(&["provider", "quota", "managed", "--json"]));
        children.push(fixture.spawn(&["provider", "list", "--json"]));
    }
    for child in children {
        child.success();
    }
    server.join().unwrap();
}
