//! Resident-model speed estimate, in tokens/sec — what recommendation v2
//! (`crate::selection::recommend`) uses for its 20% speed term.
//!
//! Token generation at batch size 1 is memory-bandwidth-bound: producing one
//! token reads every active weight once, so tok/s ≈ bandwidth / active
//! bytes. This is the Rust sibling of `ui/src/lib/speedEstimate.ts`, which
//! needs the same number in the webview for the Models page's speed column
//! and the Hugging Face quant picker. Keep the two in sync: the chip table,
//! the active-bytes rule, the Tight derating constants and
//! [`FAST_ENOUGH_TOKENS_PER_SEC`] are mirrored there, and
//! `docs/design/SPEED_ESTIMATE_ACCURACY.md` has the full calibration story.
//!
//! Regimes, mirroring the TypeScript helper exactly:
//! - `Perfect` / `Good` — weights are resident; the naive bandwidth number
//!   is the estimate.
//! - `Tight` — resident but crowded: derate continuously as the footprint
//!   approaches the RAM budget, reusing `disk_speed.rs`'s own calibrated
//!   shortfall ceiling.
//! - `DiskSlow` / `TooBig` — `0`, because every caller already hides its
//!   speed line there and a real estimate for that regime belongs to
//!   `disk_speed.rs`'s disk probe.
//!
//! Deliberately coarse: real throughput also depends on quantization kernel,
//! context length and the routing pattern. This exists to compare models on
//! one machine, not to promise a number.

use crate::types::{FitLevel, HardwareInfo, ModelSpec};

/// Apple publishes decimal (SI) GB/s — M1's 68.25 GB/s is LPDDR4X-4266
/// (decimal) × a 128-bit bus — so converting with binary GiB would inflate
/// every estimate by ~7.4%.
const GB: f64 = 1_000_000_000.0;

/// Coarse unified-memory bandwidth per Apple Silicon chip, in GB/s. Matched
/// by substring, most-specific first, so "M4 Max" is checked before "M4".
/// Mirrors `APPLE_BANDWIDTH_GBPS` in `ui/src/lib/speedEstimate.ts`.
const APPLE_BANDWIDTH_GBPS: [(&str, f64); 15] = [
    ("M1 Ultra", 800.0),
    ("M2 Ultra", 800.0),
    ("M3 Ultra", 819.0),
    ("M1 Max", 400.0),
    ("M2 Max", 400.0),
    ("M3 Max", 400.0),
    ("M4 Max", 546.0),
    ("M1 Pro", 200.0),
    ("M2 Pro", 200.0),
    ("M3 Pro", 150.0),
    ("M4 Pro", 273.0),
    ("M1", 68.25),
    ("M2", 100.0),
    ("M3", 100.0),
    ("M4", 120.0),
];

/// Unknown Apple Silicon (a future chip this table hasn't learnt yet): a
/// mid-range guess rather than refusing to estimate at all.
const UNKNOWN_APPLE_BANDWIDTH_GBPS: f64 = 100.0;
/// Conservative discrete/integrated GPU guess when the exact card is unknown.
const GENERIC_GPU_BANDWIDTH_GBPS: f64 = 300.0;
/// Conservative CPU-only generation bandwidth.
const CPU_BANDWIDTH_GBPS: f64 = 40.0;

/// Share of total RAM assumed cacheable for a resident model's weight pages.
/// Mirrors `crate::selection::RAM_BUDGET_FRACTION`, the same number the Tight
/// tier was computed from, so the miss rate below cannot drift out of step
/// with the tier in hand.
const RAM_CACHEABLE_FRACTION: f64 = 0.70;

/// How much slower generation gets as a resident-but-Tight model's footprint
/// approaches the cacheable RAM budget. Mirrors
/// `crate::disk_speed::MEASURED_SHORTFALL_FACTOR` and
/// `ui/src/lib/speedEstimate.ts::RESIDENCY_SHORTFALL_FACTOR`; reused rather
/// than fitted independently because it already bounds the same continuum
/// from mild residency pressure through full disk streaming.
const RESIDENCY_SHORTFALL_FACTOR: f64 = 6.0;

/// Tokens/sec at (and above) which the recommendation's speed term is
/// saturated at 100. A beginner does not benefit from "120 tok/s" beating
/// "25 tok/s"; anything comfortably faster than reading speed is simply
/// "fast enough". Without this ceiling the fastest tiny model would collect
/// the full 20 points on every machine and could outrank a much more capable
/// one that still fits well (see `recommend`'s tests). Keep in sync with
/// `ui/src/lib/speedEstimate.ts::FAST_ENOUGH_TOKENS_PER_SEC`.
const FAST_ENOUGH_TOKENS_PER_SEC: f64 = 20.0;

