//! The curated model catalog, embedded at compile time.
//!
//! `data/catalog.json` is a versioned envelope of *model groups*
//! (`{ "schemaVersion": 2, "models": [ … ] }`): group metadata is stored once
//! and each group carries a `variants` array of downloadable files.
//! [`Catalog::load`] validates the envelope and flattens every variant into
//! the runtime [`ModelSpec`] shape, so callers keep consuming one entry per
//! downloadable file.
//!
//! Every entry in `data/catalog.json` has been verified: the URL is a public
//! GGUF download and `sizeBytes` matches the host's Content-Length.
//! `moe`/`paramsB`/`activeParamsB` have also been checked against each
//! model's official source — see `docs/CATALOG_MODEL_SPECS.md` for the
//! per-entry citations; re-verify there before hand-editing those fields.
//! Quality scores are hand-curated relative rankings used by [`crate::selection`].
//! The group/variant shape and flattening contract are documented in
//! `docs/design/CATALOG_V2.md`.

use std::collections::{HashMap, HashSet};

use serde::Deserialize;

use crate::types::{
    general_sampling_defaults, BenchmarkLink, ModelCompanion, ModelShard, ModelSource, ModelSpec,
    SamplingParams, TaskType,
};

const CATALOG_JSON: &str = include_str!("../data/catalog.json");

/// The one catalog schema version this build understands. A future version
/// must update the DTOs and this constant together (and the bundler's
/// independent parser in `bundler/src/model.rs`).
pub const CATALOG_SCHEMA_VERSION: u32 = 2;

/// Display-chip capabilities that are not already structural flags.
const ALLOWED_CAPABILITIES: &[&str] = &["reasoning", "toolUse", "multilingual", "audio"];

/// The catalog file envelope: a schema version plus the model groups.
#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct CatalogFile {
    schema_version: u32,
    models: Vec<CatalogGroup>,
}

/// One model group: metadata stored once, plus the downloadable variants.
/// `deny_unknown_fields` makes a typo (or a variant-only field accidentally
/// left at group level) fail to parse instead of silently disappearing.
#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct CatalogGroup {
    id: String,
    name: String,
    family: String,
    publisher: String,
    description: String,
    strengths: Vec<String>,
    license: String,
    #[serde(default)]
    release_date: Option<String>,
    params_b: f32,
    #[serde(default)]
    moe: bool,
    #[serde(default)]
    active_params_b: Option<f32>,
    context_max: u32,
    quality_score: u8,
    #[serde(default)]
    task_scores: HashMap<TaskType, u8>,
    #[serde(default)]
    task_defaults: HashMap<TaskType, SamplingParams>,
    #[serde(default)]
    task_defaults_thinking: HashMap<TaskType, SamplingParams>,
    #[serde(default)]
    capabilities: Vec<String>,
    #[serde(default)]
    benchmarks: Vec<BenchmarkLink>,
    #[serde(default)]
    extra_args: Vec<String>,
    #[serde(default)]
    curated: bool,
    #[serde(default)]
    hidden: bool,
    #[serde(default)]
    vision: bool,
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

/// One downloadable quantization of a group. `quant_quality` is `Option` so
/// validation can tell an omitted value (allowed only on a single-variant
/// group, where it means 100) from an explicit one.
#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct CatalogVariant {
    id: String,
    quant: String,
    #[serde(default)]
    quant_quality: Option<u8>,
    url: String,
    file_name: String,
    size_bytes: u64,
    #[serde(default)]
    sha256: Option<String>,
    #[serde(default)]
    extra_shards: Vec<CatalogShard>,
    #[serde(default)]
    mtp: bool,
    /// Optional companion MTP/draft GGUF for a variant with no in-file heads.
    #[serde(default)]
    mtp_companion: Option<CatalogCompanion>,
}

/// Private companion DTO so typos fail through `deny_unknown_fields`, like
/// shards. This is a curator assertion of verified compatibility, not
/// something inferred from a file name or tensor list.
#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct CatalogCompanion {
    url: String,
    file_name: String,
    size_bytes: u64,
    #[serde(default)]
    sha256: Option<String>,
}

impl CatalogVariant {
    fn total_size_bytes(&self) -> u64 {
        self.size_bytes + self.extra_shards.iter().map(|s| s.size_bytes).sum::<u64>()
    }
}

/// Private shard DTO mirroring [`ModelShard`] so catalog typos fail via
/// `deny_unknown_fields` without tightening every other `ModelShard` consumer.
#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct CatalogShard {
    url: String,
    file_name: String,
    size_bytes: u64,
    #[serde(default)]
    sha256: Option<String>,
}

#[derive(Debug, Clone)]
pub struct Catalog {
    models: Vec<ModelSpec>,
}

impl Catalog {
    /// Parse the embedded catalog. Panics only if the embedded JSON is invalid,
    /// which is covered by a unit test and therefore cannot happen at runtime.
    pub fn load() -> Self {
        let models = parse_and_flatten(CATALOG_JSON).expect("embedded catalog.json is valid");
        Self { models }
    }

    /// All models, including hidden test models.
    pub fn all(&self) -> &[ModelSpec] {
        &self.models
    }

