# Runline — Pre-Public Release Codebase Audit Report

**Repository:** `runline` (Native macOS Menu Bar & Notch HUD Daemon + CLI)  
**Audit Mode:** Strictly Read-Only Full-Codebase Audit  
**Date:** 2026-12-05  
**Build & Test Baseline Observed:**
- `cargo fmt --all -- --check`: **PASS**
- `cargo clippy --workspace --all-targets -- -D warnings`: **PASS**
- `cargo test --workspace`: **PASS** (33 unit tests passed: 23 `runline-adapters`, 7 `runline-domain`, 2 `runline-service`, 1 `runline-ffi`, 0 `runline-cli`)
- `swift build --arch arm64 --disable-sandbox` (Swift 6.4.2): **PASS with linker deployment-target warnings** (see Finding `HIGH-05`)

---

## 1. Activated Global Skills

All global skill directories (`~/.gemini/antigravity/skills`, `~/.gemini/config/skills`, `~/.agents/skills`, `~/.claude/skills`, `~/.codex/skills`) were searched prior to codebase inspection. The following matching skills were read and applied throughout this audit:

| Skill | Path | How Applied in This Audit |
|---|---|---|
| `codebase-audit-pre-push` | `~/.gemini/config/skills/codebase-audit-pre-push/SKILL.md` | Checked `.gitignore` completeness, untracked OS artifacts (`.DS_Store`), dead code, debug statements, secret patterns, and README/build hygiene prior to public release. |
| `production-code-audit` | `~/.gemini/config/skills/production-code-audit/SKILL.md` | Guided line-by-line review of error handling, external call timeouts, testing gaps, CI/CD readiness, and operational observability. |
| `vibe-code-auditor` | `~/.gemini/config/skills/vibe-code-auditor/SKILL.md` | Used for dimension-based severity calibration, spotting prototype/Phase-0 stubs, blocking I/O in async contexts, and grounding every finding in exact `file:line` evidence. |
| `security-audit` | `~/.gemini/config/skills/security-audit/SKILL.md` | Applied OWASP-style input validation, injection, sensitive data exposure, and dependency/configuration security checks across adapters and IPC. |
| `cc-skill-security-review` | `~/.gemini/config/skills/cc-skill-security-review/SKILL.md` | Audited secret storage, log/snapshot redaction, input boundary validation, and error-message sanitization. |
| `secrets-management` | `~/.gemini/config/skills/secrets-management/SKILL.md` | Verified Keychain usage (`com.runline.github`, `com.runline.database`, `com.runline.redis`), checked CLI `--token` exposure, and audited credential lifecycle. |
| `supply-chain-risk-auditor` | `~/.gemini/config/skills/supply-chain-risk-auditor/SKILL.md` | Reviewed `Cargo.toml` / `Cargo.lock` dependency hygiene, vendored C libraries (`libgit2-sys`, `aws-lc-sys`, `libz-sys`), and absence of `SECURITY.md` / CI dependency checks. |
| `code-review-checklist` | `~/.gemini/config/skills/code-review-checklist/SKILL.md` | Verified edge-case handling, function/module separation, duplicate logic, and error propagation consistency. |
| `architect-review` | `~/.gemini/config/skills/architect-review/SKILL.md` | Evaluated hexagonal (`domain` / `adapters` / `service` / `ffi` / `cli`) boundaries, coupling, resilience, and fault-isolation patterns. |
| `rust-pro` | `~/.gemini/config/skills/rust-pro/SKILL.md` | Audited workspace lints (`unwrap_used`/`expect_used`/`panic` = `deny`), `unsafe` blocks (`#[allow(unsafe_code)]`), ownership/locks, and FFI boundary safety. |
| `rust-async-patterns` | `~/.gemini/config/skills/rust-async-patterns/SKILL.md` | Applied Tokio best practices: checking for blocking I/O on async workers, lock-across-await/I/O hazards, timeouts, and graceful shutdown. |
| `systems-programming-rust-project` | `~/.gemini/config/skills/systems-programming-rust-project/SKILL.md` | Checked workspace layout, `Cargo.toml` metadata (`license`), `rustfmt`/`clippy` enforcement, and CLI/library packaging. |
| `swift-concurrency-expert` | `~/.gemini/config/skills/swift-concurrency-expert/SKILL.md` | Audited `@MainActor` isolation, `@unchecked Sendable` bridge (`CoreStateListenerBridge`), detached tasks, and `GlobalHotkeyMonitor` lifecycle. |
| `swiftui-expert-skill` | `~/.gemini/config/skills/swiftui-expert-skill/SKILL.md` | Reviewed SwiftUI state wrappers, `ForEach` identity stability, view composition, and AppKit `NSPanel` integration. |
| `swiftui-performance-audit` | `~/.gemini/config/skills/swiftui-performance-audit/SKILL.md` | Applied `references/code-smells.md` to detect `ForEach` identity collisions, `GeometryReader` layout feedback loops, and unbounded history caches. |
| `macos-spm-app-packaging` | `~/.gemini/config/skills/macos-spm-app-packaging/SKILL.md` | Audited `Package.swift`, `Makefile`, `scripts/package-release.sh`, `Info.plist` keys, codesigning/hardened runtime, notarization readiness, and deployment target linkage. |
| `gha-security-review` | `~/.gemini/config/skills/gha-security-review/SKILL.md` | Checked `.github/workflows/` presence and CI/CD release pipeline security posture for public `macos-latest` builds. |

---

## 2. Executive Summary & Public-Release Readiness Verdict

### Verdict: **READY WITH FIXES**

Runline has a well-structured Hexagonal Rust core (`crates/domain`, `crates/adapters`, `crates/service`, `crates/ffi`, `crates/cli`) paired with a clean SwiftUI/AppKit frontend (`macos-app/`). Workspace Clippy rules strictly deny `unwrap_used`, `expect_used`, and `panic` in Rust, **zero hardcoded secrets or personal filesystem paths** were found in tracked files, and the existing Rust test suite (33 tests) and SwiftPM build both pass.

However, **several high-impact security, stability, build-reproducibility, and open-source hygiene issues** must be resolved before making the repository public or publishing binary/Homebrew releases:

