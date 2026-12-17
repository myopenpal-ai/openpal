//! `fetch-model` / `portable --model`: resolve a curated catalog model by id and
//! stage its GGUF weights (and any vision projector) into a Portable build's
//! read-only `models/` folder, so the distribution ships with a model ready to
//! run offline (see docs/design/PORTABLE.md §3).
//!
//! Two guard rails matter here:
//! - **License**: only Apache-2.0 / MIT-style weights embed without friction.
//!   Llama- and Gemma-licensed weights carry pass-through obligations onto the
//!   redistributed artifact, so they require an explicit `--accept-license` and
//!   print what the distributor must then comply with.
//! - **Integrity**: the download is size-checked and, when the catalog records a
//!   SHA-256, hash-verified (best-effort, via the host's hashing tool).

use std::fs;
use std::path::Path;
use std::process::Command;

use anyhow::{anyhow, bail, Context};
use serde::Deserialize;

use crate::paths;

/// The subset of a catalog `ModelSpec` the bundler needs. Serde ignores every
/// other field in catalog.json, so this stays in sync without duplicating the
/// whole schema.
#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CatalogModel {
    pub name: String,
    pub publisher: String,
    pub url: String,
    pub file_name: String,
    pub size_bytes: u64,
    // Shards 2..N of a split GGUF (`extraShards` in catalog.json); empty for
    // every single-file model. `url`/`file_name`/`size_bytes` above always
    // describe shard 1. See `crates/core/src/types.rs`'s `ModelShard`.
    #[serde(default)]
    pub extra_shards: Vec<CatalogShard>,
    #[serde(default)]
    pub sha256: Option<String>,
    pub license: String,
    // Vision models ship a companion multimodal projector that must travel with
    // the weights or the model loads text-only.
    #[serde(default)]
    pub mmproj_url: Option<String>,
    #[serde(default)]
    pub mmproj_file_name: Option<String>,
    #[serde(default)]
    pub mmproj_size_bytes: Option<u64>,
    #[serde(default)]
    pub mmproj_sha256: Option<String>,
}

