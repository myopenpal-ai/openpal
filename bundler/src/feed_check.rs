//! `feed-check`: prove the published app update feed is usable by *both*
//! SKUs before (and after) a stable cut goes live.
//!
//! `feed-health.yml` used to assert only that `latest.json` returned HTTP 200,
//! so a Portable-only feed (no `platforms` block) stayed green while every
//! Full-SKU update check failed. This command checks the invariants that
//! actually matter:
//!
//! - the manifest parses and still carries the Portable block (the channel
//!   most users are on),
//! - every required Full target (default: both macOS arches) has a non-empty
//!   URL and a signature in the format `tauri-plugin-updater` consumes (the
//!   BASE64 `.sig` blob, not the decoded minisign text),
//! - the compiled `plugins.updater.pubkey` parses the way both consumers read
//!   it: Tauri's `.pub`-file format and Portable's bare `RW…` line,
//! - with `--feed-url`, every advertised Full URL resolves (a deleted asset
//!   would otherwise 404 one architecture's install).
//!
//! `--manifest` inspects a local file (a draft's `latest.json`) without
//! probing, because draft assets need an authenticated API download.

use std::path::Path;
use std::process::{Command, Stdio};

use anyhow::{anyhow, bail, Context};
use base64::Engine as _;
use minisign_verify::Signature;
use serde_json::Value;

use crate::{paths, pubkey};

/// The two macOS Full-SKU legs docs/RELEASING.md tells operators to build.
const DEFAULT_TARGETS: &[&str] = &["darwin-aarch64", "darwin-x86_64"];

pub fn run(
    feed_url: Option<&str>,
    manifest: Option<&Path>,
    targets: &[String],
    config: Option<&Path>,
) -> anyhow::Result<()> {
    let required: Vec<String> = if targets.is_empty() {
        DEFAULT_TARGETS.iter().map(|t| (*t).to_string()).collect()
    } else {
        targets.to_vec()
    };

    let config_path = match config {
        Some(path) => path.to_path_buf(),
        None => paths::repo_root().join("crates/app/tauri.conf.json"),
    };
    let config_pubkey = compiled_pubkey(&config_path)?;
    validate_pubkey(&config_pubkey).with_context(|| {
        format!(
            "{} → plugins.updater.pubkey is not usable by both consumers",
            config_path.display()
        )
    })?;
    println!(
        "✓ compiled pubkey parses for Tauri and Portable ({})",
        config_path.display()
    );

    let (raw, source) = match (feed_url, manifest) {
        (Some(url), None) => (fetch(url)?, url.to_string()),
        (None, Some(path)) => (
            std::fs::read_to_string(path)
                .with_context(|| format!("failed to read {}", path.display()))?,
            path.display().to_string(),
        ),
        (None, None) => bail!("pass --feed-url <url> or --manifest <latest.json>"),
        (Some(_), Some(_)) => bail!("--feed-url and --manifest are mutually exclusive"),
    };

    let value: Value =
        serde_json::from_str(&raw).with_context(|| format!("{source} is not valid JSON"))?;
    let packages = validate_shape(&value, &required)?;
    println!(
        "✓ {source}: Portable block present; Full packages for {}",
        required.join(", ")
    );
    for package in &packages {
        validate_tauri_signature(&package.signature).with_context(|| {
            format!(
                "{}'s platforms signature is not Tauri-format",
                package.target
            )
        })?;
    }
    println!("✓ every Full signature is a BASE64 minisign .sig blob");

    if feed_url.is_some() {
        for package in &packages {
            probe(&package.target, &package.url)?;
            println!("✓ {} artifact resolves: {}", package.target, package.url);
        }
    }

    Ok(())
}

/// Read `plugins.updater.pubkey` from a `tauri.conf.json`-shaped file.
fn compiled_pubkey(path: &Path) -> anyhow::Result<String> {
    let raw = std::fs::read_to_string(path)
        .with_context(|| format!("failed to read {}", path.display()))?;
    let value: Value = serde_json::from_str(&raw)
        .with_context(|| format!("{} is not valid JSON", path.display()))?;
    value["plugins"]["updater"]["pubkey"]
        .as_str()
        .map(str::to_string)
        .ok_or_else(|| anyhow!("{} has no plugins.updater.pubkey string", path.display()))
}

