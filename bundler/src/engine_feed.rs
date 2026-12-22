//! Read-only planning for the rolling `engine-latest` feed refresh.
//!
//! The feed job loops sequentially because each `engine-manifest` publish
//! fetch-and-merges the shared manifest. Before spending bandwidth and signing
//! time, this planner resolves every target and compares fallback targets with
//! the currently published manifest. A fallback target is skipped only when
//! the manifest already points at its pinned tag *and* that archive is still
//! present on the release; a missing entry, a different tag, or a missing
//! archive all publish again.

use std::collections::HashSet;

use anyhow::{anyhow, bail, Context};
use serde::Serialize;
use serde_json::{Map, Value};

use crate::engine_tags::{self, FallbackInfo, ResolvedTarget};
use crate::{fetch, manifest};

const ENGINE_RELEASE_TAG: &str = "engine-latest";
const ENGINE_MANIFEST_ASSET: &str = "engine-manifest.json";

#[derive(Debug, Serialize)]
pub(crate) struct FeedPlan {
    pub(crate) reference: String,
    pub(crate) resolved_tag: String,
    pub(crate) targets: Vec<FeedTarget>,
}

#[derive(Debug, Serialize)]
pub(crate) struct FeedTarget {
    pub(crate) target: String,
    pub(crate) tag: String,
    pub(crate) source: &'static str,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(crate) fallback: Option<FallbackInfo>,
    pub(crate) action: &'static str,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(crate) current_tag: Option<String>,
}

#[derive(Debug)]
struct PublishedEngine {
    manifest: Map<String, Value>,
    assets: HashSet<String>,
}

fn archive_name(tag: &str, target: &str) -> String {
    format!("openpal-engine-{tag}-{target}.zip")
}

fn current_tag(published: Option<&PublishedEngine>, target: &str) -> Option<String> {
    published?
        .manifest
        .get("engine")?
        .get(target)?
        .get("tag")?
        .as_str()
        .map(str::to_string)
}

fn decide(entry: &ResolvedTarget, published: Option<&PublishedEngine>) -> (&'static str, bool) {
    let current = current_tag(published, &entry.target);
    let archive_present = published
        .map(|p| p.assets.contains(&archive_name(&entry.tag, &entry.target)))
        .unwrap_or(false);
    let skip = entry.fallback.is_some()
        && current.as_deref() == Some(entry.tag.as_str())
        && archive_present;
    (if skip { "skip" } else { "publish" }, archive_present)
}

fn build_plan(
    reference: &str,
    base_tag: &str,
    entries: &[ResolvedTarget],
    published: Option<&PublishedEngine>,
) -> FeedPlan {
    let targets = entries
        .iter()
        .map(|entry| {
            let (action, _) = decide(entry, published);
            FeedTarget {
                target: entry.target.clone(),
                tag: entry.tag.clone(),
                source: entry.source,
                fallback: entry.fallback.clone(),
                action,
                current_tag: if entry.fallback.is_some() {
                    current_tag(published, &entry.target)
                } else {
                    None
                },
            }
        })
        .collect();
    FeedPlan {
        reference: reference.to_string(),
        resolved_tag: base_tag.to_string(),
        targets,
    }
}

fn fetch_release() -> anyhow::Result<Option<Value>> {
    let url = format!(
        "https://api.github.com/repos/{}/releases/tags/{ENGINE_RELEASE_TAG}",
        manifest::REPO
    );
    let (status, body) = fetch::github_api_response(&url)?;
    match status {
        200 => {
            let release: Value = serde_json::from_str(&body)
                .with_context(|| format!("failed to parse the {ENGINE_RELEASE_TAG} release JSON"))?;
            Ok(Some(release))
        }
        404 => Ok(None),
        _ => bail!(
            "could not read the {ENGINE_RELEASE_TAG} release (HTTP {status}); refusing to guess whether an engine entry is current:\n{}",
            body.lines().take(5).collect::<Vec<_>>().join("\n")
        ),
    }
}

