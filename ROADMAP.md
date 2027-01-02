# ROADMAP.md

Cursed Mists is a strictly private project: no public release, no public
deployment, and no social-media announcements. Work runs in two lanes:

- **Cloud** — everything that needs no local game data: infra, protocol,
  database and migrations, login and bus.
- **Local** — everything that needs the own game installation on the Windows
  PC: content and collision builds, the full sim tests, and real runs in the
  Windows client.

Public deployment, a public domain, and social media are deliberately paused
(see "Paused" below).

Fallback: tag `pre-cursed-mists-main` on the frozen stand before the rename.

## Cloud

Done:

- [x] GitHub CI workflows from PR #7: `cargo fmt`, game-data guard, `cargo
  clippy`, workspace tests without launcher/sim, `cargo deny`, script and web
  tests, Docker Compose parse, and the Windows launcher check
- [x] Cursor Cloud Env from `.cursor/environment.json` and `docs/cloud-dev.md`
  (Docker and pinned `just` in the base install, `dockerd` in the start
  script); first cloud Build succeeded, `nw-login` offline smoke and
  `just infra-up` green
- [x] Infra CI job with PostgreSQL, Valkey and NATS service containers running
  the `nw-db`, `nw-login` and `nw-bus` infra tests (no sim tests, no full
  `just check`)
- [x] Synthetic migration tests in `nw-db`: fresh-database run with idempotent
  rerun, and upgrade from the older schema basis (global through `0014`,
  world through `0055`) with synthetic rows; migration `0021` completes the
  sealed-contacts steps of `0015`/`0016` outside the public schema

Open:

- [ ] Sim `fast` tests in CI without `local-data` (fixtures); the full sim
  tests stay local
- [ ] Docker build and `test-infra` smoke of the Compose app services (after
  the disk move); the native Windows LAN stack stays the daily driver until
  then
- [ ] Optional GitLab CI on the private mirror (GitHub remains the PR check)
- [ ] Launcher self-update signing
- [ ] Linux launcher prepare path
- [x] Re-smoke one fresh cloud agent from a Build that includes Docker and
  `just` (agent-triggered rebuilds were rejected before writing logs;
  website/auto Build works)
- [ ] Dashboard: repoint environment and default repo to `cursed-mists` if
  they still show the old name

## Local

- [ ] **Private client backup before 31.01.2027** (2027-01-31): secure the own
  game installation and the launcher/patch stand before client or content
  changes continue
- [ ] Next local play milestone: **Login → Tutorial → start beach → save →
  re-login** (Login → Tutorial → Startstrand → Speichern → erneutes
  Anmelden), as a real Windows-client run against the local LAN stack
- [ ] Play the Windows client through the launcher against the local LAN
  stack
- [ ] Copy retail capture ledgers into `local-data/captures` so
  `client-bot fleet` can run on this PC
- [x] Build content and collision from the own installation (`just content`,
  `just collision`) and check the tables
- [ ] Run the full sim tests (`just test-sim-fast`, `just test-sim-slow`)
  with local data
- [ ] Supply `Server.pak` so `content-tool ai-data` can build
  `mobs/ai-data.bin`, then rerun the sim tests (2027-01-02: fast 3575 passed /
  6 ai-data failures; slow 81 passed / 60 ai-data failures, 3 `player_drive`
  aborted at the 14-minute global timeout, 20 not run)
- [ ] Keep the realm-data zip as fallback if a content-from-install table is
  still missing (the AI data needs `Server.pak`)
- [ ] On upgraded LAN databases, read leftover `email_enc` /
  `totp_secret_enc` values or move enrolled authenticators onto the current
  `account_totp` table
- [ ] Decide on the 1 legacy `email_enc` value on this LAN DB (checked
  2027-01-02, see Done): it is XChaCha20-Poly1305 (migration 0013) and the
  current AES-256-GCM sealed-contact code cannot open it; add an old-format
  reader or accept the loss (password login unaffected)
- [ ] Investigate why the LAN `sim` died on 2027-01-02 (log ends 12:34Z with
  tick-late / slow-COMMIT warnings, no panic; port 9102 closed while the rest
  of the stack stayed up)
- [ ] Commissioned Cursed Mists artwork

## Paused (deliberate)

- [ ] Public deployment (multi-layer public deployment on Linux/Docker) —
  paused; the project stays private
- [ ] Public domain purchase — paused (no budget, no public release)
- [ ] Social media and public announcements — paused

## Done

- [x] Phase 0: freeze `pre-cursed-mists-main`, inventory of the integration
  basis, client exe hash match on the local Steam library, migration map,
  visibility audit, this file
- [x] Phase 1: nextest / sim-tests / client-bot harness; keep `nw-testclient`;
  `!echo` and `!wear` present
- [x] Phase 2: integration branch on the checked base
- [x] Phase 3a: older schema stand kept (global `0012`–`0014`, world `0055`);
  later migrations applied on top (global `0015`–`0020`, world `0091`–`0095`)
- [x] Phase 3b: `scripts/lan-*.ps1` and `prepare.ps1` on 8443/8080, workers=1,
  `target-lan`; LAN login smoke 404 JSON
- [x] Phase 3c: Tauri launcher of the LAN stack, PS1 exe-patcher,
  `nw-client-patch`, `patch_check` pin/own-install
- [x] Phase 4: single-layer default; map-cut 16 blocks; director
  `blocks assigned` layer=1; `sim-script-sweep` 5/5; movement replay 4/4;
  `nw-testclient` entered the world and `!echo` passed. `client-bot fleet`
  needs retail captures that are not on this PC
- [x] Phase 5: `content-tool content build` + `check-tables` (113 tables,
  0 errors) on client build 25810808; realm-data scripts retired; `ai-data`
  skipped without `Server.pak`
- [x] Phase 6: mists-admin live/staff/issues/settings/coverage; durable
  sessions; local LAN pages 200 after restart; Windows
  `restart = "command"` via `lan-restart-sims.ps1`
- [x] Phase 7: Cursed Mists names on launcher, admin, LAN scripts, and player
  docs; `NW_*` and the existing protocol header names unchanged
- [x] Phase 8: Windows unpatch UI; signed `/launcher/client-patch` serial 1;
  layer chooser hidden unless a world advertises more than one layer;
  self-update stays off
- [x] Phase 9: Dockerfiles, compose overlay, `.dockerignore`, `docs/docker.md`;
  `docker compose config` parsed; build/smoke waits for the HDD move
- [x] Phase 10: `docs/headless-bot.md` and `config/headless.toml.example`;
  scenario files used as the Windows manual checklist
- [x] Phase 11: GitHub PR to `main`, GitLab private mirror push, fallback tag
  kept; the old integration branch left in place until the PR merges
- [x] Sync local `main` with merged PRs #2 and #4
- [x] Rename GitHub and GitLab repos to `cursed-mists` (local folder name and
  old domain unchanged; no new domain)
- [x] `scripts/infra.ps1` one-command Up/Down/Status/Restart with smart port
  reclaim
- [x] Cloud `.cursor/environment.json` and `docs/cloud-dev.md`
- [x] First Grok cloud Build from `.cursor/environment.json` succeeded
  (`bld-20270101-1ae38bc4-a4db-49e9-a7bd-b90680d722fc`); one cloud agent on
  `main` smoke-tested: `nw-login` offline 210 passed, `just docker-config`
  parses, `just infra-up` + infra smoke all PASS after installing Docker +
  `just` 1.60.0 in `baseInstall` (`start` execs `dockerd`; no init script).
  Agent-triggered rebuilds rejected `infra_transient` x3 before logs (incl.
  default-branch diagnostic), so fresh-boot re-smoke waits for the next
  website/auto Build
- [x] Create root `AGENTS.md` (commands, layout, gotchas) for agent handoff
- [x] Add GitHub CI workflows (fmt, game-data guard, clippy, tests, deny,
  script/web tests, docker-config; Windows launcher check)
- [x] Headless bot is not run from this PC; it stays on its own Linux/GPU host
  when one exists (`config/headless.toml.example`)
- [x] Local content + collision verified 2027-01-02: `content build` exit 0
  (all steps kept; `ai-data` skipped without `Server.pak`), `check-tables`
  113 tables / 173141 positions / 0 errors, `collision` rebuilt all default
  levels (35 `collision.bin`, schema 9)
- [x] Local sim tests run 2027-01-02 (not passed): fast 3575 passed, 6 failed
  (all missing `ai-data.bin`), 197 skipped; slow 81 passed, 60 failed (all
  missing `ai-data.bin`), 3 `player_drive` aborted at the global timeout, 20
  not run. The sim Local bullet stays open until `Server.pak` is supplied
- [x] Checked leftover enc values on the upgraded LAN DB 2027-01-02 (counts
  only): 3 accounts, `email_enc`=1, `totp_secret_enc`=0, `second_factor` all
  'none', `account_totp`=0 rows, `discord_login`=0 rows — no authenticator
  migration needed; the 1 legacy email stays superseded (Local follow-up)
- [x] Fresh cloud agent re-smoke 2027-01-02 on Build
  `bld-20270102-df14637e-5fbe-4320-9e97-63d961c30855` (repo-file environment,
  Docker + `just` 1.60.0, `dockerd` start): `just docker-config` parses (with
  a placeholder `NW_GAME_DIR` for the app overlay), `cargo test -p nw-login
  --offline --lib` 210 passed / 0 failed, `just infra-up` all services healthy
  and `deploy/smoke-test.sh` all checks PASS; stack taken down afterwards