- **Zero Critical Secret Leaks:** No hardcoded tokens, passwords, or private `/Users/<name>` paths exist in tracked files; GitHub PATs use macOS Keychain (`keyring`).
- **Security & Secret Hygiene Gaps (`HIGH`):** Database connection URIs fetched from Keychain are stored in `AppSnapshot` and passed over UniFFI on every poll; `flush_redis` ignores `AUTH` failures and sends passwords over plaintext TCP; the `zsh` `preexec` hook passes full shell commands (potentially containing secrets) via CLI args and HUD state; GitHub `owner/repo` strings lack strict character validation before URL interpolation.
- **Daemon & FFI Stability (`HIGH`):** `RunlineCore` uses a 2-thread Tokio runtime where synchronous Keychain, `sysctl`, `ps`, and `config.toml` writes run directly on async worker threads (sometimes under a `RwLock` write guard); `lsof`/`lms`/Docker log reads lack timeouts and bounds; synchronous UniFFI `block_on` / `Runtime::drop` risks panicking if invoked from a Tokio thread.
- **macOS Release & Open-Source Blockers (`HIGH`/`MEDIUM`):** `Makefile` builds Rust without `MACOSX_DEPLOYMENT_TARGET=14.0` (producing macOS 27.2 objects linked into a macOS 14.0 target); there is no `LICENSE` file in the repo root despite `license = "MIT"` in `Cargo.toml`; leftover `devpulse` / `'DVPS'` identifiers remain in tests and `GlobalHotkeyMonitor.swift`; there are no `.github/workflows` CI/CD pipelines, Hardened Runtime entitlements, or notarization steps.

---

## 3. Findings by Severity

### CRITICAL

*None identified.* (No hardcoded live secrets, private keys, or committed `.env` artifacts were found in tracked files.)

---

### HIGH

#### [HIGH-01] Plaintext Database Credentials Exposed in `AppSnapshot` / FFI & Ignored Redis `AUTH` Over Unencrypted TCP
- **Category:** Security & Secret Hygiene (`secrets-management`, `cc-skill-security-review`, `security-audit`)
- **Location:**
  - `crates/adapters/src/database/mod.rs:25-37`, `64`, `124`, `182`, `281-312`
  - `crates/domain/src/entities/database.rs:20-29`
  - `crates/ffi/src/lib.rs:470-478`
  - `macos-app/Sources/RunlineApp/Views/PortsAndDbTabView.swift:13`, `112-116`
- **Root Cause & Impact:**
  1. `TcpWireDbProbeAdapter::probe_all` calls `resolve_uri()` every 20 seconds, reading `com.runline.database` from macOS Keychain and placing the raw connection URI (which may include embedded `user:password@host` credentials) into `DbHealth.connection_uri`. That secret string is held in `AppSnapshot`, transmitted across UniFFI (`FfiDbHealth.connection_uri`) on every state broadcast, and used as the SwiftUI `ForEach` view identity (`PortsAndDbTabView.swift:13`).
  2. `flush_redis` (`database/mod.rs:281-312`) reads Keychain service `"com.runline.redis"` (`"password"`), whereas `resolve_uri` reads `"com.runline.database"` (`"redis"`).
  3. In `flush_redis` (`database/mod.rs:294-297`), the `AUTH` reply is read and silently discarded (`let _ = stream.read(&mut auth_buf).await?;`) before immediately sending `FLUSHALL`.
  4. `flush_redis` sends the password over raw `TcpStream` without TLS and accepts any `host: String` from FFI without verifying it is loopback or matches configured `databases.redis`.
- **Recommended Fix:**
  - Remove secret credentials from `DbHealth.connection_uri` in `AppSnapshot` (expose only sanitized display URIs like `postgresql://127.0.0.1:5432` or a boolean `has_saved_uri`, and fetch the Keychain URI on-demand via a dedicated `get_database_uri(kind)` FFI method only when the user clicks **Copy URI**).
  - In `flush_redis`: check that the `AUTH` response starts with `+OK` before sending `FLUSHALL`, unify the Keychain service/account convention, reject non-loopback hosts unless TLS is configured, and validate `(host, port)` against `config.databases.redis`.

---

#### [HIGH-02] Shell/CLI Secret Exposure & Unescaped Binary Path in `zsh` Hook and `secret set-github-pat`
- **Category:** Security & Secret Hygiene (`secrets-management`, `cc-skill-security-review`, `codebase-audit-pre-push`)
- **Location:**
  - `crates/cli/src/main.rs:72-78`, `192-209`, `216-250`
- **Root Cause & Impact:**
  1. `emit_zsh_init_script()` (`crates/cli/src/main.rs:234`) invokes `"$__RUNLINE_BIN" hook start --id "$__RUNLINE_CMD_ID" --command "$cmd" --cwd "$PWD"` for **every** interactive `zsh` command. Commands containing secrets (e.g., `export GITHUB_TOKEN=...`, `curl -H "Authorization: Bearer ..."`, `psql postgres://user:pass@...`, or `runline secret set-github-pat --token ...`) are exposed in process arguments (`ps`), transmitted over IPC, stored in `AppSnapshot.active_build.command`, and displayed in the Menu Bar / HUD (`NotchHudView.swift:264`).
  2. `emit_zsh_init_script()` (`crates/cli/src/main.rs:217-225`) interpolates `std::env::current_exe()` directly inside `typeset -g __RUNLINE_BIN="{exe}"` without shell-quoting; if the binary path contains `"`, `$`, or backticks, `eval "$(runline init zsh)"` can fail or execute unintended shell expansions.
  3. `SecretAction::SetGithubPat` (`crates/cli/src/main.rs:74-77`) accepts `--token <TOKEN>`, leaking the PAT to `~/.zsh_history` and process argument listings, and interactive `stdin().read_to_string()` (`main.rs:197-198`) echoes typed tokens to the terminal.
- **Recommended Fix:**
  - In `zsh` `preexec` (or in `RunlineService::process_ipc_message`), strip/redact command arguments or skip/mask commands matching sensitive patterns (`export *TOKEN*`, `*PASSWORD*`, `*SECRET*`, `Authorization:`, `://user:pass@`, `runline secret *`), or record only the base command + first non-secret arg by default with an opt-in config for full command lines.
  - Shell-escape `exe` with single quotes (`'...'` replacing `'` with `'\''`) in `emit_zsh_init_script()`.
  - Remove/deprecate `--token` on `SetGithubPat` and use masked terminal input (e.g., `rpassword` or `termios` with `ECHO` disabled) when reading from a TTY, while keeping piped `stdin` support.

---

#### [HIGH-03] Unvalidated GitHub `owner/repo` & `commit_ref` Interpolated into Authenticated GitHub API URLs
- **Category:** Security & Input Validation (`security-audit`, `cc-skill-security-review`)
- **Location:**
  - `crates/adapters/src/cicd/mod.rs:215`, `233`, `287`, `339`, `386`, `423`
  - `crates/service/src/lib.rs:1135-1161`
  - `crates/domain/src/config.rs:31-41`