fn fetch_published() -> anyhow::Result<Option<PublishedEngine>> {
    let Some(release) = fetch_release()? else {
        return Ok(None);
    };
    let assets = release["assets"]
        .as_array()
        .ok_or_else(|| anyhow!("{ENGINE_RELEASE_TAG} release has no assets array"))?;
    let mut names = HashSet::new();
    for asset in assets {
        if let Some(name) = asset["name"].as_str() {
            names.insert(name.to_string());
        }
    }
    let Some(manifest_asset) = assets
        .iter()
        .find(|asset| asset["name"].as_str() == Some(ENGINE_MANIFEST_ASSET))
    else {
        return Ok(Some(PublishedEngine {
            manifest: Map::new(),
            assets: names,
        }));
    };
    let url = manifest_asset["browser_download_url"]
        .as_str()
        .ok_or_else(|| anyhow!("{ENGINE_MANIFEST_ASSET} asset has no browser_download_url"))?;
    let raw = fetch::download_text(url)?;
    let manifest = match serde_json::from_str::<Value>(&raw)
        .with_context(|| format!("failed to parse published {ENGINE_MANIFEST_ASSET}"))?
    {
        Value::Object(map) => map,
        _ => bail!("published {ENGINE_MANIFEST_ASSET} is not a JSON object"),
    };
    Ok(Some(PublishedEngine {
        manifest,
        assets: names,
    }))
}

pub(crate) fn run(reference: &str, targets: &[String]) -> anyhow::Result<()> {
    let (report, resolved) = engine_tags::resolve_targets(reference, targets)?;
    let needs_manifest = resolved.iter().any(|entry| entry.fallback.is_some());
    let published = if needs_manifest {
        fetch_published()?
    } else {
        None
    };
    let plan = build_plan(
        reference,
        &report.resolved_tag,
        &resolved,
        published.as_ref(),
    );
    println!("{}", serde_json::to_string(&plan)?);
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::engine_tags::ReleaseSnapshot;
    use serde_json::json;

    fn snapshot(tag: &str) -> ReleaseSnapshot {
        ReleaseSnapshot {
            tag: tag.to_string(),
            release: json!({ "tag_name": tag, "assets": [] }),
        }
    }

    fn entry(target: &str, tag: &str, fallback: bool) -> ResolvedTarget {
        ResolvedTarget {
            target: target.to_string(),
            tag: tag.to_string(),
            source: if fallback { "fallback" } else { "latest" },
            fallback: fallback.then(|| FallbackInfo {
                missing_from: "b13636".to_string(),
                pinned_tag: tag.to_string(),
            }),
            snapshot: snapshot(tag),
        }
    }

    fn published(tag: &str, target: &str, archive: bool) -> PublishedEngine {
        let mut assets = HashSet::new();
        if archive {
            assets.insert(archive_name(tag, target));
        }
        let mut manifest = Map::new();
        manifest.insert("engine".to_string(), json!({ target: { "tag": tag } }));
        PublishedEngine { manifest, assets }
    }

    #[test]
    fn current_fallback_entry_with_archive_is_skipped() {
        let target = entry("macos-x64", "b13171", true);
        let current = published("b13171", "macos-x64", true);
        assert_eq!(decide(&target, Some(&current)).0, "skip");
        let plan = build_plan("latest", "b13636", &[target], Some(&current));
        assert_eq!(plan.targets[0].action, "skip");
        assert_eq!(plan.targets[0].current_tag.as_deref(), Some("b13171"));
    }

    #[test]
    fn missing_archive_for_current_fallback_entry_is_republished() {
        let target = entry("macos-x64", "b13171", true);
        let current = published("b13171", "macos-x64", false);
        assert_eq!(decide(&target, Some(&current)).0, "publish");
    }

    #[test]
    fn different_or_missing_fallback_entry_is_published() {
        let target = entry("macos-x64", "b13171", true);
        assert_eq!(
            decide(&target, Some(&published("b13000", "macos-x64", true))).0,
            "publish"
        );
        assert_eq!(decide(&target, None).0, "publish");
    }

    #[test]
    fn normal_latest_target_keeps_refreshing_even_when_manifest_matches() {
        let target = entry("macos-arm64", "b13636", false);
        let current = published("b13636", "macos-arm64", true);
        assert_eq!(decide(&target, Some(&current)).0, "publish");
    }

    #[test]
    fn plan_serializes_skips_and_publishes_with_fallback_context() {
        let current = published("b13171", "macos-x64", true);
        let plan = build_plan(
            "latest",
            "b13636",
            &[
                entry("macos-arm64", "b13636", false),
                entry("macos-x64", "b13171", true),
            ],
            Some(&current),
        );
        let value = serde_json::to_value(plan).unwrap();
        assert_eq!(value["targets"][0]["action"], "publish");
        assert_eq!(value["targets"][0].get("fallback"), None);
        assert_eq!(value["targets"][1]["action"], "skip");
        assert_eq!(value["targets"][1]["fallback"]["pinned_tag"], "b13171");
    }
}
