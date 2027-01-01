// SPDX-License-Identifier: AGPL-3.0-or-later
//! `nw-rep-client` (M3 spec section 8): the shared client core, the client side of the game's
//! wire and nothing more. [`login`] walks the HTTPS routes up to the login queue's signed token,
//! and [`creation`] writes the creation settings of a character it creates;
//! [`rep`] is the REP connection with no sockets (DTLS, the carrier, the V3 registration, ping
//! echo and message send); [`udp`] runs it over a UDP socket. [`own_state`] reads the own
//! player's states from the server's messages; [`rewrite`] changes the ids and echo values of a
//! recorded client message. It holds no game rule and no server code (the test of
//! [`no_server_code`] checks the dependencies): the test client and the retail bot build their
//! play on it.

pub mod creation;
pub mod login;
#[cfg(any(test, feature = "test-util"))]
pub mod no_server_code;
pub mod own_state;
pub mod rep;
#[cfg(all(any(test, feature = "test-util"), feature = "local-data"))]
pub mod retail_ledgers;
pub mod rewrite;
#[cfg(any(test, feature = "test-util"))]
pub mod test_data;
#[cfg(any(test, feature = "test-util"))]
pub mod test_support;
pub mod udp;
