//! `feed-check`: prove the published app update feed satisfies the release
//! contract before (and after) a stable cut goes live.
//!
//! The supported contract is **Portable-only**:
//!
//! - the manifest parses and carries a non-empty `portable` block of known
//!   targets, each with a URL, SHA-256, and a minisign signature Portable can
//!   decode,
//! - the compiled `plugins.updater.pubkey` parses in both consumers' formats
//!   (so a future Full-SKU cut does not need a key-format change),
//! - with `--feed-url`, every advertised Portable URL resolves (a deleted
//!   asset would otherwise 404 that platform's update),
//! - with `--manifest --tag --release-assets`, every advertised URL is the
//!   exact download URL of an asset attached to that draft release, so a
//!   missing or mispointed asset is caught before promotion.
//!
//! A `platforms` block is not part of the current contract, so its presence,
//! absence, or contents do not affect a default check. `--require-full`
//! explicitly opts into the manual/future Full-SKU checks: a non-empty
//! `platforms` block with a Tauri-format package for every required target
//! (default: both macOS arches), plus the same URL resolution checks.
//!
//! Signature checks prove consumer-compatible encoding, not that the bytes
//! match: downloading every archive would be too expensive for a nightly
//! alarm. The smoke gate verifies the real signature against the artifact
//! before a draft can be promoted, and the app verifies it again on download.
//!
//! `--manifest` inspects a local file (a draft's `latest.json`) without
//! probing, because draft assets need an authenticated API download.

use std::path::Path;
use std::process::{Command, Stdio};

use anyhow::{anyhow, bail, Context};
use base64::Engine as _;
use minisign_verify::Signature;
use serde_json::Value;

use crate::manifest::portable_targets;
use crate::{paths, pubkey};

/// The two macOS Full-SKU legs docs/RELEASING.md tells operators to build.
const DEFAULT_FULL_TARGETS: &[&str] = &["darwin-aarch64", "darwin-x86_64"];

pub fn run(
    feed_url: Option<&str>,
    manifest: Option<&Path>,
    require_full: bool,
    targets: &[String],
    tag: Option<&str>,
    release_assets: Option<&Path>,
    config: Option<&Path>,
) -> anyhow::Result<()> {
    if !targets.is_empty() && !require_full {
        bail!("--target customizes the Full-SKU check and requires --require-full");
    }
    if tag.is_some() != release_assets.is_some() {
        bail!("--tag and --release-assets must be passed together");
    }
    if feed_url.is_some() && (tag.is_some() || release_assets.is_some()) {
        bail!("--tag and --release-assets only apply to a local --manifest draft check");
    }

    let required: Vec<String> = if targets.is_empty() {
        DEFAULT_FULL_TARGETS
            .iter()
            .map(|t| (*t).to_string())
            .collect()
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
    let checked = validate_manifest(&value, require_full, &required)?;
    println!(
        "✓ {source}: Portable packages for {}",
        checked
            .portable
            .iter()
            .map(|p| p.target.as_str())
            .collect::<Vec<_>>()
            .join(", ")
    );
    if require_full {
        println!("✓ {source}: Full packages for {}", required.join(", "));
    } else if value.get("platforms").is_some() {
        println!("• {source}: platforms block present but not checked (Portable-only contract)");
    }

    if let Some(assets_path) = release_assets {
        let assets_raw = std::fs::read_to_string(assets_path)
            .with_context(|| format!("failed to read {}", assets_path.display()))?;
        let assets_value: Value = serde_json::from_str(&assets_raw)
            .with_context(|| format!("{} is not valid JSON", assets_path.display()))?;
        let assets = parse_release_assets(&assets_value)?;
        validate_release_assets(&checked, &assets).with_context(|| {
            format!(
                "the manifest does not match release {}'s attached assets",
                tag.unwrap_or("<unknown>")
            )
        })?;
        println!(
            "✓ every advertised asset URL belongs to release {}",
            tag.unwrap_or("<unknown>")
        );
    }

    if feed_url.is_some() {
        for package in checked.all_packages() {
            probe(&package.label(), package.url())?;
            println!("✓ {} artifact resolves: {}", package.label(), package.url());
        }
    }

    Ok(())
}

/// A checked Portable package.
#[derive(Debug)]
struct PortablePackage {
    target: String,
    url: String,
}

impl PortablePackage {
    fn label(&self) -> String {
        format!("Portable {}", self.target)
    }
}

/// A checked Full-SKU package.
#[derive(Debug)]
struct FullPackage {
    target: String,
    url: String,
}

impl FullPackage {
    fn label(&self) -> String {
        format!("Full {}", self.target)
    }
}

/// What the requested contract checked. `full` is empty unless
/// `--require-full` was passed.
#[derive(Debug)]
struct CheckedFeed {
    portable: Vec<PortablePackage>,
    full: Vec<FullPackage>,
}

impl CheckedFeed {
    fn all_packages(&self) -> Vec<AdvertisedPackage<'_>> {
        self.portable
            .iter()
            .map(AdvertisedPackage::Portable)
            .chain(self.full.iter().map(AdvertisedPackage::Full))
            .collect()
    }
}