fn apple_bandwidth_bytes_per_sec(chip: &str) -> f64 {
    for (name, gbps) in APPLE_BANDWIDTH_GBPS {
        if chip.contains(name) {
            return gbps * GB;
        }
    }
    UNKNOWN_APPLE_BANDWIDTH_GBPS * GB
}

fn bandwidth_bytes_per_sec(hw: &HardwareInfo) -> f64 {
    if hw.is_apple_silicon && hw.has_metal {
        return apple_bandwidth_bytes_per_sec(&hw.chip);
    }
    if hw.has_metal || hw.gpu_vram_bytes.is_some() {
        return GENERIC_GPU_BANDWIDTH_GBPS * GB;
    }
    CPU_BANDWIDTH_GBPS * GB
}

/// Weight bytes actually touched to produce one token: the active-parameter
/// share for MoE models (only the routed experts are read), the full weights
/// for dense ones. Uses [`ModelSpec::active_fraction`], the same guard
/// `disk_speed.rs` and `selection.rs` use, so a NaN parameter count can never
/// masquerade as a tiny active set.
fn active_weight_bytes(spec: &ModelSpec) -> f64 {
    let total = spec.total_size_bytes() as f64;
    let fraction = spec.active_fraction().unwrap_or(1.0) as f64;
    total * fraction
}

/// Fraction of `total_bytes` expected to page out of the cacheable RAM
/// budget — 0 well below the budget, rising toward 1 as it is approached.
fn residency_miss_rate(total_bytes: f64, hw: &HardwareInfo) -> f64 {
    if total_bytes <= 0.0 {
        return 0.0;
    }
    let cacheable = hw.total_ram_bytes as f64 * RAM_CACHEABLE_FRACTION;
    (1.0 - cacheable / total_bytes).clamp(0.0, 1.0)
}

/// Rough tokens/sec estimate for running `spec` on `hw`, given the fit
/// already computed by [`crate::selection::fit_for`]. `0` when the spec
/// carries no size, or when the regime is `DiskSlow`/`TooBig`.
pub fn estimate_tokens_per_sec(spec: &ModelSpec, hw: &HardwareInfo, fit: FitLevel) -> f64 {
    if matches!(fit, FitLevel::DiskSlow | FitLevel::TooBig) {
        return 0.0;
    }
    let bytes = active_weight_bytes(spec);
    if bytes <= 0.0 {
        return 0.0;
    }
    let naive = bandwidth_bytes_per_sec(hw) / bytes;
    if fit == FitLevel::Tight {
        let miss_rate = residency_miss_rate(spec.total_size_bytes() as f64, hw);
        let derate = 1.0 + miss_rate * (RESIDENCY_SHORTFALL_FACTOR - 1.0);
        return naive / derate;
    }
    naive
}