/// The catalog's versioned envelope (`crates/core/data/catalog.json`):
/// group metadata stored once, one or more downloadable variants per group.
/// Kept independent of `openpal-core` (the bundler deliberately does not
/// depend on it); the field subset is the same shape `Catalog::load` flattens.
#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
struct CatalogFile {
    schema_version: u32,
    models: Vec<CatalogGroup>,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
struct CatalogGroup {
    id: String,
    name: String,
    publisher: String,
    license: String,
    #[serde(default)]
    hidden: bool,
    #[serde(default)]
    mmproj_url: Option<String>,
    #[serde(default)]
    mmproj_file_name: Option<String>,
    #[serde(default)]
    mmproj_size_bytes: Option<u64>,
    #[serde(default)]
    mmproj_sha256: Option<String>,
    default_variant_id: String,
    variants: Vec<CatalogVariant>,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
struct CatalogVariant {
    id: String,
    url: String,
    file_name: String,
    size_bytes: u64,
    #[serde(default)]
    extra_shards: Vec<CatalogShard>,
    #[serde(default)]
    sha256: Option<String>,
}

impl CatalogVariant {
    fn total_size_bytes(&self) -> u64 {
        self.size_bytes + self.extra_shards.iter().map(|s| s.size_bytes).sum::<u64>()
    }
}

/// One additional shard of a split GGUF catalog entry — mirrors
/// `crates/core/src/types.rs`'s `ModelShard`.
#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CatalogShard {
    pub url: String,
    pub file_name: String,
    pub size_bytes: u64,
    #[serde(default)]
    pub sha256: Option<String>,
}

impl CatalogModel {
    /// Total download size across every shard — what the "Staging model…"
    /// progress line should show, not just shard 1's own size.
    fn total_size_bytes(&self) -> u64 {
        self.size_bytes + self.extra_shards.iter().map(|s| s.size_bytes).sum::<u64>()
    }
}

/// Flatten one group variant into the bundler's local `CatalogModel`, copying
/// the group-level metadata the redistributable file needs.
fn model_from(group: &CatalogGroup, variant: &CatalogVariant) -> CatalogModel {
    CatalogModel {
        name: group.name.clone(),
        publisher: group.publisher.clone(),
        url: variant.url.clone(),
        file_name: variant.file_name.clone(),
        size_bytes: variant.size_bytes,
        extra_shards: variant.extra_shards.clone(),
        sha256: variant.sha256.clone(),
        license: group.license.clone(),
        mmproj_url: group.mmproj_url.clone(),
        mmproj_file_name: group.mmproj_file_name.clone(),
        mmproj_size_bytes: group.mmproj_size_bytes,
        mmproj_sha256: group.mmproj_sha256.clone(),
    }
}

/// `fetch-model` subcommand: stage a catalog model into `dest_dir` directly.
/// Used on its own (e.g. to add a model to an already-built bundle's `models/`
/// folder) and internally by `portable --model`.
pub fn run(id: &str, dest_dir: &Path, accept_license: bool) -> anyhow::Result<()> {
    let model = resolve(id)?;
    stage(&model, dest_dir, accept_license)?;
    Ok(())
}

/// Load the catalog and find one model by id. A group id resolves to that
/// group's default variant; a non-default variant id resolves to itself.
/// Errors list the embeddable group ids so a typo is easy to fix.
pub fn resolve(id: &str) -> anyhow::Result<CatalogModel> {
    let catalog = load_catalog()?;
    resolve_in(&catalog, id)
}

fn resolve_in(catalog: &CatalogFile, id: &str) -> anyhow::Result<CatalogModel> {
    for group in &catalog.models {
        let Some(default) = group
            .variants
            .iter()
            .find(|v| v.id == group.default_variant_id)
        else {
            bail!(
                "catalog group \"{}\" has no variant with id \"{}\"",
                group.id,
                group.default_variant_id
            );
        };
        if group.id == id {
            return Ok(model_from(group, default));
        }
        if let Some(variant) = group.variants.iter().find(|v| v.id == id) {
            return Ok(model_from(group, variant));
        }
    }

    let mut ids: Vec<String> = catalog
        .models
        .iter()
        .filter(|g| !g.hidden)
        .filter_map(|g| {
            let default = g.variants.iter().find(|v| v.id == g.default_variant_id)?;
            Some(format!(
                "{} ({}, {:.2} GB)",
                g.id,
                g.license,
                default.total_size_bytes() as f64 / 1e9
            ))
        })
        .collect();
    ids.sort();
    Err(anyhow!(
        "no model with id \"{id}\" in the catalog. Available models:\n  {}",
        ids.join("\n  ")
    ))
}

fn load_catalog() -> anyhow::Result<CatalogFile> {
    let path = paths::catalog_json();
    let raw = fs::read_to_string(&path)
        .with_context(|| format!("failed to read the catalog at {}", path.display()))?;
    parse_catalog(&raw)
        .with_context(|| format!("failed to parse {} as the model catalog", path.display()))
}

fn parse_catalog(raw: &str) -> anyhow::Result<CatalogFile> {
    let catalog: CatalogFile = serde_json::from_str(raw)?;
    if catalog.schema_version != 2 {
        bail!(
            "unsupported catalog schemaVersion {} (expected 2)",
            catalog.schema_version
        );
    }
    Ok(catalog)
}

/// True for the permissive licenses that embed in a redistributable product
/// bundle with at most an attribution notice (which we always generate). Matches
/// on whole tokens, not substrings, so "permitted" doesn't read as MIT and a
/// "Llama … Community License" doesn't slip through; anything outside this
/// allowlist (Llama/Gemma "community"/"terms of use", CC-BY-NC/ND, OpenRAIL use
/// restrictions, …) falls to the `--accept-license` gate, where the operator
/// confirms they will meet that license's terms.
pub fn is_permissive_license(license: &str) -> bool {
    const PERMISSIVE: &[&str] = &[
        "mit",
        "isc",
        "bsd",
        "cc0",
        "unlicense",
        "apache",
        "apache2",
        "mpl",
        "zlib",
    ];
    license
        .to_ascii_lowercase()
        .split(|c: char| !c.is_ascii_alphanumeric())
        .any(|tok| PERMISSIVE.contains(&tok))
}

/// Fail fast (before a long build) when a non-permissive model is requested
/// without explicit consent. Safe to call more than once.
pub fn check_license(model: &CatalogModel, accept_license: bool) -> anyhow::Result<()> {
    if is_permissive_license(&model.license) || accept_license {
        return Ok(());
    }
    bail!(
        "\"{}\" is under \"{}\", which imposes pass-through redistribution terms \
         (e.g. shipping the license agreement / \"Built with …\" notices) on the \
         Portable artifact.\nOpenPal will not embed it by default. If you have \
         read that license and will comply, re-run with --accept-license. \
         Otherwise pick an Apache-2.0/MIT model, or ship Portable Lite and let \
         users download it themselves.",
        model.name,
        model.license
    )
}

/// Download the weights (and projector, if any) into `dest_dir`, verifying size
/// and — when known — SHA-256. Skips files already present and complete, so a
/// re-run after a partial build is cheap.
pub fn stage(model: &CatalogModel, dest_dir: &Path, accept_license: bool) -> anyhow::Result<()> {
    check_license(model, accept_license)?;
    fs::create_dir_all(dest_dir)
        .with_context(|| format!("failed to create {}", dest_dir.display()))?;

    println!(
        "Staging model \"{}\" by {} ({}, {:.2} GB)…",
        model.name,
        model.publisher,
        model.license,
        model.total_size_bytes() as f64 / 1e9
    );
    if !is_permissive_license(&model.license) {
        println!(
            "⚠ {} is under \"{}\" — you are redistributing under --accept-license; \
             ensure the bundle complies with that license's pass-through terms.",
            model.name, model.license
        );
    }

    fetch_one(
        &model.url,
        &dest_dir.join(&model.file_name),
        model.size_bytes,
        model.sha256.as_deref(),
    )?;
    for (i, shard) in model.extra_shards.iter().enumerate() {
        println!(
            "Staging shard {} of {}…",
            i + 2,
            model.extra_shards.len() + 1
        );
        fetch_one(
            &shard.url,
            &dest_dir.join(&shard.file_name),
            shard.size_bytes,
            shard.sha256.as_deref(),
        )?;
    }

    if let (Some(url), Some(name)) = (&model.mmproj_url, &model.mmproj_file_name) {
        println!("Staging the vision projector {name}…");
        fetch_one(
            url,
            &dest_dir.join(name),
            model.mmproj_size_bytes.unwrap_or(0),
            model.mmproj_sha256.as_deref(),
        )?;
    }

    println!("✓ Model staged into {}", dest_dir.display());
    Ok(())
}

/// Download one file to `dest`, verifying it afterwards. A file already on disk
/// at the expected size (and hash, when known) is accepted as-is.
fn fetch_one(
    url: &str,
    dest: &Path,
    expected_size: u64,
    sha256: Option<&str>,
) -> anyhow::Result<()> {
    if dest.exists() {
        let len = fs::metadata(dest)?.len();
        let size_ok = expected_size == 0 || len == expected_size;
        // Only trust an existing file if we have *something* to check it against
        // (a size or a hash) and that check passes — otherwise re-download rather
        // than ship something unverified. The hash is computed at most once here.
        let have_check = expected_size != 0 || sha256.is_some();
        if have_check && size_ok {
            match sha256 {
                None => {
                    println!(
                        "  {} already staged (size {len}) — reusing it.",
                        file_name(dest)
                    );
                    return Ok(());
                }
                Some(expected) => match sha256_of(dest) {
                    Some(actual) if actual.eq_ignore_ascii_case(expected) => {
                        println!(
                            "  {} already staged (SHA-256 verified) — reusing it.",
                            file_name(dest)
                        );
                        return Ok(());
                    }
                    Some(_) => {} // hash mismatch — fall through and re-download
                    None => {
                        println!(
                            "  ⚠ no SHA-256 tool found — reusing {} on size alone.",
                            file_name(dest)
                        );
                        return Ok(());
                    }
                },
            }
        }
        println!(
            "  {} present but unverifiable/incomplete — re-downloading.",
            file_name(dest)
        );
        fs::remove_file(dest).ok();
    }

    println!("Downloading {}…", file_name(dest));
    let status = Command::new("curl")
        .args(["-fL", "--progress-bar", "-o"])
        .arg(dest)
        .arg(url)
        .status()
        .context("failed to run curl — is it installed and on PATH?")?;
    if !status.success() {
        bail!("download failed: {url} — check your network connection and retry");
    }

    if expected_size != 0 {
        let len = fs::metadata(dest)?.len();
        if len != expected_size {
            bail!(
                "size mismatch for {}: got {len} bytes, expected {expected_size}. The download \
                 may be truncated or the URL may have changed — retry.",
                file_name(dest)
            );
        }
    }
    if let Some(expected) = sha256 {
        match sha256_of(dest) {
            Some(actual) if actual.eq_ignore_ascii_case(expected) => {
                println!("  SHA-256 verified.");
            }
            Some(actual) => bail!(
                "SHA-256 mismatch for {}:\n  expected {expected}\n  got      {actual}\nThe download is corrupt or the catalog hash is stale.",
                file_name(dest)
            ),
            None => println!("  ⚠ no SHA-256 tool found on this host — skipping hash check."),
        }
    }
    Ok(())
}

/// SHA-256 of a file as lowercase hex, using whichever hashing tool the host
/// provides (`sha256sum`/`shasum` on Unix, `certutil` on Windows). `None` if no
/// tool is available — the caller then skips verification with a warning.
fn sha256_of(path: &Path) -> Option<String> {
    // Linux: coreutils `sha256sum <file>` -> "<hex>  <file>".
    if let Some(hex) = run_hash("sha256sum", &[path.as_os_str()]) {
        return Some(hex);
    }
    // macOS (and Perl-equipped Unix): `shasum -a 256 <file>` -> "<hex>  <file>".
    if let Some(hex) = run_hash(
        "shasum",
        &[
            std::ffi::OsStr::new("-a"),
            std::ffi::OsStr::new("256"),
            path.as_os_str(),
        ],
    ) {
        return Some(hex);
    }
    // Windows: `certutil -hashfile <file> SHA256` -> hex on the 2nd line.
    if let Some(hex) = run_hash(
        "certutil",
        &[
            std::ffi::OsStr::new("-hashfile"),
            path.as_os_str(),
            std::ffi::OsStr::new("SHA256"),
        ],
    ) {
        return Some(hex);
    }
    None
}

/// Run a hashing command and pull the 64-char hex digest out of its output.
/// `sha256sum`/`shasum` print the digest as the first token; `certutil` prints
/// it alone on the second line (we strip any spacing).
fn run_hash(cmd: &str, args: &[&std::ffi::OsStr]) -> Option<String> {
    let out = Command::new(cmd).args(args).output().ok()?;
    if !out.status.success() {
        return None;
    }
    let text = String::from_utf8_lossy(&out.stdout);
    if cmd == "certutil" {
        // Line 0 is a header, line 1 is the digest (possibly space-separated).
        let line = text.lines().nth(1)?;
        let hex: String = line.chars().filter(|c| c.is_ascii_hexdigit()).collect();
        return (hex.len() == 64).then_some(hex.to_ascii_lowercase());
    }
    let first = text.split_whitespace().next()?;
    (first.len() == 64 && first.chars().all(|c| c.is_ascii_hexdigit()))
        .then(|| first.to_ascii_lowercase())
}

fn file_name(path: &Path) -> String {
    path.file_name()
        .map(|n| n.to_string_lossy().into_owned())
        .unwrap_or_default()
}

#[cfg(test)]
mod tests {
    use super::{
        check_license, is_permissive_license, load_catalog, parse_catalog, resolve, resolve_in,
        CatalogModel,
    };

