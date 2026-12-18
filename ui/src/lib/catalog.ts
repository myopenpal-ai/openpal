/** The Catalog page's model list (`views/Catalog.tsx`), as pure functions.
 *
 * The page must not invent a second recommendation: which variant a group
 * shows, and which group is "our pick", are read straight from the backend's
 * `Recommendation` (`crates/core/src/selection.rs`). This module only groups
 * the already-flattened catalog specs, picks the recommended variant inside
 * each group, and derives the plain-language reason a group can't be
 * installed here (fit and free disk are both facts the backend already
 * computed or the hardware scan reported).
 */

import { groupKey, totalModelSizeBytes } from "./format";
import { groupModels, modelSpeed } from "./modelList";
import type { FitLevel, HardwareInfo, ModelInfo, Recommendation } from "./types";

/** The Catalog page's two views. "Best fits" is the beginner default; "all"
 * adds Tight fits and keeps greyed-out cards visible with their reason. */
export type CatalogFilter = "bestFits" | "all";

export const CATALOG_FILTERS: readonly CatalogFilter[] = ["bestFits", "all"];

/** Why a card can't be installed (shown instead of a download action).
 * `tight` is deliberately not one of these: a tight fit runs, it only asks
 * the user to close other apps, so it stays a normal card with a note. */
export type CatalogReason = "tooBig" | "diskSlow" | "noDisk";

/** One card: a model group (all quant variants of one model) plus the
 * variant the recommendation chose, or the group's default as a fallback. */
export interface CatalogCard {
  /** `groupKey` of the group — also the React key. */
  key: string;
  /** Every quantization of this model, default variant first (the backend's
   * flattening contract). Shown in the card's advanced disclosure. */
  variants: ModelInfo[];
  /** The variant the card is about: the recommendation's pick from
   * `Recommendation.ranked`, else the group's default variant. */
  primary: ModelInfo;
  /** True when this group holds `Recommendation.primaryModelId`. */
  recommended: boolean;
  /** Non-null when the card is greyed out — see `CatalogReason`. */
  reason: CatalogReason | null;
  /** Estimated tokens/sec for `primary` on this Mac (0 when unknown or when
   * it doesn't fit — the card hides its speed line then). */
  speed: number;
}

const GIB = 1024 ** 3;

/** Whether `bytes` fit on the models volume, using the same headroom rule as
 * Rust's `selection.rs` download gate (`size * 1.1 + 1 GB <= free`). Mirrored
 * by hand — keep both in sync. */
export function fitsOnDisk(bytes: number, freeDiskBytes: number): boolean {
  return bytes * 1.1 + GIB <= freeDiskBytes;
}

/** Bytes this model still needs downloaded: the whole file when untouched,
 * only the rest of it for a resumable download, none once installed. */
function bytesStillNeeded(model: ModelInfo): number {
  const total = totalModelSizeBytes(model.spec);
  if (model.status.type === "partiallyDownloaded") {
    return Math.max(0, total - model.status.data.receivedBytes);
  }
  if (model.status.type === "installed") return 0;
  return total;
}

/** Best-fit-first ordering (mirrors Rust's `FitLevel` ordering:
 * TooBig < DiskSlow < Tight < Good < Perfect). */
const FIT_RANK: Record<FitLevel, number> = {
  perfect: 0,
  good: 1,
  tight: 2,
  diskSlow: 3,
  tooBig: 4,
};

/** Why this card can't be installed here, in the order the ticket names the
 * reasons: memory first, then the opt-in disk-streamed tier, then disk
 * space. `null` means it can be downloaded and run. */
function reasonFor(model: ModelInfo, hardware: HardwareInfo | null): CatalogReason | null {
  if (model.fit === "tooBig") return "tooBig";
  if (model.fit === "diskSlow") return "diskSlow";
  if (hardware) {
    const needed = bytesStillNeeded(model);
    if (needed > 0 && !fitsOnDisk(needed, hardware.freeDiskBytes)) return "noDisk";
  }
  return null;
}

/** The variant a card represents: the group's entry in the backend's ranked
 * list (one variant per group, best-first), otherwise the group's default
 * variant, otherwise its first entry. Never re-scored here. */
function primaryVariant(
  variants: ModelInfo[],
  rankedIds: readonly string[],
): ModelInfo {
  for (const id of rankedIds) {
    const picked = variants.find((m) => m.spec.id === id);
    if (picked) return picked;
  }
  return variants.find((m) => m.spec.isDefaultVariant) ?? variants[0];
}

/** Build the Catalog page's cards, best-first. Only official catalog
 * entries take part — the user's own models live on the Models page. */
export function buildCatalogCards(
  models: ModelInfo[],
  recommendation: Recommendation | null | undefined,
  hardware: HardwareInfo | null,
): CatalogCard[] {
  const rankedIds = recommendation?.ranked.map((r) => r.modelId) ?? [];
  const primaryModelId = recommendation?.primaryModelId ?? null;

  const cards = groupModels(models.filter((m) => m.spec.source === "catalog")).map(
    (variants) => {
      const primary = primaryVariant(variants, rankedIds);
      return {
        key: groupKey(primary.spec),
        variants,
        primary,
        recommended:
          primaryModelId !== null && variants.some((m) => m.spec.id === primaryModelId),
        reason: reasonFor(primary, hardware),
        speed: modelSpeed(primary, hardware),
      } satisfies CatalogCard;
    },
  );

  // Usable first, then the best fit, then the better model. Ties keep the
  // catalog's own order (a stable sort), which is its curated size order —
  // never luck of `localeCompare` on translated names.
  return cards.sort(
    (a, b) =>
      (a.reason === null ? 0 : 1) - (b.reason === null ? 0 : 1) ||
      FIT_RANK[a.primary.fit] - FIT_RANK[b.primary.fit] ||
      b.primary.spec.qualityScore - a.primary.spec.qualityScore,
  );
}

/** Apply the page's filter. "Best fits" keeps only Good/Perfect fits that
 * also have no blocking reason; "all" keeps everything, greyed cards
 * included, so a blocked model is never silently invisible. */
export function filterCatalogCards(
  cards: CatalogCard[],
  filter: CatalogFilter,
): CatalogCard[] {
  if (filter === "all") return cards;
  return cards.filter(
    (c) =>
      c.reason === null && (c.primary.fit === "good" || c.primary.fit === "perfect"),
  );
}
