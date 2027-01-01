// SPDX-License-Identifier: AGPL-3.0-or-later
//! The retail bot uses no server code: the walk of `nw_rep_client::no_server_code` finds no
//! server package it reaches. The client core checks itself in its own tests.

use nw_rep_client::no_server_code::assert_reaches_no_server_package;

#[test]
fn the_bot_reaches_no_server_package() {
    assert_reaches_no_server_package(env!("CARGO_PKG_NAME"));
}
