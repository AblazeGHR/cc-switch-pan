# CLI concurrency

The `pan-cc-switch-gui/v1` JSON responses, command arguments and success/error
exit codes are unchanged. Unsupported commands still fail before opening data.

## Root cause

Previously every standalone command called `claim_owner()`, which immediately
called `try_lock_exclusive()` on `.gui-cli-owner.lock`. A second list or quota
process therefore returned `GUI/CLI is starting or busy...` and exit code 1,
even when both operations only needed to read. This failure occurs before the
provider DAO or quota transport runs; it is independent of SQLite contention.

There were two additional concurrency limitations:

- The Windows named-pipe server completed one request before accepting another.
  A slow quota request could exhaust another client's three-second pipe-open
  budget.
- Standalone quota used `Database::init()`, which performs schema/startup
  maintenance, pricing seeding and log pruning, even for an ordinary read.

The legacy-GUI safeguard also matched every other `cc-switch.exe` by basename,
including the installed console's concurrent reader processes. It now uses the
OS-reported full executable path to recognize cooperating peers of the current
binary; unrelated or inaccessible legacy process images still block mutations.

## Locking

- The GUI retains its exclusive lifetime ownership lock. Standalone commands
  hold shared ownership, excluding GUI startup and older exclusive CLI owners.
  Clients still forward to the GUI when its pipe exists; failures after receipt
  never cause standalone fallback or replay.
- A separate command lock is shared for provider list, ordinary quota and auth
  status/list. Auth default and provider switch acquire it exclusively before
  loading mutable state.
- Managed Codex OAuth quota can rotate and persist credentials. It releases its
  initial read lock, acquires the write lock, then reloads state before querying.
  It never upgrades a held read lock. Existing OAuth and legacy-GUI safeguards
  remain in effect.
- A short exclusive admission lock is held while acquiring the command lock.
  Once a writer owns admission, newly arriving readers cannot bypass it. OS
  scheduling of admission waiters is not a strict FIFO guarantee.
- Each lock acquisition has a ten-second budget (admission and command share
  one deadline). Contention waits only for admission; the command itself is
  never retried. Timeout returns the existing JSON error envelope and exit 1.
- Locks belong to kernel file handles and are released on normal exit, unwind
  or process termination. Empty lock files intentionally persist and must never
  be unlinked as a stale-lock cleanup strategy.

The pipe server keeps the next listening instance available before dispatching
each connected request. Requests use the same command lock and GUI AppState.
Provider quota reads use the existing read-only DAO connection, without startup
maintenance. These locks coordinate CLI requests; unrelated GUI actions and
external native tools continue using their existing service-level protections.

## Regression tests

Run `cargo test --manifest-path src-tauri/Cargo.toml --lib pan_ -- --test-threads=1`.
The subprocess tests execute the console entry inside the test executable and
use temporary `CC_SWITCH_TEST_HOME` / `CC_SWITCH_CONFIG_DIR` directories. They
do not launch a GUI or use installed application binaries. HTTP quota tests use
a delayed loopback upstream and assert observed overlap, not just successful
exit codes. Managed quota tests bind a missing fixture account and exercise
locking without contacting OAuth servers.

Coverage includes 24 simultaneous list/quota/auth subprocesses, 18 mixed
standalone subprocesses, 28 named-pipe requests, unchanged read data, command
JSON/exit codes, reader/writer exclusion, bounded timeout and recovery after
killing a lock-owning child process. GNU Windows test executables may need the
repository's `scripts/embed-test-manifest.py` applied to the generated test
executable after `cargo test --lib --no-run`; this only updates a target artifact.

Production GUI integration, real provider quotas, actual token rotation and
installed-binary acceptance require a separately authorized build/deployment.
