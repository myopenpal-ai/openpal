# Catalog v2: group/variant schema, quant-quality tiers, benchmark sourcing

Spike finding for issue [#189](https://github.com/myopenpal-ai/openpal/issues/189).
Written 2026-12-17. This is a decision record, not a spec: the code is the
source of truth once [#190](https://github.com/myopenpal-ai/openpal/issues/190)
and [#191](https://github.com/myopenpal-ai/openpal/issues/191) land.

No production code was changed by this spike.

## TL;DR

1. **Shape.** `crates/core/data/catalog.json` becomes a versioned object of
   *model groups*, each carrying group-level curation metadata and a
   `variants` array of downloadable files. `Catalog::load()` flattens groups
   into today's `ModelSpec` entries, so `get()`, `recommended_sampling()`,
   `fit_for()`, downloads, and the Tauri boundary keep their current shape.
2. **Visibility.** `Catalog::visible()` returns every variant. The frontend
   keeps one row/stop per model by grouping on `groupKey` and by preferring a
   group's recommended or default variant. #190 adds those guardrails (no-ops
   while every group has one variant), so #191 is a data-only PR.
3. **Quant quality.** Each variant carries a cited `quantQuality` integer
   (0–100 *relative retention*, not a benchmark score). Flattening applies it
   **once**: `qualityScore = round(group qualityScore × quantQuality / 100)`.
   No consumer multiplies by it again.
4. **Benchmarks.** Artificial Analysis data is **not embedded**. Their terms
   forbid machine-readable/structured reproduction in a customer-facing
   product, so the catalog stores *source links* (`name`, `source`, `url`,
   `retrievedDate`, `modelVersion`) and no scores. Task bars stay OpenPal's own
   `taskScores`.
5. **Recommendation's variant rule.** Per group: gate on disk + `fit ≥ Good`
   (fallback `Tight`), then take the highest-scoring eligible variant; never
   auto-pick `DiskSlow`/`TooBig`. `defaultVariantId` is the "start here" file,
   not the recommendation.
6. **Rollout.** Ladders land on the curated four only. `qwen3.6-27b` stays in
   the catalog as a non-curated single entry.

## 1. Why the old shape stops working

Today `catalog.json` is `Vec<ModelSpec>`: one downloadable file per entry.
Adding a second quantization means hand-copying name, description, task
scores, license, sampling defaults, and so on, with nothing checking the
copies agree. `ModelSpec::group_id` exists and the UI already groups by it,
but no catalog entry sets it, so the grouped path is only exercised by
Hugging Face additions.

The recommendation engine sees one fixed quant per model
(`selection.rs::recommend` sorts by `quality_score` and `total_size_bytes`),
so it cannot trade quality for memory per machine.

Three constraints shape the decision:

- `ModelSpec` is the runtime type every caller already consumes
  (`catalog.rs`, `selection.rs`, `commands.rs`, custom models, sync/export).
- The catalog is `include_str!`-embedded and a bad entry panics at load, so
  the new data must be validated by tests.
- `ui/src/lib/types.ts` mirrors `ModelSpec` by hand; every field change is a
  two-file change.

## 2. Decision: nested groups, flattened at load

```json
{
  "schemaVersion": 2,
  "models": [
    {
      "id": "qwen4-35b-a3b",
      "name": "Qwen4 35B A3B",
      "family": "Qwen4",
      "publisher": "Alibaba (Qwen team)",
      "description": "Strong at coding and agent work, with room to grow on bigger Macs.",
      "strengths": ["Strong coder", "Handles long documents"],
      "license": "Apache 2.0",
      "releaseDate": "2026-11-20",
      "paramsB": 35.0,
      "moe": true,
      "activeParamsB": 3.0,
      "contextMax": 1048576,
      "qualityScore": 88,
      "taskScores": { "general": 86, "coding": 92, "writing": 70, "mathScience": 88, "agentic": 90 },
      "taskDefaults": { "general": { "temperature": 0.7, "topP": 0.8, "topK": 20, "minP": 0.0, "repeatPenalty": 1.0, "repeatLastN": 64, "presencePenalty": 1.5, "frequencyPenalty": 0.0, "maxTokens": -1, "seed": -1 } },
      "taskDefaultsThinking": {},
      "capabilities": ["reasoning", "toolUse", "multilingual"],
      "benchmarks": [
        {
          "name": "Artificial Analysis model page",
          "source": "Artificial Analysis",
          "url": "https://artificialanalysis.ai/models/qwen4-35b-a3b",
          "retrievedDate": "2026-12-17",
          "modelVersion": "Qwen4-35B-A3B"
        }
      ],
      "curated": true,
      "hidden": false,
      "vision": true,
      "mmprojUrl": "https://huggingface.co/unsloth/Qwen4-35B-A3B-GGUF/resolve/main/mmproj-F16.gguf",
      "mmprojFileName": "Qwen4-35B-A3B-mmproj-F16.gguf",
      "mmprojSizeBytes": 899283200,
      "mmprojSha256": "…",
      "defaultVariantId": "qwen4-35b-a3b",
      "variants": [
        {
          "id": "qwen4-35b-a3b",
          "quant": "UD-Q4_K_M",
          "quantQuality": 98,
          "url": "https://huggingface.co/unsloth/Qwen4-35B-A3B-GGUF/resolve/main/UD-Q4_K_M/Qwen4-35B-A3B-UD-Q4_K_M-00001-of-00002.gguf",
          "fileName": "Qwen4-35B-A3B-UD-Q4_K_M-00001-of-00002.gguf",
          "sizeBytes": 23664328800,
          "sha256": "…",
          "extraShards": [
            {
              "url": "https://huggingface.co/unsloth/Qwen4-35B-A3B-GGUF/resolve/main/UD-Q4_K_M/Qwen4-35B-A3B-UD-Q4_K_M-00002-of-00002.gguf",
              "fileName": "Qwen4-35B-A3B-UD-Q4_K_M-00002-of-00002.gguf",
              "sizeBytes": 11520258240,
              "sha256": "…"
            }
          ],
          "mtp": false
        },
        {
          "id": "qwen4-35b-a3b-ud-q3-k-xl",
          "quant": "UD-Q3_K_XL",
          "quantQuality": 96,
          "url": "https://huggingface.co/unsloth/Qwen4-35B-A3B-GGUF/resolve/main/UD-Q3_K_XL/Qwen4-35B-A3B-UD-Q3_K_XL-00001-of-00002.gguf",
          "fileName": "Qwen4-35B-A3B-UD-Q3_K_XL-00001-of-00002.gguf",
          "sizeBytes": 19360743520,
          "sha256": "…",
          "extraShards": [
            {
              "url": "https://huggingface.co/unsloth/Qwen4-35B-A3B-GGUF/resolve/main/UD-Q3_K_XL/Qwen4-35B-A3B-UD-Q3_K_XL-00002-of-00002.gguf",
              "fileName": "Qwen4-35B-A3B-UD-Q3_K_XL-00002-of-00002.gguf",
              "sizeBytes": 11520258240,
              "sha256": "…"
            }
          ],
          "mtp": false
        }
      ]
    }
  ]
}
```

The example's sizes and shard names come from the Hugging Face tree API for
`unsloth/Qwen4-35B-A3B-GGUF`, read 2026-12-17. Its `mmprojSha256` is elided
here on purpose; a real entry must carry the verified hash.

### 2.1 Field placement

| Group (once per model family) | Variant (once per downloadable file) |
| --- | --- |
| `id`, `name`, `family`, `publisher`, `description`, `strengths` | `id`, `quant`, `quantQuality` |
| `license`, `releaseDate`, `paramsB`, `moe`, `activeParamsB`, `contextMax` | `url`, `fileName`, `sizeBytes`, `sha256`, `extraShards` |
| `qualityScore`, `taskScores`, `taskDefaults`, `taskDefaultsThinking` | `mtp` |
| `curated`, `hidden`, `vision`, `mmprojUrl/FileName/SizeBytes/Sha256` | |
| `capabilities`, `benchmarks`, `defaultVariantId`, `variants` | |

`vision` stays group-level because it describes the base model; the projector
files are group-level too, since a group's variants must all come from the
same publisher repository (see §8.2). `mtp` is per variant because it is a
property of the file and must be bench-verified per file.

`capabilities` is display metadata for chips that are not already structural
flags. Allowed values: `reasoning`, `toolUse`, `multilingual`, `audio`.
`vision` and `mtp` stay booleans and the UI composes their chips from those,
so the catalog never states the same fact twice. `audio` should not be shown
as a chip until the composer can attach audio (see #194).

`benchmarks` records links only — no score field (§6).

### 2.2 Flattening contract

`Catalog::load()` parses the versioned DTO and produces one `ModelSpec` per
variant:

- `id` = variant id.
- `group_id` = group id (set even for a one-variant group; `group_key()`
  still returns the same string, so grouping behavior is unchanged).
- `isDefaultVariant` = `variant.id == group.defaultVariantId`.
- `quantQuality` = variant value, default **100** when omitted (see §5.5 for
  what 100 means on a single-variant entry).
- `qualityScore` = `round(group.qualityScore × quantQuality / 100)`.
- Every other group field is copied verbatim (`curated`, `hidden`, `vision`,
  `taskScores`, `taskDefaults*`, `mmproj*`, `license`, `paramsB`, …).
- `source` = `ModelSource::Catalog`, `localPath` = `None`.

**Id invariant.** The group id is the public model id and must equal
`defaultVariantId`. The default variant therefore keeps today's id
(`gemma-4-e4b`, `gpt-oss-20b`, …), `Catalog::get(group_id)` keeps returning a
spec, and favorites/settings/download rows do not break. Non-default variants
use `<group-id>-<quant-slug>` (`qwen4-35b-a3b-ud-q3-k-xl`); they are internal
lookup keys and are never shown to the user. Published variant ids are never
renamed or reused.

**Ordering invariant.** The default variant is first; the remaining variants
are ordered by ascending total size. `ModelGroupRow` renders `models[0]` as
the parent row, so the parent must be the default variant.

**Why nested rather than flat duplicate rows.** With group metadata stored
once, "every variant inherited the same description/license/task scores" is
true by construction; the flat-row fallback would need a permanent
consistency test and a documented reason for the duplication. The cost is one
new deserialize layer in `catalog.rs` and a rewritten JSON file, both mechanical.

## 3. Validation (tests, not serde alone)

`catalog.rs` gains tests for the embedded file, and the DTOs use
`deny_unknown_fields` so typos fail instead of silently defaulting:

1. `schemaVersion` is the supported version.
2. Every group has exactly one variant whose id equals the group id; that id
   equals `defaultVariantId`.
3. Flattened ids are unique; variant URLs are unique.
4. `variants[0]` is the default; `variants[1..]` are ascending by
   `total_size_bytes()`.
5. A group with more than one variant declares `quantQuality` on every
   variant; the value is in `1..=100`.
6. Every variant has a non-empty `sha256`, an `https` url, a `.gguf`
   `fileName`, and a positive `sizeBytes`.
7. Every shard is a `.gguf` and shares shard 1's `-NNNNN-of-MMMMM` stem
   (existing rule, now run per variant).
8. No variant's `extraArgs` sets `-ngl`/`--n-gpu-layers`/`--spec-*`
   (existing rules).
9. Every visible variant has all `TaskType` task scores and sane sampling
   ranges (existing rules, inherited).
10. `benchmarks` records have an `https` url, a non-empty `source` and
    `modelVersion`, and an ISO `retrievedDate`; a `score` key fails to parse.
11. Curated groups have `curated: true` on every variant (inheritance), and
    the decuration/adoption path in `commands.rs` therefore never adopts a
    variant of a still-curated group.

## 4. Blast radius

### Core

- `catalog.rs`: DTOs + flattening + tests.
- `types.rs`: `ModelSpec` gains `is_default_variant: bool` (serde default
  false), `quant_quality: u8` (serde default 100), `capabilities:
  Vec<String>` (default empty), `benchmarks: Vec<BenchmarkLink>` (default
  empty). `BenchmarkLink` is a new serializable struct.
- `selection.rs`: no code change in #190. Because `qualityScore` is already
  quant-adjusted at flatten time, the existing ranking naturally prefers a
  heavier variant only when its effective quality is higher. #192 replaces
  the score itself.
- `custom.rs`: unchanged. Custom models keep `quality_score: 0`,
  `quant_quality: 100`, and no capabilities/benchmarks.

### App

- `commands.rs::get_models` iterates `visible()`, so it returns every variant
  without a code change. Adoption keys on `spec.curated`; curated is inherited,
  so a variant of a curated group is never adopted as a custom model. A
  decurated group (`qwen3.6-27b`) keeps today's behavior.

### UI

`visible()` returning every variant is safe only with two guardrails (added
and tested in #190 with synthetic multi-variant fixtures; both are no-ops
today):

- `Library.tsx`'s curated set becomes **one entry per group**: prefer the
  member with `isRecommended`, else the member with `isDefaultVariant`, else
  the first. The dial keeps one stop per model and shows the variant the
  recommendation actually chose.
- `Onboarding.tsx`'s "pick a different one" list dedupes `recommendation.ranked`
  by `groupKey`, keeping the recommended variant of each group.

The "All models" list already groups by `groupKey` and renders sub-rows, so
variants appear there as a collapsible quant ladder once #191 lands. The
top-level row count stays one per group.

TypeScript helpers use `spec.isDefaultVariant ?? true` and
`spec.quantQuality ?? 100` so custom models and older fixtures behave as
before. `ui/src/lib/types.ts` gains the four fields and a `BenchmarkLink`
interface.

### Bundler (missing from #190's original scope)

`bundler/src/model.rs` is the only other consumer of `catalog.json`. It
currently parses `Vec<CatalogModel>` and resolves one id. It must:

- parse `{ schemaVersion, models: [{ …, defaultVariantId, variants: [...] }] }`;
- flatten each variant to its local `CatalogModel` (id = variant id,
  name/publisher/license from the group);
- resolve a group id to its default variant, and a variant id to itself;
- list group ids (with the default variant's size) in the "no model with id"
  error;
- gain a test that parses the **real** catalog, so schema drift fails
  `cargo test -p openpal-bundler` rather than a release build.

`licensing.rs` only receives the resolved model, so it needs no change.

## 5. Quant-quality tiers

### 5.1 Measured evidence

All numbers below are from published evaluations of a single model each, so
the rows are comparable within a source, not across sources.

**A. Mean KL divergence, `bartowski/Qwen3.8-27B-GGUF`** (bf16 reference,
`wiki.test.raw`, 100 chunks, llama.cpp b10896, read 2026-12-17):

| Quant | Mean KLD | Same top-p |
| --- | --- | --- |
| Q8_0 | 0.000921 | 98.745% |
| Q6_K | 0.00357 | 97.353% |
| Q5_K_M | 0.005287 | 96.871% |
| Q4_K_M | 0.013878 | 94.996% |
| IQ4_XS | 0.018841 | 94.141% |
| Q4_0 | 0.026524 | 92.784% |
| Q3_K_M | 0.056425 | 89.812% |
| IQ3_XXS | 0.07388 | 88.51% |
| Q2_K | 0.161216 | 83.525% |
| IQ2_M | 0.149377 | 83.906% |
| IQ2_XXS | 0.283397 | 78.039% |

Source: <https://huggingface.co/bartowski/Qwen3.8-27B-GGUF/blob/main/perplexity.md>.

**B. 5-shot MMLU, Gemma 3 27B** (bf16 71.5), from Unsloth's Dynamic 3.0
docs:

| Quant | MMLU | Δ vs bf16 | Disk |
| --- | --- | --- | --- |
| Q8_0 | 71.60 | +0.10 | 26.74 GB |
| Q6_K | 71.87 | +0.37 | 20.64 GB |
| Q5_K_M | 71.77 | +0.27 | 17.95 GB |
| Q4_K_XL | 71.47 | −0.03 | 15.64 GB |
| Q4_K_M | 71.23 | −0.27 | 15.41 GB |
| Q3_K_XL | 70.87 | −0.63 | 12.76 GB |
| Q3_K_M | 70.70 | −0.80 | 12.51 GB |
| IQ3_XXS | 68.27 | −3.23 | 10.07 GB |
| Q2_K | 68.50 | −3.00 | 9.78 GB |
| Q2_K_XL | 68.70 | −2.80 | 9.95 GB |
| IQ2_M | 66.47 | −5.03 | 8.96 GB |
| IQ2_XXS | 59.20 | −12.30 | 7.31 GB |
| IQ1_M | 48.10 | −23.40 | 6.51 GB |
| IQ1_S | 41.87 | −29.63 | 6.06 GB |

Source: <https://unsloth.ai/docs/basics/dynamic-3.0-ggufs>. The same page
reports Google's QAT Q4_0 at 70.64 (vs 71.5 bf16) for the 27B, and 67.07 vs
67.15 for the 12B.

**C. Unsloth Dynamic (UD) mean KLD, Qwen3.5 35B-A3B** (same model, same
harness, so UD and plain rows are comparable here):

| Quant | Mean KLD |
| --- | --- |
| Q8_K_XL | 0.0026 |
| Q6_K_XL | 0.0041 |
| Q5_K_XL | 0.0069 |
| Q4_K_XL | 0.0137 |
| Q4_K_L | 0.0150 |
| Q4_K_M (UD) | 0.0192 |
| Q3_K_XL (UD) | 0.0308 |
| Q3_K_M (UD) | 0.0324 |
| IQ3_XXS (UD) | 0.0501 |
| Q2_K_XL | 0.0970 |
| IQ2_XXS (UD) | 0.1846 |

Source: <https://unsloth.ai/docs/models/qwen3.5/gguf-benchmarks> (Mar 5 2026
update).

**D. Qwen4-35B-A3B accuracy vs bf16** (95.3% bf16; 300 questions × 4 samples,
GSM8K/MATH-500/CRUXEval-O/MMLU-Pro): UD-IQ4_XS 95.2%, UD-Q4_K_XL 95.0%,
UD-Q4_K_M 94.4%, UD-IQ3_XXS 94.8%, UD-Q3_K_XL 94.0%. These are within noise
of each other; use them as context, not as an ordering. Source:
<https://unsloth.ai/docs/models/qwen4> (updated 2026-12-08).

### 5.2 Tier table

`quantQuality` is a **relative retention index** (100 = the reference
model's behavior), assigned per variant by a curator and cited below. It is
not "percent accuracy" and not a measured delta for the model carrying it.

| Index | Label | Typical quants | Measured anchor |
| --- | --- | --- | --- |
| 100 | reference / lossless | bf16/f16, Q8_0, Q6_K, Q5_K_M, UD-Q8_K_XL, UD-Q6_K_XL, UD-Q5_K_XL | KLD ≤ 0.006; MMLU within ±0.4 of bf16 |
| 99 | QAT 4-bit | publisher QAT `Q4_0` (Gemma 3/4) | MMLU 67.07 vs 67.15 (12B); 70.64 vs 71.5 (27B QAT) |
| 98 | near-lossless | Q4_K_M, Q4_K_XL, Q4_K_L, UD-Q4_K_XL | KLD 0.014–0.024; MMLU −0.03…−0.27 |
| 97 | compact 4-bit | IQ4_XS, IQ4_NL | KLD 0.015–0.019; ~1.5 GB smaller than Q4_K_M at 27B |
| 96 | small loss | Q3_K_M, Q3_K_XL, Q3_K_L, IQ3_M | KLD 0.03–0.06 (≈4× Q4_K_M median); MMLU −0.6…−0.8 |
| 95 | post-training Q4_0 | Q4_0 (non-QAT) | KLD 0.027 (≈2× Q4_K_M); no Gemma MMLU row, so no MMLU anchor |
| 94 | moderate loss | IQ3_XXS, Q2_K, Q2_K_XL | KLD 0.05–0.16; MMLU −3.0…−3.2 |
| 90 | large loss | IQ2_M, IQ2_S | KLD 0.15–0.21; MMLU −5.0 |
| 84 | severe — never a default | IQ2_XXS, IQ1_* | KLD 0.28–0.97; MMLU −12.3…−29.6; tool calling/agentic use breaks down |

The 99 row is separate because a QAT `Q4_0` is not a post-training Q4_0;
using the generic Q4_0 band (95) would under-rate the files OpenPal actually
ships for Gemma 4.

### 5.3 What is measured and what is a heuristic

**Measured:** the KLD and MMLU numbers in §5.1, each with its model, dataset,
build, and date as published.

**Heuristic:**

- the eight index bands and their boundaries;
- treating the index as a **linear multiplier** on the catalog's hand-curated
  `qualityScore`;
- applying one band to a whole quant family even though the studies measure
  one model each.

### 5.4 Caveats that must survive into UI copy

- Quality loss is model- and task-dependent. MMLU is insensitive: Q3_K_M loses
  ~0.8 MMLU points but roughly quadruples median KLD against Q4_K_M. Coding,
  agentic tool use, and long-context work can degrade sooner than either
  metric shows.
- Perplexity can mislead. The `KikoCis/Qwen3.6-27B-GGUF` card documents a
  Q3_K_M whose PPL beats bf16 while its KLD is 4× Q4_K_M's
  (<https://huggingface.co/KikoCis/Qwen3.6-27B-GGUF>).
- Publisher matters at the same nominal label. Unsloth UD/UD-XL quants use a
  different calibration and layer selection from plain `Q4_K_M`, and
  Unsloth's own docs warn that calibration data can flatter or penalize KLD
  depending on the eval corpus.
- I-quants (`IQ3_XXS`, `IQ2_*`) run about 5–10% slower than K-quants at the
  same size (Unsloth Qwen3.5 benchmarks). The speed estimate does not model
  this, so a lighter IQ variant can look better than it feels.
- Do not read a higher index as "the file is bigger". UD-XL variants can be
  both smaller and better than a plain quant of the next size up.

### 5.5 How it reaches the data

- `quantQuality` is optional in JSON and defaults to 100. A single-variant
  entry that omits it means **"not measured against siblings"**, not
  "lossless". #190 therefore changes no shipped ranking.
- A group with two or more variants must declare it on every variant; #191
  fills the curated four.
- Flattening applies it exactly once. Recommendation v2 (#192) must use the
  flattened `qualityScore` and must **not** multiply by `quantQuality` again.
- Curated ladders stop at index 94. Anything below is never a default and
  never recommended unless the disk-offload toggle is the only way to run
  anything at all.

## 6. Benchmarks from Artificial Analysis

### 6.1 Decision

**Link only. Do not embed scores.**

### 6.2 Why

Artificial Analysis' terms were read 2026-12-17:

- Data Platform Terms v1.1 (last revised 2026-08-19), §2.4(c): the customer
  shall not "embed or otherwise make raw Data available through any
  customer-facing product, API, dashboard, or service". §1.8 defines
  "External Distribution" as making data available by "direct access,
  transfer, embedding, or any other means".
- §2.3 (all tiers): only "brief citations of individual Data points in
  publicly available content (e.g., blog posts, articles, press releases)"
  are allowed, and only where they "do not reproduce Data in a structured,
  tabular, or machine-readable format". §1.10(c) explicitly excludes
  "datasets that incorporate Data in a form that could serve as a substitute
  for the API".
- The free API is documented as "Internal use only with attribution"; Pro
  permits "restricted external use"; redistribution requires a Commercial
  Order Form.
- Website Terms of Use (last revised 2026-09-15) §2.1 grants personal,
  non-commercial use only; §2.2(d) forbids copying, republishing, or
  transmitting site content.

`catalog.json` is compiled into a distributed desktop app and is machine-
readable, structured, and covers every curated model. That is exactly the
prohibited shape, regardless of attribution. Attribution does not grant
redistribution rights.

Sources: <https://artificialanalysis.ai/data-api/docs>,
<https://artificialanalysis.ai/terms-of-use>,
<https://artificialanalysiscdn.com/legal/ProDataPlatformTerms.pdf>.

### 6.3 What we store instead

A group-level array of link records:

| Field | Meaning |
| --- | --- |
| `name` | Human label, e.g. "Artificial Analysis model page" |
| `source` | "Artificial Analysis" (attribution text) |
| `url` | Public model page, `https` |
| `retrievedDate` | ISO date the link/version pairing was checked |
| `modelVersion` | The version the page described at that date |

No `score`, no index value, no table. The record type uses
`deny_unknown_fields`, so adding a score later is a deliberate schema change
that forces a terms re-check rather than a quiet data edit.

### 6.4 UI attribution

The advanced disclosure renders "Source: Artificial Analysis
(artificialanalysis.ai)" as a normal external link (system browser; the
webview has no network). No logo — their brand kit governs logo use and a
text link is sufficient. We do not fetch their pages at runtime.

A one-off prose citation of a single metric is arguably permitted under §2.3,
but OpenPal deliberately does not do it: keeping "links, never numbers"
makes the rule auditable and survives a future terms change.

## 7. The default-variant rule

### 7.1 Rule

For each model group, on the current machine:

1. **Disk gate.** Drop any variant where
   `total_size_bytes × 1.1 + 1 GiB > free_disk_bytes` (existing rule).
2. **Fit gate.** Prefer variants with `fit ≥ Good` (Perfect or Good). If none
   qualifies, allow `Tight`. Never auto-pick `DiskSlow` or `TooBig`.
3. **Score.** Among eligible variants take the highest recommendation score.
   With an empty use-case profile that is the pre-v2 rule: `qualityScore + 8`
   for a Perfect fit. With a profile it is the task/speed/comfort composite in
   §7.3. Because `qualityScore` is already quant-adjusted, the ladder trade is
   applied once either way.
4. **Tie-break.** Higher `quantQuality`, then the group's default variant,
   then the smaller download.

The group's winner then competes with other groups' winners exactly as today;
`primary_model_id` is a variant id. `defaultVariantId` is **not** the
recommendation: it is the curation-time "start here" file used by lists that
have no recommendation (and as the final tie-break). Recommendation may pick
a lighter or heavier sibling.

Every ranked row is the group's picked variant, one row per group, so
onboarding's "pick a different one" and `triage.ts` never list two rungs of the
same model. Groups with nothing eligible keep their least-bad member in
`ranked` (sorted into the tail), but never become `primary_model_id`.

### 7.2 Worked examples

Fit formula: `working_set = total_size × 1.10 + kv_cache(params) + 700 MiB`;
budget = 0.70 × RAM; Perfect ≤ 0.60 × budget, Good ≤ 0.85 × budget,
Tight ≤ budget. Sizes are the real HF files read 2026-12-17. Scores use the
current `qualityScore + 8 if Perfect` rule; base qualities are the existing
catalog values for the Gemmas (gemma-4-e2b 58, gemma-4-e4b 68) and the
proposed 88 for qwen4, and the quant-quality indices are from §5.

**8 GiB (8,589,934,592 B): budget 5.6 GiB, Perfect ≤ 3.36, Good ≤ 4.76.**

| Group / variant | Download | Working set | Fit | Score | Outcome |
| --- | --- | --- | --- | --- | --- |
| gemma-4-e2b Q8_0 | 4.97 GB | 6.16 GiB | TooBig | — | dropped |
| gemma-4-e2b Q4_0 (QAT) | 2.84 GB | 3.99 GiB | Good | 57 | **picked for this group** |
| gemma-4-e4b Q4_0 | 4.59 GB | 6.17 GiB | TooBig | — | group has no pick |
| gpt-oss-20b Q4_K_M | 11.62 GB | 13.79 GiB | TooBig | — | group has no pick |
| qwen4 Q3_K_XL | 30.88 GB | 33.52 GiB | TooBig | — | group has no pick |

The global pick on 8 GiB stays `qwen3-4b-instruct-2507`, unchanged from
today's test.

**16 GiB (17,179,869,184 B): budget 11.2 GiB, Perfect ≤ 6.72, Good ≤ 9.52.**

| Group / variant | Download | Working set | Fit | Score | Outcome |
| --- | --- | --- | --- | --- | --- |
| gemma-4-e4b Q8_0 | 8.03 GB | 9.69 GiB | Tight | — | not eligible at the Good gate |
| gemma-4-e4b Q4_0 (QAT) | 4.59 GB | 6.17 GiB | Perfect | 75 | **picked for this group** |
| gemma-4-e2b Q8_0 | 4.97 GB | 6.16 GiB | Perfect | 66 | picked for its group |
| gemma-4-e2b Q4_0 | 2.84 GB | 3.99 GiB | Perfect | 65 | loses to Q8_0 on quality |
| gpt-oss-20b Q4_K_M | 11.62 GB | 13.79 GiB | TooBig | — | group has no pick |
| qwen4 Q3_K_XL | 30.88 GB | 33.52 GiB | TooBig | — | group has no pick |

The global pick on 16 GiB stays `qwen3-8b`, unchanged from today's test.

Two more cases show the rule actually moving between rungs:

- **24 GiB.** gemma-4-e4b Q8_0 is now Perfect (9.69 ≤ 10.08), so it beats the
  QAT Q4_0 76–75 and becomes the group's pick — a non-default variant.
- **64 GiB.** qwen4 UD-Q4_K_M (37.93 GiB, Good, score 86) beats UD-IQ4_XS
  (34.70 GiB, Good, 85) and UD-Q3_K_XL (33.52 GiB, Good, 84) — also a
  non-default pick.
- **48 GiB.** qwen4 has only Tight variants; the fallback picks UD-Q3_K_XL
  (score 84). The app does not silently jump to a DiskSlow promise.

The tables above use the pre-v2 score on purpose: they isolate the disk and fit
gates. Which rung a group actually ships as its recommendation once the user
has a use-case profile is decided by the composite below.

### 7.3 Recommendation v2 composite

Implemented in `crates/core/src/selection.rs`. It applies only when the saved
`UseCaseProfile` is non-empty; skipping the onboarding step keeps the pre-v2
score (quality, with the +8 Perfect bonus) and the #189 tie-breaks, so
existing users see essentially no change: the same picks, now listed one row
per model group.

```
composite = 0.45 × task_fit + 0.25 × quality_score
          + 0.20 × speed_score + 0.10 × fit_comfort
```

- **task_fit** is the mean of the model's curated `taskScores` over the
  profile's selected `TaskType`s (0 when only "understanding images" is
  picked). Ties at the same task fit fall back to `qualityScore`.
- **quality_score** is the flattened, quant-adjusted value. Multiplying by
  `quantQuality` again would double-count it (§5.5) — `composite_score`'s test
  pins this.
- **speed_score** is `100 × min(1, estimated_tokens_per_sec / 20)` on the
  shared estimate (`crates/core/src/speed.rs`, mirroring
  `ui/src/lib/speedEstimate.ts`). The saturating scale is deliberate: a
  beginner does not benefit from 120 tok/s beating 25 tok/s, and rank
  normalization inside the candidate set made the smallest model win every
  time. Tight fits derate through the existing residency miss rate; DiskSlow
  and TooBig score 0. The estimate is active bytes over memory bandwidth, not
  "smaller is faster": at the same size an I-quant is ~5–10% slower than a
  K-quant, and qwen4's engram table means its active-parameter share
  understates what is read. Both sit inside the saturating ceiling rather than
  being modeled separately; `SPEED_ESTIMATE_ACCURACY.md` owns that trade-off.
- **fit_comfort** is Perfect 100, Good 60, Tight 30. Gates run first, so a
  DiskSlow/TooBig variant can never be a group winner or the primary pick.
- An **images** profile filters the winner pool to `vision` models whenever at
  least one eligible pick can read images. It is a need, not a task score, and
  it never adds a stored hardware field: the scan already happened.

`Recommendation.primary_trade` carries the chosen variant's quant/quality and
whether it is lighter than the group default, so the UI can explain the trade
in the user's language (`catalog.recommendation.quantWhy`) instead of printing
`UD-Q3_K_XL` at a beginner. The same sentence is in the server-side `why` and
`reasons` bullets.

Custom models never enter this ranking: `recommend()` only reads
`Catalog::visible()`, so user-declared task tags cannot steer the official
download pick. They participate only in the opt-in smart-model-router's
installed-model ranking (`ui/src/lib/triage.ts`, score 50), and never change
fit, memory, mmproj, or engine flags.

Snapshot coverage: `selection::tests::profile_recommendations_are_sane_across_memory_and_use_cases`
asserts a sane, explainable pick at 8/16/24/32/64 GiB for at least two
profiles each; the surrounding tests pin the ladder rule, the images gate, the
disk-gate trade, and the single application of `quantQuality`.

## 8. Variant rollout

### 8.1 First release: the curated four only

`gemma-4-e2b`, `gemma-4-e4b`, `gpt-oss-20b`, `qwen4-35b-a3b`. The other catalog
entries stay single-variant. `qwen3.6-27b` is decurated but kept as a
non-curated single entry for users who already have it and for the
smart-model-router plugin.

### 8.2 Ladder composition rules

- 2–3 variants per group (4 only with a written reason).
- All variants from the same publisher repository (one license, one mmproj).
- Default is the publisher's Q4-class file that best balances quality and
  size; the default's id is the group id.
- One higher rung only if it is at least ~15% larger and its `quantQuality`
  is meaningfully higher. One lighter rung only if it is at least ~15%
  smaller and still ≥94.
- Nothing below index 94; no Q2/IQ2 in the beginner path.
- Every `sha256`/`sizeBytes` verified from the HF tree API; every
  `quantQuality` cited in `docs/CATALOG_MODEL_SPECS.md`.

Proposed ladders (verify everything before shipping):

| Group | Default | Lighter | Higher | Notes |
| --- | --- | --- | --- | --- |
| gemma-4-e2b | `Q4_0` (QAT, 2.84 GB) | — | `Q8_0` (4.97 GB) | ggml-org only ships Q4_0/Q8_0/bf16; two variants is the honest ladder |
| gemma-4-e4b | `Q4_0` (QAT, 4.59 GB) | — | `Q8_0` (8.03 GB) | same |
| gpt-oss-20b | `Q4_K_M` (11.62 GB) | — | — | **no ladder**: base weights are MXFP4; Q8_0 is only 4% larger (12.11 GB) and cannot restore precision. Record this instead of shipping a fake choice |
| qwen4-35b-a3b | `UD-Q4_K_M` (35.18 GB, 2 shards) | `UD-Q3_K_XL` (30.88 GB) | `UD-Q6_K` (50.95 GB, optional) | Q6_K only fits ≥96 GiB under the current formula; ship it only if serving that class matters |

The gpt-oss exception should be written into #191: the done-when's "where the
publisher provides them" needs the recorded reason, not a token extra file.

### 8.3 qwen4-35b-a3b specifics

- **Engram shard.** Unsloth ships each quant as two files: the decoder plus
  MTP head, and a ~11.5 GB n-gram ("engram") table. Both are real downloads;
  `extraShards` carries the table and the existing shard-stem rule passes.
- **Fit is conservative.** The app counts the whole file, so UD-Q4_K_M needs
  ~37.9 GiB and only reaches Good at ≥64 GiB. Unsloth's "24 GB" guidance
  assumes the engram lives on SSD, which OpenPal does not model yet. The
  Catalog page must use OpenPal's own estimate, not the publisher's.
- **DiskSlow copy.** `active_fraction` (3B active / 35B params) predicts a
  much smaller resident set than the engram-offload reality. Do not lean on
  the gentler DiskSlow line for engram models until the memory model is
  revisited; file that as a separate follow-up if disk mode is offered.
- **Params.** Use `paramsB: 35`, `activeParamsB: 3` (decoder compute params).
  Unsloth describes the repository as "35B with 3B activated, plus 20B n-gram
  embedding and 2B MTP" (≈57B stored). Document both figures in
  `CATALOG_MODEL_SPECS.md`; the KV step function is the only place the
  difference shows up (~300 MiB), which is acceptable conservatism.
- **MTP.** Unsloth states every Qwen4 GGUF contains an MTP head and Qwen's
  official MTP update landed 2026-12-08, but OpenPal's `mtp` flag is a
  per-entry, same-machine bench result, not a file claim. `mtp: false` in
  #191; coordinate the bench with #196.

## 9. Follow-up ticket changes

- **#190** — implement this shape; add the four `ModelSpec` fields and the TS
  mirror; update the bundler and its real-catalog test; add the curated-
  picker/onboarding guardrails; validate §3; resolve its open questions
  (`visible()` = every variant, ids preserved as default variant ids,
  `defaultVariantId` == group id); update `CATALOG_MODEL_SPECS.md` and
  `ARCHITECTURE.md` (which still says "13 verified models" and describes a
  flat list).
- **#191** — benchmarks are links, not scores; per-variant `quantQuality`
  with citations; ladder rules and the gpt-oss exception; qwen4 default
  `UD-Q4_K_M`, engram/fit caveat, `mtp: false` pending bench; `qwen3.6-27b`
  stays non-curated.
- **#192** — do not multiply by `quantQuality` again; rank per group with the
  §7.1 rule, then rank groups; dedupe `triage.ts` and the onboarding picker by
  group; note I-quant slowness and engram models in the speed/DiskSlow copy.
- **#193** — one card per **model group**, not per family (Gemma 4 E2B/E4B/12B
  share a family but are different models); render benchmark **source links**
  rather than scores; show the recommendation's variant, not just the default;
  hold the `audio` chip until the composer can attach audio.
- **#194** — group installed variants under one row; `capabilities` is
  group-level while `mtp` is per variant.

## 10. Risks and deferred work

- **Cross-group quality comparability** is approximate until every entry
  declares `quantQuality`; only laddered groups are adjusted at first.
- **Interim UI** relies on #190's guardrails; #191 must not land without them.
- **Engram-aware memory model** is out of scope. The current formula is
  conservative for qwen4 and its DiskSlow resident estimate is optimistic in
  the other direction.
- **AA terms** are point-in-time; the record keeps `retrievedDate` and quotes
  the clauses. Re-check before adding any number.
- **No global recalibration** of `qualityScore` happens here; that stays a
  curation decision for each ladder.

## Sources

Read 2026-12-17 unless noted.

- Artificial Analysis: <https://artificialanalysis.ai/data-api/docs>,
  <https://artificialanalysis.ai/data-api>,
  <https://artificialanalysis.ai/terms-of-use>,
  <https://artificialanalysiscdn.com/legal/ProDataPlatformTerms.pdf>.
- Quant quality: <https://huggingface.co/bartowski/Qwen3.8-27B-GGUF/blob/main/perplexity.md>,
  <https://unsloth.ai/docs/basics/dynamic-3.0-ggufs>,
  <https://unsloth.ai/docs/models/qwen3.5/gguf-benchmarks>,
  <https://unsloth.ai/docs/models/qwen4>,
  <https://www.unsloth.ai/blog/dynamic-v2> (Apr 24 2025),
  <https://huggingface.co/KikoCis/Qwen3.6-27B-GGUF>.
- File sizes/sha256: Hugging Face tree API for
  `ggml-org/gemma-4-E2B-it-GGUF`, `ggml-org/gemma-4-E4B-it-GGUF`,
  `unsloth/gpt-oss-20b-GGUF`, and `unsloth/Qwen4-35B-A3B-GGUF`, read
  2026-12-17.
