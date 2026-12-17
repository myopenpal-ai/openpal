/** Pure helper for the request-triage feature's model auto-pick
 * (`useTriageAutopilot`, `ChatView.tsx`) — ranks already-installed models for
 * a task type. Only ever recommends models the user has already downloaded;
 * never suggests downloading something new. Consulted only when the opt-in
 * `smart-model-router` plugin is enabled (`smartModelRouterAvailable`, `store.ts`).
 *
 * Two model families share a group key (quant rungs of one model): a tag ranks
 * the group once, keeping its best-scoring installed rung, so the router can
 * never flip between two quantizations of the same model. */

import { groupKey } from "./format";
import type { ModelInfo, TaskType } from "./types";

/** Minimum `taskScores` point margin an installed model must beat the
 * currently-loaded one by before it's worth switching — avoids thrashing the
 * engine over marginal, noise-level differences. */
const SUGGESTION_MARGIN = 10;

/** What a user-declared task tag counts for. A tag is an assertion ("I use
 * this one for writing"), not a measured score, so it sits mid-scale: it
 * beats an untagged/unscored model, but a curated `taskScores` above 50 still
 * wins. Never applied to catalog entries — only custom models carry tags. */
const USER_TASK_TAG_SCORE = 50;

/** A model's score for `tag`: its curated `taskScores` when present (missing
 * = neutral 0), else 50 when the user tagged it for this task, else 0. */
function scoreFor(model: ModelInfo, tag: TaskType): number {
  const curated = model.spec.taskScores[tag];
  if (curated !== undefined) return curated;
  return model.spec.userTaskTags?.includes(tag) ? USER_TASK_TAG_SCORE : 0;
}

/** `true` when `candidate` represents its group better than `current` for
 * `tag`: higher task score, then higher `qualityScore`. */
function betterForTag(candidate: ModelInfo, current: ModelInfo, tag: TaskType): boolean {
  const candidateScore = scoreFor(candidate, tag);
  const currentScore = scoreFor(current, tag);
  return (
    candidateScore > currentScore ||
    (candidateScore === currentScore &&
      candidate.spec.qualityScore > current.spec.qualityScore)
  );
}

/** One installed model per group, keeping the best-scoring rung for `tag`
 * (ties by `qualityScore`). Order is the first-seen group order. */
function onePerGroupForTag(models: ModelInfo[], tag: TaskType): ModelInfo[] {
  const order: ModelInfo[] = [];
  const indexByKey = new Map<string, number>();
  for (const model of models) {
    const key = groupKey(model.spec);
    const at = indexByKey.get(key);
    if (at === undefined) {
      indexByKey.set(key, order.length);
      order.push(model);
    } else if (betterForTag(model, order[at], tag)) {
      order[at] = model;
    }
  }
  return order;
}

/** The best already-installed model for `tag`, if one is a meaningfully
 * better fit than the model currently loaded (or nothing is loaded yet).
 * Ranks by `taskScores[tag]` (missing = neutral 0, user-tagged custom models
 * = 50), tie-broken by `qualityScore`, over one model per group. Returns
 * `null` when nothing installed is worth switching to — this never suggests
 * downloading something new. */
export function bestModelForTag(
  models: ModelInfo[],
  tag: TaskType,
  currentModelId: string | null,
): ModelInfo | null {
  const installed = models.filter((m) => m.status.type === "installed");
  if (installed.length === 0) return null;

  const candidates = onePerGroupForTag(installed, tag);
  const ranked = [...candidates].sort(
    (a, b) =>
      scoreFor(b, tag) - scoreFor(a, tag) ||
      b.spec.qualityScore - a.spec.qualityScore,
  );
  const best = ranked[0];
  if (best.spec.id === currentModelId) return null;

  const current = installed.find((m) => m.spec.id === currentModelId);
  const currentScore = current ? scoreFor(current, tag) : -Infinity;
  if (scoreFor(best, tag) < currentScore + SUGGESTION_MARGIN) return null;

  return best;
}
