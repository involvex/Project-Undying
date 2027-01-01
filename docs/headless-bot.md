# Headless bot oracle (Linux/GPU host)

`blighted-emu-headless` stays a separate repository. This Windows LAN box does not run it. Use `nw-testclient` and `client-bot` here. When a Linux/GPU host exists, copy `config/headless.toml.example` to that host as `local-data/headless.toml` and fill secrets there.

## Template values

- `api_base`: `https://login.lan.projectundying.com:8443`
- `host_tcp_ports`: `8443`, `33435` (and `8080` for the region ping)
- Bot accounts: game accounts with `game_master` rank
- Trust the mkcert CA that signed `login.lan.projectundying.com`

## Artefacts the Linux host needs

- Patched client copy (`CursedMistsNewWorld.exe` or the Linux equivalent)
- `frida-gadget.so` and `trace-preload.so`
- `delaytrace.js`
- tesseract
- Per-client pictures and calibration from the headless repo

## Scenarios

From the headless repo `scenarios/`: `foundation`, `skip-tutorial`, `walk-mode`, `gathering`, `crafting`, `quests`, `mounts`, `dungeons`, `pvp`. Run foundation first, then gathering/quests, then dungeons/pvp. Treat reports as leads that need server and client agreement.

If no Linux host is available, use those scenario files and `notes/findings/` as the manual Windows-client checklist:

1. Log in with CursedMistsLauncher against `lan.projectundying.com:8443` and enter the world.
2. Walk, gather, and craft on the open map.
3. Take a quest and finish one objective.
4. Enter a dungeon or expedition if a group is available.
5. Toggle PvP and confirm the client stays connected.

That fallback is recorded in `ROADMAP.md` Later.
