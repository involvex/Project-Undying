# Cursed Mists launcher

The player launcher of Cursed Mists (New World). It logs in to the server, prepares
the game copy on Windows and starts the game. How it works is in
[docs/launcher.md](../../docs/launcher.md) and [docs/client-patch.md](../../docs/client-patch.md).

## Authenticator sign-in

Password logins use `/launcher/login` and the authenticator paths `/launcher/totp*`.
The QR code is drawn in the launcher from the otpauth link. The secret and the recovery
codes stay in memory only; the token stays in Windows Credential Manager.

## Interface update signing key

Client interface updates are applied only when signed by the key in
`src/client_patch.rs`, `CLIENT_PATCH_PUBLIC_KEY_HEX` (64 hex digits, from
`nw-client-patch public-key`). The matching private key stays in gitignored
`local-data/secrets/`.

## Local test server (debug builds only)

A debug build can be pointed at a local test server with the settings folder
`dev-server.txt` file (first line: the server domain). Release builds keep the
built-in LAN/public names.

## NOTICE

Based on the BlightedEmu launcher (GPL-3.0-or-later):
https://github.com/BlightedEmu/blighted-emu

This launcher is a modified version of `bins/launcher` of that repository and stays under the
same licence, GPL-3.0-or-later (the rest of the repository is AGPL-3.0, see `LICENSE`). The
licence header of each file is kept.

What Cursed Mists changed:

- Name, colours, logo and icons ("Cursed Mists"; program `CursedMistsLauncher`; identifier
  `com.cursedmists.launcher`; settings folder `cursed-mists-launcher`). Settings and
  credentials from `undying-launcher` and `blighted-launcher` are read once and copied.
- The update check is off: nothing is fetched from the upstream releases and the upstream
  signing key is not trusted (`src/updates.rs`, `UPDATES_ENABLED`).
- On Windows the login token is kept in Windows Credential Manager ("Cursed Mists launcher"),
  not in `settings.json`; passwords are never saved.
- The patched game copy is `CursedMistsNewWorld.exe`; `UndyingNewWorld.exe` and
  `BlightedNewWorld.exe` from older launchers are still accepted and renamed at start.
  Remove Cursed Mists patch deletes those copies and never touches Steam's `NewWorld.exe`.
- Prepare checks that the official exe is the player's Steam install of the pinned build
  (`config/client-build.toml` SHA-256).
