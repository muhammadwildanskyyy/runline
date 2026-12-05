# Runline (Runtime + Pipeline) — Architecture & System Documentation

**Runline** is a native macOS Developer Notch HUD & CLI companion built with a **Rust core** (Hexagonal / Ports & Adapters architecture) and a **SwiftUI/AppKit frontend** connected through **UniFFI** (`runline_core`).

---

## 1. High-Level System Overview

```mermaid
flowchart TB
    subgraph UI["macOS Frontend (SwiftUI / AppKit)"]
        App["RunlineApp (NotchPanel + MenuBar)"]
        Store["RunlineStore (@Published State)"]
        Tabs["Tabs: Docker | Ports & DB | Git & CI | System & LLM | Settings"]
        App --> Store --> Tabs
    end

    subgraph FFI["UniFFI Bridge (crates/ffi)"]
        Core["RunlineCore (Arc<RunlineService>)"]
        Listener["StateListener Callback"]
    end

    subgraph Service["Application Service (crates/service)"]
        Svc["RunlineService + Adaptive Poll Loops"]
        State["RwLock<ServiceState> + Broadcast Channel"]
        Svc --> State
    end

    subgraph Domain["Pure Domain (crates/domain)"]
        Entities["Entities: Container, CiRepoStatus, DirtyGitRepo, PortProcess, DbHealth, LlmModel, SystemTelemetry"]
        Config["AppConfig (~/.config/runline/config.toml)"]
        Ports["Port Traits (12 async/sync traits)"]
    end

    subgraph Adapters["Infrastructure Adapters (crates/adapters)"]
        Docker["BollardDockerAdapter (Docker Desktop / Colima / OrbStack)"]
        PortsScan["MacOsPortScannerAdapter (lsof + kill + tunnels)"]
        Db["TcpWireDbProbeAdapter (Postgres / Redis / Mongo)"]
        Llm["HttpLocalLlmAdapter (Ollama / LM Studio)"]
        CiCd["GitHubActionsAdapter (Actions + Deployments + Check Runs + Commit Status)"]
        Git["Git2ScannerAdapter (git2 working tree + all local branches)"]
        Ipc["UnixSocketIpcServer (~/Library/Application Support/Runline/runline-$UID.sock)"]
        Os["MacOsTelemetryAdapter, KeyringSecretStore, LaunchAgent, Terminal"]
    end

    CLI["runline CLI (crates/cli)"] -->|NDJSON over Unix Socket| Ipc
    Tabs -->|Actions| Core
    Core --> Svc
    State -->|Snapshot Push| Listener --> Store
    Svc --> Ports
    Adapters -.->|Implements| Ports
```

---

## 2. Workspace Structure (5 Rust Crates + Swift App)

| Component | Path | Responsibility |
| --- | --- | --- |
| **Domain** | `crates/domain` | Pure business entities, config schema (`AppConfig`), `StatusLevel` evaluation, `Docker` compose grouping, idle-battery rules, and 12 port traits. Zero async runtime or OS I/O dependencies. |
| **Adapters** | `crates/adapters` | Concrete implementations of all domain ports (`bollard`, `git2`, `reqwest`, `keyring`, `lsof`, macOS `sysctl`/IOKit, Unix domain socket IPC, TOML config loader). |
| **Service** | `crates/service` | Orchestrates polling loops, Docker event streaming, IPC message handling, build timers, auto-caffeinate, alert generation, and snapshot broadcasting. |
| **FFI** | `crates/ffi` | Exposes `RunlineCore` and `Ffi*` records/enums via `uniffi`, plus `uniffi_bindgen` binary to generate Swift bindings and C headers (`runline_coreFFI`). |
| **CLI** | `crates/cli` | Companion binary `runline` for `status`, `init zsh`, `hook start/finish`, `ping`, and `secret set-github-pat`. |
| **macOS App** | `macos-app/` | SwiftPM executable target `RunlineApp` linking `librunline_core.a` and `runline_coreFFI`, rendering the Notch HUD panel (`NotchPanel`), Menu Bar item, and 5-tab UI. |

