# Cursed Mists Phase 0 inventory

Read-only facts gathered on 2027-01-01 before the base-swap. No secrets.

## Git freeze

| Ref | Commit |
|---|---|
| PU `main` (fallback tag `pre-cursed-mists-main`) | `4aaafbac38535844f9eec0a57605e33787cb43b6` |
| Shared merge-base | `dc3a4bbedda5a8cc0446b23cdb83c6ee96951178` |
| PU commits past merge-base | 8 |
| blighted-emu HEAD (refreshed `blighted-local/main`) | `e4348dbd3e3219aa2cb75c8af4224f7d8194acb3` |
| blighted commits past merge-base | 2064 |

`feat/port-blighted-emu-2026-12` (`b6752dc2`) is already merged to `main` via PR #1. Those selective ports are superseded by blighted HEAD, which continued the same features.

## Steam install and exe pin

blighted `config/client-build.toml` pins `new_world_exe_sha256 = "30fe6461f929ba44178376a72f0765dc5da28ccba20e5006a60a229babd74033"`.

| Path | Result |
|---|---|
| `C:\Program Files (x86)\Steam\steamapps\common\New World` | **Missing** (the path in `local-data/m3-test.env` and older `AGENTS.md`) |
| `F:\SteamLibrary\steamapps\common\New World\Bin64\NewWorld.exe` | Present, 179214008 bytes, SHA-256 **matches the pin** |

No `NW_CLIENT_NEW_WORLD_EXE_SHA256` override is needed for the F: install. LAN content builds must use `NW_GAME_DIR=F:\SteamLibrary\steamapps\common\New World` until the C: path is restored.

## Visibility (AGS-aware)

| Repo | GitHub visibility |
|---|---|
| `involvex/cursed-mists` (renamed from the former Project-Undying GitHub repo) | PUBLIC |
| `involvex/blighted-emu` | PUBLIC |
| `involvex/blighted-emu-headless` | PUBLIC |

GitLab remotes exist for Cursed Mists (`gitlab.com/Involvex/cursed-mists`, was `project-undying`) and blighted-emu (`gitlab.com/Involvex/blighted-emu`). The GitHub and GitLab repos were renamed to `cursed-mists`; the public domain stays `projectundying.com`. GitLab remains the private backup mirror.

## PU-only files to re-apply after base-swap

These exist on PU `main` and are absent from blighted HEAD. Classification:

### Keep / re-apply (PU original)

- `scripts/lan-setup.ps1`, `lan-infra-up.ps1`, `lan-up.ps1`, `lan-down.ps1`, `prepare.ps1`
- `crates/nw-client-patch/**`
- Launcher patcher stack: `bins/launcher/resources/CursedMists-Patch.ps1`, `prepare.rs`, `client_patch.rs`, `patch_client.rs`, `token_store.rs`, `second_factor.rs`, `ui/prepare.js`, `ui/second-factor.js`, icons/logo
- Global migrations `0012_account_earn`, `0013_account_security`, `0014_totp` plus `crates/nw-db/src/{earn,account_security,second_factor}.rs`
- World migration `world/0055_gather_node_layer.sql` (must stay; blighted `0092` duplicates its gather-node part)
- `bins/nw-testclient/**`, `bins/nw-tcp-sniff/**`
- `tools/ghidra/**`
- `scripts/patch-client-lua.py` (+ test) until the signed `nw-client-patch` bundle replaces Lua pop-up edits

### Keep if still useful after blighted content-from-install

- `scripts/realm-data.sh` (+ test) and `bins/content-tool/src/realm_pack/**` — retired after content-from-install on build 25810808; keep a zip only as a Later fallback if a table is still missing
- `crates/nw-content/src/player_sequences_undying.json` and recorded sim testdata blighted deleted (`player-attacks-25810808.json`, `player-sequences-25810808.json`) — only if Slayer/replay tests still need them

### Superseded by blighted HEAD (do not restore as the primary path)

- `b6752dc2` gameplay/admin Gear page (blighted continued Gear, random encounters, loot tracker, etc.)
- PU copies of later world migrations `0056`–`0090` (same SQL as blighted `0055`–`0090` after PU reserved `0055` for gather-node layer)

### Review during launcher slice (PU login vs blighted login)

These PU-only sim/login files may already have blighted equivalents under other names (`client-bot`, layers, takeover). Re-apply only what blighted HEAD still lacks after a file-level check:

- `bins/sim/src/{db_batch,feedback_layers,mob_path,reason_log,retail_home_points,takeover}.rs`
- `bins/sim/src/world/{earn,layers,...}.rs` — blighted now has its own `world/layer.rs`
- `crates/nw-login/src/{pii,gateways,layer_counts,layer_memory,expeditions}.rs`

## Files blighted HEAD has that PU `main` lacks (arrive with the base)

- `.config/nextest.toml`, `scripts/sim-tests.sh`, `scripts/build-lock.sh`, `scripts/target-size.sh`
- `crates/nw-rep-client`, `bins/client-bot`, `bins/retail-bot`, `bins/retail-bot-offline`
- `crates/nw-sim-core/src/slayer_script/**`
- World migrations `0091`–`0095`
- Global migrations blighted `0012_sealed_contacts`, `0013_drop_plain_email`, `0014_issues`, `0015_admin_folders`, `0016_account_steam_id`
- Admin coverage / issues / settings pages
- Launcher `patch_check.rs` and `layers.rs` (verification ideas and layer chooser only; in-launcher PU patcher stays)

See `docs/cursed-mists-migration-map.md` for numbering.
