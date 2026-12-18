/** What belongs on the Models page: only models the user has installed or is
 * currently downloading, split into official and user-added lists.
 *
 * Deliberately independent of `spec.curated`: a downloaded catalog model that
 * later leaves the curated set still belongs under "Your models". Models that
 * are merely listed in the catalog (or added but never downloaded) belong on
 * the Catalog page, not here. */

import { groupKey } from "./format";
import type { ModelInfo } from "./types";

export type LibrarySectionName = "yours" | "downloading" | "customs";

/** Key presence is all we need from the store's download progress map. */
export type DownloadPresence = Readonly<Record<string, unknown>>;

export interface LibrarySections {
  yours: ModelInfo[];
  downloading: ModelInfo[];
  customs: ModelInfo[];
}

/**
 * Which section a model belongs to, or null when the page must not list it.
 *
 * Partial downloads are downloads, never installed models. Active progress is
 * also a download even before the backend flips the persisted status. A
 * running (or starting) model is always kept visible — its status can lag
 * behind the engine while a download or refresh is in flight — and official
 * versus custom is decided by the catalog source, not by `curated`.
 */
export function classifyLibraryModel(
  model: ModelInfo,
  downloads: DownloadPresence,
  activeModelId: string | null,
): LibrarySectionName | null {
  const id = model.spec.id;
  const downloading =
    Object.prototype.hasOwnProperty.call(downloads, id) ||
    model.status.type === "partiallyDownloaded";
  if (downloading) return "downloading";

  if (model.status.type === "installed" || id === activeModelId) {
    return model.spec.source === "catalog" ? "yours" : "customs";
  }
  return null;
}

/** Flat per-section lists, preserving the backend's order inside each one. */
export function librarySections(
  models: ModelInfo[],
  downloads: DownloadPresence,
  activeModelId: string | null,
): LibrarySections {
  const sections: LibrarySections = { yours: [], downloading: [], customs: [] };
  for (const model of models) {
    const section = classifyLibraryModel(model, downloads, activeModelId);
    if (section) sections[section].push(model);
  }
  return sections;
}

/**
 * Quant groups for the Downloading section: active transfers lead, resumable
 * partials follow, and ties keep the backend order. Grouping preserves
 * first-seen order inside each group so the parent row's identity stays put.
 */
export function downloadingGroups(
  models: ModelInfo[],
  downloads: DownloadPresence,
): ModelInfo[][] {
  const order: string[] = [];
  const byKey = new Map<string, ModelInfo[]>();
  for (const model of models) {
    const key = groupKey(model.spec);
    const group = byKey.get(key);
    if (group) {
      group.push(model);
    } else {
      byKey.set(key, [model]);
      order.push(key);
    }
  }
  const isActive = (group: ModelInfo[]) =>
    group.some((m) => Object.prototype.hasOwnProperty.call(downloads, m.spec.id));
  return order
    .map((key) => byKey.get(key)!)
    .sort((a, b) => {
      const active = Number(isActive(b)) - Number(isActive(a));
      if (active !== 0) return active;
      return a[0].spec.name.localeCompare(b[0].spec.name);
    });
}