- **Root Cause & Impact:**
  - `normalize_github_repos` (`crates/service/src/lib.rs:1149-1155`) splits by `/` and takes only the first two non-empty segments (`parts.next(), parts.next()`), silently discarding extra path segments and **never validating** allowed characters (`?`, `#`, `&`, `..`, `%`, whitespace).
  - `AppConfig::validate()` (`crates/domain/src/config.rs:31-41`) does not validate `cicd.github.repos` loaded from `~/.config/runline/config.toml` at startup.
  - `GitHubActionsAdapter` interpolates `{repo}` and `{commit_ref}` (from `run.head_sha`) directly into `https://api.github.com/repos/{repo}/...` with the user's GitHub PAT sent as a `Bearer` token (`cicd/mod.rs:183-186`). A crafted `repo` string in `config.toml` or pasted into the UI (e.g., `owner/repo?per_page=100#` or `owner/..`) can alter the authenticated API path/query.
- **Recommended Fix:**
  - Add a shared domain validator `validate_github_repo_slug(raw: &str)` enforcing exact `owner/repo` structure where `owner` and `repo` are non-empty, not `.` or `..`, and contain only `[A-Za-z0-9._-]`. Call it in both `AppConfig::validate()` and `normalize_github_repos()`.
  - Validate `head_sha` in `cicd/mod.rs` is `"HEAD"` or 7–64 ASCII hex digits before interpolating into URLs.

---

#### [HIGH-04] Synchronous Blocking Keychain, Subprocess, and Disk I/O on a 2-Thread Tokio Runtime (Plus Lock Held Across I/O)
- **Category:** Concurrency & Daemon Efficiency (`rust-async-patterns`, `rust-pro`, `vibe-code-auditor`)
- **Location:**
  - `crates/ffi/src/lib.rs:1184-1188` (`worker_threads(2)`)
  - `crates/adapters/src/database/mod.rs:25-37`, `283-287`
  - `crates/adapters/src/cicd/mod.rs:592-596`
  - `crates/adapters/src/docker/settings.rs:48-68`, `483-506`, `651-662`
  - `crates/adapters/src/docker/mod.rs:92-124`, `146-204`
  - `crates/service/src/lib.rs:478-484`, `1029-1031`, `1053-1060`, `1069`
- **Root Cause & Impact:**
  - `RunlineCore` configures Tokio with only **2 worker threads** (`crates/ffi/src/lib.rs:1185`).
  - Every 20s, `TcpWireDbProbeAdapter::probe_all` performs 3 synchronous `KeyringSecretStore::get_secret` calls (macOS `Security.framework` IPC), and `refresh_git_and_cicd` + `GitHubActionsAdapter::fetch_repo_statuses` perform 2 more synchronous Keychain reads on Tokio worker threads. If Keychain prompts for user authorization or locks, both worker threads can stall, freezing all background polling and FFI calls.
  - `collect_resource_settings` (`settings.rs:483`) is an `async fn` that synchronously spawns `sysctl` twice (`read_host_hardware`), `ps` (`detect_active_disk_folder`), and synchronous `std::fs::read_to_string` calls.
  - `RunlineService::update_git_ci_config` (`service/src/lib.rs:1053-1060`) executes synchronous disk writes (`self.ports.config.save_config(&next_cfg)`) **while holding `self.state.write().await`**, stalling all snapshot readers and writers during disk I/O.
  - `BollardDockerAdapter::connect` (`docker/mod.rs:92-124, 172-204`) reads `~/.docker/config.json` and `~/.docker/contexts/meta/*/meta.json` synchronously and re-probes candidates sequentially (up to 3s timeout each) on every Docker call instead of caching the active socket/client.
- **Recommended Fix:**
  - Move all `KeyringSecretStore`, `ConfigPort::save_config`, `LaunchAgentPort`, `TerminalLauncher`, and `read_host_hardware` / `detect_active_disk_folder` calls into `tokio::task::spawn_blocking`.
  - Cache `github_pat_configured` (and optionally the Keychain lookup result in memory, invalidated on `save_github_pat`) instead of polling macOS Keychain 4–5 times every 20 seconds.
  - Drop `self.state` write guard before calling `save_config` (or guard config persistence with a dedicated `tokio::sync::Mutex` around disk writes before updating in-memory state).
  - Cache the working Docker socket path / `Docker` client in `BollardDockerAdapter` and invalidate on connection failure.

---

#### [HIGH-05] Missing `MACOSX_DEPLOYMENT_TARGET=14.0` in Rust Build Causes SDK Version Mismatch (`27.2` vs `14.0`)
- **Category:** Build Reproducibility & macOS Distribution (`macos-spm-app-packaging`)
- **Location:**
  - `Makefile:14-15`, `52`
  - `macos-app/Package.swift:6-8`
  - `README.md:9`
- **Root Cause & Impact:**
  - `macos-app/Package.swift` targets `.macOS(.v14)` and `Makefile:52` writes `LSMinimumSystemVersion = 14.0` to `Info.plist`, matching `README.md:9` ("macOS 14.0 (Sonoma) or newer").
  - However, `Makefile:15` invokes `cargo build --release --target aarch64-apple-darwin` without setting `MACOSX_DEPLOYMENT_TARGET=14.0`. Observed during `swift build`: the linker emits hundreds of warnings:
    `ld: warning: object file (macos-app/Lib/librunline_core.a[...]) was built for newer 'macOS' version (27.2) than being linked (14.0)` (affecting Rust objects and vendored C crates `aws-lc-sys`, `libgit2-sys`, `libz-sys`, `pcre2`).
  - Binaries built on newer macOS hosts or GitHub Actions runners without `MACOSX_DEPLOYMENT_TARGET=14.0` can fail to launch on macOS 14/15 with `dyld` symbol/version errors.
- **Recommended Fix:**
  - Set `export MACOSX_DEPLOYMENT_TARGET := 14.0` (and pass it to `cargo build` / `cargo test` / `swift build`) in `Makefile` and in CI release build scripts.

---

#### [HIGH-06] Missing Timeouts on `lsof`, `ps`, `lms`, `osascript` Subprocesses & Unbounded Docker Logs / IPC Reads
- **Category:** Daemon Reliability & DoS Prevention (`rust-async-patterns`, `vibe-code-auditor`, `security-audit`)
- **Location:**
  - `crates/adapters/src/os_macos/ports.rs:249-253`, `270-277`, `301-304`
  - `crates/adapters/src/llm/mod.rs:126`, `201-204`
  - `crates/adapters/src/os_macos/terminal.rs:77-80`
  - `crates/adapters/src/docker/mod.rs:420-440`
  - `crates/adapters/src/ipc/mod.rs:20-23`, `84-118`
