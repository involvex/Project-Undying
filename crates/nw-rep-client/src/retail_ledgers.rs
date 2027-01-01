// SPDX-License-Identifier: AGPL-3.0-or-later
//! The retail ledgers of the `local-data` tests: own retail captures under
//! `local-data/captures/own/` (or `NW_CAPTURES_DIR`). A test whose ledger is missing says so
//! and passes.

use std::path::PathBuf;

/// The directory of the captures; overrides `local-data/captures` of the checkout.
const CAPTURES_DIR_ENV: &str = "NW_CAPTURES_DIR";
/// The captures of the checkout, from this crate's directory.
const CHECKOUT_CAPTURES: &str = "../../local-data/captures";

/// The retail capture of a new character's tutorial and beach (2026-09-18).
pub const NEWCHAR_LEDGER: &str = "own/newchar-retail-2026-09-18/ledger.bin";
/// Five own retail ledgers for the round trip (design 5.1).
pub const ROUND_TRIP_LEDGERS: [&str; 5] = [
    NEWCHAR_LEDGER,
    "own/newchar-linux-2026-09-12/ledger.bin",
    "own/general-other-01/ledger.bin",
    "own/menus-linux-2026-09-12/ledger.bin",
    "own/mount-menu-buying-all-store-horses/ledger.bin",
];

/// The bytes of the retail ledger `name` (a path under the captures directory); `None`, with a
/// line that says the test skips it, when it cannot be read.
pub fn read_retail_ledger(name: &str) -> Option<Vec<u8>> {
    let directory = std::env::var_os(CAPTURES_DIR_ENV).map_or_else(
        || PathBuf::from(env!("CARGO_MANIFEST_DIR")).join(CHECKOUT_CAPTURES),
        PathBuf::from,
    );
    let path = directory.join(name);
    match std::fs::read(&path) {
        Ok(bytes) => Some(bytes),
        Err(error) => {
            println!("skipped: cannot read {}: {error}", path.display());
            None
        }
    }
}
