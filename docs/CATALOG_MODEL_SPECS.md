# Catalog model specs — source verification

`crates/core/data/catalog.json` is a versioned envelope of **model groups**
(`{ "schemaVersion": 2, "models": [ … ] }`): group metadata is stored once,
and each group carries a `defaultVariantId` plus a `variants` array of
downloadable quantization files. `Catalog::load()`
(`crates/core/src/catalog.rs`) validates the envelope and flattens every
variant into one runtime `ModelSpec`; the decision record is
[`design/CATALOG_V2.md`](./design/CATALOG_V2.md).

The catalog's `moe`/`paramsB`/`activeParamsB` fields feed directly into the
token/sec speed estimate (`ui/src/lib/speedEstimate.ts`, see
[`SPEED_ESTIMATE_ACCURACY.md`](./design/SPEED_ESTIMATE_ACCURACY.md)): for a MoE entry the estimate scales
by `activeParamsB / paramsB`, so a wrong active-params figure is a wrong speed estimate by that
same factor. The catalog is a small, fixed list of default models — rather than adding runtime
verification machinery for something that never changes once shipped, this is a one-time audit:
every entry checked against official sources and the figures hardcoded here for the record.

Discover (Hugging Face) downloads and manually-added local files don't need this — they already
get exact `moe`/`activeParamsB` at runtime by parsing the model's own GGUF header
(`crates/core/src/gguf_meta.rs`; see "Not in the catalog" below).

## Verdict

All 19 original entries checked out. **No `catalog.json` changes were needed** for that
audit — every `moe`, `paramsB`, and `activeParamsB` value already matched its official source
(within normal rounding). This file exists so that fact is on record with citations, and as a
template for verifying any model added to the catalog in the future.

The 20th entry, `qwen4-35b-a3b`, was added by #191; its figures and the curated-four
quant ladders are verified in “Curated-four quant ladders” below.

## Catalog v2 shape (groups and variants)

The file is one object:

```json
{
  "schemaVersion": 2,
  "models": [
    {
      "id": "gemma-4-e4b",
      "name": "Gemma 4 E4B",
      "family": "Gemma 4",
      "publisher": "Google",
      "description": "…",
      "strengths": ["…"],
      "license": "Apache 2.0",
      "releaseDate": "2026-…",
      "paramsB": 7.5,
      "moe": false,
      "activeParamsB": null,
      "contextMax": 131072,
      "qualityScore": 68,
      "taskScores": { "general": 68, "coding": 66, "writing": 72, "mathScience": 62, "agentic": 64 },
      "taskDefaults": { "general": { "temperature": 1.0, "topP": 0.95, "topK": 64 } },
      "taskDefaultsThinking": {},
      "capabilities": ["reasoning"],
      "benchmarks": [
        {
          "name": "Artificial Analysis model page",
          "source": "Artificial Analysis",
          "url": "https://artificialanalysis.ai/models/gemma-4-e4b",
          "retrievedDate": "2026-12-17",
          "modelVersion": "Gemma-4-E4B"
        }
      ],
      "extraArgs": [],
      "curated": true,
      "hidden": false,
      "vision": true,
      "mmprojUrl": "https://…",
      "mmprojFileName": "…",
      "mmprojSizeBytes": 123,
      "mmprojSha256": "…",
      "defaultVariantId": "gemma-4-e4b",
      "variants": [
        {
          "id": "gemma-4-e4b",
          "quant": "Q4_0",
          "quantQuality": 99,
          "url": "https://…",
          "fileName": "…gguf",
          "sizeBytes": 4590000000,
          "sha256": "…",
          "extraShards": [],
          "mtp": false
        },
        {
          "id": "gemma-4-e4b-q8-0",
          "quant": "Q8_0",
          "quantQuality": 100,
          "url": "https://…",
          "fileName": "…gguf",
          "sizeBytes": 8030000000,
          "sha256": "…",
          "extraShards": [],
          "mtp": false
        }
      ]
    }
  ]
}
```

The field split (see `design/CATALOG_V2.md` §2.1 for the full table):

| Stored once per group | Stored per variant (downloaded file) |
| --- | --- |
| `id`, `name`, `family`, `publisher`, `description`, `strengths` | `id`, `quant`, `quantQuality` |
| `license`, `releaseDate`, `paramsB`, `moe`, `activeParamsB`, `contextMax` | `url`, `fileName`, `sizeBytes`, `sha256`, `extraShards` |
| `qualityScore`, `taskScores`, `taskDefaults`, `taskDefaultsThinking` | `mtp`, `mtpCompanion` |
| `curated`, `hidden`, `vision`, `mmprojUrl`/`FileName`/`SizeBytes`/`Sha256` | |
| `capabilities`, `benchmarks`, `extraArgs`, `defaultVariantId`, `variants` | |