- **Root Cause & Impact:**
  - `MacOsPortScannerAdapter` runs `/usr/sbin/lsof` (including `-d cwd`, which stats open filesystem descriptors) and `/bin/ps` every 10s with **no timeout**. A stalled NFS/SMB/FUSE mount can block `lsof` indefinitely and wedge the 10s poll loop.
  - `HttpLocalLlmAdapter` runs `lms ps --json` every 20s and `lms unload` with **no timeout** and no `--` flag separator / leading-`-` check on `model_name`.
  - `AppleScriptTerminalLauncher` runs synchronous `std::process::Command::new("/usr/bin/osascript")` with **no timeout**; an unresponsive Automation/TCC prompt or hung terminal app blocks the FFI thread indefinitely.
  - `BollardDockerAdapter::fetch_logs` (`docker/mod.rs:420-440`) collects container log chunks with **no timeout** and **no line/byte cap**.
  - `UnixSocketIpcServer::handle_client` (`ipc/mod.rs:84-118`) calls `lines.next_line()` with **no max line length**, **no idle timeout**, and **no concurrent connection limit**; a local process connecting to the socket can send unbounded bytes without `\n` to exhaust memory. Furthermore, `default_socket_path` (`ipc/mod.rs:21-22`) places the socket directly in `/tmp/runline-<uid>.sock` instead of a user-owned `0700` directory (`$TMPDIR` or `~/Library/Application Support/Runline/`).
- **Recommended Fix:**
  - Wrap all `tokio::process::Command` invocations in `tokio::time::timeout` (e.g., 3–5s) with `.kill_on_drop(true)`.
  - Validate `model_name` does not start with `-` before passing to `lms unload`.
  - Bound `fetch_logs` with a stream timeout (e.g., 5s) and max line/byte limit (e.g., `tail_lines.min(500)` / 1 MiB).
  - Cap `handle_client` line reads (e.g., `AsyncReadExt::take(64 * 1024)` per message with a read timeout), bound active IPC connections (e.g., `Semaphore::new(16)`), and move the Unix socket into a `0700` per-user runtime directory (syncing `docs/ARCHITECTURE.md`).

---

#### [HIGH-07] UniFFI Tokio `Runtime::block_on` Re-entrancy & `Runtime::drop` Panic Hazard
- **Category:** FFI Safety & Concurrency (`rust-pro`, `rust-async-patterns`, `swift-concurrency-expert`)
- **Location:**
  - `crates/ffi/src/lib.rs:901-921`, `923-1165`, `1280-1284`
- **Root Cause & Impact:**
  - Every synchronous `RunlineCore` method executes `self.runtime.block_on(...)` (`crates/ffi/src/lib.rs:902`, `924`, `930`, ...). Meanwhile, `register_listener` (`crates/ffi/src/lib.rs:905-921`) invokes `StateListener::on_state_changed` and `on_alert` directly on Tokio worker threads inside `spawn_state_forwarder` / `spawn_alert_forwarder`.
  - While `CoreStateListenerBridge` (`RunlineStore.swift:1203-1213`) currently hops to `@MainActor` asynchronously, any synchronous callback into `RunlineCore` from a `StateListener` implementation will call `Runtime::block_on` from inside a Tokio worker thread, **immediately panicking** across the `extern "C"` UniFFI boundary.
  - Additionally, `RunlineCore::drop` drops `runtime: Runtime` synchronously; if the last `Arc<RunlineCore>` is ever released from an async context, dropping `Runtime` panics, and otherwise blocks indefinitely on any active `spawn_blocking` tasks (e.g., `git2` scan or `docker.raw` sparse copy).
- **Recommended Fix:**
  - Dispatch `StateListener` callbacks from a dedicated standard OS thread fed by an `mpsc`/broadcast bridge (so listener implementations never execute on Tokio worker threads), or expose `async` UniFFI methods instead of `block_on`.
  - In `RunlineCore::drop`, check `tokio::runtime::Handle::try_current().is_ok()` or move `runtime` out via `Option<Runtime>` and call `rt.shutdown_timeout(Duration::from_secs(2))` on shutdown rather than risking an unbounded or panicking drop.

---

### MEDIUM

#### [MEDIUM-01] Missing Root `LICENSE` File Despite `MIT` Claim in `Cargo.toml`
- **Category:** Public Open-Source Release Hygiene (`codebase-audit-pre-push`, `systems-programming-rust-project`)
- **Location:**
  - Repository root (missing `LICENSE`), `Cargo.toml:15`, `README.md`
- **Root Cause & Impact:**
  - `Cargo.toml:15` declares `license = "MIT"`, and `README.md` does not include a License section, while no `LICENSE` file exists in the repository root. Public GitHub repositories and Homebrew Casks require an explicit `LICENSE` file for legal clarity and automated license detection.
- **Recommended Fix:**
  - Add a standard `LICENSE` file (`MIT`) at the repository root and add a brief **License** section to `README.md`.

---

#### [MEDIUM-02] Leftover Old Project Identifiers (`devpulse` / `'DVPS'`) in Codebase
- **Category:** Public Release Naming Cleanup (`codebase-audit-pre-push`)
- **Location:**
  - `crates/ffi/src/lib.rs:1335` (`"ZGV2cHVsc2Utb2s="` -> Base64 `"devpulse-ok"`)
  - `macos-app/Sources/RunlineApp/Integrations/GlobalHotkeyMonitor.swift:39` (`signature: 0x4456_5053, id: 1 // 'DVPS'`)
- **Root Cause & Impact:**
  - Residual identifiers from the previous project name (`devpulse` / `DVPS`) remain in the FFI unit test and the Carbon global hotkey signature.
- **Recommended Fix:**
  - Replace `"ZGV2cHVsc2Utb2s="` in `crates/ffi/src/lib.rs:1335` with `"cnVubGluZS1vaw=="` (`"runline-ok"`, matching `crates/adapters/src/lib.rs:308`).
  - Replace `0x4456_5053 // 'DVPS'` in `GlobalHotkeyMonitor.swift:39` with `0x524E_4C4E // 'RNLN'`.

---

#### [MEDIUM-03] Missing CI/CD Workflows, Incomplete `.gitignore`, and Hardened Runtime / Notarization Gaps
- **Category:** CI/CD & macOS Release Readiness (`macos-spm-app-packaging`, `gha-security-review`, `codebase-audit-pre-push`)
- **Location:**
  - `.gitignore:1-6`
  - `Makefile:1-74`
  - `scripts/package-release.sh:1-20`
  - `.github/workflows/` (absent)