enum AdvertisedPackage<'a> {
    Portable(&'a PortablePackage),
    Full(&'a FullPackage),
}

impl AdvertisedPackage<'_> {
    fn label(&self) -> String {
        match self {
            Self::Portable(package) => package.label(),
            Self::Full(package) => package.label(),
        }
    }

    fn url(&self) -> &str {
        match self {
            Self::Portable(package) => &package.url,
            Self::Full(package) => &package.url,
        }
    }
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

/// Validate the manifest against the selected contract. The Full block is
/// deliberately ignored unless `require_full` is true: it is opt-in, not part
/// of the current release contract.
fn validate_manifest(
    value: &Value,
    require_full: bool,
    required_full: &[String],
) -> anyhow::Result<CheckedFeed> {
    value["version"]
        .as_str()
        .filter(|v| !v.is_empty())
        .ok_or_else(|| anyhow!("the manifest has no non-empty \"version\""))?;

    let portable = value["portable"].as_object().ok_or_else(|| {
        anyhow!(
            "the manifest has no \"portable\" block — this stable feed would strand every \
             Portable install (docs/RELEASING.md)"
        )
    })?;
    if portable.is_empty() {
        bail!("the manifest's \"portable\" block is empty — Portable installs cannot update");
    }

    let known_targets = portable_targets();
    let mut portable_packages = Vec::with_capacity(portable.len());
    for (target, entry) in portable {
        if !known_targets.contains(&target.as_str()) {
            bail!(
                "the manifest has an unknown Portable target \"{target}\" (known: {})",
                known_targets.join(", ")
            );
        }
        let url = entry["url"]
            .as_str()
            .filter(|u| !u.is_empty())
            .ok_or_else(|| anyhow!("the Portable {target} entry has no url"))?;
        let sha256 = entry["sha256"]
            .as_str()
            .filter(|s| !s.is_empty())
            .ok_or_else(|| anyhow!("the Portable {target} entry has no sha256"))?;
        validate_sha256(sha256)
            .with_context(|| format!("the Portable {target} sha256 is not valid"))?;
        let signature = entry["signature"]
            .as_str()
            .filter(|s| !s.is_empty())
            .ok_or_else(|| anyhow!("the Portable {target} entry has no signature"))?;
        validate_portable_signature(signature)
            .with_context(|| format!("the Portable {target} signature is not usable"))?;
        portable_packages.push(PortablePackage {
            target: target.clone(),
            url: url.to_string(),
        });
    }

    let full_packages = if require_full {
        validate_full_platforms(value, required_full)?
    } else {
        Vec::new()
    };

    Ok(CheckedFeed {
        portable: portable_packages,
        full: full_packages,
    })
}

fn validate_full_platforms(value: &Value, required: &[String]) -> anyhow::Result<Vec<FullPackage>> {
    let platforms = value["platforms"].as_object().ok_or_else(|| {
        anyhow!(
            "--require-full was requested, but the manifest has no \"platforms\" block \
             (docs/RELEASING.md → Future/manual Full SKU additions)"
        )
    })?;
    if platforms.is_empty() {
        bail!(
            "--require-full was requested, but the manifest's \"platforms\" block is empty \
             (docs/RELEASING.md → Future/manual Full SKU additions)"
        );
    }

    let mut out = Vec::with_capacity(required.len());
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
        validate_tauri_signature(signature)
            .with_context(|| format!("{target}'s platforms signature is not Tauri-format"))?;
        out.push(FullPackage {
            target: target.clone(),
            url: url.to_string(),
        });
    }
    Ok(out)
}