/// The compiled key must parse as Tauri's `.pub`-file value (the Full
/// consumer) *and* yield a bare key line Portable can verify with.
fn validate_pubkey(config_value: &str) -> anyhow::Result<()> {
    pubkey::decode_tauri(config_value)
        .context("tauri-plugin-updater (Full SKU) cannot parse it")?;
    let line = pubkey::minisign_line(config_value)
        .context("Portable/engine verification cannot parse it")?;
    minisign_verify::PublicKey::from_base64(&line)
        .context("the extracted bare key line is not a minisign public key")?;
    Ok(())
}

/// One Full-SKU package the feed must advertise.
#[derive(Debug)]
struct FullPackage {
    target: String,
    url: String,
    signature: String,
}

/// Validate the manifest's shape and return each required Full package.
/// Messages name the release's actual keys so a failure is actionable.
fn validate_shape(value: &Value, required: &[String]) -> anyhow::Result<Vec<FullPackage>> {
    value["version"]
        .as_str()
        .filter(|v| !v.is_empty())
        .ok_or_else(|| anyhow!("the manifest has no non-empty \"version\""))?;

    // The stable feed must keep serving Portable installs; a Full-only cut
    // would otherwise silently strand them (docs/RELEASING.md).
    let portable = value["portable"].as_object().ok_or_else(|| {
        anyhow!(
            "the manifest has no \"portable\" block — this stable feed would strand every \
             Portable install (docs/RELEASING.md)"
        )
    })?;
    if portable.is_empty() {
        bail!("the manifest's \"portable\" block is empty — Portable installs cannot update");
    }

    let platforms = value["platforms"].as_object().ok_or_else(|| {
        anyhow!(
            "the manifest has no \"platforms\" block — this is a Portable-only feed, so \
             Full-SKU installs cannot update (docs/RELEASING.md → Full SKU cuts)"
        )
    })?;
    if platforms.is_empty() {
        bail!(
            "the manifest's \"platforms\" block is empty — no Full-SKU install can update \
             (docs/RELEASING.md → Full SKU cuts)"
        );
    }

    let mut out = Vec::new();
    for target in required {
        let entry = platforms.get(target).ok_or_else(|| {
            let known: Vec<&str> = platforms.keys().map(String::as_str).collect();
            anyhow!(
                "the manifest has no Full package for \"{target}\" (has: {}) — run \
                 `bundler manifest --tag <tag> --full-dir ...` on that Mac",
                if known.is_empty() {
                    "none".to_string()
                } else {
                    known.join(", ")
                }
            )
        })?;
        let url = entry["url"]
            .as_str()
            .filter(|u| !u.is_empty())
            .ok_or_else(|| anyhow!("the {target} platforms entry has no url"))?;
        let signature = entry["signature"]
            .as_str()
            .filter(|s| !s.is_empty())
            .ok_or_else(|| anyhow!("the {target} platforms entry has no signature"))?;
        out.push(FullPackage {
            target: target.clone(),
            url: url.to_string(),
            signature: signature.to_string(),
        });
    }

    Ok(out)
}

/// Parse a `platforms.signature` exactly as `tauri-plugin-updater` does:
/// BASE64-decode the field to the four-line minisign text, then
/// `Signature::decode` that text.
fn validate_tauri_signature(signature: &str) -> anyhow::Result<()> {
    let decoded = base64::engine::general_purpose::STANDARD
        .decode(signature.trim())
        .context("not BASE64 — did the generator write decoded minisign text?")?;
    let text = std::str::from_utf8(&decoded)
        .context("BASE64 does not decode to UTF-8 (not a .sig blob)")?;
    Signature::decode(text).context("the decoded text is not a minisign signature")?;
    Ok(())
}

fn fetch(url: &str) -> anyhow::Result<String> {
    let out = Command::new("curl")
        .args(["-fsSL", "--max-time", "30", "-A", "openpal-feed-health"])
        .arg(url)
        .output()
        .context("failed to run curl — is it installed and on PATH?")?;
    if !out.status.success() {
        bail!(
            "failed to download {url} ({})",
            String::from_utf8_lossy(&out.stderr).trim()
        );
    }
    String::from_utf8(out.stdout).context("the feed response is not UTF-8")
}

