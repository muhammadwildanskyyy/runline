# Runline (Runtime + Pipeline) — User Guide

**Runline** is a lightweight macOS Notch HUD & Menu Bar companion (plus CLI) for monitoring your local developer runtime (Docker, ports, tunnels, databases, local LLMs, system memory) and your code pipeline (GitHub Actions, Vercel deployments, and local Git repositories).

---

## 1. Requirements

- **OS**: macOS 14.0 (Sonoma) or newer on **Apple Silicon (`arm64`)**
- **Build Tools** (when building from source):
  - Rust toolchain (`rustup` / `cargo` ≥ 1.85) with target `aarch64-apple-darwin`
  - Apple Command Line Tools (`xcode-select --install`) or Xcode
  - `make`
- **Optional Runtimes** (auto-detected if installed):
  - Docker Desktop, Colima, or OrbStack
  - Ollama or LM Studio
  - `zsh` (for shell command timer hooks)

---

## 2. Download, Build & Install

### Option A: Build & Run from Source

1. **Clone the repository**:
   ```sh
   git clone https://github.com/muhammadwildanskyyy/runline.git runline
   cd runline
   ```

2. **Build the macOS app and CLI**:
   ```sh
   make app
   ```
   This compiles the Rust core (`librunline_core.a`) and CLI (`target/aarch64-apple-darwin/release/runline`), generates Swift UniFFI bindings, and creates `target/macos/Runline.app`.

3. **Launch Runline**:
   ```sh
   make run
   ```
   *(If an older instance is already running, restart it with `pkill -x RunlineApp; make run`.)*

4. **Package standalone release artifacts (optional)**:
   ```sh
   make release
   ```
   This outputs `dist/Runline.app` and `dist/runline`.

5. **Install the `runline` CLI into your `PATH` (recommended)**:
   ```sh
   cp target/aarch64-apple-darwin/release/runline /usr/local/bin/runline
   # or ~/.local/bin/runline if ~/.local/bin is in your PATH
   ```

---

## 3. Initial Setup

### 3.1 Open the HUD
- Click the **Runline** icon in the macOS Menu Bar or hover/click the Notch HUD pill.
- Default global hotkey: **`Cmd + Shift + D`** (configurable in `~/.config/runline/config.toml`).

### 3.2 Enable Zsh Build Timer Hooks (Optional)
Track long-running terminal commands (>10s by default) in the Notch HUD and trigger automatic `caffeinate` while builds run:

Add this line to your `~/.zshrc`:
```zsh
eval "$(runline init zsh)"
```
Reload your shell (`source ~/.zshrc`). You can also send manual notifications to the HUD anytime:
```sh
runline ping "Deploy finished" --status ok
runline ping "Migration warning" --status warn
runline ping "Build failed" --status error
```

Check CLI & socket status anytime with:
```sh
runline status
```

### 3.3 Track GitHub Actions & Vercel Deployments
1. Open the **Git & CI** tab in Runline.
2. Click **Set GitHub PAT** (or run via CLI):
   ```sh
   runline secret set-github-pat
   ```
   Your Personal Access Token is stored securely in **macOS Keychain** (`com.runline.github`)—never in plaintext config files.
   - *Permissions needed*: `repo` (for private repos) or `public_repo` (for public repos), plus `actions:read` / `deployments:read` / `checks:read`.
3. Click **Add Repo** and enter `owner/repo` (e.g. `vercel/next.js`).
4. When a repo has both GitHub Actions and Vercel:
   - Runline groups them under the repo name with an expandable `>` toggle.
   - Pushing a commit turns both **GitHub Actions** and **Vercel** yellow (`Running`) while building, then green (`Success`) or red (`Failure` with an **Open Failed Logs** button).

### 3.4 Watch Local Git Repositories
1. In the **Git & CI** tab under **Local Git Repositories**, expand **Watched Folders (`>`)** and click **Add Folder…** to pick workspace folders via Finder.
2. Any repository with uncommitted changes or unpushed commits appears in the list:
   - Click `>` on a repository to inspect its **`dirty (N)`** files (with status badge, filename, and relative path) and **`unpushed (N)`** commits (short hash + commit message).
   - Use the **branch selector dropdown** next to the repository name to switch and inspect unpushed commits on any other local branch.

---

## 4. Feature Overview by Tab

| Tab | What You Can Do |
| --- | --- |
| **Docker** | View Compose stacks & standalone containers, start/stop/restart/remove containers, inspect live CPU/RAM charts, view logs or open a shell in your terminal, prune unused images/build cache. |
| **Ports & DB** | Inspect listening TCP ports (default range `3000–9000` + `5432`, `6379`, `27017`), detect active tunnels (`ssh`, `kubectl`, `ngrok`, `cloudflared`), kill processes (`SIGTERM` / `SIGKILL`), check Postgres/Redis/Mongo health, and flush Redis. |
| **Git & CI** | Track GitHub Actions & Vercel builds, manage watched local folders, inspect dirty files & unpushed commits per branch, and toggle **Launch at Login** (`LaunchAgent`). |
| **System & LLM** | Monitor macOS memory pressure, swap, battery, toggle manual Caffeinate, view/unload Ollama or LM Studio models, and decode clipboard artifacts (JWT, Unix timestamps, JSON, Base64, URL-encoded strings). |
| **Settings (Gear Icon)** | View/edit Docker Desktop or Colima CPU, RAM, swap, and disk settings, and control Docker Desktop daemon state. |

---

## 5. Configuration (`~/.config/runline/config.toml`)

Runline works out of the box with built-in defaults. To customize, create or edit `~/.config/runline/config.toml`:

```toml
[general]
terminal = "iterm2" # "iterm2" or "terminal"
global_hotkey = "Cmd+Shift+D"
command_timer_threshold_secs = 10
idle_container_battery_hours = 2

[ports]
ranges = [[3000, 9000]]
include = [5432, 6379, 27017]
exclude = []

[llm]
ollama_url = "http://localhost:11434"
lm_studio_url = "http://localhost:1234"

[git]
scan_dirs = ["~/projects"]

[cicd.github]
enabled = true
repos = ["owner/repo"]

[presets]
dev = ["postgres", "redis"]
```

---

## 6. Troubleshooting

- **App doesn't reflect a new build**: Run `pkill -x RunlineApp; make run` so macOS doesn't reuse an already-running background instance.
- **`runline status` says socket unreachable**: Make sure `Runline.app` is running; the GUI app hosts the Unix IPC socket.
- **GitHub/Vercel rate limit or missing private repo status**: Ensure your GitHub PAT is saved via **Set GitHub PAT** in the app or `runline secret set-github-pat`.
- **Logs**: Application logs are written to `~/Library/Logs/Runline/runline.log`.

---

## 7. License

Runline is released under the [MIT License](LICENSE).