- **Root Cause & Impact:**
  - **No CI/CD (`macos-latest`):** There are no `.github/workflows/` files to run `make check` (`cargo fmt`, `cargo clippy`, `cargo test`, `swift build`) on PRs or build reproducible tagged releases for Homebrew Cask distribution.
  - **`.gitignore` gaps:** Missing common artifacts (`*.log`, `.env`, `.env.*`, `*.swp`, `*.tmp`, `*.bak`, `DerivedData/`, `*.dSYM`, `*.zip`, `*.dmg`, `.vscode/`, `.idea/`). Tracked generated UniFFI files (`macos-app/Sources/RunlineApp/Bridges/runline_core.swift`, `runline_coreFFI.h`, `module.modulemap`) alongside gitignored `macos-app/Lib/librunline_core.a` can also cause stale-binding drift if `crates/ffi` is edited without running `make bindings`.
  - **macOS packaging gaps:** `Makefile:39-57` and `scripts/package-release.sh:16-17` only perform ad-hoc signing (`codesign --force --sign -`) without `--options runtime` (Hardened Runtime), entitlements (e.g., `com.apple.security.automation.apple-events` for iTerm2/Terminal/Docker AppleScript), `NSAppleEventsUsageDescription` in `Info.plist`, app icon (`CFBundleIconFile`), `notarytool` notarization/stapling support, or `.zip`/`.dmg` + SHA256 generation for Homebrew Cask. Additionally, `Makefile:1` hardcodes `aarch64-apple-darwin` only.
- **Recommended Fix:**
  - Add `.github/workflows/ci.yml` (pinned action SHAs, `permissions: contents: read`, running `cargo fmt --check`, `cargo clippy -- -D warnings`, `cargo test`, and `make app`) and a tag-triggered `release.yml` generating `.zip`/`.dmg` + SHA256 checksums (with optional Developer ID signing & `notarytool` when secrets are configured).
  - Add `Info.plist` template + `.entitlements` with `NSAppleEventsUsageDescription` and `LSApplicationCategoryType` (`public.app-category.developer-tools`), support `--options runtime` when `APP_IDENTITY` is set, and expand `.gitignore`.

---

#### [MEDIUM-04] Out-of-Order `CommandFinished` Can Terminate an Active Build Timer
- **Category:** Logic Bug (`code-review-checklist`, `vibe-code-auditor`)
- **Location:**
  - `crates/service/src/lib.rs:645-646`
- **Root Cause & Impact:**
  - In `process_ipc_message(IpcMessage::CommandFinished { id, .. })`, the guard checks:
    `if build.id == id || build.status == BuildStatus::Running`
  - Because of `|| build.status == BuildStatus::Running`, a delayed `CommandFinished` message from an older or different terminal tab (`id != build.id`) will prematurely finish and clear/overwrite the currently active build timer of another shell command.
- **Recommended Fix:**
  - Require `build.id == id` (or only match `id` exactly, ignoring stale `CommandFinished` events for superseded builds).

---

#### [MEDIUM-05] SwiftUI `ForEach` Identity Collisions & Unstable Index Identities
- **Category:** SwiftUI Correctness & Performance (`swiftui-expert-skill`, `swiftui-performance-audit`)
- **Location:**
  - `macos-app/Sources/RunlineApp/Views/PortsAndDbTabView.swift:13`, `55`
  - `macos-app/Sources/RunlineApp/Views/DockerTabView.swift:392`, `473`
  - `macos-app/Sources/RunlineApp/Views/GitAndCiTabView.swift:181`, `522`, `590`
- **Root Cause & Impact:**
  - `PortsAndDbTabView.swift:55` uses `ForEach(store.snapshot.ports, id: \.pid)`. Because `parse_lsof_listen_output` deduplicates by `(port, pid)`, a single process listening on multiple ports (e.g., Node/Vite/Docker proxy on `:3000` and `:3001`) emits multiple `PortProcess` rows with the **same `pid`**, causing SwiftUI identity collisions, duplicated/dropped rows, and broken button state.
  - `DockerTabView.swift:392` uses `ForEach(container.ports, id: \.hostPort)`, which collides if both TCP and UDP (or IPv4/IPv6) bind the same `hostPort`.
  - `PortsAndDbTabView.swift:13` uses `id: \.connectionUri` (which collides if URIs match and ties UI identity to a secret-bearing field).
  - `GitAndCiTabView.swift:181, 522, 590` and `DockerTabView.swift:473` use `ForEach(Array(...enumerated()), id: \.offset)` (positional indices).
- **Recommended Fix:**
  - Use composite stable IDs: `"\(proc.pid):\(proc.port)"` for `PortProcess`, `"\(port.hostPort):\(port.containerPort):\(port.protocol)"` for `PortBinding`, `db.kind` for `DbHealth`, and stable domain keys (e.g., `"\(file.status):\(file.path)"`, `commit.hash`, `"\(run.workflowName):\(run.branch)"`) instead of `.offset`.

---

#### [MEDIUM-06] Unescaped YAML Scalar Interpolation in `colima.yaml` Writer
- **Category:** Config Integrity & Injection (`security-audit`, `code-review-checklist`)
- **Location:**
  - `crates/adapters/src/docker/colima.rs:310-319`
- **Root Cause & Impact:**
  - `emit_colima_docker_block` formats `daemon.builder_gc_keep_storage` and `daemon.default_shm_size` directly into YAML double-quoted strings (`defaultKeepStorage: "{keep}"`, `default-shm-size: "{shm}"`) without escaping `"`, `\`, or newlines (`\n`/`\r`), and without validating format (e.g., `20GB`, `512m`). Invalid characters corrupt `colima.yaml` or inject extra YAML keys.
- **Recommended Fix:**
  - Validate `builder_gc_keep_storage` and `default_shm_size` (e.g., alphanumeric + unit suffix only, or escape `\` / `"` and reject control characters/newlines) before writing `colima.yaml`.

---

#### [MEDIUM-07] Missing Validation on Docker Container/Stack IDs & Self-PID Signal Guard
- **Category:** Defense-in-Depth & Input Validation (`cc-skill-security-review`, `code-review-checklist`)
- **Location:**
  - `crates/service/src/lib.rs:793-884`, `1175-1187`
  - `crates/adapters/src/os_macos/ports.rs:311-316`
