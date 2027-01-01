// SPDX-License-Identifier: AGPL-3.0-or-later
//! The process's TLS crypto provider: every program that serves or calls HTTPS installs it.

/// Installs the `ring` TLS crypto provider for this process. HTTPS serving and the Discord client
/// both use it. A second call has no effect.
pub fn install_crypto_provider() {
    // Err only means a provider is already installed.
    let _ = rustls::crypto::ring::default_provider().install_default();
}