- **Id invariant.** The group `id` is the public model id and must equal
  `defaultVariantId`. The default variant therefore keeps the model's
  established id (`gemma-4-e4b`, `gpt-oss-20b`, …); non-default variants use
  `<group-id>-<quant-slug>` (internal lookup keys, never user-facing).
- **Ordering invariant.** The default variant is listed first;
  `variants[1..]` are ascending by `total_size_bytes()` (shard 1 + extra
  shards). The UI's "All models" group row renders `models[0]` as the parent.
- **Flattening.** `Catalog::load()` produces one `ModelSpec` per variant:
  `id` = variant id, `group_id` = group id (even for single-variant groups),
  `isDefaultVariant` = variant id equals `defaultVariantId`, `quantQuality`
  = variant value or `100` when omitted, `qualityScore =
  round(group qualityScore × quantQuality / 100)` applied **exactly once**
  here, and every other group field copied verbatim. Callers never multiply
  by `quantQuality` again.
- **`quantQuality`** is a curator-assigned relative retention index (1–100,
  100 = base-model behavior), not "percent accuracy". It is optional on a
  single-variant group (omitted = 100, "not measured against siblings") and
  **required on every variant of a multi-variant group**. The tier anchors
  and heuristic caveats are recorded in `design/CATALOG_V2.md` §5; per-variant
  citations for the shipped ladders are added alongside the ladder data.
- **MTP is per variant.** `mtp: true` means verified in-file heads usable for
  `--spec-type draft-mtp` self-drafting. `mtpCompanion` is an optional second
  file (`url`, `fileName`, `sizeBytes`, `sha256`) for variants whose MTP
  support lives in a separate GGUF; it downloads as an optional asset and is
  armed as an external CPU draft only when the engine help advertises both
  `draft-mtp` and the draft-model/offload options. In-file heads win if both
  are declared. Neither field is auto-detected from tensor names; both are
  curator assertions and the engine gate remains final.
- **`capabilities`** are display chips not already covered by structural
  flags: allowed values `reasoning`, `toolUse`, `multilingual`, `audio`
  (`vision` and `mtp` stay booleans and are composed into chips separately).
- **`benchmarks`** are public source **links only** — `name`, `source`, `url`
  (`https`), `retrievedDate` (`YYYY-MM-DD`), `modelVersion`, and no score
  field (`deny_unknown_fields` rejects one). Artificial Analysis terms forbid
  embedding machine-readable results in a distributed product; see
  `design/CATALOG_V2.md` §6. Task bars remain OpenPal's own `taskScores`.
- `bundler/src/model.rs` parses the same envelope independently (it does not
  depend on `openpal-core`): a group id resolves to its default variant, a
  variant id to itself, and a test parses the real `catalog.json` so schema
  drift fails `cargo test -p openpal-bundler`.
- **Validation.** `deny_unknown_fields` on every DTO plus `catalog.rs` tests
  reject an unsupported `schemaVersion`, a missing/mismatched default
  variant, duplicate ids or URLs, wrong variant order, missing/out-of-range
  `quantQuality`, incomplete variant data, and malformed benchmark/capability
  records.

## Curated-four quant ladders (#191)

Verified 2026-12-17. Every `sizeBytes` and `sha256` below comes from the
Hugging Face tree API for that repository
(`https://huggingface.co/api/models/<repo>/tree/main?recursive=true`; the LFS
entry's `oid` is the file's SHA-256). Before changing a number here, download
the URL and compare the host's `Content-Length` as well.

`quantQuality` is the relative-retention index from
[`design/CATALOG_V2.md`](./design/CATALOG_V2.md) §5.2. The value below names
the cited band; it is not a fresh measurement of this specific model.
Descriptions, `qualityScore` and `taskScores` remain hand-curated relative
rankings, not benchmark results.

### `qwen4-35b-a3b`