    /// Models that should appear in the UI. Every variant of a group is
    /// returned; the frontend collapses groups where it needs one row/stop per
    /// model (`groupKey`).
    pub fn visible(&self) -> impl Iterator<Item = &ModelSpec> {
        self.models.iter().filter(|m| !m.hidden)
    }

    pub fn get(&self, id: &str) -> Option<&ModelSpec> {
        self.models.iter().find(|m| m.id == id)
    }

    /// Recommended sampling defaults for `model_id` at `task_type`: when
    /// `show_thinking` is true and the model has a curated thinking-mode
    /// entry for this task ([`ModelSpec::task_defaults_thinking`]), that
    /// wins; otherwise its regular (instruct/non-thinking) override
    /// ([`ModelSpec::task_defaults`]) when the catalog has one for this
    /// task type; otherwise the model-agnostic general default
    /// ([`general_sampling_defaults`]). A `model_id` outside the catalog
    /// (Hugging Face / local-file models, which carry no `ModelSpec` here)
    /// gets the general default outright, same as a catalog entry with no
    /// override of its own — mirrored in the frontend's
    /// `recommendedSampling` (`ui/src/lib/types.ts`).
    pub fn recommended_sampling(
        &self,
        model_id: &str,
        task_type: TaskType,
        show_thinking: bool,
    ) -> SamplingParams {
        let Some(model) = self.get(model_id) else {
            return general_sampling_defaults(task_type);
        };
        if show_thinking {
            if let Some(sampling) = model.task_defaults_thinking.get(&task_type) {
                return *sampling;
            }
        }
        model
            .task_defaults
            .get(&task_type)
            .copied()
            .unwrap_or_else(|| general_sampling_defaults(task_type))
    }
}

/// Parse, validate, and flatten a catalog JSON document. Returns a clear
/// error message on the first violated invariant so both the embedded-file
/// unit tests and synthetic validation tests can point at the bad data.
fn parse_and_flatten(json: &str) -> Result<Vec<ModelSpec>, String> {
    let file: CatalogFile =
        serde_json::from_str(json).map_err(|e| format!("catalog.json is not valid: {e}"))?;
    if file.schema_version != CATALOG_SCHEMA_VERSION {
        return Err(format!(
            "unsupported schemaVersion {} (expected {CATALOG_SCHEMA_VERSION})",
            file.schema_version
        ));
    }

    let mut models = Vec::new();
    for group in &file.models {
        validate_group(group)?;
        for variant in &group.variants {
            models.push(flatten(group, variant));
        }
    }

    // Flattened ids must stay unique across the whole catalog (the default
    // variant keeps the group id, non-default variants add a quant slug), and
    // no two downloadable files — shard 1 or extra shard — may share a URL.
    let mut ids: HashSet<&str> = HashSet::new();
    let mut urls: HashSet<&str> = HashSet::new();
    for model in &models {
        if !ids.insert(model.id.as_str()) {
            return Err(format!("duplicate flattened model id \"{}\"", model.id));
        }
        if !urls.insert(model.url.as_str()) {
            return Err(format!(
                "model \"{}\": duplicate download URL \"{}\"",
                model.id, model.url
            ));
        }
        for shard in &model.extra_shards {
            if !urls.insert(shard.url.as_str()) {
                return Err(format!(
                    "model \"{}\": duplicate download URL \"{}\"",
                    model.id, shard.url
                ));
            }
        }
        if let Some(companion) = &model.mtp_companion {
            if !urls.insert(companion.url.as_str()) {
                return Err(format!(
                    "model \"{}\": duplicate companion download URL \"{}\"",
                    model.id, companion.url
                ));
            }
        }
    }

    Ok(models)
}

fn validate_group(group: &CatalogGroup) -> Result<(), String> {
    let id = &group.id;
    if group.default_variant_id != *id {
        return Err(format!(
            "group \"{id}\": defaultVariantId \"{}\" must equal the group id",
            group.default_variant_id
        ));
    }
    if group.variants.is_empty() {
        return Err(format!("group \"{id}\": must have at least one variant"));
    }
    let default_matches = group
        .variants
        .iter()
        .filter(|v| v.id == group.default_variant_id)
        .count();
    if default_matches != 1 {
        return Err(format!(
            "group \"{id}\": must have exactly one variant whose id equals defaultVariantId (found {default_matches})"
        ));
    }
    if group.variants[0].id != group.default_variant_id {
        return Err(format!(
            "group \"{id}\": the default variant \"{}\" must be listed first",
            group.default_variant_id
        ));
    }
    let mut previous_size: Option<u64> = None;
    for variant in &group.variants[1..] {
        let size = variant.total_size_bytes();
        if let Some(previous) = previous_size {
            if size < previous {
                return Err(format!(
                    "group \"{id}\": non-default variants must be ascending by total size ({} after {})",
                    variant.id, previous
                ));
            }
        }
        previous_size = Some(size);
    }
    if group.variants.len() > 1 {
        for variant in &group.variants {
            if variant.quant_quality.is_none() {
                return Err(format!(
                    "group \"{id}\": variant \"{}\" must declare quantQuality in a multi-variant group",
                    variant.id
                ));
            }
        }
    }
    for capability in &group.capabilities {
        if !ALLOWED_CAPABILITIES.contains(&capability.as_str()) {
            return Err(format!(
                "group \"{id}\": unknown capability \"{capability}\" (allowed: {})",
                ALLOWED_CAPABILITIES.join(", ")
            ));
        }
    }
    for link in &group.benchmarks {
        validate_benchmark(id, link)?;
    }
    for variant in &group.variants {
        validate_variant(id, variant)?;
    }
    Ok(())
}

