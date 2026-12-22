//! Per-target llama.cpp release resolution.
//!
//! `latest` normally means every target uses the newest asset-bearing
//! llama.cpp release. When upstream drops a target's binary, a reviewed pin in
//! `bundler/engine-fallbacks.json` keeps that target on a known-good older
//! release while every available target stays on latest. An explicit release
//! reference never falls back: asking for a concrete tag and a target it does
//! not ship is an error, not permission to choose a different tag.

use std::collections::{BTreeMap, HashMap, HashSet};

use anyhow::{anyhow, bail, Context};
use serde::Serialize;
use serde_json::Value;

use crate::{fetch, manifest};

const FALLBACK_PINS_FILE: &str = "bundler/engine-fallbacks.json";
const FALLBACK_PINS_JSON: &str = include_str!("../engine-fallbacks.json");

#[derive(Clone, Debug)]
pub(crate) struct FallbackPins(BTreeMap<String, String>);

impl FallbackPins {
    fn load() -> anyhow::Result<Self> {
        Self::parse(FALLBACK_PINS_JSON)
    }

    fn parse(raw: &str) -> anyhow::Result<Self> {
        let pins: BTreeMap<String, String> = serde_json::from_str(raw).with_context(|| {
            format!("{FALLBACK_PINS_FILE} must be a JSON object of target → tag")
        })?;
        let known = manifest::portable_targets();
        for (target, tag) in &pins {
            if !known.contains(&target.as_str()) {
                bail!(
                    "unknown target \"{target}\" in {FALLBACK_PINS_FILE} — known targets: {}",
                    known.join(", ")
                );
            }
            if tag.trim().is_empty() || tag == "latest" {
                bail!(
                    "invalid fallback pin for target \"{target}\" in {FALLBACK_PINS_FILE}: \
                     expected a concrete llama.cpp tag, got \"{tag}\""
                );
            }
        }
        Ok(Self(pins))
    }

    fn get(&self, target: &str) -> Option<&str> {
        self.0.get(target).map(String::as_str)
    }
}

#[derive(Clone, Debug)]
pub(crate) struct ReleaseSnapshot {
    pub(crate) tag: String,
    pub(crate) release: Value,
}

impl ReleaseSnapshot {
    fn has_target(&self, target: &str) -> anyhow::Result<bool> {
        let assets = self.release["assets"]
            .as_array()
            .ok_or_else(|| anyhow!("release {} has no assets array", self.tag))?;
        Ok(fetch::find_target_asset(assets, target).is_some())
    }

    fn available_assets(&self) -> String {
        self.release["assets"]
            .as_array()
            .map(|assets| {
                assets
                    .iter()
                    .filter_map(|a| a["name"].as_str())
                    .collect::<Vec<_>>()
                    .join("\n  ")
            })
            .unwrap_or_default()
    }
}

pub(crate) trait ReleaseSource {
    /// Resolve `latest` or an explicit reference to the concrete release,
    /// following llama.cpp's target-independent nightly pointer when needed.
    fn resolve(&mut self, reference: &str, quiet: bool) -> anyhow::Result<ReleaseSnapshot>;

    /// Fetch a pinned release by exact tag, without following a pointer.
    fn exact(&mut self, tag: &str) -> anyhow::Result<ReleaseSnapshot>;
}

pub(crate) struct GithubReleaseSource;

impl ReleaseSource for GithubReleaseSource {
    fn resolve(&mut self, reference: &str, quiet: bool) -> anyhow::Result<ReleaseSnapshot> {
        let (tag, release) = fetch::resolve_tag(reference, None, quiet)?;
        Ok(ReleaseSnapshot { tag, release })
    }

