/** Shared "What will you use OpenPal for?" vocabulary: the option list and
 * label keys used by the onboarding step, the Models page's change dialog and
 * Settings, plus the small derived checks those surfaces share. Kept out of
 * the picker component so non-React callers (tests, summaries) can use it too.
 *
 * Mirrors the ticket's copy table. `images` is deliberately not a `TaskType`:
 * it is a need gated on `ModelSpec.vision`, not a task score. */

import type { ModelInfo, TaskType, UseCaseProfile } from "./types";

/** The five `TaskType` options, in the order every surface shows them. `as
 * const` keeps each `labelKey` a literal, so `t(option.labelKey)` stays
 * type-checked against `en.json`'s key union. */
export const USE_CASE_TASK_OPTIONS = [
  { task: "general", labelKey: "onboarding.useCase.chat" },
  { task: "writing", labelKey: "onboarding.useCase.writing" },
  { task: "coding", labelKey: "onboarding.useCase.coding" },
  { task: "mathScience", labelKey: "onboarding.useCase.study" },
  { task: "agentic", labelKey: "onboarding.useCase.agents" },
] as const satisfies readonly { task: TaskType; labelKey: string }[];

/** Every label key the use-case vocabulary can produce, so summary chips and
 * dialogs can narrow their translation calls. */
export type UseCaseLabelKey =
  | (typeof USE_CASE_TASK_OPTIONS)[number]["labelKey"]
  | typeof USE_CASE_IMAGES_LABEL_KEY;

/** The "Understanding images" option's label key. */
export const USE_CASE_IMAGES_LABEL_KEY = "onboarding.useCase.images" as const;

/** Whether any model can read images — the condition for offering the
 * "Understanding images" option at all. Checked against the loaded models so
 * it follows the catalog rather than a hard-coded build flag. */
export function visionSupported(models: ModelInfo[]): boolean {
  return models.some((model) => model.spec.vision);
}

/** The label keys for a profile's selected options, in canonical order. */
export function useCaseLabelKeys(
  profile: UseCaseProfile | null | undefined,
): UseCaseLabelKey[] {
  if (!profile) return [];
  const keys: UseCaseLabelKey[] = USE_CASE_TASK_OPTIONS.filter((option) =>
    profile.tasks.includes(option.task),
  ).map((option) => option.labelKey);
  if (profile.images) keys.push(USE_CASE_IMAGES_LABEL_KEY);
  return keys;
}
