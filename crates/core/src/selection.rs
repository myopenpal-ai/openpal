//! Pick the best model for this machine — the heart of "it just works".
//!
//! ## Memory model (Apple Silicon unified memory)
//!
//! Estimated working set for a model at our default 8k context:
//!
//! ```text
//! working_set = size_bytes * 1.10          (weights + runtime overhead)
//!             + kv_cache(params, 8192)     (~0.4–1.5 GB depending on size; a
//!                                           simple params-based step function
//!                                           is fine: <5B: 400MB, <15B: 800MB,
//!                                           <40B: 1.2GB, else 1.5GB)
//!             + 700 MB                     (llama-server + Metal buffers)
//! ```
//!
//! The OS and the user's other apps need room too, so we only let models use
//! a budget of `total_ram * 0.70`:
//!
//! - `working_set <= budget * 0.60` → [`FitLevel::Perfect`]
//! - `working_set <= budget * 0.85` → [`FitLevel::Good`]
//! - `working_set <= budget`        → [`FitLevel::Tight`]
//! - otherwise, when the "run huge models from disk" Settings toggle is on
//!   → [`FitLevel::DiskSlow`] (dense or MoE — the toggle alone decides
//!   eligibility; the user is the judge of whether to try it, not a
//!   resident-set fit check). The `why` copy still distinguishes two cases
//!   for honesty: a MoE model whose active experts alone fit `budget`
//!   (`resident_set = size_bytes * (active_params_b / params_b) + kv_cache +
//!   700 MB`) gets the gentler "runs slowly from disk" line; everything
//!   else (dense, or MoE whose active set also doesn't fit) gets a starker
//!   one — llama.cpp's mmap loader touches every weight of a dense model
//!   every token, so streaming one bigger than RAM means reading nearly the
//!   whole file per word.
//! - otherwise                      → [`FitLevel::TooBig`]
//!
//! ## Recommendation
//!
//! Every recommendation first picks **one variant per model group** (a quant
//! ladder): drop anything the download doesn't fit on disk
//! (`size_bytes * 1.1 + 1 GB <= free_disk_bytes`), prefer variants with
//! `fit >= Good`, allow `Tight` only when nothing in the group is `Good`, then
//! take the highest score. Ties go to the higher `quantQuality`, then the
//! group's default variant, then the smaller download. `DiskSlow` and
//! `TooBig` are never auto-picked — `DiskSlow` is opt-in and intentionally
//! slow, so it is only ever a selectable option.
//!
//! **With a remembered use-case profile** (recommendation v2,
//! [`crate::types::UseCaseProfile`]) the score is a 0-100 composite: task fit
//! 45% (mean of the model's `task_scores` over the selected tasks), quality
//! 25% (the catalog's flattened `quality_score` — already quant-adjusted, so
//! `quantQuality` is *not* applied again), speed 20% (the per-machine
//! [`crate::speed`] estimate on a saturating "fast enough" scale) and fit
//! comfort 10%. "Understanding images" is a need, not a task score: it gates
//! the winner pool on `ModelSpec::vision` whenever an eligible pick can read
//! images.
//!
//! **Without a profile** (the onboarding step was skipped) the pre-v2 score
//! applies: highest `quality_score`, with a Perfect fit getting a +8 bonus,
//! and the same #189 tie-breaks. Group winners compete exactly the same way.
//! If nothing reaches `Good`, the best `Tight` fit wins; the smallest model
//! (excluding `DiskSlow`) is the last resort so `primary_model_id` is
//! effectively always Some.
//!
//! The returned `ranked` list carries one entry per group (the picked
//! variant, or the group's least-bad member when nothing fits), best-first,
//! so "pick a different one" and the smart-model-router never show the same
//! model twice.
//!
//! ## Copy guidelines (IMPORTANT — read by total beginners)
//!
//! `why`, `headline` and `reasons` are shown verbatim in the UI:
//! - Talk about "memory", never "RAM/VRAM/unified memory".
//! - Round sizes to friendly numbers ("about 2.5 GB").
//! - Reasons explain the *benefit*, not the spec: "Runs fast on your Apple M4
//!   chip", "Leaves plenty of room for your other apps", "Downloads in a few
//!   minutes on a typical connection".
//! - Tight fit: gently suggest closing other apps, never warn scarily.
//! - MoE models (`spec.moe`): mention they're "surprisingly fast for their
//!   size".

use crate::catalog::Catalog;
use crate::speed;
use crate::types::{
    FitLevel, HardwareInfo, ModelSpec, RankedModel, Recommendation, RecommendedTrade, TaskType,
    UseCaseProfile,
};
use std::cmp::Ordering;
use std::collections::HashMap;

const MIB: u64 = 1024 * 1024;
const GIB: f64 = (1024u64 * 1024 * 1024) as f64;
/// Added to `quality_score` for Perfect fits when picking the primary
/// recommendation on the legacy (empty-profile) path — see the module docs.
const PERFECT_FIT_BONUS: i32 = 8;
/// Recommendation v2's weights, applied only when the user has an active
/// [`UseCaseProfile`]. Task fit 45%, quality 25%, speed 20%, fit comfort 10%
/// (gates run first). The empty-profile path keeps the pre-v2 rule verbatim.
const TASK_FIT_WEIGHT: f64 = 0.45;
const QUALITY_WEIGHT: f64 = 0.25;
const SPEED_WEIGHT: f64 = 0.20;
const FIT_COMFORT_WEIGHT: f64 = 0.10;
/// Share of total RAM a model's working set may use — the rest is left for
/// the OS and the user's other apps. Mirrored verbatim (same literal value)
/// by `ui/src/lib/speedEstimate.ts::RAM_CACHEABLE_FRACTION`, which uses it
/// to derate the Tight-fit tok/s estimate — if this is retuned, reconsider
/// that constant too (see docs/design/SPEED_ESTIMATE_ACCURACY.md).
const RAM_BUDGET_FRACTION: f64 = 0.70;

fn ram_budget_bytes(hw: &HardwareInfo) -> f64 {
    hw.total_ram_bytes as f64 * RAM_BUDGET_FRACTION
}

/// Whether `spec`'s full weights don't fit in `hw`'s memory budget —
/// deliberately independent of the `disk_offload` Settings toggle, unlike
/// [`fit_for`]. This is the question that matters for engine-startup safety:
/// `crates/app/src/commands.rs::start_engine` uses it to decide whether to
/// force `-ngl 0`, and a model doesn't stop being dangerous to partially
/// GPU-offload just because the toggle happens to be off right now, or
/// because it's a dense/custom model that can never reach `FitLevel::DiskSlow`
/// in the first place. Metal wires the *whole* mmapped file into a residency
/// set as soon as any GPU layers are requested for a file that doesn't fit
/// (llama.cpp issue #24510) — that's a property of the file and the machine,
/// not of this app's Settings state.
pub fn exceeds_ram(spec: &ModelSpec, hw: &HardwareInfo) -> bool {
    working_set_bytes(spec) as f64 > ram_budget_bytes(hw)
}