/// Portable passes the signature string straight to `Signature::decode`; it is
/// the four-line minisign text, not the BASE64 `.sig` blob Full uses.
fn validate_portable_signature(signature: &str) -> anyhow::Result<()> {
    Signature::decode(signature).context(
        "not a raw minisign signature — did the generator write the BASE64 .sig blob instead?",
    )?;
    Ok(())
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

fn validate_sha256(value: &str) -> anyhow::Result<()> {
    if value.len() != 64 || !value.bytes().all(|b| b.is_ascii_hexdigit()) {
        bail!("expected 64 hexadecimal characters, got {value:?}");
    }
    Ok(())
}

#[derive(Debug)]
struct ReleaseAsset {
    name: String,
    url: String,
}

/// Parse `gh release view <tag> --json assets` (or just its `assets` array).
fn parse_release_assets(value: &Value) -> anyhow::Result<Vec<ReleaseAsset>> {
    let entries = value["assets"]
        .as_array()
        .or_else(|| value.as_array())
        .ok_or_else(|| anyhow!("expected an object with an \"assets\" array, or an array"))?;
    let mut out = Vec::with_capacity(entries.len());
    for (index, entry) in entries.iter().enumerate() {
        let name = entry["name"]
            .as_str()
            .filter(|s| !s.is_empty())
            .ok_or_else(|| anyhow!("assets[{index}] has no non-empty name"))?;
        let url = entry["url"]
            .as_str()
            .filter(|s| !s.is_empty())
            .ok_or_else(|| anyhow!("asset {name:?} has no non-empty url"))?;
        out.push(ReleaseAsset {
            name: name.to_string(),
            url: url.to_string(),
        });
    }
    Ok(out)
}

/// Prove each advertised URL is exactly the download URL of an asset attached
/// to the release being verified. Comparing the whole URL (not just the file
/// name) catches a manifest that still points at another tag.
fn validate_release_assets(checked: &CheckedFeed, assets: &[ReleaseAsset]) -> anyhow::Result<()> {
    for package in checked.all_packages() {
        let url = package.url();
        if assets.iter().any(|asset| asset.url == url) {
            continue;
        }
        let advertised_name = url_file_name(url);
        if let Some(asset) = assets.iter().find(|asset| asset.name == advertised_name) {
            bail!(
                "{} advertises {url}, which is not attached to this release; \
                 the attached asset {advertised_name:?} is at {}",
                package.label(),
                asset.url
            );
        }
        bail!(
            "{} advertises {url}, but this release has no attached asset named {advertised_name:?}",
            package.label()
        );
    }
    Ok(())
}

fn url_file_name(url: &str) -> &str {
    let path = url.split(['?', '#']).next().unwrap_or(url);
    path.rsplit('/').next().unwrap_or(path)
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
fn probe(label: &str, url: &str) -> anyhow::Result<()> {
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
        bail!("{label}'s advertised URL does not resolve: {url}");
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

    const SHA: &str = "0123456789abcdef0123456789abcdef0123456789abcdef0123456789abcdef";

    fn sig_blob() -> String {
        base64::engine::general_purpose::STANDARD.encode(SIG_TEXT.as_bytes())
    }

    fn portable_entry(target: &str) -> Value {
        json!({
            "url": format!("https://example.test/OpenPal-portable-{target}.zip"),
            "sha256": SHA,
            "signature": SIG_TEXT,
        })
    }

    fn portable_only() -> Value {
        json!({
            "version": "9.9.9",
            "portable": {
                "macos-arm64": portable_entry("macos-arm64"),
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
        let mut manifest = portable_only();
        manifest["platforms"] = platforms;
        manifest
    }

    fn macos_targets() -> Vec<String> {
        DEFAULT_FULL_TARGETS
            .iter()
            .map(|t| (*t).to_string())
            .collect()
    }

    #[test]
    fn a_valid_portable_only_manifest_passes_by_default() {
        let checked = validate_manifest(&portable_only(), false, &macos_targets()).unwrap();
        assert_eq!(checked.portable.len(), 1);
        assert_eq!(checked.portable[0].target, "macos-arm64");
        assert!(checked.full.is_empty());
    }

    #[test]
    fn an_optional_full_block_is_ignored_without_require_full() {
        let checked = validate_manifest(&full(false), false, &macos_targets()).unwrap();
        assert!(checked.full.is_empty());
    }

    #[test]
    fn a_missing_portable_block_is_rejected() {
        let err =
            validate_manifest(&json!({"version": "9.9.9"}), false, &macos_targets()).unwrap_err();
        assert!(err.to_string().contains("portable"), "{err}");
    }

    #[test]
    fn an_empty_portable_block_is_rejected() {
        let err = validate_manifest(
            &json!({"version": "9.9.9", "portable": {}}),
            false,
            &macos_targets(),
        )
        .unwrap_err();
        assert!(err.to_string().contains("empty"), "{err}");
    }

    #[test]
    fn portable_entries_need_a_url_sha256_and_signature() {
        for field in ["url", "sha256", "signature"] {
            let mut manifest = portable_only();
            manifest["portable"]["macos-arm64"]
                .as_object_mut()
                .unwrap()
                .remove(field);
            let err = validate_manifest(&manifest, false, &macos_targets()).unwrap_err();
            assert!(err.to_string().contains(field), "missing {field}: {err}");
        }
    }

    #[test]
    fn a_bad_portable_sha256_is_rejected() {
        let mut manifest = portable_only();
        manifest["portable"]["macos-arm64"]["sha256"] = json!("deadbeef");
        let err = validate_manifest(&manifest, false, &macos_targets()).unwrap_err();
        assert!(err.to_string().contains("sha256"), "{err}");
    }

    #[test]
    fn a_base64_wrapped_portable_signature_is_rejected() {
        let mut manifest = portable_only();
        manifest["portable"]["macos-arm64"]["signature"] = json!(sig_blob());
        let err = validate_manifest(&manifest, false, &macos_targets()).unwrap_err();
        assert!(err.to_string().contains("signature"), "{err}");
    }

    #[test]
    fn a_known_portable_target_is_not_enough_if_an_unknown_one_is_advertised() {
        let mut manifest = portable_only();
        manifest["portable"]["macos-arm64-typo"] = portable_entry("macos-arm64-typo");
        let err = validate_manifest(&manifest, false, &macos_targets()).unwrap_err();
        assert!(err.to_string().contains("unknown Portable target"), "{err}");
    }

    #[test]
    fn a_full_manifest_with_both_macos_entries_passes_when_required() {
        let checked = validate_manifest(&full(true), true, &macos_targets()).unwrap();
        assert_eq!(checked.portable.len(), 1);
        assert!(checked.full.iter().any(|p| p.target == "darwin-aarch64"));
        assert!(checked.full.iter().any(|p| p.target == "darwin-x86_64"));
    }

    #[test]
    fn require_full_rejects_a_portable_only_manifest() {
        let err = validate_manifest(&portable_only(), true, &macos_targets()).unwrap_err();
        assert!(err.to_string().contains("platforms"), "{err}");
    }

    #[test]
    fn a_missing_macos_arch_is_named_when_full_is_required() {
        let err = validate_manifest(&full(false), true, &macos_targets()).unwrap_err();
        assert!(err.to_string().contains("darwin-x86_64"), "{err}");
    }

    #[test]
    fn a_decoded_signature_is_rejected_as_a_full_signature() {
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

    fn release_asset(name: &str, tag: &str) -> Value {
        json!({
            "name": name,
            "url": format!("https://github.com/myopenpal-ai/openpal/releases/download/{tag}/{name}"),
        })
    }

    #[test]
    fn a_draft_manifest_passes_when_every_url_is_an_attached_asset() {
        let mut manifest = portable_only();
        manifest["portable"]["macos-arm64"]["url"] = json!(
            "https://github.com/myopenpal-ai/openpal/releases/download/v9.9.9/OpenPal-portable-macos-arm64.zip"
        );
        let checked = validate_manifest(&manifest, false, &macos_targets()).unwrap();
        let assets = parse_release_assets(&json!({
            "assets": [release_asset("OpenPal-portable-macos-arm64.zip", "v9.9.9")]
        }))
        .unwrap();
        validate_release_assets(&checked, &assets).unwrap();
    }

    #[test]
    fn a_draft_manifest_with_a_missing_attached_asset_is_rejected() {
        let mut manifest = portable_only();
        manifest["portable"]["macos-arm64"]["url"] = json!(
            "https://github.com/myopenpal-ai/openpal/releases/download/v9.9.9/OpenPal-portable-macos-arm64.zip"
        );
        let checked = validate_manifest(&manifest, false, &macos_targets()).unwrap();
        let assets = parse_release_assets(&json!({"assets": []})).unwrap();
        let err = validate_release_assets(&checked, &assets).unwrap_err();
        assert!(err.to_string().contains("no attached asset"), "{err}");
    }

    #[test]
    fn a_draft_manifest_pointing_at_another_tag_is_rejected() {
        let mut manifest = portable_only();
        manifest["portable"]["macos-arm64"]["url"] = json!(
            "https://github.com/myopenpal-ai/openpal/releases/download/v9.9.8/OpenPal-portable-macos-arm64.zip"
        );
        let checked = validate_manifest(&manifest, false, &macos_targets()).unwrap();
        let assets = parse_release_assets(&json!({
            "assets": [release_asset("OpenPal-portable-macos-arm64.zip", "v9.9.9")]
        }))
        .unwrap();
        let err = validate_release_assets(&checked, &assets).unwrap_err();
        assert!(
            err.to_string().contains("not attached to this release"),
            "{err}"
        );
    }
}
