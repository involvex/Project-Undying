// SPDX-License-Identifier: AGPL-3.0-or-later
//! Shared configuration loading, logging setup, the wall clock, UDP sockets, the stop signal, the
//! TLS crypto provider and the names of the sim's metrics that a client reads, for all emulator
//! programs.

pub mod config;
pub mod logging;
pub mod net;
pub mod prometheus;
pub mod shutdown;
pub mod sim_metrics;
pub mod time;
pub mod tls;
