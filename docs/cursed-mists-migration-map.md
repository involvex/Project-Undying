# Cursed Mists migration map

sqlx records applied versions in `_sqlx_migrations`. Changing a version's filename or checksum on a database that already applied it fails the next `edge-http migrate`. Two live histories exist, so Cursed Mists must not copy blighted filenames onto a PU LAN database.

## Current histories

### PU `main` global (`nw_global`)

| Version | File |
|---|---|
| 0012 | `0012_account_earn.sql` |
| 0013 | `0013_account_security.sql` |
| 0014 | `0014_totp.sql` |

### blighted-emu HEAD global

| Version | File |
|---|---|
| 0012 | `0012_sealed_contacts.sql` |
| 0013 | `0013_drop_plain_email.sql` |
| 0014 | `0014_issues.sql` |
| 0015 | `0015_admin_folders.sql` |
| 0016 | `0016_account_steam_id.sql` |

### PU `main` world (`nw_world_1`) vs blighted HEAD

| PU version | PU file | blighted version | blighted file |
|---|---|---|---|
| 0055 | `0055_gather_node_layer.sql` | — | (part of `0092_layers.sql`) |
| 0056 | `0056_world_map_points.sql` | 0055 | `0055_world_map_points.sql` |
| 0057 | `0057_held_weapon_option.sql` | 0056 | `0056_held_weapon_option.sql` |
| 0060–0090 | same names as blighted 0060–0090 | same | same |
| — | — | 0091 | `0091_character_inside_home.sql` |
| — | — | 0092 | `0092_layers.sql` |
| — | — | 0093 | `0093_character_pvp_track.sql` |
| — | — | 0094 | `0094_character_pushed_objectives.sql` |
| — | — | 0095 | `0095_dynamic_group_ids.sql` |

PU `0055` adds `world_gather_node.layer SMALLINT` and PK `(level, layer, gde_ref)`. blighted `0092` adds the same gather-node change as `INTEGER` with `CHECK (layer BETWEEN 0 AND 256)`, plus map-point layer PK, `player_character.layer*`, and `faction_control_capture`.

## Target numbering on the integration branch

Keep every version PU LAN databases have already applied. Append only schema that is new.

### Global — PU LAN / upgraded databases

| Target | Source | Notes |
|---|---|---|
| 0012 | PU `0012_account_earn.sql` | Unchanged |
| 0013 | PU `0013_account_security.sql` | Unchanged |
| 0014 | PU `0014_totp.sql` | Unchanged |
| 0015 | blighted `0012_sealed_contacts.sql` rewritten | Add sealed-contact / `login_ban` / address columns with `IF NOT EXISTS`. Create `account_totp` (blighted login). If PU `account_recovery_code.code_hash` exists, rename that table to `account_recovery_code_undying` and create blighted `code_key` table. |
| 0016 | blighted `0013_drop_plain_email.sql` | Drop `discord_login.email` only after emails are sealed; no-op if already gone. |
| 0017 | blighted `0014_issues.sql` | Admin Issues page |
| 0018 | blighted `0015_admin_folders.sql` | Settings folder picker |
| 0019 | blighted `0016_account_steam_id.sql` | Steam ticket id (`IF NOT EXISTS`) |
| 0020 | Cursed Mists `0020_admin_session.sql` | Durable `admin_session` and `player_session` rows |

### Global — fresh database that never ran PU 0012–0014

A brand-new database still runs the PU 0012–0014 files first (earn + PU security + PU TOTP), then 0015–0020. Blighted login/admin code that expects sealed contacts must read the new columns; PU launcher TOTP keeps using PU columns. Dual TOTP tables are avoided.

### World — PU LAN / upgraded databases

| Target | Source | Notes |
|---|---|---|
| 0055 | PU `0055_gather_node_layer.sql` | Keep |
| 0056 | PU `0056_world_map_points.sql` | Keep (blighted 0055 content) |
| 0057 | PU `0057_held_weapon_option.sql` | Keep |
| 0060–0090 | existing PU/blighted files | Keep; do not duplicate |
| 0091 | blighted `0091_character_inside_home.sql` | As-is |
| 0092 | blighted `0092_layers.sql` **split** | **Omit** the `world_gather_node` ALTER/PK (already 0055). Keep map-point layer PK, `player_character.layer` / `layer_moved_ms`, `faction_control_capture`, drop `capturing_faction`. If 0055 used `SMALLINT`, leave it; do not rewrite the gather-node column to `INTEGER` in 0092. |
| 0093 | blighted `0093_character_pvp_track.sql` | As-is |
| 0094 | blighted `0094_character_pushed_objectives.sql` | As-is |
| 0095 | blighted `0095_dynamic_group_ids.sql` | As-is |

### World — fresh database

Same target list: 0055 gather-node layer first, then 0056 map points, 0057 weapon option, then 0060–0095.

## Fresh vs upgraded tests

After the DB slice:

1. Empty Postgres: `edge-http migrate` applies global 0001–0020 and world 0001–0095.
2. Dump or clone of a PU `main` LAN database: migrate applies only 0015–0020 and world 0091–0095 (split).
3. A blighted-shaped database is **not** a supported upgrade path for this LAN box; those installs are the other fork.

## Code follow-up (not just SQL)

- `crates/nw-db` must query both PU security columns (`email_enc`, `account_ip`, `value_ban`, `totp_secret_enc`) and blighted sealed-contact columns after 0015.
- Steam id, issues, and admin folders are new tables/columns; wire blighted readers after the renumber.
- Never restore blighted global filenames `0012_sealed_contacts` / `0013_drop_plain_email` / `0014_issues` on this branch.
