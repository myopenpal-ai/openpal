import { useTranslation } from "react-i18next";
import {
  USE_CASE_IMAGES_LABEL_KEY,
  USE_CASE_TASK_OPTIONS,
} from "../lib/useCases";
import type { TaskType, UseCaseProfile } from "../lib/types";

export interface UseCasePickerProps {
  value: UseCaseProfile;
  onChange: (next: UseCaseProfile) => void;
  /** Whether to offer "Understanding images" at all. Callers pass `true` when
   * a visible catalog model carries `vision`; the choice keeps its stored
   * value even while hidden, so a future vision model restores it. */
  showImages?: boolean;
  /** Ids for what names/describes this group, when the surrounding heading
   * isn't inside the picker itself (onboarding's scene heading). */
  labelledBy?: string;
  describedBy?: string;
  disabled?: boolean;
}

/** Multi-select for "What will you use OpenPal for?" — a plain checkbox
 * group, deliberately not a card grid: the same six options appear in
 * onboarding, the Models page's change dialog and Settings, and a single
 * compact control keeps all three identical.
 *
 * Order is canonical (`USE_CASE_TASK_OPTIONS` then images) no matter which
 * order the user ticks them, so the stored profile and the chips that
 * summarize it never reorder under the user. */
export default function UseCasePicker({
  value,
  onChange,
  showImages = false,
  labelledBy,
  describedBy,
  disabled = false,
}: UseCasePickerProps) {
  const { t } = useTranslation();

  const toggleTask = (task: TaskType, checked: boolean) => {
    const selected = new Set(value.tasks);
    if (checked) selected.add(task);
    else selected.delete(task);
    onChange({
      ...value,
      tasks: USE_CASE_TASK_OPTIONS.map((option) => option.task).filter((option) =>
        selected.has(option),
      ),
    });
  };

  return (
    <div
      className="use-case-picker"
      role="group"
      aria-labelledby={labelledBy}
      aria-describedby={describedBy}
    >
      {USE_CASE_TASK_OPTIONS.map(({ task, labelKey }) => (
        <label key={task} className="use-case-option">
          <input
            type="checkbox"
            checked={value.tasks.includes(task)}
            disabled={disabled}
            onChange={(event) => toggleTask(task, event.target.checked)}
          />
          <span>{t(labelKey)}</span>
        </label>
      ))}
      {showImages && (
        <label className="use-case-option">
          <input
            type="checkbox"
            checked={value.images}
            disabled={disabled}
            onChange={(event) => onChange({ ...value, images: event.target.checked })}
          />
          <span>{t(USE_CASE_IMAGES_LABEL_KEY)}</span>
        </label>
      )}
    </div>
  );
}
