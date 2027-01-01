// SPDX-License-Identifier: GPL-3.0-or-later
//! The launcher tokens in the Windows Credential Manager (Windows only). Each saved server's token
//! is one generic credential of the service `Cursed Mists launcher`, with the server's launcher
//! API base URL as its user name. The settings file then holds no token. Tokens stored under the
//! older `cursed-mists-launcher`, `Project Undying launcher`, `undying-launcher` or
//! `blighted-launcher` service names are read once and copied.

use keyring_core::api::CredentialStoreApi;
use keyring_core::{Entry, Error};
use windows_native_keyring_store::Store;

use crate::settings::{LEGACY_SETTINGS_DIRS, TokenVault};

/// Player-visible Credential Manager service name.
const SERVICE: &str = "Cursed Mists launcher";
/// Service names written by earlier launcher builds.
const LEGACY_SERVICES: [&str; 4] = [
    crate::settings::SETTINGS_DIR,
    "Project Undying launcher",
    LEGACY_SETTINGS_DIRS[0],
    LEGACY_SETTINGS_DIRS[1],
];

/// The [`TokenVault`] of the Windows Credential Manager.
pub struct CredentialVault;

impl CredentialVault {
    /// The credential entry of `server` under `service`.
    fn entry_for(service: &str, server: &str) -> Result<Entry, String> {
        Store::new()
            .and_then(|store| store.build(service, server, None))
            .map_err(|error| error.to_string())
    }

    /// The credential entry of `server`.
    fn entry(server: &str) -> Result<Entry, String> {
        Self::entry_for(SERVICE, server)
    }
}

impl TokenVault for CredentialVault {
    fn read(&self, server: &str) -> Result<Option<String>, String> {
        match Self::entry(server)?.get_password() {
            Ok(token) => return Ok(Some(token)),
            Err(Error::NoEntry) => {}
            Err(error) => return Err(error.to_string()),
        }
        for legacy in LEGACY_SERVICES {
            match Self::entry_for(legacy, server)?.get_password() {
                Ok(token) => {
                    let _ = Self::entry(server)?.set_password(&token);
                    return Ok(Some(token));
                }
                Err(Error::NoEntry) => {}
                Err(error) => return Err(error.to_string()),
            }
        }
        Ok(None)
    }

    fn write(&self, server: &str, token: &str) -> Result<(), String> {
        Self::entry(server)?
            .set_password(token)
            .map_err(|error| error.to_string())
    }

    fn forget(&self, server: &str) -> Result<(), String> {
        let current = match Self::entry(server)?.delete_credential() {
            Ok(()) | Err(Error::NoEntry) => Ok(()),
            Err(error) => Err(error.to_string()),
        };
        for legacy in LEGACY_SERVICES {
            let _ = Self::entry_for(legacy, server)?.delete_credential();
        }
        current
    }
}
