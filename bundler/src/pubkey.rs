//! The one updater pubkey, in the two formats its consumers use.
//!
//! `crates/app/tauri.conf.json` stores the value in Tauri's `.pub`-file form:
//! one BASE64 string that decodes to the two-line minisign public-key text
//! (`untrusted comment: …` + the `RW…` key line). `tauri-plugin-updater`
//! base64-decodes the config value and calls `PublicKey::decode` on the text.
//! Portable/engine verification calls `PublicKey::from_base64` on the bare
//! `RW…` line. Before this module existed the config held the bare line, so
//! the Full path could never verify an artifact; these helpers make both
//! consumers parse the same value and let the publish tooling fail loudly if
//! either would reject it.

use anyhow::{anyhow, Context};
use base64::Engine as _;
use minisign_verify::PublicKey;

/// Return the bare `RW…` key line from any supported spelling:
/// the raw line itself, Tauri's `.pub`-file BASE64, or literal `.pub` text.
pub fn minisign_line(value: &str) -> anyhow::Result<String> {
    if PublicKey::from_base64(value).is_ok() {
        return Ok(value.to_string());
    }

    if let Some(line) = value.lines().nth(1) {
        if PublicKey::from_base64(line).is_ok() {
            return Ok(line.to_string());
        }
    }

    let decoded = base64::engine::general_purpose::STANDARD
        .decode(value.trim())
        .context("the updater pubkey is neither a bare minisign key nor BASE64")?;
    let text = std::str::from_utf8(&decoded)
        .context("the updater pubkey BASE64 does not decode to UTF-8 (not a .pub file)")?;
    text.lines()
        .find(|line| PublicKey::from_base64(line).is_ok())
        .map(str::to_string)
        .ok_or_else(|| anyhow!("the decoded updater pubkey contains no valid minisign key line"))
}

/// Parse the value exactly the way `tauri-plugin-updater` does: BASE64-decode
/// it to the `.pub`-file text, then `PublicKey::decode` the second line.
/// Used by the publish tooling to prove the compiled key is in the format the
/// Full SKU actually verifies with.
pub fn decode_tauri(value: &str) -> anyhow::Result<PublicKey> {
    let decoded = base64::engine::general_purpose::STANDARD
        .decode(value.trim())
        .context("plugins.updater.pubkey is not BASE64 (Tauri expects the .pub file content)")?;
    let text = std::str::from_utf8(&decoded)
        .context("plugins.updater.pubkey BASE64 does not decode to UTF-8 (expected .pub text)")?;
    PublicKey::decode(text).context("plugins.updater.pubkey is not a valid minisign .pub file")
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The key compiled into the app before the fix, and the line the CI
    /// smoke secret carries.
    const RAW_KEY: &str = "RWQIz5dTTFV5d+qB5/dbMJ13Xh7uQZlHHb6HYavwWlVoJVCQ0CMtHLRi";
    /// The same key as Tauri's `.pub`-file content.
    const TAURI_PUBKEY: &str = "dW50cnVzdGVkIGNvbW1lbnQ6IG1pbmlzaWduIHB1YmxpYyBrZXkgNzc3OTU1NEM1Mzk3Q0YwOApSV1FJejVkVFRGVjVkK3FCNS9kYk1KMTNYaDd1UVpsSEhiNkhZYXZ3V2xWb0pWQ1EwQ010SExSaQo=";

    #[test]
    fn bare_key_is_the_tauri_failure_case() {
        // The pre-fix value: Portable parsed it, Tauri did not. This is the
        // exact regression the config change fixes.
        assert_eq!(minisign_line(RAW_KEY).unwrap(), RAW_KEY);
        assert!(PublicKey::from_base64(RAW_KEY).is_ok());
        assert!(decode_tauri(RAW_KEY).is_err());
    }

    #[test]
    fn pub_file_value_parses_for_both_consumers() {
        assert_eq!(minisign_line(TAURI_PUBKEY).unwrap(), RAW_KEY);
        assert!(PublicKey::from_base64(RAW_KEY).is_ok());
        assert!(decode_tauri(TAURI_PUBKEY).is_ok());
    }

    #[test]
    fn literal_pub_text_is_accepted_by_the_portable_side() {
        let text = format!("untrusted comment: minisign public key\n{RAW_KEY}\n");
        assert_eq!(minisign_line(&text).unwrap(), RAW_KEY);
    }

    #[test]
    fn garbage_is_rejected() {
        assert!(minisign_line("not a key").is_err());
        assert!(decode_tauri("not a key").is_err());
    }
}