- **Root Cause & Impact:**
  - `RunlineService::open_container_shell` and `open_container_logs_terminal` validate `container_id` with `sanitize_shell_token`, but `container_action`, `remove_container`, `stack_action`, `remove_stack`, `update_container_resources`, and `fetch_container_logs` pass raw `container_id` / `project` directly to Bollard URL paths/filters without checking non-empty / safe characters.
  - `MacOsPortScannerAdapter::kill_process` (`ports.rs:312`) checks `pid <= 1`, but does not guard against `pid == std::process::id()`, allowing an accidental self-kill if the app's own PID is ever passed.
- **Recommended Fix:**
  - Reject empty/whitespace/path-traversal `container_id` and `project` strings at the `RunlineService` boundary, and reject `pid == std::process::id()` in `kill_process`.

---

#### [MEDIUM-08] Documentation & Feature-Claim Drift (`warp` / `ghostty`, IPC Socket Path, `scan_dirs` Defaults)
- **Category:** Documentation Accuracy (`codebase-audit-pre-push`, `code-review-checklist`)
- **Location:**
  - `README.md:27`, `121`, `136`
  - `docs/ARCHITECTURE.md:42`, `88`, `116`
  - `crates/adapters/src/os_macos/terminal.rs:41-71`
  - `crates/adapters/src/ipc/mod.rs:21-22`
  - `crates/domain/src/config.rs:170`
- **Root Cause & Impact:**
  - `README.md:121` and `docs/ARCHITECTURE.md:88` advertise `"warp"` and `"ghostty"` terminal support, whereas `AppleScriptTerminalLauncher::build_script` (`terminal.rs:43-70`) only branches on `"terminal"` and defaults all other values (including `"warp"` and `"ghostty"`) to `"iTerm"`.
  - `docs/ARCHITECTURE.md:42, 116` documents `$TMPDIR/runline-<uid>.sock`, while `default_socket_path` (`ipc/mod.rs:22`) hardcodes `/tmp/runline-{uid}.sock`.
  - `README.md:27` contains `<repository-url>` placeholder; `README.md:136` shows `~/Programming` while `GitConfig::default()` uses `~/projects`.
- **Recommended Fix:**
  - Either implement `warp` / `ghostty` launch support or document only `iterm2` and `terminal` until implemented; align `default_socket_path` and `docs/ARCHITECTURE.md`; update `README.md` URL and default `scan_dirs`.

---

### LOW

#### [LOW-01] Dead Phase-0 Stubs & Type Aliases
- **Category:** Dead Code Cleanup (`codebase-audit-pre-push`, `vibe-code-auditor`)
- **Location:**
  - `macos-app/Sources/RunlineApp/Integrations/TerminalIntegration.swift:1-6` (`protocol TerminalIntegrating` unused anywhere)
  - `crates/adapters/src/os_macos/mod.rs:14-16` (`NoopPortScannerAdapter`, `NoopTelemetryAdapter`, `Iterm2LauncherStub`)
  - `crates/adapters/src/docker/mod.rs:731-732` (`NoopDockerAdapter`)
  - `crates/adapters/src/decoder/mod.rs:216` (`NoopClipboardDecoderAdapter`)
  - `crates/adapters/src/git/mod.rs:231` (`NoopGitScannerAdapter`)
  - `crates/adapters/src/llm/mod.rs:220` (`NoopLlmAdapter`)
- **Root Cause & Impact:** Leftover Phase 0 stub protocol and `Noop*`/`Stub` aliases add confusion for external contributors.
- **Recommended Fix:** Remove `TerminalIntegration.swift` and the unused `Noop*`/`Stub` aliases after confirming zero external references.

---

#### [LOW-02] Unbounded Per-Container Stats History Map in `RunlineStore`
- **Category:** Daemon Memory Efficiency (`swiftui-performance-audit`, `vibe-code-auditor`)
- **Location:**
  - `macos-app/Sources/RunlineApp/Store/RunlineStore.swift:275-312`
- **Root Cause & Impact:**
  - `perContainerCpuHistory` and `perContainerMemHistory` only remove container IDs when deleted via Runline UI (`deleteContainer` / `deleteStack`). Containers stopped/removed via `docker rm` externally accumulate stale entries in memory for the lifetime of the daemon.
- **Recommended Fix:** Prune keys in `perContainerCpuHistory` and `perContainerMemHistory` that are no longer present in `allContainers` inside `recordDockerStatsIfNeeded`.

---

#### [LOW-03] `GeometryReader` Height Feedback During SwiftUI Body Evaluation & Static Menu Hotkey Label
- **Category:** SwiftUI Layout & Lifecycle (`swiftui-performance-audit`, `swiftui-expert-skill`)
- **Location:**
  - `macos-app/Sources/RunlineApp/Views/NotchHudView.swift:146-188`
  - `macos-app/Sources/RunlineApp/AppDelegate.swift:150-156`
- **Root Cause & Impact:**
  - `NotchHudView` uses `GeometryReader` inside `.background` to trigger `store.updateChromeHeight` / `updateBodyHeight` -> `NSPanel.animator().setFrame(...)`, which can cause extra layout passes during fast state changes. (Gated by `> 1.5` threshold, keeping impact low.)
  - `AppDelegate.swift:151` builds `"Open / Close Popup (\(store.snapshot.globalHotkey))"` once at launch; `NotchPanel.swift:77` overrides `canBecomeKey` to `false` (fine currently because text inputs use `NSAlert` modals, but prevents future inline `TextField` focus).
- **Recommended Fix:** Keep `onPreferenceChange` / debounced height updates if layout jitter occurs, and document `canBecomeKey = false` limitation if inline inputs are added later.

---

#### [LOW-04] `LaunchAgent` Uses Dev Build Binary Path When Toggled During Local Dev & No `launchctl` Sync
- **Category:** macOS Packaging & UX (`macos-spm-app-packaging`)
- **Location:**
  - `crates/adapters/src/os_macos/launch_agent.rs:55-57`, `78-103`
- **Root Cause & Impact:**
  - `MacOsLaunchAgentAdapter::default_user_agent()` captures `std::env::current_exe()`. If toggled while running from `target/macos/Runline.app`, it writes the build-directory path into `~/Library/LaunchAgents/com.runline.agent.plist` instead of preferring `/Applications/Runline.app/...` or warning when outside `/Applications`.
- **Recommended Fix:** Document or prefer `/Applications/Runline.app/Contents/MacOS/RunlineApp` when installed there, or migrate to `SMAppService.mainApp` for signed macOS 13+ bundles.

---