**Model facts.** The official base repo is
[`Qwen/Qwen4-35B-A3B`](https://huggingface.co/Qwen/Qwen4-35B-A3B). Its card and
`config.json` state: 35B decoder parameters with 3B activated, 256 experts
(8 routed + 1 shared), a native 1,048,576-token context, a vision encoder, and
Apache-2.0. The card describes the stored repository as “35B with 3B activated,
plus 20B n-gram embedding and 2B MTP” — roughly **57B stored**, while
`paramsB`/`activeParamsB` stay the 35/3 decoder figures the speed and KV
estimates use. Release date **2026-12-04** is from Unsloth's
[Qwen4 guide](https://unsloth.ai/docs/models/qwen4) (“Released December 4, 2026
under Apache 2.0”, last updated 2026-12-08); the HF repo itself was created
2026-12-03.

**Download shape.** The GGUF publisher is
[`unsloth/Qwen4-35B-A3B-GGUF`](https://huggingface.co/unsloth/Qwen4-35B-A3B-GGUF).
Every quant is two shards: the decoder plus an n-gram/“engram” table. The two
shipped rungs share the same engram content (the same LFS `oid`), but each
quant folder has its own URL and file name:

| variant id | quant | quantQuality | shard 1 (decoder) | shard 2 (engram) | total |
|---|---|---|---|---|---|
| `qwen4-35b-a3b` (default) | `UD-Q4_K_M` | 98 | 23,664,328,800 B<br>`d37d19099ff3c2eebc58c0bea9e0919fb4a1a4697d61e6081660762489b5f433` | 11,520,258,240 B<br>`419b93856e79a6f2338160d98d3b6b75042c57786af92c3010405b7b808dc4b4` | 35,184,587,040 B |
| `qwen4-35b-a3b-ud-q3-k-xl` | `UD-Q3_K_XL` | 96 | 19,360,743,520 B<br>`8f74f0d5a9dda914c5dc2046249002d529cdbb84155559514921779d68b61810` | same 11,520,258,240 B / `419b…` | 30,881,001,760 B |

The vision projector is `mmproj-F16.gguf`, 899,283,200 bytes,
sha256 `3805de49141d2695d7d399ec67766b9f9d9b5f7b00050c1f3e78b3793be77ac6`.

**Quant quality citations.** `UD-Q4_K_M` gets band 98 from Unsloth's Qwen3.5
UD KLD table (UD-Q4_K_M 0.0192; band 98 covers KLD 0.014–0.024).
`UD-Q3_K_XL` gets band 96 from the same table (UD-Q3_K_XL 0.0308; band 96
covers KLD 0.03–0.06). Qwen4's own accuracy table (94.4% for UD-Q4_K_M and
94.0% for UD-Q3_K_XL, vs 95.3% bf16) is within noise and is context, not an
ordering. Sources: <https://unsloth.ai/docs/models/qwen3.5/gguf-benchmarks>
and <https://unsloth.ai/docs/models/qwen4>.

**Ladder spread exception.** UD-Q3_K_XL's total download is 12.2% smaller than
UD-Q4_K_M's (the decoder shard alone is 18.2% smaller); the shared 11.52 GB
engram shard dilutes the ratio below the ~15% guideline in
`design/CATALOG_V2.md` §8.2. The ticket's resolved ladder explicitly names
UD-Q3_K_XL, and it stays at index 96 (above the 94 floor), so this is the one
recorded exception rather than a false 15% claim. A third `UD-Q6_K` rung is
deferred: its total is 50,947,413,600 B with a larger 21,760,487,616 B engram
shard, and it only reaches OpenPal's Good fit at ≥96 GiB.

**Fit and MTP.** OpenPal's own working-set formula
(`weights × 1.10 + KV cache + 700 MiB`, 8k context) gives the default
`UD-Q4_K_M` ≈37.93 GiB, so it is **Good only at ≥64 GiB** and TooBig at 48 GiB;
the Q3_K_XL sibling is ≈33.52 GiB and Tight at 48 GiB. Unsloth's “24 GB”
guidance assumes the engram lives on SSD, which OpenPal does not model yet;
the Catalog page must publish OpenPal's number. `mtp: false` on every variant
until the same-machine bench process used for `qwen3.6-27b` passes with the
bundled engine (#196). Unsloth embedding an MTP head in every file is a file
claim, not a bench result.

**Sampling.** The official card's Best Practices give one thinking set
(`temperature 1.0, topP 0.95, topK 20, minP 0.0, presencePenalty 0.0,
repeatPenalty 1.0`) and one non-thinking set (`0.7, 0.80, 20, 0.0, 1.5, 1.0`).
`taskDefaults`/`taskDefaultsThinking` apply each set to all five `TaskType`s.
The card's suggested 262,144-token reasoning / 131,072-token final caps are
not mapped because the app exposes one `maxTokens` field and leaves it at -1.

**Benchmarks.** Group-level links only: the
[Artificial Analysis model page](https://artificialanalysis.ai/models/qwen4-35b-a3b)
and the [Unsloth Qwen4 guide](https://unsloth.ai/docs/models/qwen4). No AA
scores, indices, or tables are embedded; see `design/CATALOG_V2.md` §6.

### Gemma 4 E2B / E4B

Both ladders come from the same `ggml-org` repository as their default
(`ggml-org/gemma-4-E2B-it-GGUF`, `ggml-org/gemma-4-E4B-it-GGUF`), so the
group-level vision projector is shared. The Q4_0 files are Google's QAT
weights; the Q8_0 files are the higher rung.

| group | variant | quant | quantQuality | size | sha256 |
|---|---|---|---|---|---|
| `gemma-4-e2b` | default `gemma-4-e2b` | `Q4_0` QAT | 99 | 2,841,481,184 B | `8e30dff3ac4c8434c49a7036fa15564bdbb6044e42bf04550bf1a096ad7e6a52` |
| | `gemma-4-e2b-q8-0` | `Q8_0` | 100 | 4,967,491,520 B | `c36d5e6be0d91124d8b995f5ad4e1ab0d307f6d95cdd08308820350dbd96ad15` |
| `gemma-4-e4b` | default `gemma-4-e4b` | `Q4_0` QAT | 99 | 4,590,807,392 B | `a555b900214b477d8880e7832e0b8925e139b0159640036b09fe472b6f2097f2` |
| | `gemma-4-e4b-q8-0` | `Q8_0` | 100 | 8,031,237,344 B | `49008e7cc7edadf154c8748904a89ee86eb6905d220aac568f6b7b92ca6aa0c6` |

Sizes/sha256: the tree API above for the two `ggml-org` repos, read
2026-12-17. The Q8_0 rung is 74.8% larger (E2B) and 74.9% larger (E4B), well
above the ladder minimum.

`quantQuality` citations: QAT `Q4_0` gets band **99**, not the generic
post-training Q4_0 band (95), because Google's QAT weights retain quality:
Unsloth's Dynamic 3.0 docs report QAT Q4_0 at 70.64 MMLU vs 71.5 bf16 (27B)
and 67.07 vs 67.15 (12B). Q8_0 gets band **100**: the Bartowski Qwen3.8-27B
KLD table gives 0.000921, and Unsloth's Gemma 3 27B table gives 71.60 MMLU vs
71.5 bf16. These are band anchors from other models, not a fresh E2B/E4B
measurement. Sources: <https://unsloth.ai/docs/basics/dynamic-3.0-ggufs>,
<https://huggingface.co/bartowski/Qwen3.8-27B-GGUF/blob/main/perplexity.md>.

The separate `mtp-gemma-4-*.gguf` files are not shipped or enabled: `mtp`
stays false until the bundled-engine bench verifies them for these entries.

### `gpt-oss-20b` — no ladder

`gpt-oss-20b` deliberately stays single-variant. Its base weights are MXFP4,
so re-quantizing barely changes the file size: the 8-bit file is 12,109,567,168
bytes vs 11,624,759,488 for Q4_K_M — only **+4.17%** — and cannot restore
precision the base weights do not have. Shipping that as a “higher quality”
rung would be a fake choice. Size source: the tree API for
`unsloth/gpt-oss-20b-GGUF`, read 2026-12-17.

## MoE entries (6)

| id | total (B) | active (B) | experts (total/used) | source |
|---|---|---|---|---|
| `gpt-oss-20b` | 20.9 | 3.6 | 32 / 4 | [openai/gpt-oss-20b](https://huggingface.co/openai/gpt-oss-20b) |
| `qwen3-30b-a3b-instruct-2507` | 30.5 | 3.3 | 128 / 8 | [Qwen/Qwen3-30B-A3B-Instruct-2507](https://huggingface.co/Qwen/Qwen3-30B-A3B-Instruct-2507) |
| `qwen3.5-35b-a3b` | 35 (catalog: 36, within rounding) | 3 | 256 / 8 + 1 shared | [Qwen/Qwen3.5-35B-A3B](https://huggingface.co/Qwen/Qwen3.5-35B-A3B) |
| `qwen4-35b-a3b` | 35 (decoder; ≈57 stored with the 20B n-gram + 2B MTP) | 3 | 256 / 8 + 1 shared | [Qwen/Qwen4-35B-A3B](https://huggingface.co/Qwen/Qwen4-35B-A3B) |
| `glm-4.7-flash` | 31.22 | 3.6 | 64 / 4 + 1 shared | [zai-org/GLM-4.7-Flash](https://huggingface.co/zai-org/GLM-4.7-Flash) config.json; active figure from [Unsloth's docs](https://unsloth.ai/docs/models/tutorials/glm-4.7-flash) (the official card doesn't state one) |
| `glm-4.5-air` | 106 | 12 | 128 / 8 + 1 shared | [zai-org/GLM-4.5-Air](https://huggingface.co/zai-org/GLM-4.5-Air) |

All six publishers state total/active parameters directly on the model card — that's the figure
used, not a hand-derived one, since it already accounts for shared experts and attention/embedding
layers correctly. For `qwen4-35b-a3b`, the card's “35B with 3B activated, plus 20B n-gram embedding
and 2B MTP” is the stored total; the catalog keeps 35/3 so the KV and speed estimates describe the
decoder. See “Curated-four quant ladders” above.

## Dense entries worth individual scrutiny (4)

These looked risky enough (an "effective-params" naming pattern, or a post-training-cutoff
version bump) to warrant checking individually rather than trusting the size/name alone.

| id | total (B) | verdict |
|---|---|---|
| `gemma-4-e2b` | 4.65 (catalog: 4.6) | Dense. "E2B" = MatFormer/Per-Layer-Embeddings "effective 2B", not MoE — see naming trap below. |
| `gemma-4-e4b` | 7.52 (catalog: 7.5) | Dense, same reason. |
| `gemma-4-12b` | 11.95 (catalog: 12.0) | Dense — `config.json` explicitly sets `enable_moe_block: false`. |
| `qwen3.6-27b` | 27 (catalog: 27.3) | Dense — hybrid Gated-DeltaNet/Attention, no expert fields in `config.json`. **Ships MTP (multi-token prediction) heads usable by the bundled engine for speculative self-drafting** — bench-verified 2026-11-08 (b11960, exact DiskSlow recipe: depth-4 `draft-mtp` 0.074 tok/s vs <0.036 baseline upper bound); entry is `mtp: true`, so `start_engine` arms `--spec-type draft-mtp --spec-draft-n-max 4` for it (see `docs/design/DISK_OFFLOAD.md` round 4). **No longer curated as of #191**, but kept as a single non-curated entry; a previously downloaded file is adopted into the user's custom list. |

Sources: official `google/gemma-4-{E2B,E4B,12B}-it` and `Qwen/Qwen3.6-27B` Hugging Face repos
(README + `config.json`), cross-checked against the GGUF files OpenPal actually ships
(`ggml-org/gemma-4-*-it-GGUF`, `unsloth/Qwen3.6-27B-MTP-GGUF`).

## `releaseDate` (added for the "All models" table, `ui/src/views/Library.tsx`)

12 of the 19 original entries got a `releaseDate` (well-documented, widely-reported launch dates for models this
audit already treats as real, citable releases): `llama-3.2-1b`/`llama-3.2-3b` (2024-09-25),
`llama-3.1-8b` (2024-07-23), `llama-3.3-70b` (2024-12-06), `gemma-3-4b` (2025-03-12), `gpt-oss-20b`
(2025-08-05), `qwen3-8b`/`qwen3-14b`/`qwen3-32b` (2025-04-29, the original Qwen3 launch),
`qwen3-4b-instruct-2507`/`qwen3-30b-a3b-instruct-2507` (2025-07, the "-2507" refresh wave — month
only, day not independently confirmed), `glm-4.5-air` (2025-07, month only). The 20th entry,
`qwen4-35b-a3b`, got **2026-12-04** from Unsloth's Qwen4 guide (“Released December 4, 2026 under
Apache 2.0”; the HF repo itself was created 2026-12-03) — so 13 of 20 entries now carry a date.

The remaining 7 (`smollm2-135m` — hidden test model, out of scope; `gemma-4-e2b`/`gemma-4-e4b`/
`gemma-4-12b`; `qwen3.6-27b`; `qwen3.5-35b-a3b`; `glm-4.7-flash`) were **deliberately left without
one** — this pass could confirm `moe`/`paramsB` for them against `config.json`, but found no
independently-dated announcement to cite for *when* they shipped, and this file's own discipline is
to record only what's actually been verified rather than a plausible-looking guess. The UI shows
"—" for these until a future pass finds a real date to cite. Do not backfill a date here without
a source line the way every other entry in this file has one.

## Well-known dense entries (10)

Batch-checked for completeness; none had any real chance of being wrong (long-established, widely
documented releases with no same-name/same-size MoE sibling to confuse them with):
`smollm2-135m`, `llama-3.2-1b`, `llama-3.2-3b`, `gemma-3-4b`, `qwen3-4b-instruct-2507`,
`llama-3.1-8b`, `qwen3-8b`, `qwen3-14b`, `qwen3-32b`, `llama-3.3-70b`. All confirmed dense, all
`paramsB` figures matched their official model cards.

## Naming traps hit during this audit

- **"E<n>B" ≠ MoE.** Gemma's `E2B`/`E4B` naming (introduced in Gemma 3n, continued in Gemma 4)
  means "effective <n>B" — a MatFormer/Per-Layer-Embeddings dense architecture where Google
  publishes a compute-proxy parameter count smaller than the checkpoint's real weight count. It
  is not sparse expert routing and has no `expert_count`/`expert_used_count` in `config.json`.
  Real MoE variants use "A\<n\>B" ("active \<n\>B") instead — e.g. Gemma 4's actual MoE model is a
  separate `26B-A4B` release (128 experts, 8 used, ~3.8B active of ~25.2B total), not curated here.
- **"-MTP" in a filename ≠ MoE.** `unsloth/Qwen3.6-27B-MTP-GGUF`'s "MTP" is Multi-Token
  Prediction (a speculative-decoding technique), unrelated to expert routing. Qwen3.6-27B is
  fully dense.
- **Version numbers matter.** `qwen3.5-35b-a3b` (MoE, verified above) and `qwen3.6-27b`
  (dense, verified above, now non-curated) are two different Qwen releases; a third,
  `Qwen3.6-35B-A3B` (MoE, same size class as the 3.5 model), also exists on Hugging Face but is not
  in this catalog; the curated Qwen pick is now `qwen4-35b-a3b`, a newer release again. Easy to
  conflate by size/shape alone — check the exact repo.
- **A publisher's "effective" params aren't necessarily what drives memory-bandwidth-bound
  tok/s.** One research pass flagged that Gemma 4 E4B's PLE design might make real tok/s faster
  than a naive dense (bandwidth ÷ full file size) estimate predicts, since "effective 4.5B"
  is smaller than the shipped 7.5B checkpoint. It isn't, in practice — the estimate landed dead-on
  against the user's own measured benchmark (16 est. vs 16 real) with the catalog's current
  `activeParamsB: null` (fully dense) treatment. PLE apparently saves FLOPs, not the memory
  traffic that gates single-batch generation speed — so E2B/E4B are left as dense entries here,
  deliberately not "corrected" toward their marketing figure.

## Not in the catalog

Two real MoE models surfaced during this audit that aren't curated: Gemma 4 `26B-A4B` (128
experts, 8 used, ~3.8B active) and `Qwen3.6-35B-A3B`. Both match the worst two error cases in the
original speed-estimate bug report almost exactly by shape (a 26B-class and a 35B-class sparse
MoE). Since neither is curated, OpenPal never trusted a hardcoded figure for them — a Discover
download range-fetches the model's own GGUF header and computes `moe`/`activeParamsB` exactly
(`crates/core/src/gguf_meta.rs`, wired through `commands::get_hf_quant_picker`); a manually-added
local file parses its own header the same way, synchronously, off disk
(`custom::local_spec`). No action needed here — this section just records that the two
worst-offending models from the original report were already covered by that machinery, and the
9.8×/40× estimate errors reported for them came from the fit-blindness bug fixed separately (see
`SPEED_ESTIMATE_ACCURACY.md`), not from bad sparsity detection.

## Task defaults (sampling recommendations)

`catalog.json` entries can also carry a `taskDefaults` map (one key per
`TaskType`) of curated `SamplingParams` — consulted by
`Catalog::recommended_sampling` / the frontend's `recommendedSampling`
(`ui/src/lib/types.ts`) to seed a new conversation's Generation panel
instead of one flat app-wide default, and to auto-tune it as request-triage
classifies what the user is typing. A model with no `taskDefaults` entry
for the current task (every Hugging Face / local-file model, and any
catalog entry without a documented recommendation) falls back to
`general_sampling_defaults` — this app's own model-agnostic default,
reasonable for anything not called out below.

A model with a hybrid thinking/non-thinking mode can additionally carry a
`taskDefaultsThinking` map, consulted first whenever `Settings.showThinking`
is on and it has an entry for the current task — `taskDefaults` then doubles
as that model's instruct/non-thinking-mode table.

Unlike the `moe`/`paramsB`/`activeParamsB` audit above, these are **not**
individually verified against each model's own model card — several of
these catalog entries (`qwen3.5-35b-a3b`, `qwen3.6-27b`, the `gemma-4-*`
line, `glm-4.7-flash`) are past this assistant's training cutoff, so their
exact official generation config can't be confirmed here. Every entry
except Gemma 4, Qwen3.5, Qwen3.6, and Qwen4 (below) uses its **family's
well-established, long-published convention**:

| family / variant | temperature | topP | topK | minP | applies to |
|---|---|---|---|---|---|
| Llama 3.x | 0.6 | 0.9 | (default) | (default) | `llama-3.2-1b`, `llama-3.2-3b`, `llama-3.1-8b`, `llama-3.3-70b` |
| Qwen3 hybrid think/non-think (thinking mode, this app's default) | 0.6 | 0.95 | 20 | 0 | `qwen3-8b`, `qwen3-14b`, `qwen3-32b` |
| Qwen3 "-Instruct-2507" (non-thinking-only releases) | 0.7 | 0.8 | 20 | 0 | `qwen3-4b-instruct-2507`, `qwen3-30b-a3b-instruct-2507` |
| Gemma (2/3) | 1.0 | 0.95 | 64 | (default) | `gemma-3-4b` |
| GLM-4.5+ | 0.6 | 0.95 | (default) | (default) | `glm-4.5-air`, `glm-4.7-flash` |
| gpt-oss | 1.0 | 1.0 | (default) | (default) | `gpt-oss-20b` |

"(default)" means that knob is left at llama.cpp's own default (`topK: 40`,
`minP: 0.05`) — none of these publishers document a specific recommendation
for it. `smollm2-135m` (hidden test model) has no override. Every other
`SamplingParams` field (`repeatPenalty`, `repeatLastN`, `presencePenalty`,
`frequencyPenalty`, `maxTokens`, `seed`) is left at its llama.cpp default
across every entry above — none of those families publish guidance for those.

**Gemma 4** (`gemma-4-e2b`, `gemma-4-e4b`, `gemma-4-12b`): directly supplied
guidance gives one flat preset across every use case — `temperature: 1.0,
topP: 0.95, topK: 64` — applied to all five `TaskType`s alike (no
`taskDefaultsThinking`; Gemma has no thinking mode). `gemma-3-4b` keeps the
family-convention row above rather than this newer, model-specific data.

**Qwen3.5** (`qwen3.5-35b-a3b`) and **Qwen3.6** (`qwen3.6-27b`): directly
supplied guidance splits by thinking vs. instruct mode, and (for Qwen3.5)
further by task:

| model | mode | task | temperature | topP | topK | minP | presencePenalty | repeatPenalty |
|---|---|---|---|---|---|---|---|---|
| Qwen3.5 | thinking | general | 1.0 | 0.95 | 20 | 0 | 1.5 | 1.0 |
| Qwen3.5 | thinking | coding | 0.6 | 0.95 | 20 | 0 | 0.0 | 1.0 |
| Qwen3.5 | instruct | general | 0.7 | 0.8 | 20 | 0 | 1.5 | 1.0 |
| Qwen3.5 | instruct | mathScience (reasoning) | 1.0 | 0.95 | 20 | 0 | 1.5 | 1.0 |
| Qwen3.6 | thinking | general | 1.0 | 0.95 | 20 | 0 | 0.0 | 1.0 |
| Qwen3.6 | thinking | coding | 0.6 | 0.95 | 20 | 0 | 0.0 | 1.0 |
| Qwen3.6 | instruct | any task | 0.7 | 0.80 | 20 | 0 | 1.5 | 1.0 |

Task/mode combinations not listed above (e.g. Qwen3.5 instruct+coding, or
Qwen3.5's or Qwen3.6's `writing`/`agentic` in either mode) have no curated
entry and fall through the normal chain (`taskDefaultsThinking` → `taskDefaults` →
`general_sampling_defaults`) — no data was supplied for them, so nothing is
fabricated.

**Qwen4** (`qwen4-35b-a3b`): the official card's Best Practices gives one
thinking set and one non-thinking set for every task, so both maps apply their
set to all five `TaskType`s:

| mode | temperature | topP | topK | minP | presencePenalty | repeatPenalty |
|---|---|---|---|---|---|---|
| thinking (`taskDefaultsThinking`) | 1.0 | 0.95 | 20 | 0 | 0.0 | 1.0 |
| non-thinking (`taskDefaults`) | 0.7 | 0.80 | 20 | 0 | 1.5 | 1.0 |

The card's suggested 262,144-token reasoning / 131,072-token final output caps
are not mapped: `SamplingParams` has one `maxTokens` field, which stays at -1.
Source: the Qwen4 model card's “Best Practices”
(<https://huggingface.co/Qwen/Qwen4-35B-A3B>).

If a future model's *actual* published recommendation is confirmed to
differ from its family's convention (or this directly-supplied data), update
its `taskDefaults`/`taskDefaultsThinking` entry and this section together.

## Model-based routing (`smart-model-router` plugin)

Every visible entry also carries a `taskScores` map — one 0-100 fit score
per `TaskType`, answering a different question from `taskDefaults` above:
not "what sampling should *this* model use for this task", but "how *good*
is this model at this task, relative to the rest of the catalog". This is
what the opt-in `smart-model-router` plugin's model auto-pick
(`ui/src/lib/triage.ts`'s `bestModelForTag`, consulted only when the
plugin is enabled — see `plugins/smart-model-router/`) ranks installed models by.
Multi-model auto-pick lives in a plugin rather than baked into the core app
so OpenPal's default experience stays single-model (the user picks/switches
models by hand); `taskScores` itself is core catalog data either way, same
posture as `qualityScore` — always present, whether or not the plugin is
installed/enabled.

Hand-curated relative rankings, same posture as `qualityScore` — not
individually benchmarked. `general`/`coding`/`writing` are grounded in each
entry's existing `description`/`strengths` fields (e.g. GLM-4.7-Flash and
GLM-4.5-Air are already described above as coding/agentic-strong; the Gemma
line as writing/many-languages-strong). `mathScience` and `agentic` are
newer categories with less textual grounding in the catalog's own copy, so
they lean more on each model family's public reputation instead:
- **`mathScience`** (math/science reasoning): the Qwen3 line, GLM-4.5+, and
  gpt-oss score highest — all three families are widely reported to do well
  on math/reasoning benchmarks; the smaller Llama 3.2 and Gemma entries score
  lowest.
- **`agentic`** (tool-use / function-calling / benchmark-style agentic
  tasks): GLM-4.7-Flash and GLM-4.5-Air score highest (both explicitly
  marketed as agentic specialists — see their `description`/`strengths`
  above) alongside gpt-oss-20b (OpenAI's open model, built around reliable
  tool calling); the Llama 3.x and smaller Gemma entries score lowest — none
  of those are specifically tuned for structured tool-call output.

If a future model's real agentic/math benchmark results (e.g. a published
BFCL or GSM8K/MATH score) become available, prefer them over this
reputation-based estimate and update its `taskScores` entry accordingly.

The same `taskScores` feed recommendation v2's task-fit term for the official
download pick (`design/CATALOG_V2.md` §7.3: task fit 45%, quality 25%, speed
20%, fit comfort 10%, gates first). That is why an entry's per-task numbers
must reflect real relative strengths rather than all clustering near its
`qualityScore`. Custom models do **not** carry curated `taskScores`; they carry
the separate, user-declared `userTaskTags` (`set_custom_model_task_tags`), which
rank installed models in the smart-model router and never affect the official
download recommendation or any fit/memory/engine field.

## Verifying a new catalog entry

When adding a model to `catalog.json`:
1. Find the *official* base-model Hugging Face repo (not a GGUF re-upload) and read its README
   and `config.json`. Most current MoE releases state "Total Parameters" / "Activated Parameters"
   directly — use that figure, don't hand-derive it.
2. If unsure whether it's MoE, check `config.json` for `num_experts`/`num_local_experts` and
   `num_experts_per_tok`/`top_k_experts` (naming varies by architecture family). Their absence (or
   explicit `null`/`enable_moe_block: false`) means dense.
3. Watch for the naming traps above — "effective" params, "-MTP" suffixes, and off-by-one-version
   confusion between similarly-sized releases.
4. If the official card doesn't state an active-params figure, the GGUF quantizer's own docs
   (Unsloth, ggml-org) are a reasonable secondary source — they usually restate it.
5. Add the model as a group: put the shared metadata (name, description, task scores, license,
   vision projector, sampling defaults, capabilities, benchmark links) at group level and list
   every downloadable file in `variants[]`. Keep the default variant first, give it the group id
   (`defaultVariantId` must equal it), and verify each variant's `sizeBytes`/`sha256` against the
   host. A second variant needs its own `quantQuality` (cited here) and an id of
   `<group-id>-<quant-slug>`.
6. Run `cargo test -p openpal-core` (validation/embedded-catalog tests) and
   `cargo test -p openpal-bundler` (parses the real file independently).

Audited 2026-07-19.