---

## 3. Domain Layer (`crates/domain`)

### Key Entities (`crates/domain/src/entities/`)
- **Containers & Docker**: `Container`, `ComposeStack`, `ContainerState`, `ContainerHealth`, `ContainerStats`, `DockerDaemonSettings`, `DockerResourceSettings`, `DockerRuntimeKind`.
- **Networking & Databases**: `PortProcess`, `ActiveTunnel` (`Ssh`, `Kubectl`, `Ngrok`, `Cloudflared`), `DbHealth`, `DatabaseKind` (`Postgres`, `Redis`, `Mongo`).
- **Git & CI/CD**:
  - `CiRepoStatus` (`repo`, `workflow_name`, `branch`, `state`: `Running | Success | Failure | Unknown`, `html_url`).
  - `DirtyGitRepo` (`path`, `name`, `current_branch`, `uncommitted_files`, `unpushed_commits`, `dirty_files: Vec<DirtyFileEntry>`, `unpushed_commit_items: Vec<UnpushedCommitEntry>`, `branches: Vec<GitBranchStatus>`).
- **System, LLM & Utilities**: `SystemTelemetry` (`memory_pressure`, `swap_used_bytes`, `on_battery`, `caffeinate_active`), `LlmModel` (`Ollama`, `LmStudio`), `DecodedClip` (`Jwt`, `UnixTimestamp`, `Json`, `UrlEncoded`, `Base64`), `BuildTimer`, `BannerPing`, `AlertEvent`.

### Port Traits (`crates/domain/src/ports/mod.rs`)
1. `ConfigPort` — load/save `~/.config/runline/config.toml`
2. `DockerPort` — container lifecycle, logs, events, daemon resource settings
3. `PortScannerPort` — listening TCP ports, active tunnels, process kill
4. `DbProbePort` — TCP/wire health checks & Redis `FLUSHALL`
5. `LlmPort` — list & unload local LLM models
6. `CiProviderPort` — fetch GitHub Actions & Vercel deployment/check status
7. `GitScannerPort` — scan local repos for dirty files & unpushed commits across branches
8. `ClipboardDecoderPort` — decode JWT, timestamps, JSON, Base64, URL strings
9. `SystemTelemetryPort` — macOS memory pressure, swap, battery, `caffeinate` assertion
10. `TerminalLauncher` — open shell/log tabs in configured terminal (`iterm2`, `terminal`)
11. `SecretStorePort` — macOS Keychain read/write
12. `LaunchAgentPort` — manage `~/Library/LaunchAgents/com.runline.agent.plist`

---

## 4. Infrastructure Adapters (`crates/adapters`)

### 4.1 CI/CD & Vercel Status (`crates/adapters/src/cicd/mod.rs`)
`GitHubActionsAdapter` reads the GitHub PAT from macOS Keychain (`service: com.runline.github`, `account: pat`) and queries up to 4 GitHub REST endpoints per tracked `owner/repo`:
1. `GET /repos/{repo}/actions/runs?per_page=1` — latest workflow run (any branch), extracting `head_sha` and `head_branch`.
2. `GET /repos/{repo}/deployments?per_page=5` + `statuses?per_page=1` — prefers the newest deployment created by `vercel`, retaining its commit `sha`.
3. `GET /repos/{repo}/commits/{commit_ref}/check-runs?per_page=20` — uses `head_sha` (or `HEAD`) to detect Vercel Check Runs (`queued` / `in_progress` → `Running`).
4. `GET /repos/{repo}/commits/{commit_ref}/status` — fallback commit status prioritizing Vercel contexts.

`select_extra_status` ensures that a `Running` (yellow) Vercel Check Run or Commit Status on the newly pushed commit overrides a stale `Success` (green) deployment from an earlier commit.