#### [LOW-05] Duplicate Config Load on Startup, Stale Socket Detection in CLI, and Zero CLI Tests
- **Category:** Maintainability & Test Coverage (`production-code-audit`, `code-review-checklist`)
- **Location:**
  - `crates/ffi/src/lib.rs:1198-1223` vs `crates/service/src/lib.rs:88`
  - `crates/cli/src/main.rs:113`
  - `crates/cli/src/main.rs` (`0` unit tests)
- **Root Cause & Impact:**
  - `RunlineCore::new_with_options` calls `config_port.load_config()` and then `RunlineService::new` calls `ports.config.load_config()` a second time.
  - `runline status` (`crates/cli/src/main.rs:113`) checks `socket_path.exists()`, reporting `active: true` even when a stale socket file remains after an unclean daemon exit.
  - `crates/cli` has 0 tests (e.g., `emit_zsh_init_script`, CLI arg parsing).
- **Recommended Fix:** Pass `loaded_cfg` into `RunlineService::new` (or read `terminal` from `service.snapshot()`), test socket connectivity in `runline status`, and add unit tests for `crates/cli`.

---

#### [LOW-06] Predictable Temp Filename & `truncate(true)` in Sparse Disk Relocation
- **Category:** Filesystem Hygiene (`cc-skill-security-review`)
- **Location:**
  - `crates/adapters/src/docker/settings.rs:743`, `774-778`
- **Root Cause & Impact:**
  - `move_sparse_file_safely` constructs `.{file_name}.runline.{pid}.tmp` and opens with `.create(true).truncate(true)` instead of `create_new(true)`. Low risk because destination is a user-selected directory, not `/tmp`.
- **Recommended Fix:** Use `create_new(true)` (or `tempfile::NamedTempFile::new_in(parent)`) for atomic temporary disk file creation.

---

## 4. Pre-Public Release Blocker Checklist

| Check | Status | Evidence / Notes |
|---|---|---|
| **Hardcoded Secrets / PATs / API Keys / Passwords** | **PASS** | Scanned entire repo; zero hardcoded credentials. UI placeholder `"ghp_... or github_pat_..."` (`GitAndCiTabView.swift:697`) only. |
| **No Leaked Local Paths (`/Users/...`) or Personal IPs** | **PASS** | All `/Users/...` hits (`crates/adapters/src/lib.rs:105-443`) are synthetic test fixtures (`/Users/tester`, `/Users/dev`, `/Users/test`). |
| **Sensitive Credentials in macOS Keychain (No Plaintext / `UserDefaults`)** | **PARTIAL / FIX** | GitHub PAT & DB URIs stored via `keyring` (`apple-native-keyring-store`); `UserDefaults` only stores macOS security-scoped folder bookmark (`RunlineStore.swift:865`). **Fix needed:** Stop caching raw DB URI inside `AppSnapshot` (`HIGH-01`) and remove `--token` CLI flag (`HIGH-02`). |
| **Old Project Naming Cleanup (`devpulse` / `DVPS`)** | **FAIL** | Leftover `"ZGV2cHVsc2Utb2s="` (`"devpulse-ok"`) at `crates/ffi/src/lib.rs:1335` and `0x4456_5053 // 'DVPS'` at `GlobalHotkeyMonitor.swift:39` (`MEDIUM-02`). |
| **`.gitignore` & Untracked Artifacts Hygiene** | **PARTIAL / FIX** | `.DS_Store`, `/target/`, `/dist/`, `/macos-app/.build/`, `/macos-app/Lib/` ignored; working tree clean. Add `.env*`, `*.log`, `*.dmg`, `*.zip`, `*.dSYM`, IDE dirs (`MEDIUM-03`). |
| **Open-Source Legal / License File** | **FAIL** | No `LICENSE` file in repo root despite `license = "MIT"` in `Cargo.toml:15` (`MEDIUM-01`). |
| **Clean Build & Deployment Target (`macOS 14.0`)** | **FAIL** | Rust builds without `MACOSX_DEPLOYMENT_TARGET=14.0`, emitting macOS `27.2` vs `14.0` linker warnings (`HIGH-05`). |
| **CI/CD & Release Distribution Readiness** | **FAIL** | No `.github/workflows/`, no Hardened Runtime / `NSAppleEventsUsageDescription` / notarization / `.zip`+SHA256 packaging (`MEDIUM-03`). |

---

## 5. Phased Remediation Plan

### Phase 1: Security & Public Blockers (Must Complete Before Making Repo Public)
1. **Add `LICENSE` (`MIT`) & Clean Naming (`MEDIUM-01`, `MEDIUM-02`):**
   - Create root `LICENSE` (MIT) and add License section + real clone URL to `README.md`.
   - Replace `"ZGV2cHVsc2Utb2s="` in `crates/ffi/src/lib.rs:1335` with `"cnVubGluZS1vaw=="` and `0x4456_5053` in `GlobalHotkeyMonitor.swift:39` with `0x524E_4C4E // 'RNLN'`.
   - Expand `.gitignore` for `.env*`, `*.log`, `*.dmg`, `*.zip`, `*.dSYM`, `.vscode/`, `.idea/`.
2. **Harden Credential Handling & CLI Hooks (`HIGH-01`, `HIGH-02`, `HIGH-03`):**
   - Strip Keychain credentials from `DbHealth.connection_uri` in `AppSnapshot`; load URI on-demand when copying.
   - Fix `flush_redis` to verify `+OK` on `AUTH`, unify Keychain service name, enforce loopback-only when unencrypted, and validate host/port against config.
   - Redact/filter sensitive commands in `zsh` `preexec` / `hook start`, single-quote-escape `exe` in `emit_zsh_init_script`, and remove `--token` flag from `runline secret set-github-pat` in favor of masked TTY input / stdin.
   - Enforce strict `^[A-Za-z0-9._-]+/[A-Za-z0-9._-]+$` validation in `AppConfig::validate()` and `normalize_github_repos()`, and hex-validate `head_sha` in `GitHubActionsAdapter`.
3. **Fix macOS Deployment Target & Packaging Basics (`HIGH-05`, `MEDIUM-03`):**
   - Set `MACOSX_DEPLOYMENT_TARGET=14.0` in `Makefile` (`rust-build`, `check`).
   - Add `NSAppleEventsUsageDescription` and `LSApplicationCategoryType` to `Info.plist`, add entitlements for Hardened Runtime (`com.apple.security.automation.apple-events`), and create `.github/workflows/ci.yml` for `macos-latest`.