    fn exact(&mut self, tag: &str) -> anyhow::Result<ReleaseSnapshot> {
        let (tag, release) = fetch::fetch_release_exact(tag)?;
        Ok(ReleaseSnapshot { tag, release })
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub(crate) struct FallbackInfo {
    pub(crate) missing_from: String,
    pub(crate) pinned_tag: String,
}

#[derive(Clone, Debug)]
pub(crate) struct ResolvedTarget {
    pub(crate) target: String,
    pub(crate) tag: String,
    pub(crate) source: &'static str,
    pub(crate) fallback: Option<FallbackInfo>,
    pub(crate) snapshot: ReleaseSnapshot,
}

#[derive(Debug, Serialize)]
pub(crate) struct ResolveReport {
    pub(crate) reference: String,
    pub(crate) resolved_tag: String,
    pub(crate) targets: Vec<TargetReport>,
}

#[derive(Debug, Serialize)]
pub(crate) struct TargetReport {
    pub(crate) target: String,
    pub(crate) tag: String,
    pub(crate) source: &'static str,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(crate) fallback: Option<FallbackInfo>,
}

impl ResolveReport {
    fn from_resolved(reference: &str, base_tag: &str, resolved: &[ResolvedTarget]) -> Self {
        Self {
            reference: reference.to_string(),
            resolved_tag: base_tag.to_string(),
            targets: resolved
                .iter()
                .map(|entry| TargetReport {
                    target: entry.target.clone(),
                    tag: entry.tag.clone(),
                    source: entry.source,
                    fallback: entry.fallback.clone(),
                })
                .collect(),
        }
    }
}

fn normalize_targets(targets: &[String]) -> anyhow::Result<Vec<String>> {
    let known = manifest::portable_targets();
    let mut seen = HashSet::new();
    let mut out = Vec::new();
    for raw in targets {
        let target = raw.trim();
        if target.is_empty() {
            continue;
        }
        if !known.contains(&target) {
            bail!(
                "unknown target \"{target}\" — known targets: {}",
                known.join(", ")
            );
        }
        if seen.insert(target.to_string()) {
            out.push(target.to_string());
        }
    }
    if out.is_empty() {
        bail!("no targets requested — known targets: {}", known.join(", "));
    }
    Ok(out)
}

fn resolve_with<S: ReleaseSource>(
    reference: &str,
    targets: &[String],
    pins: &FallbackPins,
    source: &mut S,
    quiet: bool,
) -> anyhow::Result<(ReleaseSnapshot, Vec<ResolvedTarget>)> {
    let targets = normalize_targets(targets)?;
    let base = source.resolve(reference, quiet)?;
    let allow_fallback = reference == "latest";
    let mut pinned_releases: HashMap<String, ReleaseSnapshot> = HashMap::new();
    let mut resolved = Vec::with_capacity(targets.len());

    for target in targets {
        if base.has_target(&target)? {
            resolved.push(ResolvedTarget {
                target,
                tag: base.tag.clone(),
                source: if allow_fallback { "latest" } else { "explicit" },
                fallback: None,
                snapshot: base.clone(),
            });
            continue;
        }

        if !allow_fallback {
            bail!(
                "no llama.cpp asset for target \"{target}\" in explicit release {}; available assets:\n  {}",
                base.tag,
                base.available_assets()
            );
        }

        let pinned_tag = pins.get(&target).ok_or_else(|| {
            anyhow!(
                "no llama.cpp asset for target \"{target}\" in latest release {} and no fallback pin for it in {FALLBACK_PINS_FILE}",
                base.tag
            )
        })?;
        let pinned = match pinned_releases.get(pinned_tag) {
            Some(release) => release.clone(),
            None => {
                let release = source.exact(pinned_tag).with_context(|| {
                    format!(
                        "fallback pin for target \"{target}\" points to llama.cpp release \"{pinned_tag}\""
                    )
                })?;
                pinned_releases.insert(pinned_tag.to_string(), release.clone());
                release
            }
        };
        if !pinned.has_target(&target)? {
            bail!(
                "engine fallback pin for target \"{target}\" points to \"{pinned_tag}\", but that release has no matching asset (latest {} also lacks it); available assets:\n  {}",
                base.tag,
                pinned.available_assets()
            );
        }
        resolved.push(ResolvedTarget {
            target,
            tag: pinned_tag.to_string(),
            source: "fallback",
            fallback: Some(FallbackInfo {
                missing_from: base.tag.clone(),
                pinned_tag: pinned_tag.to_string(),
            }),
            snapshot: pinned,
        });
    }

    Ok((base, resolved))
}

/// Resolve every requested target against one upstream-release snapshot.
pub(crate) fn resolve_targets(
    reference: &str,
    targets: &[String],
) -> anyhow::Result<(ResolveReport, Vec<ResolvedTarget>)> {
    let pins = FallbackPins::load()?;
    let mut source = GithubReleaseSource;
    let (base, resolved) = resolve_with(reference, targets, &pins, &mut source, true)?;
    let report = ResolveReport::from_resolved(reference, &base.tag, &resolved);
    Ok((report, resolved))
}

pub(crate) fn print_report(report: &ResolveReport) -> anyhow::Result<()> {
    println!("{}", serde_json::to_string(report)?);
    Ok(())
}

/// Resolution used by `fetch-engine`, `portable`, and `doctor`.
///
/// `latest` gets the same per-target fallback policy as CI; an explicit tag
/// keeps the original strict, target-aware resolution path.
pub(crate) fn resolve_for_fetch(reference: &str, target: &str) -> anyhow::Result<(String, Value)> {
    if reference != "latest" {
        return fetch::resolve_tag(reference, Some(target), false);
    }

    let pins = FallbackPins::load()?;
    let mut source = GithubReleaseSource;
    let (_base, resolved) = resolve_with(
        "latest",
        std::slice::from_ref(&target.to_string()),
        &pins,
        &mut source,
        false,
    )?;
    let selected = resolved
        .into_iter()
        .next()
        .ok_or_else(|| anyhow!("no engine selected for target {target}"))?;
    if let Some(fallback) = &selected.fallback {
        println!(
            "⚠ llama.cpp latest {} has no asset for {target}; using pinned fallback {}",
            fallback.missing_from, fallback.pinned_tag
        );
    }
    Ok((selected.tag, selected.snapshot.release))
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn asset(name: &str) -> Value {
        json!({
            "name": name,
            "browser_download_url": format!("https://example.com/{name}"),
        })
    }

    fn release(tag: &str, asset_names: &[&str]) -> ReleaseSnapshot {
        ReleaseSnapshot {
            tag: tag.to_string(),
            release: json!({
                "tag_name": tag,
                "assets": asset_names.iter().map(|name| asset(name)).collect::<Vec<_>>(),
            }),
        }
    }

    fn pins(raw: &str) -> FallbackPins {
        FallbackPins::parse(raw).unwrap()
    }

    struct FakeSource {
        resolved: HashMap<String, ReleaseSnapshot>,
        exact: HashMap<String, ReleaseSnapshot>,
        calls: Vec<String>,
    }

    impl ReleaseSource for FakeSource {
        fn resolve(&mut self, reference: &str, _quiet: bool) -> anyhow::Result<ReleaseSnapshot> {
            self.calls.push(format!("resolve:{reference}"));
            self.resolved
                .get(reference)
                .cloned()
                .ok_or_else(|| anyhow!("missing fake reference {reference}"))
        }

        fn exact(&mut self, tag: &str) -> anyhow::Result<ReleaseSnapshot> {
            self.calls.push(format!("exact:{tag}"));
            self.exact
                .get(tag)
                .cloned()
                .ok_or_else(|| anyhow!("missing fake exact tag {tag}"))
        }
    }

    fn source(latest: ReleaseSnapshot, exact: Vec<ReleaseSnapshot>) -> FakeSource {
        FakeSource {
            resolved: HashMap::from([("latest".to_string(), latest)]),
            exact: exact
                .into_iter()
                .map(|release| (release.tag.clone(), release))
                .collect(),
            calls: Vec::new(),
        }
    }

    #[test]
    fn targets_with_assets_use_latest_and_ignore_pins() {
        let latest = release(
            "b13636",
            &[
                "llama-b13636-bin-macos-arm64.tar.gz",
                "llama-b13636-bin-macos-x64.tar.gz",
            ],
        );
        let mut source = source(latest, vec![release("b13171", &[])]);
        let (base, resolved) = resolve_with(
            "latest",
            &["macos-arm64".to_string(), "macos-x64".to_string()],
            &pins(r#"{"macos-x64":"b13171"}"#),
            &mut source,
            true,
        )
        .unwrap();
        assert_eq!(base.tag, "b13636");
        assert!(resolved.iter().all(|entry| entry.tag == "b13636"));
        assert!(resolved.iter().all(|entry| entry.fallback.is_none()));
        assert_eq!(source.calls, vec!["resolve:latest"]);
    }

    #[test]
    fn missing_target_uses_the_validated_pin() {
        let latest = release("b13636", &["llama-b13636-bin-macos-arm64.tar.gz"]);
        let pin = release("b13171", &["llama-b13171-bin-macos-x64.tar.gz"]);
        let mut source = source(latest, vec![pin]);
        let (_base, resolved) = resolve_with(
            "latest",
            &["macos-arm64".to_string(), "macos-x64".to_string()],
            &pins(r#"{"macos-x64":"b13171"}"#),
            &mut source,
            true,
        )
        .unwrap();

        assert_eq!(resolved[0].tag, "b13636");
        assert_eq!(resolved[0].source, "latest");
        assert_eq!(resolved[1].tag, "b13171");
        assert_eq!(resolved[1].source, "fallback");
        assert_eq!(
            resolved[1].fallback,
            Some(FallbackInfo {
                missing_from: "b13636".to_string(),
                pinned_tag: "b13171".to_string(),
            })
        );
    }

    #[test]
    fn missing_pin_names_target_and_latest_tag() {
        let mut source = source(
            release("b13636", &["llama-b13636-bin-macos-arm64.tar.gz"]),
            vec![],
        );
        let err = resolve_with(
            "latest",
            &["macos-x64".to_string()],
            &pins("{}"),
            &mut source,
            true,
        )
        .unwrap_err()
        .to_string();
        assert!(err.contains("macos-x64"), "{err}");
        assert!(err.contains("b13636"), "{err}");
        assert!(err.contains(FALLBACK_PINS_FILE), "{err}");
    }

    #[test]
    fn pin_release_without_the_asset_names_target_and_tag() {
        let mut source = source(
            release("b13636", &["llama-b13636-bin-macos-arm64.tar.gz"]),
            vec![release("b13171", &["llama-b13171-bin-macos-arm64.tar.gz"])],
        );
        let err = resolve_with(
            "latest",
            &["macos-x64".to_string()],
            &pins(r#"{"macos-x64":"b13171"}"#),
            &mut source,
            true,
        )
        .unwrap_err()
        .to_string();
        assert!(err.contains("macos-x64"), "{err}");
        assert!(err.contains("b13171"), "{err}");
    }

    #[test]
    fn invalid_or_unknown_pin_configuration_is_rejected() {
        let unknown = FallbackPins::parse(r#"{"macos-intel":"b13171"}"#).unwrap_err();
        assert!(unknown.to_string().contains("macos-intel"));
        let latest = FallbackPins::parse(r#"{"macos-x64":"latest"}"#).unwrap_err();
        assert!(latest.to_string().contains("macos-x64"));
        let malformed = FallbackPins::parse(r#"["macos-x64"]"#).unwrap_err();
        assert!(malformed.to_string().contains(FALLBACK_PINS_FILE));
    }

    #[test]
    fn unknown_requested_target_is_rejected_before_network() {
        let mut source = source(
            release("b13636", &["llama-b13636-bin-macos-arm64.tar.gz"]),
            vec![],
        );
        let err = resolve_with(
            "latest",
            &["mystery-target".to_string()],
            &pins("{}"),
            &mut source,
            true,
        )
        .unwrap_err()
        .to_string();
        assert!(err.contains("mystery-target"), "{err}");
        assert!(source.calls.is_empty());
    }

    #[test]
    fn explicit_release_is_strict_and_never_uses_a_pin() {
        let explicit = release("b13636", &["llama-b13636-bin-macos-arm64.tar.gz"]);
        let mut source = FakeSource {
            resolved: HashMap::from([("b13636".to_string(), explicit.clone())]),
            exact: HashMap::from([(
                "b13171".to_string(),
                release("b13171", &["llama-b13171-bin-macos-x64.tar.gz"]),
            )]),
            calls: Vec::new(),
        };
        let err = resolve_with(
            "b13636",
            &["macos-x64".to_string()],
            &pins(r#"{"macos-x64":"b13171"}"#),
            &mut source,
            true,
        )
        .unwrap_err()
        .to_string();
        assert!(err.contains("macos-x64"), "{err}");
        assert!(err.contains("b13636"), "{err}");
        assert_eq!(source.calls, vec!["resolve:b13636"]);
    }

    #[test]
    fn one_pinned_release_is_fetched_once_for_multiple_targets() {
        let latest = release("b13636", &["llama-b13636-bin-macos-arm64.tar.gz"]);
        let pin = release(
            "b13171",
            &[
                "llama-b13171-bin-macos-x64.tar.gz",
                "llama-b13171-bin-win-vulkan-x64.zip",
            ],
        );
        let mut source = source(latest, vec![pin]);
        let (_base, resolved) = resolve_with(
            "latest",
            &["macos-x64".to_string(), "win-vulkan-x64".to_string()],
            &pins(r#"{"macos-x64":"b13171","win-vulkan-x64":"b13171"}"#),
            &mut source,
            true,
        )
        .unwrap();
        assert_eq!(resolved.len(), 2);
        assert_eq!(
            source
                .calls
                .iter()
                .filter(|call| call.as_str() == "exact:b13171")
                .count(),
            1
        );
    }

    #[test]
    fn report_serializes_fallback_details_for_workflow_annotations() {
        let latest = release("b13636", &["llama-b13636-bin-macos-arm64.tar.gz"]);
        let pin = release("b13171", &["llama-b13171-bin-macos-x64.tar.gz"]);
        let mut source = source(latest, vec![pin]);
        let (base, resolved) = resolve_with(
            "latest",
            &["macos-x64".to_string()],
            &pins(r#"{"macos-x64":"b13171"}"#),
            &mut source,
            true,
        )
        .unwrap();
        let report = ResolveReport::from_resolved("latest", &base.tag, &resolved);
        let value = serde_json::to_value(report).unwrap();
        assert_eq!(value["resolved_tag"], "b13636");
        assert_eq!(value["targets"][0]["tag"], "b13171");
        assert_eq!(value["targets"][0]["fallback"]["missing_from"], "b13636");
        assert_eq!(value["targets"][0]["fallback"]["pinned_tag"], "b13171");
    }
}