    const GROUPED_CATALOG: &str = r#"{
        "schemaVersion": 2,
        "models": [{
            "id": "test-group",
            "name": "Test Group",
            "publisher": "Test Publisher",
            "license": "Apache 2.0",
            "defaultVariantId": "test-group",
            "variants": [
                {
                    "id": "test-group",
                    "url": "https://example.com/test-group-q4.gguf",
                    "fileName": "test-group-q4.gguf",
                    "sizeBytes": 4000,
                    "sha256": "sha-q4"
                },
                {
                    "id": "test-group-q3",
                    "url": "https://example.com/test-group-q3.gguf",
                    "fileName": "test-group-q3.gguf",
                    "sizeBytes": 3000,
                    "sha256": "sha-q3"
                }
            ]
        }]
    }"#;

    #[test]
    fn the_real_catalog_parses_and_group_ids_resolve_to_their_default_variant() {
        let catalog = load_catalog().expect("the real catalog is a valid v2 envelope");
        assert_eq!(catalog.schema_version, 2);
        assert!(!catalog.models.is_empty());

        let model = resolve("qwen3-4b-instruct-2507").expect("a known catalog group");
        assert!(!model.name.is_empty());
        assert!(!model.license.is_empty());

        for group in &catalog.models {
            let resolved = resolve(&group.id)
                .unwrap_or_else(|e| panic!("group {} should resolve: {e}", group.id));
            let default = group
                .variants
                .iter()
                .find(|v| v.id == group.default_variant_id)
                .expect("group has a default variant");
            assert_eq!(
                resolved.url, default.url,
                "group id resolves to its default variant"
            );
            assert_eq!(resolved.name, group.name);
        }
    }

