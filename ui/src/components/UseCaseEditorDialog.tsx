import { useId, useState } from "react";
import { createPortal } from "react-dom";
import { useTranslation } from "react-i18next";
import UseCasePicker from "./UseCasePicker";
import { useDialogFocus } from "./useDialogFocus";
import type { UseCaseProfile } from "../lib/types";

export interface UseCaseEditorDialogProps {
  title: string;
  hint: string;
  value: UseCaseProfile;
  /** Offer "Understanding images" (Models page / onboarding: only while a
   * catalog model has vision; custom-model tags never do). */
  showImages?: boolean;
  /** Called with the edited profile on Save. While it runs both buttons are
   * disabled, so a slow save cannot be double-submitted. */
  onSave: (next: UseCaseProfile) => void | Promise<void>;
  onClose: () => void;
}

/** The modal shell shared by the Models page's "change what you use OpenPal
 * for" action and the custom-model tag editor: same `.modal-backdrop`/
 * `.modal` idiom as ConfirmDialog, with the multi-select inside. The caller
 * owns saving (Settings vs the custom-model command) so this stays a dumb
 * editor. */
export default function UseCaseEditorDialog({
  title,
  hint,
  value,
  showImages = false,
  onSave,
  onClose,
}: UseCaseEditorDialogProps) {
  const { t } = useTranslation();
  const titleId = useId();
  const hintId = useId();
  const dialogRef = useDialogFocus<HTMLDivElement>(onClose);
  const [draft, setDraft] = useState<UseCaseProfile>(value);
  const [saving, setSaving] = useState(false);

  const save = async () => {
    if (saving) return;
    setSaving(true);
    try {
      await onSave(draft);
      onClose();
    } finally {
      setSaving(false);
    }
  };

  // Click-to-dismiss on the backdrop itself rather than `stopPropagation` on
  // the dialog, so no static element needs a click handler a keyboard can't
  // reach — Escape via `useDialogFocus` is the keyboard equivalent (same
  // pattern as DiskSlowDialog / ConfirmDialog).
  return createPortal(
    <div
      className="modal-backdrop"
      role="presentation"
      onClick={(event) => {
        if (event.target === event.currentTarget) onClose();
      }}
    >
      <div
        ref={dialogRef}
        tabIndex={-1}
        className="modal"
        role="dialog"
        aria-modal="true"
        aria-labelledby={titleId}
        aria-describedby={hintId}
      >
        <h2 id={titleId}>{title}</h2>
        <div className="model-confirm">
          <p id={hintId} className="model-confirm-text">
            {hint}
          </p>
          <UseCasePicker
            value={draft}
            onChange={setDraft}
            showImages={showImages}
            labelledBy={titleId}
            describedBy={hintId}
            disabled={saving}
          />
          <div className="model-confirm-actions">
            <button className="btn-quiet" type="button" disabled={saving} onClick={onClose}>
              {t("common.cancel")}
            </button>
            <button className="btn" type="button" disabled={saving} onClick={() => void save()}>
              {t("common.save")}
            </button>
          </div>
        </div>
      </div>
    </div>,
    document.body,
  );
}