/// A one-byte ranged GET: proves the asset exists without downloading a
/// potentially hundreds-of-MB archive.
fn probe(target: &str, url: &str) -> anyhow::Result<()> {
    let status = Command::new("curl")
        .args([
            "-fsSL",
            "-r",
            "0-0",
            "--max-time",
            "30",
            "-A",
            "openpal-feed-health",
        ])
        .arg(url)
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .status()
        .context("failed to run curl — is it installed and on PATH?")?;
    if !status.success() {
        bail!("{target}'s advertised Full URL does not resolve: {url}");
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    /// A real Tauri `.sig` file blob (BASE64 wrapping the four-line minisign
    /// text), reused from `manifest.rs`'s signing test.
    const SIG_TEXT: &str = "untrusted comment: signature from tauri secret key\n\
RUQeXjZl0LQ1Cy/o/W+I+NAhtmBqhoYbxs4jcrghWYDusqdI6pyShw+hXxKNaxxybtWIJT/EBQPGzXgujvrK65CFFcvbMSv4Pws=\n\
trusted comment: timestamp:1794749128\tfile:OpenPal-portable-macos-arm64.zip\n\
pPvxUtM3ZOFeC8+YwSui29fEN9fceotapUFSFxZZ8jr/HFUdcB4T+00LnuWy/JmYOd+ghXtLpP+a1eurCgwFCQ==\n";

    fn sig_blob() -> String {
        base64::engine::general_purpose::STANDARD.encode(SIG_TEXT.as_bytes())
    }

    fn portable_only() -> Value {
        json!({
            "version": "9.9.9",
            "portable": {
                "macos-arm64": {
                    "url": "https://example.test/OpenPal-portable-macos-arm64.zip",
                    "sha256": "deadbeef",
                    "signature": "untrusted comment: signature\nAAA\n"
                }
            }
        })
    }

    fn full(include_x64: bool) -> Value {
        let mut platforms = json!({
            "darwin-aarch64": {
                "url": "https://example.test/OpenPal_9.9.9_aarch64.app.tar.gz",
                "signature": sig_blob(),
            }
        });
        if include_x64 {
            platforms["darwin-x86_64"] = json!({
                "url": "https://example.test/OpenPal_9.9.9_x64.app.tar.gz",
                "signature": sig_blob(),
            });
        }
        json!({
            "version": "9.9.9",
            "portable": {
                "macos-arm64": {
                    "url": "https://example.test/OpenPal-portable-macos-arm64.zip",
                    "sha256": "deadbeef",
                    "signature": "untrusted comment: signature\nAAA\n"
                }
            },
            "platforms": platforms,
        })
    }

    fn macos_targets() -> Vec<String> {
        DEFAULT_TARGETS.iter().map(|t| (*t).to_string()).collect()
    }

    #[test]
    fn a_portable_only_manifest_is_rejected() {
        let err = validate_shape(&portable_only(), &macos_targets()).unwrap_err();
        assert!(
            err.to_string().contains("platforms"),
            "error must name the missing block: {err}"
        );
    }

    #[test]
    fn a_full_manifest_with_both_macos_entries_passes() {
        let packages = validate_shape(&full(true), &macos_targets()).unwrap();
        assert!(packages.iter().any(|p| p.target == "darwin-aarch64"));
        assert!(packages.iter().any(|p| p.target == "darwin-x86_64"));
    }

    #[test]
    fn a_missing_macos_arch_is_named() {
        let err = validate_shape(&full(false), &macos_targets()).unwrap_err();
        assert!(
            err.to_string().contains("darwin-x86_64"),
            "error must name the missing target: {err}"
        );
    }

    #[test]
    fn a_decoded_signature_is_rejected() {
        // The pre-fix bundler wrote the decoded four-line text; the plugin
        // BASE64-decodes this field, so that shape must fail.
        assert!(validate_tauri_signature(SIG_TEXT).is_err());
        assert!(validate_tauri_signature(&sig_blob()).is_ok());
    }

    #[test]
    fn a_bare_pubkey_is_rejected_and_the_pub_file_form_passes() {
        const RAW: &str = "RWQIz5dTTFV5d+qB5/dbMJ13Xh7uQZlHHb6HYavwWlVoJVCQ0CMtHLRi";
        const TAURI: &str = "dW50cnVzdGVkIGNvbW1lbnQ6IG1pbmlzaWduIHB1YmxpYyBrZXkgNzc3OTU1NEM1Mzk3Q0YwOApSV1FJejVkVFRGVjVkK3FCNS9kYk1KMTNYaDd1UVpsSEhiNkhZYXZ3V2xWb0pWQ1EwQ010SExSaQo=";
        assert!(validate_pubkey(RAW).is_err(), "the pre-fix value must fail");
        assert!(validate_pubkey(TAURI).is_ok());
    }
}