fn validate_variant(group_id: &str, variant: &CatalogVariant) -> Result<(), String> {
    let label = format!("{group_id}/{}", variant.id);
    if !variant.url.starts_with("https://") {
        return Err(format!("{label}: url must be https"));
    }
    if variant.size_bytes == 0 {
        return Err(format!("{label}: sizeBytes must be positive"));
    }
    if !variant.file_name.ends_with(".gguf") {
        return Err(format!("{label}: fileName must be a .gguf file"));
    }
    if variant
        .sha256
        .as_deref()
        .is_none_or(|sha| sha.trim().is_empty())
    {
        return Err(format!("{label}: sha256 must be set"));
    }
    if let Some(quality) = variant.quant_quality {
        if !(1..=100).contains(&quality) {
            return Err(format!(
                "{label}: quantQuality {quality} must be in 1..=100"
            ));
        }
    }
    for shard in &variant.extra_shards {
        if !shard.url.starts_with("https://") {
            return Err(format!(
                "{label}: shard \"{}\" url must be https",
                shard.file_name
            ));
        }
        if shard.size_bytes == 0 {
            return Err(format!(
                "{label}: shard \"{}\" sizeBytes must be positive",
                shard.file_name
            ));
        }
        if !shard.file_name.ends_with(".gguf") {
            return Err(format!(
                "{label}: shard \"{}\" must be a .gguf file",
                shard.file_name
            ));
        }
    }
    if let Some(companion) = &variant.mtp_companion {
        if !companion.url.starts_with("https://") {
            return Err(format!("{label}: mtpCompanion url must be https"));
        }
        if companion.size_bytes == 0 {
            return Err(format!("{label}: mtpCompanion sizeBytes must be positive"));
        }
        if !companion.file_name.ends_with(".gguf")
            || companion.file_name.contains('/')
            || companion.file_name.contains('\\')
            || companion.file_name.contains("..")
        {
            return Err(format!(
                "{label}: mtpCompanion fileName must be a plain .gguf file name"
            ));
        }
        if companion
            .sha256
            .as_deref()
            .is_none_or(|sha| sha.trim().is_empty())
        {
            return Err(format!("{label}: mtpCompanion sha256 must be set"));
        }
    }
    Ok(())
}

fn validate_benchmark(group_id: &str, link: &BenchmarkLink) -> Result<(), String> {
    let label = format!("{group_id}: benchmark \"{}\"", link.name);
    if link.name.trim().is_empty() {
        return Err(format!("{group_id}: benchmark name must be set"));
    }
    if !link.url.starts_with("https://") {
        return Err(format!("{label}: url must be https"));
    }
    if link.source.trim().is_empty() {
        return Err(format!("{label}: source must be set"));
    }
    if link.model_version.trim().is_empty() {
        return Err(format!("{label}: modelVersion must be set"));
    }
    if chrono::NaiveDate::parse_from_str(&link.retrieved_date, "%Y-%m-%d").is_err() {
        return Err(format!(
            "{label}: retrievedDate \"{}\" must be an ISO date (YYYY-MM-DD)",
            link.retrieved_date
        ));
    }
    Ok(())
}

