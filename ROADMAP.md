# ROADMAP.md

Cursed Mists: integrate blighted-emu `e4348dbd` by base-swap, keep PU LAN/launcher/auth work, rename the product (name only, no new domain), finish launcher patch/unpatch, unify the admin web app, and prepare Docker without moving off the native Windows LAN stack yet.

Fallback: tag `pre-cursed-mists-main` at PU `main` `4aaafbac`.

## Now

- [x] Open the GitHub PR `feat/cursed-mists-integration` → `main` and push the GitLab private mirror

## Next

- [ ] Play the Windows client through CursedMistsLauncher against `lan.projectundying.com:8443`
- [ ] Copy retail capture ledgers into `local-data/captures` so `client-bot fleet` can run on this box

## Later

- [ ] Public domain purchase (budget + AGS-risk review; no announcement in this roadmap)
- [ ] Launcher self-update signing
- [ ] Linux launcher prepare path
- [ ] Multi-layer public deployment (`ping_listen` and gateway workers > 1 on Linux/Docker)
- [ ] Docker cutover after HDD move + `docker build` + `test-infra` smoke
- [ ] Run `blighted-emu-headless` on a Linux/GPU host
- [ ] Commissioned Cursed Mists artwork
- [ ] Keep realm-data zip as fallback if a content-from-install table is still missing (`ai-data` needs `Server.pak`)
- [ ] On upgraded PU LAN databases, read leftover `email_enc` / `totp_secret_enc` or move enrolled authenticators onto blighted `account_totp`
- [ ] Re-smoke one fresh cloud agent booted from the first Build that includes Docker + just (agent-triggered Builds currently fail `infra_transient` before writing logs; website/auto Build works)
- [ ] Dashboard: repoint environment/default repo from `Project-Undying` to `cursed-mists` if it still shows the old name
- [ ] GitHub CI: run `just test-infra` against Postgres/Valkey/NATS service containers
- [ ] GitHub CI: sim-fast tests without `local-data` (or with fixtures)
- [ ] Optional GitLab CI on the private mirror (GitHub remains the PR check)

## Done

- [x] Phase 0: freeze `pre-cursed-mists-main`, refresh `blighted-local` to `e4348dbd`, inventory, exe SHA match on `F:\SteamLibrary\...`, migration map, visibility audit, this file
- [x] Phase 1: nextest / sim-tests / client-bot harness; keep `nw-testclient`; `!echo` and `!wear` present
- [x] Phase 2: branch `feat/cursed-mists-integration` from blighted `e4348dbd`
- [x] Phase 3a: PU global 0012–0014 and world 0055 kept; blighted globals 0015–0020 and world 0091–0095 applied
- [x] Phase 3b: `scripts/lan-*.ps1` and `prepare.ps1` on 8443/8080, workers=1, `target-lan`; LAN login smoke 404 JSON
- [x] Phase 3c: PU Tauri launcher, PS1 exe-patcher, `nw-client-patch`, `patch_check` pin/own-install
- [x] Phase 4: single-layer default; map-cut 16 blocks; director `blocks assigned` layer=1; `sim-script-sweep` 5/5; movement replay 4/4; `nw-testclient` entered the world and `!echo` passed. `client-bot fleet` needs retail captures that are not on this PC
- [x] Phase 5: `content-tool content build` + `check-tables` (113 tables, 0 errors) on Steam 25810808; realm-data scripts retired; `ai-data` skipped without `Server.pak`
- [x] Phase 6: mists-admin live/staff/issues/settings/coverage; durable sessions; local LAN pages 200 after restart; Windows `restart = "command"` via `lan-restart-sims.ps1`
- [x] Phase 7: Cursed Mists names on launcher, admin, LAN scripts, and player docs; `NW_*` and `X-Blighted-*` protocol headers unchanged
- [x] Phase 8: Windows unpatch UI; signed `/launcher/client-patch` serial 1; layer chooser hidden unless a world advertises more than one layer; self-update stays off
- [x] Phase 9: Dockerfiles, compose overlay, `.dockerignore`, `docs/docker.md`; `docker compose config` parsed; build/smoke waits for the HDD move
- [x] Phase 10: `docs/headless-bot.md` and `config/headless.toml.example`; scenario files used as the Windows manual checklist
- [x] Phase 11: GitHub PR to `main`, GitLab private mirror push, fallback tag kept; `feat/port-blighted-emu-2026-12` left in place until the PR merges
- [x] Sync local `main` with merged PRs #2 and #4
- [x] Rename GitHub and GitLab repos to `cursed-mists` (local folder stays `Project-Undying`; domain stays `projectundying.com`)
- [x] `scripts/infra.ps1` one-command Up/Down/Status/Restart with smart port reclaim
- [x] Cloud `.cursor/environment.json` and `docs/cloud-dev.md`
- [x] First Grok cloud Build from `.cursor/environment.json` succeeded (`bld-20270101-1ae38bc4-a4db-49e9-a7bd-b90680d722fc`); one cloud agent on `main` smoke-tested: `nw-login` offline 210 passed, `just docker-config` parses, `just infra-up` + infra smoke all PASS after installing Docker + `just` 1.60.0 in `baseInstall` (`start` execs `dockerd`; no init script). Agent-triggered rebuilds rejected `infra_transient` x3 before logs (incl. default-branch diagnostic), so fresh-boot re-smoke waits for the next website/auto Build
- [x] Create root `AGENTS.md` (commands, layout, gotchas) for agent handoff
- [x] Add GitHub CI workflows (fmt, game-data guard, clippy, tests, deny, script/web tests, docker-config; Windows launcher check)