### Phase 2: Stability, Concurrency & FFI Safety
1. **Eliminate Blocking I/O on Tokio Workers & Lock-Across-I/O (`HIGH-04`):**
   - Offload `KeyringSecretStore`, `ConfigPort::save_config`, `LaunchAgentPort`, `TerminalLauncher`, and `sysctl`/`ps` calls in `settings.rs` onto `tokio::task::spawn_blocking`.
   - Cache `github_pat_configured` (and/or PAT presence) instead of reading Keychain on every 20s poll; drop `self.state.write().await` before disk I/O in `update_git_ci_config`.
   - Cache the active Docker socket / `Bollard` client in `BollardDockerAdapter`.
2. **Bound All Subprocesses, Logs & IPC Connections (`HIGH-06`):**
   - Add `tokio::time::timeout` + `kill_on_drop(true)` to `lsof`, `ps`, `lms`, and `osascript` calls; reject leading `-` in `unload_model`.
   - Cap `fetch_logs` stream size/duration and bound IPC `handle_client` line size (64 KiB), idle timeout, and concurrent connections; move socket into a `0700` user runtime directory.
3. **Harden UniFFI Lifecycle & Build Timer Correlation (`HIGH-07`, `MEDIUM-04`, `MEDIUM-07`):**
   - Dispatch `StateListener` callbacks from a dedicated OS thread (not Tokio worker threads) and handle `RunlineCore::drop` safely via `shutdown_timeout` without panicking if dropped in an async context.
   - Fix `crates/service/src/lib.rs:646` to match `build.id == id` strictly.
   - Validate `container_id` / `project` in `RunlineService` actions and reject self-PID in `kill_process`.

### Phase 3: Polish, SwiftUI Correctness & Refactor
1. **Fix SwiftUI `ForEach` Identities & Memory Pruning (`MEDIUM-05`, `LOW-02`, `LOW-03`):**
   - Replace duplicate/unstable `ForEach` IDs (`PortsAndDbTabView.swift:13, 55`, `DockerTabView.swift:392, 473`, `GitAndCiTabView.swift:181, 522, 590`) with stable composite keys.
   - Prune removed containers from `perContainerCpuHistory` / `perContainerMemHistory` in `RunlineStore`.
2. **YAML Escaping, Docs Sync & Dead Code Removal (`MEDIUM-06`, `MEDIUM-08`, `LOW-01`, `LOW-04`, `LOW-05`, `LOW-06`):**
   - Escape/validate YAML scalars in `colima.rs:310-319`.
   - Implement `warp`/`ghostty` in `AppleScriptTerminalLauncher` or update `README.md` / `docs/ARCHITECTURE.md` to match supported terminals and IPC socket path.
   - Remove `TerminalIntegration.swift` and `Noop*`/`Stub` aliases, eliminate double `load_config()` in `RunlineCore::new_with_options`, check socket connectivity in `runline status`, use `create_new(true)` for sparse disk temp files, and add unit tests for `crates/cli`.

---

## 6. Phase 3 Remediation — Closure Table

| Finding | Resolution | Status |
|---|---|---|
| **MEDIUM-05** SwiftUI `ForEach` identity collisions | Replaced duplicate/unstable IDs with stable composite keys: `PortsAndDbTabView.swift` (`id: \.kind` for DBs, `compositeId = "\(pid):\(port)"` for ports), `DockerTabView.swift` (`compositeId = "\(hostPort):\(containerPort):\(`protocol`)"` for bindings, `LogLineRow(id: "\(container.id):\(idx):\(line)")` for logs), `GitAndCiTabView.swift` (`compositeId = "\(workflowName):\(branch)"`, `"\(status):\(path)"`, `id: \.hash`). | ✅ Resolved |
| **LOW-02** Unbounded per-container stats history | `RunlineStore.recordDockerStatsIfNeeded` now prunes `perContainerCpuHistory` / `perContainerMemHistory` keys absent from `allContainers`. | ✅ Resolved |
| **LOW-03** `GeometryReader` feedback + static hotkey label | `NotchPanel.canBecomeKey = false` documented with comment for future inline input; `AppDelegate.setupStatusBar` refreshes `toggleMenuItem` title from `snapshot.globalHotkey` on every snapshot. | ✅ Resolved |
| **MEDIUM-06** Unescaped YAML scalar in `colima.yaml` | Added `validate_docker_size_literal` (rejects control chars, quotes, backslash, `#`/`:`/space, enforces numeric+unit syntax) and `emit_colima_docker_block` validates `builder_gc_keep_storage` / `default_shm_size` before writing. | ✅ Resolved |
| **LOW-06** Predictable temp filename + `truncate(true)` | `move_sparse_file_safely` uses unique `.nanos.seq` suffix; `copy_sparse_file_fast` opens destination with `OpenOptions::new().write(true).create_new(true)`. | ✅ Resolved |
| **LOW-01** Dead Phase-0 stubs & `Noop*` aliases | Removed `TerminalIntegration.swift` and all `Noop*` / `Iterm2LauncherStub` aliases after confirming zero references. | ✅ Resolved |
| **LOW-04** LaunchAgent dev-build path | `MacOsLaunchAgentAdapter::default_user_agent` prefers `/Applications/Runline.app/Contents/MacOS/RunlineApp` when present (documented). | ✅ Resolved |
| **LOW-05** Duplicate `load_config`, stale socket, zero CLI tests | `RunlineCore::new_with_options` loads config once and passes it to `RunlineService::new_with_config`; `runline status` uses `is_socket_reachable` (live `UnixStream::connect` probe); added 4 `runline-cli` unit tests (`emit_zsh_init_script`, CLI arg parsing, `--token` rejection, socket reachability). | ✅ Resolved |
| **MEDIUM-08** Documentation drift | `README.md` and `docs/ARCHITECTURE.md` synced: terminals documented as `iterm2`/`terminal` only, clone URL `https://github.com/muhammadwildanskyyy/runline.git`, default `scan_dirs = ["~/projects"]`, IPC socket path `~/Library/Application Support/Runline/runline-<uid>.sock`. | ✅ Resolved |

### Verification (final)

| Check | Result |
|---|---|
| `cargo fmt --all -- --check` | ✅ PASS |
| `cargo clippy --workspace --all-targets -- -D warnings` | ✅ PASS (zero warnings) |
| `cargo test --workspace` | ✅ PASS (51 tests; `runline-cli` now has 4 passing unit tests) |
| `make check` / `make app` | ✅ PASS (clean macOS 14.0 build; `MACOSX_DEPLOYMENT_TARGET=14.0` resolves the 27.2-vs-14.0 linker warning) |

> Note: the only remaining linker messages are benign `ld: warning: search path '/Library/Developer/CommandLineTools/...' not found` from building with Command Line Tools (no full Xcode), unrelated to the deployment-target mismatch fixed in `HIGH-05`.