/// Flatten one variant into the runtime `ModelSpec`. The group's
/// `qualityScore` is folded with the variant's `quantQuality` exactly here,
/// and nowhere else.
fn flatten(group: &CatalogGroup, variant: &CatalogVariant) -> ModelSpec {
    let quant_quality = variant.quant_quality.unwrap_or(100);
    let quality_score =
        ((u32::from(group.quality_score) * u32::from(quant_quality) + 50) / 100) as u8;
    ModelSpec {
        id: variant.id.clone(),
        name: group.name.clone(),
        family: group.family.clone(),
        publisher: group.publisher.clone(),
        description: group.description.clone(),
        strengths: group.strengths.clone(),
        url: variant.url.clone(),
        file_name: variant.file_name.clone(),
        size_bytes: variant.size_bytes,
        extra_shards: variant
            .extra_shards
            .iter()
            .map(|shard| ModelShard {
                url: shard.url.clone(),
                file_name: shard.file_name.clone(),
                size_bytes: shard.size_bytes,
                sha256: shard.sha256.clone(),
            })
            .collect(),
        quant: variant.quant.clone(),
        sha256: variant.sha256.clone(),
        params_b: group.params_b,
        moe: group.moe,
        active_params_b: group.active_params_b,
        context_max: group.context_max,
        quality_score,
        license: group.license.clone(),
        extra_args: group.extra_args.clone(),
        hidden: group.hidden,
        curated: group.curated,
        task_defaults: group.task_defaults.clone(),
        task_defaults_thinking: group.task_defaults_thinking.clone(),
        source: ModelSource::Catalog,
        local_path: None,
        vision: group.vision,
        mmproj_url: group.mmproj_url.clone(),
        mmproj_file_name: group.mmproj_file_name.clone(),
        mmproj_size_bytes: group.mmproj_size_bytes,
        mmproj_sha256: group.mmproj_sha256.clone(),
        mtp: variant.mtp,
        mtp_companion: variant.mtp_companion.as_ref().map(|c| ModelCompanion {
            url: c.url.clone(),
            file_name: c.file_name.clone(),
            size_bytes: c.size_bytes,
            sha256: c.sha256.clone(),
        }),
        task_scores: group.task_scores.clone(),
        user_task_tags: vec![],
        group_id: Some(group.id.clone()),
        is_default_variant: variant.id == group.default_variant_id,
        quant_quality,
        capabilities: group.capabilities.clone(),
        benchmarks: group.benchmarks.clone(),
        release_date: group.release_date.clone(),
        custom_metadata: None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::{json, Value};

    fn minimal_catalog() -> Value {
        json!({
            "schemaVersion": 2,
            "models": [{
                "id": "test-model",
                "name": "Test Model",
                "family": "Test",
                "publisher": "Test Publisher",
                "description": "A test model.",
                "strengths": ["Test"],
                "license": "Apache 2.0",
                "paramsB": 4.0,
                "moe": false,
                "contextMax": 8192,
                "qualityScore": 80,
                "taskScores": {
                    "general": 80, "coding": 80, "writing": 80, "mathScience": 80, "agentic": 80
                },
                "taskDefaults": {},
                "taskDefaultsThinking": {},
                "defaultVariantId": "test-model",
                "variants": [{
                    "id": "test-model",
                    "quant": "Q4_K_M",
                    "url": "https://example.com/test-model.gguf",
                    "fileName": "test-model.gguf",
                    "sizeBytes": 1000,
                    "sha256": "sha-default",
                    "extraShards": [],
                    "mtp": false
                }]
            }]
        })
    }

    fn multi_variant_catalog() -> Value {
        let mut value = minimal_catalog();
        let group = &mut value["models"][0];
        group["variants"] = json!([
            {
                "id": "test-model",
                "quant": "Q4_K_M",
                "quantQuality": 98,
                "url": "https://example.com/test-model-q4.gguf",
                "fileName": "test-model-q4.gguf",
                "sizeBytes": 3000,
                "sha256": "sha-q4",
                "extraShards": [],
                "mtp": false
            },
            {
                "id": "test-model-q3",
                "quant": "Q3_K_M",
                "quantQuality": 96,
                "url": "https://example.com/test-model-q3.gguf",
                "fileName": "test-model-q3.gguf",
                "sizeBytes": 2000,
                "sha256": "sha-q3",
                "extraShards": [],
                "mtp": false
            }
        ]);
        value
    }

    fn parse_value(value: &Value) -> Result<Vec<ModelSpec>, String> {
        parse_and_flatten(&value.to_string())
    }

    #[test]
    fn embedded_catalog_parses_and_is_sane() {
        let catalog = Catalog::load();
        assert!(
            catalog.visible().count() >= 5,
            "catalog should cover all RAM tiers"
        );
        for m in catalog.all() {
            assert!(m.url.starts_with("https://"), "{}: url must be https", m.id);
            assert!(m.size_bytes > 0, "{}: sizeBytes must be set", m.id);
            assert!(m.file_name.ends_with(".gguf"), "{}: must be a gguf", m.id);
            assert!(!m.description.is_empty(), "{}: needs a description", m.id);
            assert!(
                m.sha256.as_deref().is_some_and(|s| !s.is_empty()),
                "{}: sha256 must be set",
                m.id
            );
        }
        // ids are unique
        let mut ids: Vec<_> = catalog.all().iter().map(|m| &m.id).collect();
        ids.sort();
        ids.dedup();
        assert_eq!(ids.len(), catalog.all().len(), "duplicate model ids");
    }

    #[test]
    fn embedded_catalog_flattens_group_entries_with_their_variants() {
        let catalog = Catalog::load();
        let mut variant_counts: HashMap<&str, usize> = HashMap::new();
        for m in catalog.all() {
            let group_id = m
                .group_id
                .as_deref()
                .expect("every flattened entry carries its group id");
            *variant_counts.entry(group_id).or_default() += 1;
        }

        for m in catalog.all() {
            let group_id = m.group_id.as_deref().expect("group id is set");
            assert_eq!(m.source, ModelSource::Catalog);
            assert!(m.local_path.is_none());
            if m.id == group_id {
                assert!(
                    m.is_default_variant,
                    "{}: the default variant keeps the group id",
                    m.id
                );
                if variant_counts[group_id] == 1 {
                    assert_eq!(
                        m.quant_quality, 100,
                        "{}: omitted quantQuality defaults to 100 on a single-variant group",
                        m.id
                    );
                } else {
                    assert!(
                        (1..=100).contains(&m.quant_quality),
                        "{}: a ladder variant declares its own quantQuality",
                        m.id
                    );
                }
            } else {
                assert!(
                    !m.is_default_variant,
                    "{}: a non-default variant must not claim the default",
                    m.id
                );
                assert!(
                    m.id.starts_with(&format!("{group_id}-")),
                    "{}: non-default variants use <group-id>-<quant-slug>",
                    m.id
                );
                assert!(
                    (1..=100).contains(&m.quant_quality),
                    "{}: a ladder variant declares its own quantQuality",
                    m.id
                );
            }
        }
    }

    #[test]
    fn curated_groups_are_the_expected_four() {
        let catalog = Catalog::load();
        let mut curated: Vec<&str> = catalog
            .all()
            .iter()
            .filter(|m| m.curated && m.is_default_variant)
            .map(|m| m.group_id.as_deref().expect("group id is set"))
            .collect();
        curated.sort_unstable();
        curated.dedup();
        assert_eq!(
            curated,
            vec!["gemma-4-e2b", "gemma-4-e4b", "gpt-oss-20b", "qwen4-35b-a3b"],
            "the beginner picker has exactly one curated entry per group"
        );

        let old_qwen = catalog
            .get("qwen3.6-27b")
            .expect("qwen3.6-27b stays in the catalog as a non-curated entry");
        assert!(!old_qwen.curated, "qwen3.6-27b is no longer curated");
        let new_qwen = catalog
            .get("qwen4-35b-a3b")
            .expect("qwen4-35b-a3b is the curated Qwen pick");
        assert!(new_qwen.curated);
        assert!(new_qwen.is_default_variant);
    }

    #[test]
    fn qwen4_records_its_real_download_shape() {
        let catalog = Catalog::load();
        let default = catalog
            .get("qwen4-35b-a3b")
            .expect("qwen4-35b-a3b is a catalog entry");
        assert_eq!(default.params_b, 35.0, "decoder total parameters");
        assert!(default.moe);
        assert_eq!(
            default.active_params_b,
            Some(3.0),
            "decoder active parameters"
        );
        assert_eq!(default.context_max, 1_048_576);
        assert!(default.vision);
        assert!(!default.mtp, "MTP stays off until the #196 bench passes");
        assert_eq!(default.extra_shards.len(), 1, "decoder + engram shard");
        assert_eq!(
            default.total_size_bytes(),
            35_184_587_040,
            "UD-Q4_K_M total download"
        );

        let lighter = catalog
            .get("qwen4-35b-a3b-ud-q3-k-xl")
            .expect("the lighter qwen4 rung is in the catalog");
        assert!(!lighter.is_default_variant);
        assert_eq!(lighter.quant_quality, 96);
        assert_eq!(
            lighter.total_size_bytes(),
            30_881_001_760,
            "UD-Q3_K_XL total download"
        );
        assert!(!lighter.mtp);
        assert_eq!(
            lighter.extra_shards[0].file_name,
            "Qwen4-35B-A3B-UD-Q3_K_XL-00002-of-00002.gguf"
        );
    }

    /// A group's ladder must stay inside one publisher repository so every
    /// rung shares the same license and vision projector (CATALOG_V2 §8.2).
    #[test]
    fn multi_variant_groups_share_one_publisher_repository() {
        let catalog = Catalog::load();
        let mut repos: HashMap<&str, HashSet<&str>> = HashMap::new();
        for m in catalog.all() {
            let group_id = m.group_id.as_deref().expect("group id is set");
            let repo = m
                .url
                .split_once("/resolve/")
                .map(|(prefix, _)| prefix)
                .expect("catalog urls are Hugging Face resolve urls");
            repos.entry(group_id).or_default().insert(repo);
        }
        for (group_id, repos) in repos {
            assert_eq!(
                repos.len(),
                1,
                "group {group_id}: every variant must come from one publisher repository, found {repos:?}"
            );
        }
    }

    #[test]
    fn multi_variant_group_flattens_quality_once_and_inherits_metadata() {
        let mut value = multi_variant_catalog();
        value["models"][0]["curated"] = json!(true);
        value["models"][0]["capabilities"] = json!(["reasoning", "toolUse"]);
        value["models"][0]["benchmarks"] = json!([{
            "name": "Artificial Analysis model page",
            "source": "Artificial Analysis",
            "url": "https://artificialanalysis.ai/models/test-model",
            "retrievedDate": "2026-12-17",
            "modelVersion": "Test-Model"
        }]);
        let models = parse_value(&value).expect("valid multi-variant catalog");
        assert_eq!(models.len(), 2);

        let default = &models[0];
        assert_eq!(default.id, "test-model");
        assert_eq!(default.group_id.as_deref(), Some("test-model"));
        assert!(default.is_default_variant);
        assert_eq!(default.quant_quality, 98);
        assert_eq!(default.quality_score, 78, "80 × 98 / 100 = 78.4 → 78");

        let lighter = &models[1];
        assert_eq!(lighter.id, "test-model-q3");
        assert_eq!(lighter.group_id.as_deref(), Some("test-model"));
        assert!(!lighter.is_default_variant);
        assert_eq!(lighter.quant_quality, 96);
        assert_eq!(lighter.quality_score, 77, "80 × 96 / 100 = 76.8 → 77");

        // Group metadata is inherited identically by every variant, including
        // the curated flag the adopt-on-decuration path keys on.
        for variant in &models {
            assert_eq!(variant.name, default.name);
            assert_eq!(variant.description, default.description);
            assert_eq!(variant.license, default.license);
            assert!(variant.curated);
            assert_eq!(variant.capabilities, vec!["reasoning", "toolUse"]);
            assert_eq!(variant.benchmarks.len(), 1);
            assert_eq!(variant.task_scores, default.task_scores);
        }
    }

    #[test]
    fn visible_returns_every_variant_of_a_visible_group() {
        let mut value = multi_variant_catalog();
        value["models"][0]["hidden"] = json!(false);
        let models = parse_value(&value).expect("valid multi-variant catalog");
        let visible: Vec<_> = models.iter().filter(|m| !m.hidden).collect();
        assert_eq!(visible.len(), 2);

        value["models"][0]["hidden"] = json!(true);
        let models = parse_value(&value).expect("valid hidden multi-variant catalog");
        assert!(models.iter().all(|m| m.hidden));
    }

    #[test]
    fn unsupported_schema_version_is_rejected() {
        let mut value = minimal_catalog();
        value["schemaVersion"] = json!(3);
        let error = parse_value(&value).unwrap_err();
        assert!(error.contains("unsupported schemaVersion 3"), "{error}");
    }

    #[test]
    fn a_variant_can_declare_an_optional_mtp_companion() {
        let mut value = minimal_catalog();
        value["models"][0]["variants"][0]["mtpCompanion"] = json!({
            "url": "https://example.com/test-model-mtp.gguf",
            "fileName": "test-model-mtp.gguf",
            "sizeBytes": 250,
            "sha256": "sha-mtp"
        });
        let models = parse_value(&value).unwrap();
        let companion = models[0].mtp_companion.as_ref().unwrap();
        assert_eq!(companion.file_name, "test-model-mtp.gguf");
        assert_eq!(companion.size_bytes, 250);
        assert!(!models[0].mtp);

        value["models"][0]["variants"][0]["mtpCompanion"]["fileName"] = json!("../escape.gguf");
        let error = parse_value(&value).unwrap_err();
        assert!(error.contains("plain .gguf file name"), "{error}");
    }

    #[test]
    fn default_variant_must_exist_and_match_the_group_id() {
        let mut value = minimal_catalog();
        value["models"][0]["defaultVariantId"] = json!("other-id");
        let error = parse_value(&value).unwrap_err();
        assert!(error.contains("must equal the group id"), "{error}");

        let mut value = minimal_catalog();
        value["models"][0]["variants"][0]["id"] = json!("other-id");
        let error = parse_value(&value).unwrap_err();
        assert!(
            error.contains("exactly one variant whose id equals defaultVariantId"),
            "{error}"
        );
    }

    #[test]
    fn duplicate_ids_and_urls_are_rejected() {
        let mut value = multi_variant_catalog();
        let second = value["models"][0]["variants"][1].clone();
        value["models"][0]["variants"]
            .as_array_mut()
            .unwrap()
            .push(second);
        let error = parse_value(&value).unwrap_err();
        assert!(error.contains("duplicate flattened model id"), "{error}");

        let mut value = multi_variant_catalog();
        value["models"][0]["variants"][1]["url"] = value["models"][0]["variants"][0]["url"].clone();
        let error = parse_value(&value).unwrap_err();
        assert!(error.contains("duplicate download URL"), "{error}");
    }

    #[test]
    fn variants_must_be_default_first_then_ascending_by_size() {
        let mut value = multi_variant_catalog();
        let variants = value["models"][0]["variants"].as_array_mut().unwrap();
        variants.swap(0, 1);
        let error = parse_value(&value).unwrap_err();
        assert!(error.contains("must be listed first"), "{error}");

        let mut value = multi_variant_catalog();
        // Default is first, but the third variant is smaller than the second.
        value["models"][0]["variants"]
            .as_array_mut()
            .unwrap()
            .push(json!({
                "id": "test-model-q2",
                "quant": "Q2_K",
                "quantQuality": 94,
                "url": "https://example.com/test-model-q2.gguf",
                "fileName": "test-model-q2.gguf",
                "sizeBytes": 1000,
                "sha256": "sha-q2",
                "extraShards": [],
                "mtp": false
            }));
        let error = parse_value(&value).unwrap_err();
        assert!(error.contains("ascending by total size"), "{error}");
    }

    #[test]
    fn multi_variant_group_requires_quant_quality_on_every_variant() {
        let mut value = multi_variant_catalog();
        value["models"][0]["variants"][1]
            .as_object_mut()
            .unwrap()
            .remove("quantQuality");
        let error = parse_value(&value).unwrap_err();
        assert!(
            error.contains("must declare quantQuality in a multi-variant group"),
            "{error}"
        );
    }

    #[test]
    fn quant_quality_must_be_between_1_and_100() {
        for bad in [0, 101] {
            let mut value = multi_variant_catalog();
            value["models"][0]["variants"][0]["quantQuality"] = json!(bad);
            let error = parse_value(&value).unwrap_err();
            assert!(error.contains("must be in 1..=100"), "{error}");
        }
    }

    #[test]
    fn variant_data_must_be_complete_and_well_formed() {
        let mut value = minimal_catalog();
        value["models"][0]["variants"][0]["sha256"] = json!("");
        assert!(parse_value(&value)
            .unwrap_err()
            .contains("sha256 must be set"));

        let mut value = minimal_catalog();
        value["models"][0]["variants"][0]["url"] = json!("http://example.com/a.gguf");
        assert!(parse_value(&value)
            .unwrap_err()
            .contains("url must be https"));

        let mut value = minimal_catalog();
        value["models"][0]["variants"][0]["fileName"] = json!("model.bin");
        assert!(parse_value(&value)
            .unwrap_err()
            .contains("must be a .gguf file"));

        let mut value = minimal_catalog();
        value["models"][0]["variants"][0]["sizeBytes"] = json!(0);
        assert!(parse_value(&value)
            .unwrap_err()
            .contains("sizeBytes must be positive"));
    }

    #[test]
    fn benchmark_records_are_validated_and_forbid_a_score_field() {
        let link = json!({
            "name": "Artificial Analysis model page",
            "source": "Artificial Analysis",
            "url": "https://artificialanalysis.ai/models/test-model",
            "retrievedDate": "2026-12-17",
            "modelVersion": "Test-Model"
        });

        let mut value = minimal_catalog();
        value["models"][0]["benchmarks"] = json!([link.clone()]);
        assert!(parse_value(&value).is_ok());

        let mut with_score = link.clone();
        with_score["score"] = json!(88);
        let mut value = minimal_catalog();
        value["models"][0]["benchmarks"] = json!([with_score]);
        let error = parse_value(&value).unwrap_err();
        assert!(error.contains("unknown field `score`"), "{error}");

        let mut bad_date = link.clone();
        bad_date["retrievedDate"] = json!("17/12/2026");
        let mut value = minimal_catalog();
        value["models"][0]["benchmarks"] = json!([bad_date]);
        assert!(parse_value(&value).unwrap_err().contains("ISO date"));

        let mut bad_url = link.clone();
        bad_url["url"] = json!("http://example.com/page");
        let mut value = minimal_catalog();
        value["models"][0]["benchmarks"] = json!([bad_url]);
        assert!(parse_value(&value)
            .unwrap_err()
            .contains("url must be https"));

        let mut empty_source = link;
        empty_source["source"] = json!("");
        let mut value = minimal_catalog();
        value["models"][0]["benchmarks"] = json!([empty_source]);
        assert!(parse_value(&value)
            .unwrap_err()
            .contains("source must be set"));
    }

    #[test]
    fn unknown_capabilities_are_rejected() {
        let mut value = minimal_catalog();
        value["models"][0]["capabilities"] = json!(["reasoning", "telepathy"]);
        let error = parse_value(&value).unwrap_err();
        assert!(
            error.contains("unknown capability \"telepathy\""),
            "{error}"
        );
    }

    /// A catalog entry's `extraArgs` must never set GPU layers itself:
    /// `start_engine` (crates/app/src/commands.rs) appends `extraArgs` after
    /// its own `-ngl <cfg.gpu_layers>`, so a per-model `-ngl` would silently
    /// win — and for a MoE model running in "disk slow" mode, that safety
    /// override (`-ngl 0`, avoiding a Metal OOM per llama.cpp issue #24510)
    /// existing to keep it correct at all depends on this never happening.
    #[test]
    fn no_catalog_entry_sets_its_own_gpu_layers() {
        let catalog = Catalog::load();
        for m in catalog.all() {
            assert!(
                !m.extra_args
                    .iter()
                    .any(|a| a == "-ngl" || a == "--n-gpu-layers"),
                "{}: extraArgs must not set GPU layers — that's EngineConfig.gpu_layers' job",
                m.id
            );
        }
    }

    /// The MTP self-drafting flags (`--spec-type draft-mtp`, `--spec-draft-*`)
    /// must never come from a catalog entry's `extraArgs`: they are produced
    /// programmatically by `start_engine` from the bench-verified `mtp` field
    /// (and gated on the engine's `--help`). Same defense-in-depth posture as
    /// `no_catalog_entry_sets_its_own_gpu_layers`.
    #[test]
    fn no_catalog_entry_sets_its_own_spec_type() {
        let catalog = Catalog::load();
        for m in catalog.all() {
            assert!(
                !m.extra_args
                    .iter()
                    .any(|a| a == "--spec-type" || a.starts_with("--spec-")),
                "{}: extraArgs must not set --spec-* flags — that's the `mtp` field's job",
                m.id
            );
        }
    }

    /// qwen3.6-27b ships its own MTP heads in a layout the current bundled
    /// engine can use, verified by same-machine bench (2026-11-08, see
    /// docs/design/DISK_OFFLOAD.md) — the entry must be `mtp: true` or
    /// `start_engine` never enables self-drafting for it.
    #[test]
    fn qwen_3_6_27b_enables_mtp_self_drafting() {
        let catalog = Catalog::load();
        let qwen = catalog
            .all()
            .iter()
            .find(|m| m.id == "qwen3.6-27b")
            .expect("qwen3.6-27b is a catalog entry");
        assert!(
            qwen.mtp,
            "qwen3.6-27b was bench-verified for MTP self-drafting — must be mtp: true"
        );
    }

    /// Every shard of a split catalog entry must be a real `.gguf` file and
    /// share the same "-NNNNN-of-MMMMM" stem as shard 1 — llama.cpp's
    /// auto-shard-discovery relies on that when it opens shard 2..N given
    /// only shard 1's path.
    #[test]
    fn catalog_shards_are_well_formed_and_share_shard_ones_stem() {
        let catalog = Catalog::load();
        for m in catalog.all() {
            if m.extra_shards.is_empty() {
                continue;
            }
            assert!(
                m.file_name.ends_with(".gguf"),
                "{}: shard 1 must be a gguf",
                m.id
            );
            let stem1 = m
                .file_name
                .rsplit_once("-of-")
                .map(|(s, _)| s.rsplit_once('-').map(|(s, _)| s));
            for shard in &m.extra_shards {
                assert!(
                    shard.file_name.ends_with(".gguf"),
                    "{}: extraShards must be gguf files",
                    m.id
                );
                let stem_n = shard
                    .file_name
                    .rsplit_once("-of-")
                    .map(|(s, _)| s.rsplit_once('-').map(|(s, _)| s));
                assert_eq!(
                    stem1, stem_n,
                    "{}: shard {} must share shard 1's stem for llama.cpp auto-discovery",
                    m.id, shard.file_name
                );
            }
        }
    }

    /// Every hand-typed `taskDefaults`/`taskDefaultsThinking` override must
    /// stay within the sampling parameters' sane ranges — the same ranges
    /// the frontend's sliders in `ChatToolbar.tsx` clamp to. Catches a
    /// fat-fingered value (e.g. a `topP` > 1) that would otherwise only
    /// surface as a confusing generation bug.
    #[test]
    fn catalog_task_defaults_use_sane_sampling_ranges() {
        let catalog = Catalog::load();
        for m in catalog.all() {
            for (task_type, sampling) in m.task_defaults.iter().chain(&m.task_defaults_thinking) {
                let label = format!("{}/{:?}", m.id, task_type);
                assert!(
                    (0.0..=2.0).contains(&sampling.temperature),
                    "{label}: temperature out of range"
                );
                assert!(
                    (0.0..=1.0).contains(&sampling.top_p),
                    "{label}: topP out of range"
                );
                assert!(sampling.top_k >= 0, "{label}: topK must not be negative");
                assert!(
                    (0.0..=1.0).contains(&sampling.min_p),
                    "{label}: minP out of range"
                );
                assert!(
                    sampling.repeat_penalty >= 1.0,
                    "{label}: repeatPenalty below 1.0 would encourage repetition"
                );
            }
        }
    }

    /// Every visible catalog entry must carry a hand-curated task-suitability
    /// score for every `TaskType` — `ui/src/lib/triage.ts`'s
    /// `bestModelForTag` (consulted only when the opt-in `smart-model-router`
    /// plugin is enabled) otherwise silently treats a missing task type as a
    /// neutral 0, which would quietly favor whichever real entry got curated
    /// and leave a newly-added catalog model never suggested for any task.
    #[test]
    fn every_visible_catalog_entry_has_all_task_scores() {
        let catalog = Catalog::load();
        for m in catalog.visible() {
            for task_type in TaskType::ALL {
                assert!(
                    m.task_scores.contains_key(&task_type),
                    "{}: missing taskScores.{}",
                    m.id,
                    task_type.wire()
                );
            }
        }
    }

    /// A curated model's own override wins over the general default.
    #[test]
    fn recommended_sampling_prefers_the_models_own_curated_override() {
        let catalog = Catalog::load();
        let overridden = catalog
            .all()
            .iter()
            .find(|m| !m.task_defaults.is_empty())
            .expect("at least one curated entry has a taskDefaults override");
        let recommended = catalog.recommended_sampling(&overridden.id, TaskType::General, false);
        assert_eq!(
            recommended,
            *overridden.task_defaults.get(&TaskType::General).unwrap()
        );
    }

    /// A model outside the catalog (Hugging Face / local-file) always falls
    /// back to the general default — there's no `ModelSpec` for it to carry
    /// an override on.
    #[test]
    fn recommended_sampling_falls_back_to_general_for_an_uncatalogued_model() {
        let catalog = Catalog::load();
        assert_eq!(
            catalog.recommended_sampling("not-a-real-model-id", TaskType::General, true),
            general_sampling_defaults(TaskType::General)
        );
    }

    /// When `show_thinking` is on, a model's thinking-mode override for a
    /// task takes priority over its regular (instruct/non-thinking) one —
    /// the two curated Qwen "hybrid" lines (Qwen3.5, Qwen3.6) rely on this
    /// to get different sampling depending on whether reasoning is showing.
    #[test]
    fn recommended_sampling_prefers_the_thinking_table_when_thinking_is_on() {
        let catalog = Catalog::load();
        let hybrid = catalog
            .all()
            .iter()
            .find(|m| !m.task_defaults_thinking.is_empty())
            .expect("at least one curated entry has a taskDefaultsThinking override");
        let task_type = *hybrid
            .task_defaults_thinking
            .keys()
            .next()
            .expect("non-empty map has a key");

        let thinking = catalog.recommended_sampling(&hybrid.id, task_type, true);
        assert_eq!(
            thinking,
            *hybrid.task_defaults_thinking.get(&task_type).unwrap()
        );

        // With thinking off, the same model/task must NOT use the thinking
        // table — it falls to `task_defaults`/the generic default instead.
        let not_thinking = catalog.recommended_sampling(&hybrid.id, task_type, false);
        assert_ne!(thinking, not_thinking);
    }
}