/// How well `spec` fits `hw`, plus one plain-English sentence explaining it.
/// `disk_offload` is the user's "run huge models from disk" Settings toggle
/// (see module docs on [`FitLevel::DiskSlow`]) — `false` reproduces the
/// pre-disk-offload behavior exactly (a model that doesn't fit in memory is
/// always `TooBig`).
pub fn fit_for(
    spec: &crate::types::ModelSpec,
    hw: &HardwareInfo,
    disk_offload: bool,
) -> (FitLevel, String) {
    let working_set = working_set_bytes(spec) as f64;
    let budget = ram_budget_bytes(hw);

    let fit = if working_set <= budget * 0.60 {
        FitLevel::Perfect
    } else if working_set <= budget * 0.85 {
        FitLevel::Good
    } else if working_set <= budget {
        FitLevel::Tight
    } else if disk_offload {
        FitLevel::DiskSlow
    } else {
        FitLevel::TooBig
    };

    let ram_gb = friendly_ram_gb(hw.total_ram_bytes);
    let mut why = match fit {
        FitLevel::Perfect => format!(
            "Fits easily in your {ram_gb} GB of memory, with plenty of room left for everything else."
        ),
        FitLevel::Good => {
            format!("Fits comfortably in your {ram_gb} GB of memory with room to spare.")
        }
        FitLevel::Tight => format!(
            "Fits in your {ram_gb} GB of memory. Closing other apps while you chat will keep it feeling quick."
        ),
        // Two honesty tiers: a MoE model whose active experts alone fit
        // `budget` gets the gentler line (llama.cpp keeps only those
        // resident); everything else — dense, or MoE whose active set also
        // doesn't fit — has no such shortcut, so it's told plainly.
        FitLevel::DiskSlow if resident_set_fits(spec, budget) => {
            "Too big to fit in your memory, but it can run slowly straight from \
             disk, so answers may take several minutes."
                .to_string()
        }
        FitLevel::DiskSlow => "This doesn't fit your memory at all, so running it means reading \
                               almost the whole file from disk for every word. Expect it to be \
                               dramatically slower, often many minutes per reply."
            .to_string(),
        FitLevel::TooBig => format!(
            "Needs more memory than your computer's {ram_gb} GB, so it wouldn't run well here."
        ),
    };
    // Only for models that already fit comfortably — DiskSlow is the opposite
    // of fast, so it must never get the "surprisingly fast" bonus line.
    if spec.moe && fit > FitLevel::DiskSlow {
        why.push_str(" Its efficient design also makes it surprisingly fast for its size.");
    }

    (fit, why)
}

/// Whether `spec`'s active parameters (the part of a MoE model llama.cpp must
/// actually keep resident while the rest streams from disk) fit `budget` —
/// used only to pick the gentler of `fit_for`'s two `DiskSlow` explanations,
/// not to gate `DiskSlow` itself (the toggle alone decides eligibility now;
/// see the module docs). Always `false` for dense models and for MoE models
/// without a known active size — there's nothing to base the gentler
/// promise on, so they get the starker one instead. `ModelSpec::active_fraction`
/// guards the params_b division: every catalog entry has a real parameter
/// count today, but nothing stops a future data error, so this must never
/// silently misclassify via a `0.0 / 0.0` or divide-by-zero rather than
/// plainly falling back to the starker copy.
fn resident_set_fits(spec: &crate::types::ModelSpec, budget: f64) -> bool {
    spec.active_fraction()
        .is_some_and(|fraction| memory_estimate(spec, fraction as f64) as f64 <= budget)
}

/// Estimated memory the model needs at `resident_fraction` of its full size —
/// the shared shape behind both [`working_set_bytes`] (fraction `1.10`, all
/// weights resident) and [`resident_set_fits`] (fraction = active-parameter
/// share, MoE disk streaming): weights at that fraction, plus KV cache, plus
/// runtime overhead.
fn memory_estimate(spec: &ModelSpec, resident_fraction: f64) -> u64 {
    (spec.total_size_bytes() as f64 * resident_fraction) as u64
        + kv_cache_bytes(spec.params_b)
        + 700 * MIB
}

/// One visible catalog entry, ready to rank.
struct Entry<'a> {
    spec: &'a ModelSpec,
    fit: FitLevel,
    why: String,
    /// 0-100 on the saturating "fast enough" scale, see [`crate::speed`].
    speed_score: f64,
}

/// Recommendation v2's composite for an entry (0-100): task fit 45%, quality
/// 25%, speed 20%, fit comfort 10%. `quality_score` is already
/// quant-adjusted at catalog load — this must never multiply by
/// `quant_quality` again (see `docs/design/CATALOG_V2.md` §5.5).
fn composite_score(entry: &Entry<'_>, profile: &UseCaseProfile) -> f64 {
    let task_fit = if profile.tasks.is_empty() {
        0.0
    } else {
        let sum: u32 = profile
            .tasks
            .iter()
            .map(|task| u32::from(*entry.spec.task_scores.get(task).unwrap_or(&0)))
            .sum();
        sum as f64 / profile.tasks.len() as f64
    };
    let comfort = match entry.fit {
        FitLevel::Perfect => 100.0,
        FitLevel::Good => 60.0,
        FitLevel::Tight => 30.0,
        FitLevel::DiskSlow | FitLevel::TooBig => 0.0,
    };
    TASK_FIT_WEIGHT * task_fit
        + QUALITY_WEIGHT * f64::from(entry.spec.quality_score)
        + SPEED_WEIGHT * entry.speed_score
        + FIT_COMFORT_WEIGHT * comfort
}

