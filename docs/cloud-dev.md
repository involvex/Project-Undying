# Grok Build cloud development

Cloud agents run on Ubuntu microVMs. They do not have the Windows LAN scripts, the Steam install, or `local-data/`. Use this file for cloud setup. Native play stays on `scripts/infra.ps1`.

The committed source of truth is [`.cursor/environment.json`](../.cursor/environment.json). Builds read that file from `main` after it is merged. Until then, paste the same three strings into the Cloud Agents dashboard.

## Dashboard fields

Paste these strings exactly. They match `.cursor/environment.json`.

**Base install script**

```bash
sudo apt-get update && sudo apt-get install -y --no-install-recommends build-essential cmake clang pkg-config libssl-dev perl ca-certificates curl git docker.io docker-compose-v2 && sudo usermod -aG docker ubuntu && (command -v rustup >/dev/null || curl --proto '=https' --tlsv1.2 -sSf https://sh.rustup.rs | sh -s -- -y --profile minimal) && export PATH="$HOME/.cargo/bin:$PATH" && (command -v cargo-nextest >/dev/null || cargo install cargo-nextest --locked) && cd /tmp && curl -fsSL https://github.com/casey/just/releases/download/1.60.0/just-1.60.0-x86_64-unknown-linux-musl.tar.gz -o just-1.60.0.tar.gz && tar -xzf just-1.60.0.tar.gz just && sudo install -m 0755 just /usr/local/bin/just && just --version
```

**Install script**

```bash
export PATH="$HOME/.cargo/bin:$PATH" && cargo fetch --locked
```

**Start script**

```bash
exec sudo dockerd
```

`baseInstall` and `install` share the Install timeout (default 90 minutes). `cargo-nextest` is installed in Base install because a source build is slow. Feature-branch agents reuse the Build disk and re-run `install` when dependencies change. Do not add a `cargo test --no-run` warm-up unless Build logs show agents spending too long compiling; a full workspace warm-up can hit the timeout.

Rust comes from `rust-toolchain.toml` (currently 1.95.0) after rustup is installed. OpenSSL is vendored on Linux, so the Windows scoop OpenSSL / `OPENSSL_NO_VENDOR` steps do not apply. Base install also installs `docker.io` + `docker-compose-v2` and pinned `just` 1.60.0 to `/usr/local/bin`, so `just docker-config` and `just infra-up` work in cloud; the Start script execs `sudo dockerd` on each boot because the Ubuntu package ships no init script (`sudo service docker start` cannot work).

## Dashboard checklist

1. Install the Cursor GitHub and GitLab apps on `involvex/cursed-mists` (GitLab: `Involvex/cursed-mists`).
2. Create or open the Cloud Agents environment. Point it at the repo `.cursor/environment.json`, or paste the three fields above.
3. If an older environment still names `Project-Undying`, repoint it to `cursed-mists`.
4. Set the default repository to `involvex/cursed-mists` and the base branch to `main`.
5. Add secrets by **name only** as Runtime Secrets. Do not paste secret values into the repo, the environment scripts, or chat. Typical names: `NW_SECRET_SIGNING_KEY`, `NW_SECRET_GLOBAL_DATABASE_PASSWORD`, `NW_SECRET_WORLD_1_DATABASE_PASSWORD`.
6. Trigger a Build. Confirm it finishes in the Builds tab before the Install timeout.
7. Start one cloud agent on `main` and run a no-content unit subset, for example `cargo test -p nw-login --offline --lib`.

## What cloud agents can run

- Compile and unit-test crates that do not need Steam data or `local-data/`.
- When a task needs Postgres, Redis/Valkey, or NATS: copy `deploy/.env.example` to `deploy/.env`, set local passwords, then `just infra-up`. The Start script only starts the Docker daemon.
- `just docker-config` is safe. Do not `docker build` the game images unless the task is the Docker cutover.

## What cloud agents cannot run

- `scripts/lan-*.ps1`, `scripts/infra.ps1`, and the native Windows LAN stack.
- `content-tool content build` and any test that needs `NW_GAME_DIR` / `NW_CONTENT_DIR` or `local-data/captures`.
- Launching `NewWorld.exe` or CursedMistsLauncher.

Prefer `cargo test -p <crate>` or `cargo nextest run -p <crate>` without `local-data` / `infra` features unless Docker infra is up.