/// The recommendation's speed term: [`estimate_tokens_per_sec`] on a
/// saturating "fast enough" scale, 0-100. Saturated at
/// [`FAST_ENOUGH_TOKENS_PER_SEC`] so a tiny model's raw throughput cannot
/// dominate a much better one that is still comfortably fast.
pub fn speed_score(spec: &ModelSpec, hw: &HardwareInfo, fit: FitLevel) -> f64 {
    let tps = estimate_tokens_per_sec(spec, hw, fit);
    if tps <= 0.0 {
        return 0.0;
    }
    (tps / FAST_ENOUGH_TOKENS_PER_SEC).min(1.0) * 100.0
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::types::{ModelShard, ModelSource};
    use std::collections::HashMap;

    fn hw(chip: &str, total_ram_bytes: u64) -> HardwareInfo {
        HardwareInfo {
            chip: chip.to_string(),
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

    fn dense(size_bytes: u64, params_b: f32) -> ModelSpec {
        ModelSpec {
            id: "test".to_string(),
            name: "Test".to_string(),
            family: "Test".to_string(),
            publisher: "Test".to_string(),
            description: String::new(),
            strengths: vec![],
            url: String::new(),
            file_name: "test.gguf".to_string(),
            size_bytes,
            extra_shards: Vec::<ModelShard>::new(),
            quant: "Q4_K_M".to_string(),
            sha256: None,
            params_b,
            moe: false,
            active_params_b: None,
            context_max: 8192,
            quality_score: 50,
            license: "Apache 2.0".to_string(),
            extra_args: vec![],
            hidden: false,
            curated: false,
            task_defaults: HashMap::new(),
            task_defaults_thinking: HashMap::new(),
            task_scores: HashMap::new(),
            user_task_tags: vec![],
            source: ModelSource::Catalog,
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

    /// A 4B Q4 model (~2.5 GB) on an M4 Pro: bandwidth-bound, ~109 tok/s by
    /// the formula, well over the "fast enough" ceiling.
    #[test]
    fn a_small_resident_model_saturates_the_speed_score() {
        let spec = dense(2_500_000_000, 4.0);
        let machine = hw("Apple M4 Pro", 64 * 1024 * 1024 * 1024);
        let tps = estimate_tokens_per_sec(&spec, &machine, FitLevel::Perfect);
        assert!((tps - 109.2).abs() < 1.0, "unexpected tok/s: {tps}");
        assert_eq!(speed_score(&spec, &machine, FitLevel::Perfect), 100.0);
    }

    /// MoE models read only their active experts, so a 35B/3B model is fast
    /// for its size and saturates too.
    #[test]
    fn a_moe_model_is_scored_by_active_bytes_not_total_size() {
        let mut spec = dense(35_000_000_000, 35.0);
        spec.moe = true;
        spec.active_params_b = Some(3.0);
        let machine = hw("Apple M4 Pro", 64 * 1024 * 1024 * 1024);
        let tps = estimate_tokens_per_sec(&spec, &machine, FitLevel::Good);
        // 273 GB/s ÷ 3 GB of active weights ≈ 91 tok/s.
        assert!((tps - 91.0).abs() < 1.0, "unexpected tok/s: {tps}");
        assert_eq!(speed_score(&spec, &machine, FitLevel::Good), 100.0);
    }

    /// Larger chips score at least as high as smaller ones for the same
    /// model, and the saturating scale never exceeds 100.
    #[test]
    fn bandwidth_ordering_is_preserved_and_bounded() {
        let spec = dense(20_000_000_000, 20.0);
        let m1 = hw("Apple M1", 16 * 1024 * 1024 * 1024);
        let m4_max = hw("Apple M4 Max", 128 * 1024 * 1024 * 1024);
        let small = speed_score(&spec, &m1, FitLevel::Good);
        let big = speed_score(&spec, &m4_max, FitLevel::Good);
        assert!(small <= big, "{small} must not exceed {big}");
        assert!(big <= 100.0);
    }

    #[test]
    fn tight_fit_never_estimates_faster_than_good() {
        let machine = hw("Apple M4", 16 * 1024 * 1024 * 1024);
        let spec = dense(10_000_000_000, 12.0);
        let tight = estimate_tokens_per_sec(&spec, &machine, FitLevel::Tight);
        let good = estimate_tokens_per_sec(&spec, &machine, FitLevel::Good);
        assert!(tight > 0.0);
        assert!(tight <= good);
        assert!(speed_score(&spec, &machine, FitLevel::Tight) <= 100.0);
    }

    /// The residency miss rate is the derating's input: 0 while a model's
    /// footprint stays inside the cacheable share of RAM, rising toward 1
    /// past it. With `selection.rs`'s own fit formula a Tight model always
    /// sits below that share, so the derate is a safety net rather than a
    /// routine tax — this pins the shape rather than a live example.
    #[test]
    fn residency_miss_rate_rises_past_the_cacheable_share() {
        let machine = hw("Apple M4", 16 * 1024 * 1024 * 1024);
        let cacheable = machine.total_ram_bytes as f64 * RAM_CACHEABLE_FRACTION;
        assert_eq!(residency_miss_rate(cacheable / 2.0, &machine), 0.0);
        assert!((residency_miss_rate(cacheable * 1.5, &machine) - 1.0 / 3.0).abs() < 1e-9);
        assert_eq!(residency_miss_rate(cacheable * 4.0, &machine), 0.75);
    }

    #[test]
    fn regimes_that_are_not_resident_score_zero() {
        let spec = dense(40_000_000_000, 40.0);
        let machine = hw("Apple M4", 16 * 1024 * 1024 * 1024);
        assert_eq!(
            estimate_tokens_per_sec(&spec, &machine, FitLevel::TooBig),
            0.0
        );
        assert_eq!(
            estimate_tokens_per_sec(&spec, &machine, FitLevel::DiskSlow),
            0.0
        );
    }

    /// A future Apple chip this table doesn't know yet should still produce a
    /// finite, bounded estimate rather than 0 or an infinity.
    #[test]
    fn an_unknown_apple_chip_falls_back_to_a_sane_bandwidth() {
        let spec = dense(2_500_000_000, 4.0);
        let machine = hw("Apple M9 Pro", 64 * 1024 * 1024 * 1024);
        let tps = estimate_tokens_per_sec(&spec, &machine, FitLevel::Good);
        assert!((tps - (UNKNOWN_APPLE_BANDWIDTH_GBPS * GB / 2.5e9)).abs() < 1.0);
        assert_eq!(speed_score(&spec, &machine, FitLevel::Good), 100.0);
    }
}