### 4.2 Local Git Scanner (`crates/adapters/src/git/mod.rs`)
`Git2ScannerAdapter` walks configured `scan_dirs` (depth ≤ 2, skipping `.git`, `target`, `node_modules`) and inspects each repository using `git2`:
- **Working Tree (`dirty_files`)**: `StatusOptions` with `include_untracked(true)` and `recurse_untracked_dirs(true)` (capped at 50 entries) capturing file `name`, relative `path`, and short status (`M`, `A`, `D`, `R`, `U`, `?`).
- **All Local Branches (`branches`)**: iterates `repo.branches(Some(BranchType::Local))`, computes `ahead` count against each branch's upstream, and walks unpushed commits (`hash` 7 chars + `summary`, capped at 50 per branch).

### 4.3 Docker & Runtime Settings (`crates/adapters/src/docker/`)
- Auto-discovers sockets across active Docker CLI contexts, Docker Desktop (`~/.docker/run/docker.sock`), Colima (`~/.colima/default/docker.sock`), OrbStack (`~/.orbstack/run/docker.sock`), and `/var/run/docker.sock`.
- Supports live container stats, compose stack grouping, build cache pruning, and editing Colima YAML / Docker Desktop `settings.json` (preserving unrelated keys).

### 4.4 Unix Socket IPC (`crates/adapters/src/ipc/mod.rs`)
`UnixSocketIpcServer` binds a `0600`-permissioned Unix domain socket inside a `0700` user-owned directory (`~/Library/Application Support/Runline/runline-<uid>.sock`, or `$TMPDIR/runline-<uid>/runline-<uid>.sock` when `HOME` is unset) accepting bounded NDJSON `IpcMessage` lines from `runline` CLI:
- `BuildStart` / `BuildFinish` (from `zsh` `preexec`/`precmd` hooks)
- `Ping` (transient HUD banner notification)

---

## 5. Service Orchestration & Adaptive Polling (`crates/service/src/lib.rs`)

`RunlineService` manages state behind `Arc<RwLock<ServiceState>>` and pushes `AppSnapshot` updates over a `tokio::sync::broadcast` channel:
- **Expanded Docker Loop (2s)**: refreshes Docker containers *with stats* only while `hud_expanded == true`.
- **Adaptive Background Loop (10s base tick)**:
  - Every **10s**: ports, tunnels, system telemetry; Docker (without stats) when HUD is collapsed.
  - Every **20s**: database probes and local LLM model checks.
  - **Git & CI/CD adaptive interval**:
    - **10s** when GitHub PAT is configured and any CI status is `Running` (catches fast Vercel builds).
    - **20s** when GitHub PAT is configured and idle.
    - **40s** when no PAT is configured (protects GitHub's 60 req/hr unauthenticated rate limit).
- **Docker Event Stream**: listens to Docker daemon events for instant container state refresh and crash/OOM alert notifications.

---

## 6. Swift macOS Frontend & Build Pipeline

- **UniFFI Generation (`Makefile`)**:
  1. `rust-build`: compiles `runline-ffi` (`librunline_core.a` / `.dylib`) and `runline-cli` (`runline`) for `aarch64-apple-darwin` release.
  2. `bindings`: runs `uniffi-bindgen` to generate `runline_core.swift`, `runline_coreFFI.h`, and `module.modulemap` into `macos-app/`.
  3. `swift-build` & `app`: builds `RunlineApp` via SwiftPM (`swift build -c release --arch arm64`), bundles `target/macos/Runline.app` (`LSUIElement = true`, `CFBundleIdentifier = com.runline.app`), and ad-hoc codesigns it.
- **State Management**: `RunlineStore` (`ObservableObject`) holds all `@Published` UI state (including expandable tree sets `expandedCiRepos`, `expandedGitRepos`, `expandedDirtySubRepos`, `expandedUnpushedSubRepos`, `isWatchedFoldersExpanded`, and `selectedGitBranches`) without relying on `@State` macros, ensuring compatibility with Apple CommandLineTools Swift toolchains.
