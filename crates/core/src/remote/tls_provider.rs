//! The one place this workspace reaches for rustls's `ring` crypto
//! provider.
//!
//! Why `ring` at all: see `crates/core/Cargo.toml`'s comments on `rustls`
//! and `rcgen` — every TLS surface here (`reqwest`'s `rustls-tls`,
//! `tauri-plugin-updater`'s own `reqwest`, `axum-server`'s
//! `tls-rustls-no-provider`) resolves to a single crypto backend, and that
//! backend is `ring`. The alternative, `aws-lc-rs`, would add a second
//! backend plus a `cmake`/C build step to the Windows, Android and portable
//! builds — exactly the native-toolchain risk this feature avoids.
//!
//! rustls 0.23.48 deprecated `ring::default_provider()` outright ("no
//! support for post-quantum algorithms") without offering a way to build
//! the same provider by hand: the `SecureRandom`/`KeyProvider` impls and
//! the signature-algorithm table it fills in are private, so the four
//! public statics it composes are not enough. Upstream's own answer for
//! ring users is to keep the call under a lint suppression
//! (rustls/rustls#3487), which is what this module is: the single seam that
//! suppression lives in, so every caller in this workspace stays clean
//! under CI's `-D warnings`.
//!
//! The deprecation is about key-exchange preference, not a flaw in the
//! cipher suites this workspace relies on: `ring` still does TLS 1.2/1.3
//! with the same ECDSA/Ed25519 verification already pinned to our
//! self-signed gateway certificates, and post-quantum key exchange is not
//! load-bearing for Remote Access (LAN / overlay-network only). Revisit if
//! rustls drops `ring` entirely, or if OpenPal adopts `aws-lc-rs`.

use rustls::crypto::CryptoProvider;
use std::sync::Arc;

/// This workspace's `ring`-backed [`CryptoProvider`], for callers that need
/// to hand one to `ClientConfig::builder_with_provider` or to verify a
/// handshake signature against it.
#[allow(deprecated)] // rustls 0.23.48 deprecates ring's provider with no non-deprecated equivalent — see this module's docs.
pub fn ring_provider() -> CryptoProvider {
    rustls::crypto::ring::default_provider()
}

/// Installs [`ring_provider`] as the process-wide default. `Err` only means
/// another provider was installed first, which every caller here treats as
/// fine (same as calling this twice).
pub fn install_ring_provider() -> Result<(), Arc<CryptoProvider>> {
    ring_provider().install_default()
}