/// Preference order for two candidate indices: `Greater` when `a` is the
/// better pick. Under a use-case profile: composite desc, then the #189
/// tie-breaks — higher `quantQuality`, the group's default variant, smaller
/// download. On the legacy path: the v1 score (quality desc) with the same
/// #189 tie-breaks after it.
fn preference(entries: &[Entry<'_>], a: usize, b: usize, profile: &UseCaseProfile) -> Ordering {
    let (ea, eb) = (&entries[a], &entries[b]);
    if profile.is_active() {
        composite_score(ea, profile)
            .total_cmp(&composite_score(eb, profile))
            .then(ea.spec.quant_quality.cmp(&eb.spec.quant_quality))
            .then(ea.spec.is_default_variant.cmp(&eb.spec.is_default_variant))
            .then(eb.spec.total_size_bytes().cmp(&ea.spec.total_size_bytes()))
    } else {
        ea.spec
            .quality_score
            .cmp(&eb.spec.quality_score)
            .then(ea.spec.quant_quality.cmp(&eb.spec.quant_quality))
            .then(ea.spec.is_default_variant.cmp(&eb.spec.is_default_variant))
            .then(eb.spec.total_size_bytes().cmp(&ea.spec.total_size_bytes()))
    }
}

/// The primary pick's order: on the legacy path a Perfect fit gets the +8
/// head start (today's rule); under a profile the composite already carries
/// fit comfort, so it is just [`preference`].
fn primary_preference(
    entries: &[Entry<'_>],
    a: usize,
    b: usize,
    profile: &UseCaseProfile,
) -> Ordering {
    if profile.is_active() {
        composite_score(&entries[a], profile)
            .total_cmp(&composite_score(&entries[b], profile))
            .then(
                entries[a]
                    .spec
                    .quant_quality
                    .cmp(&entries[b].spec.quant_quality),
            )
            .then(
                entries[a]
                    .spec
                    .is_default_variant
                    .cmp(&entries[b].spec.is_default_variant),
            )
            .then(
                entries[b]
                    .spec
                    .total_size_bytes()
                    .cmp(&entries[a].spec.total_size_bytes()),
            )
    } else {
        let score = |i: usize| {
            i32::from(entries[i].spec.quality_score)
                + if entries[i].fit == FitLevel::Perfect {
                    PERFECT_FIT_BONUS
                } else {
                    0
                }
        };
        score(a)
            .cmp(&score(b))
            .then(
                entries[a]
                    .spec
                    .quant_quality
                    .cmp(&entries[b].spec.quant_quality),
            )
            .then(
                entries[a]
                    .spec
                    .is_default_variant
                    .cmp(&entries[b].spec.is_default_variant),
            )
            .then(
                entries[b]
                    .spec
                    .total_size_bytes()
                    .cmp(&entries[a].spec.total_size_bytes()),
            )
    }
}

/// Plain-English names for the use-case chips, used in the recommendation's
/// `why`/`reasons` bullets. Deliberately no jargon.
fn task_phrase(tasks: &[TaskType]) -> String {
    let mut names: Vec<&str> = Vec::new();
    for task in tasks {
        let name = match task {
            TaskType::General => "everyday questions",
            TaskType::Coding => "coding and technical work",
            TaskType::Writing => "writing and editing",
            TaskType::MathScience => "study, maths and science",
            TaskType::Agentic => "research and agents",
        };
        if !names.contains(&name) {
            names.push(name);
        }
    }
    match names.as_slice() {
        [] => String::new(),
        [only] => (*only).to_string(),
        [rest @ .., last] => format!("{} and {last}", rest.join(", ")),
    }
}

/// Rank every visible catalog model group for this machine and pick the
/// winner.
///
/// **With an active [`UseCaseProfile`]** (recommendation v2): each group's
/// variant is chosen by the #189 rule — disk gate, then `fit >= Good`
/// (falling back to `Tight` only when nothing is `Good`), highest
/// [`composite_score`], then the #189 tie-breaks — and never a `DiskSlow` or
/// `TooBig` auto-pick. Group winners then compete on the same composite. An
/// "understanding images" profile gates the winner pool on
/// [`ModelSpec::vision`] (a need, not a task score) whenever some eligible
/// pick can read images.
///
/// **With an empty profile** (skipped onboarding, pre-existing installs):
/// the v1 score formula — highest `quality_score` (+8 for a Perfect fit) —
/// followed by the same #189 tie-breaks, so nothing visibly changes for those
/// users beyond the group-deduped list and a tie going to the curated default
/// rather than the smaller file.
///
/// `ranked` always carries **one entry per model group** (the group's picked
/// variant, or its least-bad member for a group nothing fits), so consumers
/// like onboarding's "pick a different one" and `triage.ts` never show the
/// same model twice. `disk_offload` is the user's "run huge models from
/// disk" Settings toggle — see [`fit_for`] and [`FitLevel::DiskSlow`].
pub fn recommend(
    catalog: &Catalog,
    hw: &HardwareInfo,
    disk_offload: bool,
    profile: &UseCaseProfile,
) -> Recommendation {
    let use_profile = profile.is_active();
    let entries: Vec<Entry> = catalog
        .visible()
        .map(|spec| {
            let (fit, why) = fit_for(spec, hw, disk_offload);
            Entry {
                spec,
                fit,
                why,
                speed_score: speed::speed_score(spec, hw, fit),
            }
        })
        .collect();

    let fits_on_disk =
        |spec: &ModelSpec| spec.total_size_bytes() as f64 * 1.1 + GIB <= hw.free_disk_bytes as f64;

    // Group indices in first-seen (catalog) order — the default variant is
    // first per the flattening contract, which keeps group labels stable.
    let mut group_order: Vec<&str> = Vec::new();
    let mut groups: HashMap<&str, Vec<usize>> = HashMap::new();
    for (i, entry) in entries.iter().enumerate() {
        let key = entry.spec.group_key();
        groups
            .entry(key)
            .or_insert_with(|| {
                group_order.push(key);
                Vec::new()
            })
            .push(i);
    }

    let best_of = |candidates: &[usize]| {
        candidates
            .iter()
            .copied()
            .max_by(|&a, &b| preference(&entries, a, b, profile))
    };

    // One pick per group (disk + fit gates, then score + tie-breaks), and a
    // representative for every group so `ranked` stays complete and
    // group-deduped even when nothing fits.
    let mut winners: Vec<usize> = Vec::new();
    let mut representatives: Vec<usize> = Vec::new();
    for key in &group_order {
        let members = groups.get(key).expect("every group key is in the map");
        let good: Vec<usize> = members
            .iter()
            .copied()
            .filter(|&i| entries[i].fit >= FitLevel::Good && fits_on_disk(entries[i].spec))
            .collect();
        let tight: Vec<usize> = members
            .iter()
            .copied()
            .filter(|&i| entries[i].fit == FitLevel::Tight && fits_on_disk(entries[i].spec))
            .collect();
        let pick = best_of(&good).or_else(|| best_of(&tight));
        match pick {
            Some(i) => {
                winners.push(i);
                representatives.push(i);
            }
            None => {
                // No rung is eligible: keep the group visible in `ranked`
                // (sorted into the tail by fit) rather than dropping it.
                let rep = members
                    .iter()
                    .copied()
                    .max_by(|&a, &b| {
                        entries[a]
                            .fit
                            .cmp(&entries[b].fit)
                            .then(preference(&entries, a, b, profile))
                    })
                    .expect("a catalog group has at least one variant");
                representatives.push(rep);
            }
        }
    }

    let vision_gate = |pool: Vec<usize>| -> Vec<usize> {
        if use_profile && profile.images {
            let vision: Vec<usize> = pool
                .iter()
                .copied()
                .filter(|&i| entries[i].spec.vision)
                .collect();
            if !vision.is_empty() {
                return vision;
            }
        }
        pool
    };

    let mut pool: Vec<usize> = winners
        .iter()
        .copied()
        .filter(|&i| entries[i].fit >= FitLevel::Good)
        .collect();
    if pool.is_empty() {
        pool = winners
            .iter()
            .copied()
            .filter(|&i| entries[i].fit == FitLevel::Tight)
            .collect();
    }
    let pool = vision_gate(pool);
    let primary = pool
        .iter()
        .copied()
        .max_by(|&a, &b| primary_preference(&entries, a, b, profile))
        .or_else(|| {
            // Last resort so `primary_model_id` is effectively always Some —
            // but never an opt-in tier like DiskSlow (see
            // `is_auto_recommendable`).
            let candidates: Vec<usize> = entries
                .iter()
                .enumerate()
                .filter(|(_, entry)| entry.fit.is_auto_recommendable())
                .map(|(i, _)| i)
                .collect();
            vision_gate(candidates)
                .iter()
                .copied()
                .min_by_key(|&i| entries[i].spec.total_size_bytes())
        });

    let trade = primary.and_then(|i| {
        if !use_profile {
            return None;
        }
        let members = groups.get(entries[i].spec.group_key())?;
        if members.len() < 2 {
            return None;
        }
        let default = members
            .iter()
            .copied()
            .find(|&m| entries[m].spec.is_default_variant)
            .unwrap_or(members[0]);
        Some(RecommendedTrade {
            quant: entries[i].spec.quant.clone(),
            quant_quality: entries[i].spec.quant_quality,
            lighter_than_default: entries[i].spec.total_size_bytes()
                < entries[default].spec.total_size_bytes(),
        })
    });

    let headline = match primary {
        Some(i) if entries[i].fit >= FitLevel::Good => {
            "Great news! Your computer can run a really capable AI model.".to_string()
        }
        Some(i) if entries[i].fit == FitLevel::Tight => {
            "Your computer can run a capable AI model, but it needs most of your memory while it works."
                .to_string()
        }
        Some(_) => {
            "Your computer can run a small AI model, great for quick questions and writing help."
                .to_string()
        }
        None => "We couldn't find a model for this computer.".to_string(),
    };

    let reasons = primary
        .map(|i| reasons_for(entries[i].spec, entries[i].fit, hw, profile, trade.as_ref()))
        .unwrap_or_default();

    representatives.sort_by(|&a, &b| {
        entries[b]
            .fit
            .cmp(&entries[a].fit)
            .then(preference(&entries, a, b, profile).reverse())
    });

    Recommendation {
        primary_model_id: primary.map(|i| entries[i].spec.id.clone()),
        headline,
        reasons,
        ranked: representatives
            .iter()
            .map(|&i| RankedModel {
                model_id: entries[i].spec.id.clone(),
                fit: entries[i].fit,
                why: ranked_why(&entries[i], profile, primary == Some(i), trade.as_ref()),
            })
            .collect(),
        primary_trade: trade,
    }
}

/// The `why` line for a ranked entry: the fit explanation plus, when the user
/// has a profile, the plain-language task reason — and, for the primary pick,
/// the quality/size trade it made.
fn ranked_why(
    entry: &Entry<'_>,
    profile: &UseCaseProfile,
    is_primary: bool,
    trade: Option<&RecommendedTrade>,
) -> String {
    let mut why = entry.why.clone();
    if !profile.tasks.is_empty() {
        why.push_str(&format!(
            " It's a strong match for {}.",
            task_phrase(&profile.tasks)
        ));
    }
    if profile.images && entry.spec.vision {
        why.push_str(" It can also understand images, which you said you'd use.");
    }
    if is_primary {
        if let Some(trade) = trade {
            if trade.lighter_than_default {
                why.push_str(
                    " It's the lighter version of this model: a little less detail, but it leaves more room for your other apps.",
                );
            } else {
                why.push_str(" It's the full-quality version of this model.");
            }
        }
    }
    why
}

/// Plain-English bullets explaining the benefit of the chosen model.
fn reasons_for(
    spec: &ModelSpec,
    fit: FitLevel,
    hw: &HardwareInfo,
    profile: &UseCaseProfile,
    trade: Option<&RecommendedTrade>,
) -> Vec<String> {
    let ram_gb = friendly_ram_gb(hw.total_ram_bytes);
    let room = match fit {
        FitLevel::Perfect => "with plenty of room left for your other apps",
        FitLevel::Good => "with room to spare for your other apps",
        _ => "though closing other apps while you chat will help",
    };
    let mut reasons = vec![
        format!(
            "Your computer's {ram_gb} GB of memory is enough to run {} smoothly, {room}.",
            spec.name
        ),
        if hw.has_metal {
            format!(
                "It runs fast on your {} chip, which is built for this kind of AI.",
                hw.chip
            )
        } else {
            "It runs on your processor. Answers may take a little longer, but everything still works."
                .to_string()
        },
        format!(
            "The download is about {}, ready in a few minutes on a typical connection.",
            friendly_size(spec.total_size_bytes())
        ),
    ];
    if !profile.tasks.is_empty() {
        reasons.push(format!(
            "You said you'd use OpenPal for {}. This model is one of the best matches for that on your computer.",
            task_phrase(&profile.tasks)
        ));
    }
    if profile.images && spec.vision {
        reasons.push("It can also understand images, which you said you'd use.".to_string());
    }
    if let Some(trade) = trade {
        reasons.push(if trade.lighter_than_default {
            "It's the lighter version of this model: a little less detail, but it leaves more room for your other apps."
                .to_string()
        } else {
            "It's the full-quality version of this model.".to_string()
        });
    }
    if spec.moe {
        reasons.push(
            "Its clever, efficient design makes it surprisingly fast for its size.".to_string(),
        );
    }
    reasons
}

/// Estimated memory the model needs while running, per the module docs.
fn working_set_bytes(spec: &ModelSpec) -> u64 {
    memory_estimate(spec, 1.10)
}

/// KV-cache estimate at our default 8k context: a params-based step function.
fn kv_cache_bytes(params_b: f32) -> u64 {
    if params_b < 5.0 {
        400 * MIB
    } else if params_b < 15.0 {
        800 * MIB
    } else if params_b < 40.0 {
        1228 * MIB // ~1.2 GB
    } else {
        1536 * MIB // 1.5 GB
    }
}

/// Memory size for display: whole gigabytes ("16").
fn friendly_ram_gb(bytes: u64) -> u64 {
    (bytes as f64 / GIB).round().max(1.0) as u64
}

/// Download size for display: "about 2.5 GB" granularity.
fn friendly_size(bytes: u64) -> String {
    let gb = bytes as f64 / GIB;
    if gb >= 10.0 {
        format!("{} GB", gb.round() as u64)
    } else if gb >= 1.0 {
        let half = (gb * 2.0).round() / 2.0;
        if half.fract() == 0.0 {
            format!("{} GB", half as u64)
        } else {
            format!("{half:.1} GB")
        }
    } else {
        format!("{} MB", (bytes / MIB).max(1))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn use_cases(tasks: &[TaskType]) -> UseCaseProfile {
        UseCaseProfile {
            tasks: tasks.to_vec(),
            images: false,
        }
    }

    fn gib(n: u64) -> u64 {
        n * 1024 * 1024 * 1024
    }

    fn ranked_for_group<'a>(
        catalog: &Catalog,
        rec: &'a Recommendation,
        group_key: &str,
    ) -> &'a RankedModel {
        rec.ranked
            .iter()
            .find(|row| {
                catalog
                    .get(&row.model_id)
                    .is_some_and(|spec| spec.group_key() == group_key)
            })
            .unwrap_or_else(|| panic!("group {group_key} must appear in ranked"))
    }

    fn hw(total_ram_bytes: u64) -> HardwareInfo {
        HardwareInfo {
            chip: "Apple M4".to_string(),
            is_apple_silicon: true,
            total_ram_bytes,
            available_ram_bytes: total_ram_bytes / 2,
            cpu_cores: 10,
            has_metal: true,
            free_disk_bytes: 500_000_000_000,
            os_version: "macOS 26.5".to_string(),
            gpu_name: None,
            gpu_vram_bytes: None,
        }
    }

    #[test]
    fn sixteen_gb_machine_gets_a_mid_size_model() {
        let catalog = Catalog::load();
        // Real value reported by 16 GB Apple hardware (16 GiB), not 16e9:
        // gemma-4-12b rates "Good" here, but the Perfect-fit bonus keeps the
        // roomier qwen3-8b as the kinder default.
        let rec = recommend(
            &catalog,
            &hw(17_179_869_184),
            false,
            &UseCaseProfile::default(),
        );
        assert_eq!(rec.primary_model_id.as_deref(), Some("qwen3-8b"));

        let primary = rec
            .ranked
            .iter()
            .find(|r| Some(r.model_id.as_str()) == rec.primary_model_id.as_deref())
            .expect("primary appears in ranked");
        assert!(
            primary.fit >= FitLevel::Good,
            "primary must never be TooBig or Tight here"
        );
    }

    #[test]
    fn eight_gb_machine_gets_a_small_model() {
        let catalog = Catalog::load();
        let rec = recommend(
            &catalog,
            &hw(8_589_934_592),
            false,
            &UseCaseProfile::default(),
        ); // 8 GiB
        assert_eq!(
            rec.primary_model_id.as_deref(),
            Some("qwen3-4b-instruct-2507")
        );

        let primary = rec
            .ranked
            .iter()
            .find(|r| Some(r.model_id.as_str()) == rec.primary_model_id.as_deref())
            .unwrap();
        assert_ne!(primary.fit, FitLevel::TooBig);
    }

    /// qwen4-35b-a3b's engram shard makes Unsloth's "runs on 24 GB" guidance
    /// wrong for OpenPal, which counts the whole file. The docs publish our
    /// own estimate instead: the default is Good only at >=64 GiB, and at
    /// 48 GiB only the lighter rung is Tight rather than TooBig.
    #[test]
    fn qwen4_needs_64_gib_for_a_good_fit() {
        let catalog = Catalog::load();
        let default = catalog
            .get("qwen4-35b-a3b")
            .expect("qwen4-35b-a3b is a catalog entry");
        let lighter = catalog
            .get("qwen4-35b-a3b-ud-q3-k-xl")
            .expect("the lighter qwen4 rung is in the catalog");

        assert_eq!(
            fit_for(default, &hw(64 * 1024 * 1024 * 1024), false).0,
            FitLevel::Good
        );
        assert_eq!(
            fit_for(default, &hw(48 * 1024 * 1024 * 1024), false).0,
            FitLevel::TooBig
        );
        assert_eq!(
            fit_for(lighter, &hw(48 * 1024 * 1024 * 1024), false).0,
            FitLevel::Tight
        );
    }

    #[test]
    fn ranked_is_best_first_complete_and_group_deduped() {
        let catalog = Catalog::load();
        let profiles = [
            UseCaseProfile::default(),
            UseCaseProfile {
                tasks: vec![TaskType::Writing],
                images: false,
            },
        ];
        let groups: std::collections::HashSet<&str> =
            catalog.visible().map(|s| s.group_key()).collect();
        for profile in &profiles {
            let rec = recommend(&catalog, &hw(16_000_000_000), false, profile);
            assert_eq!(
                rec.ranked.len(),
                groups.len(),
                "ranked carries one entry per model group"
            );
            let mut seen = std::collections::HashSet::new();
            for ranked in &rec.ranked {
                let spec = catalog.get(&ranked.model_id).expect("ranked ids exist");
                assert!(!spec.hidden, "{} is hidden and must not be ranked", spec.id);
                assert!(
                    seen.insert(spec.group_key().to_string()),
                    "group {} is listed twice",
                    spec.group_key()
                );
            }
            for pair in rec.ranked.windows(2) {
                assert!(
                    pair[0].fit >= pair[1].fit,
                    "ranked must be sorted by fit, best first"
                );
            }
        }
    }

    #[test]
    fn all_user_facing_copy_is_present() {
        let catalog = Catalog::load();
        for total in [
            4_000_000_000u64,
            8_000_000_000,
            16_000_000_000,
            64_000_000_000,
        ] {
            let rec = recommend(&catalog, &hw(total), false, &UseCaseProfile::default());
            assert!(rec.primary_model_id.is_some());
            assert!(!rec.headline.is_empty());
            assert!(!rec.reasons.is_empty());
            assert!(rec.reasons.iter().all(|r| !r.is_empty()));
            assert!(rec.ranked.iter().all(|r| !r.why.is_empty()));
        }
    }

    #[test]
    fn tiny_machine_still_gets_a_recommendation() {
        let catalog = Catalog::load();
        let rec = recommend(
            &catalog,
            &hw(3_000_000_000),
            false,
            &UseCaseProfile::default(),
        );
        // Nothing fits, so the smallest visible model is the last resort.
        assert_eq!(rec.primary_model_id.as_deref(), Some("llama-3.2-1b"));
    }

    #[test]
    fn moe_models_mention_their_speed() {
        let catalog = Catalog::load();
        let moe = catalog.get("gpt-oss-20b").unwrap();
        let (fit, why) = fit_for(moe, &hw(64_000_000_000), false);
        assert!(fit > FitLevel::TooBig);
        assert!(why.contains("surprisingly fast for its size"));
    }

    /// A synthetic 200B-param MoE model, 80GB on disk. `active_params_b`
    /// controls how small its resident set is — callers tune it per test.
    fn synthetic_moe(active_params_b: Option<f32>) -> ModelSpec {
        ModelSpec {
            id: "test-moe".to_string(),
            name: "Test MoE".to_string(),
            family: "Test".to_string(),
            publisher: "Test".to_string(),
            description: String::new(),
            strengths: vec![],
            url: String::new(),
            file_name: "test-moe.gguf".to_string(),
            size_bytes: 80_000_000_000,
            extra_shards: vec![],
            quant: "Q4_K_M".to_string(),
            sha256: None,
            params_b: 200.0,
            moe: true,
            active_params_b,
            context_max: 8192,
            quality_score: 50,
            license: "Apache 2.0".to_string(),
            extra_args: vec![],
            hidden: false,
            curated: false,
            task_defaults: std::collections::HashMap::new(),
            task_defaults_thinking: std::collections::HashMap::new(),
            task_scores: std::collections::HashMap::new(),
            user_task_tags: vec![],
            source: crate::types::ModelSource::Catalog,
            local_path: None,
            vision: false,
            mmproj_url: None,
            mmproj_file_name: None,
            mmproj_size_bytes: None,
            mmproj_sha256: None,
            mtp: false,
            mtp_companion: None,
            group_id: None,
            is_default_variant: false,
            quant_quality: 100,
            capabilities: vec![],
            benchmarks: vec![],
            release_date: None,
            custom_metadata: None,
        }
    }

    #[test]
    fn disk_offload_off_keeps_oversized_moe_as_toobig() {
        // 8B active out of 200B total comfortably fits the resident-set rule —
        // but the toggle is off, so this must still be TooBig, unchanged from
        // pre-disk-offload behavior.
        let spec = synthetic_moe(Some(8.0));
        let (fit, why) = fit_for(&spec, &hw(16_000_000_000), false);
        assert_eq!(fit, FitLevel::TooBig);
        assert!(!why.contains("from disk"));
    }

    #[test]
    fn disk_offload_on_classifies_fitting_resident_set_as_diskslow() {
        let spec = synthetic_moe(Some(8.0));
        let (fit, why) = fit_for(&spec, &hw(16_000_000_000), true);
        assert_eq!(fit, FitLevel::DiskSlow);
        assert!(why.contains("disk"));
        assert!(
            !why.contains("surprisingly fast"),
            "DiskSlow must never get the fast-MoE bonus line: {why}"
        );
    }

    #[test]
    fn disk_offload_helps_dense_models_too() {
        // The toggle alone decides DiskSlow eligibility now — "let the user
        // be the judge" — so a dense model reaches it just like MoE, but
        // with the starker explanation since it has no active-expert
        // shortcut to fall back on.
        let mut spec = synthetic_moe(Some(8.0));
        spec.moe = false; // otherwise identical, so only `moe` is under test
        let (fit, why) = fit_for(&spec, &hw(16_000_000_000), true);
        assert_eq!(fit, FitLevel::DiskSlow);
        assert!(
            why.contains("almost the whole file"),
            "expected the starker copy: {why}"
        );
    }

    #[test]
    fn disk_offload_still_helps_when_the_resident_set_also_exceeds_budget() {
        // 150B of the 200B total is "active" — nowhere near small enough to
        // keep resident even with disk streaming, but the toggle no longer
        // gates on that: it's still DiskSlow, just with the starker copy.
        let spec = synthetic_moe(Some(150.0));
        let (fit, why) = fit_for(&spec, &hw(16_000_000_000), true);
        assert_eq!(fit, FitLevel::DiskSlow);
        assert!(
            why.contains("almost the whole file"),
            "expected the starker copy: {why}"
        );
    }

    #[test]
    fn disk_offload_still_helps_without_a_known_active_size() {
        // moe:true but no active_params_b (today's user-added models): still
        // reaches DiskSlow once the toggle alone decides eligibility, with
        // the starker copy since there's nothing to base the gentler
        // "active experts fit" promise on.
        let spec = synthetic_moe(None);
        let (fit, why) = fit_for(&spec, &hw(16_000_000_000), true);
        assert_eq!(fit, FitLevel::DiskSlow);
        assert!(
            why.contains("almost the whole file"),
            "expected the starker copy: {why}"
        );
    }

    #[test]
    fn exceeds_ram_ignores_the_disk_offload_toggle() {
        // A model too big for RAM is too big for RAM whether or not the
        // toggle happens to be on — start_engine relies on this to keep
        // forcing -ngl 0 for an already-installed oversized model even after
        // the user flips the toggle off (or for a dense/custom model that
        // could never reach FitLevel::DiskSlow in the first place).
        let spec = synthetic_moe(Some(8.0));
        let machine = hw(16_000_000_000);
        let (fit_with_toggle_on, _) = fit_for(&spec, &machine, true);
        let (fit_with_toggle_off, _) = fit_for(&spec, &machine, false);
        assert_eq!(fit_with_toggle_on, FitLevel::DiskSlow);
        assert_eq!(fit_with_toggle_off, FitLevel::TooBig);
        // Both cases: the full model still doesn't fit in RAM.
        assert!(exceeds_ram(&spec, &machine));
    }

    #[test]
    fn exceeds_ram_is_false_for_a_model_that_fits() {
        let catalog = Catalog::load();
        let small = catalog.get("llama-3.2-1b").expect("test fixture exists");
        assert!(!exceeds_ram(small, &hw(64_000_000_000)));
    }

    #[test]
    fn exceeds_ram_stays_true_even_when_the_toggle_moves_a_dense_model_to_diskslow() {
        // A dense model can now reach FitLevel::DiskSlow with the toggle on
        // (the toggle alone decides eligibility) — but exceeds_ram is
        // deliberately independent of the toggle (see its own doc comment):
        // start_engine relies on it to keep forcing -ngl 0 for this model
        // regardless of Settings, so it must still flag it as unsafe for GPU
        // offload rather than reading "DiskSlow" as "safe".
        let mut spec = synthetic_moe(Some(8.0));
        spec.moe = false;
        let machine = hw(16_000_000_000);
        assert!(exceeds_ram(&spec, &machine));
        let (fit, _) = fit_for(&spec, &machine, true);
        assert_eq!(fit, FitLevel::DiskSlow);
    }

    #[test]
    fn disk_slow_is_never_the_primary_recommendation() {
        let catalog = Catalog::load();
        // Small enough that gpt-oss-20b's full working set doesn't fit, but
        // (once catalog.json carries its activeParamsB) its resident set does.
        let rec = recommend(
            &catalog,
            &hw(8_000_000_000),
            true,
            &UseCaseProfile::default(),
        );
        assert!(
            rec.ranked.iter().any(|r| r.fit == FitLevel::DiskSlow),
            "expected at least one DiskSlow entry at 8GB with disk offload on"
        );
        if let Some(primary_id) = &rec.primary_model_id {
            let primary_fit = rec
                .ranked
                .iter()
                .find(|r| &r.model_id == primary_id)
                .expect("primary appears in ranked")
                .fit;
            assert_ne!(
                primary_fit,
                FitLevel::DiskSlow,
                "DiskSlow must never be the primary pick"
            );
        }
    }

    /// The Phase 4 flagship: a real 42.68 GB single-file MoE catalog entry
    /// large enough to actually exercise DiskSlow end-to-end (unlike the
    /// synthetic fixtures above, or gpt-oss-20b/qwen3-30b-a3b, both of which
    /// fit normally on any machine this feature would plausibly target).
    #[test]
    fn glm_4_5_air_reaches_disk_slow_on_a_32gb_machine_but_not_without_the_toggle() {
        let catalog = Catalog::load();
        let spec = catalog
            .get("glm-4.5-air")
            .expect("catalog carries the disk-mode flagship");
        let machine = hw(32_000_000_000);

        let (fit_with_toggle, _) = fit_for(spec, &machine, true);
        let (fit_without_toggle, _) = fit_for(spec, &machine, false);
        assert_eq!(fit_with_toggle, FitLevel::DiskSlow);
        assert_eq!(fit_without_toggle, FitLevel::TooBig);

        // The safety behavior in start_engine (forcing -ngl 0) must still
        // trigger for this model even when the toggle is off — this is
        // exactly the case exceeds_ram exists to catch.
        assert!(exceeds_ram(spec, &machine));
    }

    /// Fit math must use the combined size across every shard, not shard 1
    /// alone — otherwise a split model could be misjudged as fitting RAM
    /// comfortably from its first (small) shard, and `start_engine` would
    /// then skip the `-ngl 0` safety recipe for a file that's actually far
    /// bigger than RAM once every shard is counted (llama.cpp issue #24510).
    #[test]
    fn fit_math_counts_every_shard_not_just_shard_one() {
        let mut spec = synthetic_moe(Some(8.0));
        spec.size_bytes = 10_000_000_000; // shard 1 alone: a comfortably small 10 GB
        spec.extra_shards = vec![
            crate::types::ModelShard {
                url: String::new(),
                file_name: "test-moe-00002-of-00003.gguf".to_string(),
                size_bytes: 35_000_000_000,
                sha256: None,
            },
            crate::types::ModelShard {
                url: String::new(),
                file_name: "test-moe-00003-of-00003.gguf".to_string(),
                size_bytes: 35_000_000_000,
                sha256: None,
            },
        ];
        // 80 GB total (matching the unsharded synthetic_moe fixture above) on
        // a 64 GB machine: shard 1 alone (10 GB) would rate Perfect; the true
        // 80 GB total does not fit in RAM at all.
        let machine = hw(64_000_000_000);
        assert!(
            exceeds_ram(&spec, &machine),
            "80 GB across 3 shards must not fit a 64 GB machine's budget"
        );

        let (fit, why) = fit_for(&spec, &machine, true);
        assert_eq!(
            fit,
            FitLevel::DiskSlow,
            "must reach DiskSlow via the resident-set rule, not Perfect/Good from shard 1 alone"
        );
        assert!(why.contains("disk"));
    }
    /// Recommendation v2's snapshot: at least two profiles per memory size,
    /// asserting the pick and its fit are sane and explainable. Numbers are
    /// the catalog's real entries and `speed.rs`'s M4 bandwidth (120 GB/s).
    #[test]
    fn profile_recommendations_are_sane_across_memory_and_use_cases() {
        let catalog = Catalog::load();
        let cases: &[(u64, &[TaskType], &str)] = &[
            (8, &[TaskType::General], "qwen3-4b-instruct-2507"),
            (8, &[TaskType::Writing], "gemma-3-4b"),
            (16, &[TaskType::General], "qwen3-8b"),
            (16, &[TaskType::Writing], "gemma-4-e4b"),
            (24, &[TaskType::General], "gpt-oss-20b"),
            (24, &[TaskType::Writing], "gemma-4-12b"),
            (32, &[TaskType::General], "qwen3.5-35b-a3b"),
            (32, &[TaskType::Agentic], "gpt-oss-20b"),
            (64, &[TaskType::General], "qwen4-35b-a3b"),
            (64, &[TaskType::Coding], "glm-4.7-flash"),
        ];
        for &(ram_gib, tasks, expected) in cases {
            let profile = use_cases(tasks);
            let rec = recommend(&catalog, &hw(gib(ram_gib)), false, &profile);
            assert_eq!(
                rec.primary_model_id.as_deref(),
                Some(expected),
                "{ram_gib} GiB, {tasks:?}"
            );
            let primary = rec
                .ranked
                .iter()
                .find(|row| Some(row.model_id.as_str()) == rec.primary_model_id.as_deref())
                .expect("primary appears in ranked");
            assert!(
                primary.fit >= FitLevel::Good,
                "{ram_gib} GiB: primary must never be Tight/TooBig here"
            );
            assert!(primary.why.contains("strong match for"));
            assert!(rec.reasons.iter().any(|reason| reason.contains("You said")));
        }
    }

    /// An "understanding images" profile gates the winner pool on vision
    /// whenever an eligible pick can read images — on 16 GB the legacy pick
    /// is the text-only qwen3-8b, the gated one is gemma-4-e4b.
    #[test]
    fn an_images_profile_picks_a_vision_model() {
        let catalog = Catalog::load();
        let images = UseCaseProfile {
            tasks: vec![],
            images: true,
        };
        let rec = recommend(&catalog, &hw(gib(16)), false, &images);
        let primary = catalog
            .get(rec.primary_model_id.as_deref().expect("a pick"))
            .expect("primary is a catalog entry");
        assert!(primary.vision, "{} cannot read images", primary.id);
        assert_eq!(rec.primary_model_id.as_deref(), Some("gemma-4-e4b"));
        assert!(rec
            .reasons
            .iter()
            .any(|reason| reason.contains("understand images")));
    }

    /// The #189 ladder rule in practice: gemma-4-e2b's Q8_0 rung is a
    /// non-default variant that wins its group on a 16 GB machine, while the
    /// group's default stays the curated "start here" file.
    #[test]
    fn a_group_can_pick_a_non_default_rung() {
        let catalog = Catalog::load();
        let rec = recommend(
            &catalog,
            &hw(gib(16)),
            false,
            &use_cases(&[TaskType::General]),
        );
        let row = ranked_for_group(&catalog, &rec, "gemma-4-e2b");
        assert_eq!(row.model_id, "gemma-4-e2b-q8-0");
        assert!(!catalog.get(&row.model_id).unwrap().is_default_variant);
    }

    /// 48 GiB leaves qwen4 only Tight rungs, so its group falls back to the
    /// lighter one — but the global pick still comes from a group that is
    /// genuinely Good.
    #[test]
    fn a_group_with_only_tight_rungs_falls_back_without_going_primary() {
        let catalog = Catalog::load();
        let rec = recommend(
            &catalog,
            &hw(gib(48)),
            false,
            &use_cases(&[TaskType::General]),
        );
        let row = ranked_for_group(&catalog, &rec, "qwen4-35b-a3b");
        assert_eq!(row.model_id, "qwen4-35b-a3b-ud-q3-k-xl");
        assert_eq!(row.fit, FitLevel::Tight);
        let primary = rec
            .ranked
            .iter()
            .find(|r| Some(r.model_id.as_str()) == rec.primary_model_id.as_deref())
            .unwrap();
        assert!(primary.fit >= FitLevel::Good);
    }

    /// A tight disk can push a group to a lighter rung than its default; the
    /// structured trade tells the UI to say so, and the copy follows.
    #[test]
    fn a_disk_gate_can_push_the_pick_to_a_lighter_rung() {
        let catalog = Catalog::load();
        let mut machine = hw(gib(64));
        // Fits UD-Q3_K_XL (30.88 GB × 1.1 + 1 GB ≈ 35.0 GB) but not the
        // default UD-Q4_K_M (≈ 39.8 GB).
        machine.free_disk_bytes = 36_000_000_000;
        let rec = recommend(&catalog, &machine, false, &use_cases(&[TaskType::General]));
        assert_eq!(
            rec.primary_model_id.as_deref(),
            Some("qwen4-35b-a3b-ud-q3-k-xl")
        );
        let trade = rec.primary_trade.as_ref().expect("laddered pick");
        assert!(trade.lighter_than_default);
        assert_eq!(trade.quant, "UD-Q3_K_XL");
        assert_eq!(trade.quant_quality, 96);
        assert!(rec
            .reasons
            .iter()
            .any(|reason| reason.contains("lighter version")));
    }

    /// `composite_score` reads the flattened `quality_score` only. Two
    /// identical entries that differ solely in `quant_quality` must score the
    /// same — applying the index a second time is exactly the double-count
    /// #190/#192 forbid.
    #[test]
    fn composite_never_reapplies_quant_quality() {
        let catalog = Catalog::load();
        let spec = catalog
            .get("qwen4-35b-a3b")
            .expect("qwen4 is a catalog entry");
        let mut same = spec.clone();
        same.quant_quality = 40;
        let profile = use_cases(&[TaskType::Coding]);
        let a = Entry {
            spec,
            fit: FitLevel::Good,
            why: String::new(),
            speed_score: 100.0,
        };
        let b = Entry {
            spec: &same,
            fit: FitLevel::Good,
            why: String::new(),
            speed_score: 100.0,
        };
        assert_eq!(composite_score(&a, &profile), composite_score(&b, &profile));
    }

    /// Even on the legacy (empty-profile) path, a tie in the v1 score follows
    /// the #189 order: higher `quantQuality`, then the default variant, then
    /// the smaller download.
    #[test]
    fn legacy_ties_follow_the_189_order() {
        let catalog = Catalog::load();
        let default = catalog.get("gemma-4-e2b").expect("default variant");
        let higher = catalog.get("gemma-4-e2b-q8-0").expect("Q8 rung");
        let mut q4 = default.clone();
        q4.quality_score = 60;
        let mut q8 = higher.clone();
        q8.quality_score = 60;
        let legacy = UseCaseProfile::default();

        let entries = [
            Entry {
                spec: &q8,
                fit: FitLevel::Perfect,
                why: String::new(),
                speed_score: 0.0,
            },
            Entry {
                spec: &q4,
                fit: FitLevel::Perfect,
                why: String::new(),
                speed_score: 0.0,
            },
        ];
        // Higher quantQuality beats the default variant despite being larger.
        assert_eq!(preference(&entries, 0, 1, &legacy), Ordering::Greater);

        // Equal quantQuality: the curated default wins over the smaller file.
        q4.quant_quality = 100;
        assert!(q4.is_default_variant);
        let entries = [
            Entry {
                spec: &q8,
                fit: FitLevel::Perfect,
                why: String::new(),
                speed_score: 0.0,
            },
            Entry {
                spec: &q4,
                fit: FitLevel::Perfect,
                why: String::new(),
                speed_score: 0.0,
            },
        ];
        assert_eq!(preference(&entries, 1, 0, &legacy), Ordering::Greater);

        // Equal quantQuality and neither is the default: smaller download wins.
        let mut q8_not_default = q8.clone();
        q8_not_default.is_default_variant = false;
        let mut q4_not_default = q4.clone();
        q4_not_default.is_default_variant = false;
        let entries = [
            Entry {
                spec: &q8_not_default,
                fit: FitLevel::Perfect,
                why: String::new(),
                speed_score: 0.0,
            },
            Entry {
                spec: &q4_not_default,
                fit: FitLevel::Perfect,
                why: String::new(),
                speed_score: 0.0,
            },
        ];
        assert_eq!(preference(&entries, 1, 0, &legacy), Ordering::Greater);
    }

    /// User-declared tags are a custom-model field; the catalog must never
    /// carry one, so recommendation's official download pick cannot be
    /// steered by them.
    #[test]
    fn user_task_tags_never_reach_the_catalog_or_its_pick() {
        let catalog = Catalog::load();
        assert!(catalog
            .all()
            .iter()
            .all(|spec| spec.user_task_tags.is_empty()));
        let rec = recommend(
            &catalog,
            &hw(gib(16)),
            false,
            &use_cases(&[TaskType::Writing, TaskType::Coding]),
        );
        assert!(rec
            .ranked
            .iter()
            .all(|row| catalog.get(&row.model_id).is_some()));
    }
}
