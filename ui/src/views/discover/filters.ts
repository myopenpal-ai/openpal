import type { HfModelSummary, HfSearchQuery, HfSortKey } from "../../lib/types";

export const SORT_OPTIONS: HfSortKey[] = ["trending", "downloads", "likes", "lastModified"];

export interface DiscoverFilters {
  /** Sent to the Hub as the `author` query parameter. */
  author: string;
  /** Sent to the Hub as the `license:<id>` tag filter. */
  license: string;
  /** Client-side bounds, stored as text so the inputs can be empty. */
  minParams: string;
  maxParams: string;
  minSize: string;
  maxSize: string;
  quants: string[];
  /** Client-side "fits my Mac" filter. */
  fitOnly: boolean;
  vision: boolean;
  moe: boolean;
}

export const EMPTY_FILTERS: DiscoverFilters = {
  author: "",
  license: "",
  minParams: "",
  maxParams: "",
  minSize: "",
  maxSize: "",
  quants: [],
  fitOnly: false,
  vision: false,
  moe: false,
};

export function activeFilterCount(filters: DiscoverFilters): number {
  let count = 0;
  if (filters.author.trim()) count += 1;
  if (filters.license) count += 1;
  if (filters.minParams.trim() || filters.maxParams.trim()) count += 1;
  if (filters.minSize.trim() || filters.maxSize.trim()) count += 1;
  if (filters.quants.length > 0) count += 1;
  if (filters.fitOnly) count += 1;
  if (filters.vision) count += 1;
  if (filters.moe) count += 1;
  return count;
}

export function serverSearchQuery(
  query: string,
  sort: HfSortKey,
  filters: DiscoverFilters,
  cursor: string | null,
): HfSearchQuery {
  return {
    search: query.trim() || null,
    author: filters.author.trim() || null,
    pipelineTag: null,
    license: filters.license || null,
    sort,
    cursor,
  };
}

function parseBound(raw: string): number | null {
  const trimmed = raw.trim();
  if (!trimmed) return null;
  const value = Number(trimmed);
  return Number.isFinite(value) && value >= 0 ? value : null;
}

function within(value: number | null, minRaw: string, maxRaw: string): boolean {
  const min = parseBound(minRaw);
  const max = parseBound(maxRaw);
  if (min === null && max === null) return true;
  if (value === null) return false;
  if (min !== null && value < min) return false;
  if (max !== null && value > max) return false;
  return true;
}

/**
 * Client-side predicates. Author and license are deliberately absent: they
 * are sent to the Hub so they apply across pages. Everything here reads only
 * the compact fields already returned by one search request — changing a
 * filter never starts a network call.
 */
export function matchesFilters(model: HfModelSummary, filters: DiscoverFilters): boolean {
  const paramsB = model.gguf?.totalParams != null ? model.gguf.totalParams / 1e9 : null;
  if (!within(paramsB, filters.minParams, filters.maxParams)) return false;

  const repoSizeGb = model.gguf?.totalFileSize != null ? model.gguf.totalFileSize / 1024 ** 3 : null;
  if (!within(repoSizeGb, filters.minSize, filters.maxSize)) return false;

  if (filters.quants.length > 0 && !model.quants.some((q) => filters.quants.includes(q))) {
    return false;
  }
  if (filters.fitOnly && (model.fit === null || model.fit === "tooBig")) return false;
  if (filters.vision && !model.vision) return false;
  if (filters.moe && !model.moe) return false;
  return true;
}

/** Union of every quant listed by the currently loaded results. */
export function quantOptions(results: HfModelSummary[]): string[] {
  const set = new Set<string>();
  for (const model of results) {
    for (const quant of model.quants) set.add(quant);
  }
  return [...set].sort((a, b) => a.localeCompare(b));
}

/** Same charset rule as Rust's `parse_input`/`validate_repo_id`. A pasted
 * `owner/repo` is validated client-side only to decide whether to open it
 * directly; the model-page command validates again before any HTTP call. */
export function isRepoId(input: string): boolean {
  const value = input.trim();
  const slash = value.indexOf("/");
  if (slash <= 0 || slash !== value.lastIndexOf("/")) return false;
  const owner = value.slice(0, slash);
  const repo = value.slice(slash + 1);
  const segment = (segment: string, dots: boolean) =>
    segment.length > 0 &&
    segment !== "." &&
    segment !== ".." &&
    [...segment].every(
      (c) => /[A-Za-z0-9_-]/.test(c) || (dots && c === "."),
    );
  return segment(owner, false) && segment(repo, true);
}

export function toggleQuant(filters: DiscoverFilters, quant: string): DiscoverFilters {
  return {
    ...filters,
    quants: filters.quants.includes(quant)
      ? filters.quants.filter((q) => q !== quant)
      : [...filters.quants, quant],
  };
}