    #[test]
    fn a_group_id_and_a_variant_id_both_resolve() {
        let catalog = parse_catalog(GROUPED_CATALOG).expect("synthetic v2 catalog parses");

        let default = resolve_in(&catalog, "test-group").expect("group id resolves");
        assert_eq!(default.url, "https://example.com/test-group-q4.gguf");

        let sibling = resolve_in(&catalog, "test-group-q3").expect("variant id resolves");
        assert_eq!(sibling.url, "https://example.com/test-group-q3.gguf");
        assert_eq!(sibling.name, "Test Group");
        assert_eq!(sibling.license, "Apache 2.0");
    }

    #[test]
    fn the_unknown_id_error_lists_groups_once_not_variants() {
        let catalog = parse_catalog(GROUPED_CATALOG).expect("synthetic v2 catalog parses");
        let error = resolve_in(&catalog, "nope").unwrap_err().to_string();
        assert!(error.contains("test-group (Apache 2.0"), "{error}");
        assert!(!error.contains("test-group-q3"), "{error}");
    }

    #[test]
    fn an_unsupported_schema_version_is_rejected() {
        let error = parse_catalog(r#"{ "schemaVersion": 3, "models": [] }"#).unwrap_err();
        assert!(
            error
                .to_string()
                .contains("unsupported catalog schemaVersion 3"),
            "{error}"
        );
    }

    fn fixture(license: &str) -> CatalogModel {
        CatalogModel {
            name: "Test Model".to_string(),
            publisher: "Test Publisher".to_string(),
            url: "https://example.com/test.gguf".to_string(),
            file_name: "test.gguf".to_string(),
            size_bytes: 1_000,
            extra_shards: Vec::new(),
            sha256: None,
            license: license.to_string(),
            mmproj_url: None,
            mmproj_file_name: None,
            mmproj_size_bytes: None,
            mmproj_sha256: None,
        }
    }

    #[test]
    fn permissive_license_never_needs_accept_license() {
        let model = fixture("MIT");
        assert!(check_license(&model, false).is_ok());
        assert!(check_license(&model, true).is_ok());
    }

    #[test]
    fn non_permissive_license_is_gated_without_accept_license() {
        let model = fixture("Llama 3.2 Community License");
        assert!(check_license(&model, false).is_err());
        assert!(check_license(&model, true).is_ok());
    }

    #[test]
    fn permissive_licenses_pass() {
        for ok in [
            "Apache 2.0",
            "Apache-2.0",
            "MIT",
            "MIT License",
            "BSD-3-Clause",
            "ISC",
            "CC0-1.0",
            "The Unlicense",
            "MPL-2.0",
            "zlib",
        ] {
            assert!(is_permissive_license(ok), "{ok:?} should be permissive");
        }
    }

    #[test]
    fn non_permissive_licenses_are_gated() {
        for blocked in [
            "Llama 3.2 Community License",
            "Llama 3.3 Community License",
            "Gemma Terms of Use",
            // Restricted Creative Commons variants must NOT read as permissive.
            "CC-BY-NC-4.0",
            "CC-BY-ND-4.0",
            "CC-BY-NC-SA-4.0",
            "CC-BY-4.0",
            "OpenRAIL-M",
            "Proprietary",
        ] {
            assert!(!is_permissive_license(blocked), "{blocked:?} must be gated");
        }
    }

    #[test]
    fn short_tokens_do_not_substring_match() {
        // Whole-word matching: these contain "mit"/"isc"/"bsd" as substrings but
        // are not those licenses.
        for blocked in [
            "Permitted use only",
            "Submitted works license",
            "Misc terms",
        ] {
            assert!(
                !is_permissive_license(blocked),
                "{blocked:?} must not match"
            );
        }
    }
}
