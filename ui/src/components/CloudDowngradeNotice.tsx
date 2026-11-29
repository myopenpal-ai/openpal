import { useTranslation } from "react-i18next";

const CloseIcon = () => (
  <svg viewBox="0 0 24 24" fill="none" stroke="currentColor" strokeWidth="1.9"
    strokeLinecap="round" strokeLinejoin="round" aria-hidden="true">
    <path d="M6 6l12 12M18 6 6 18" />
  </svg>
);

/** The one-line notice that a cloud reply came from a different model than the
 * one the user picked (issue #149) — shown once per conversation, above the
 * composer, dismissible.
 *
 * Stateless by design, like `SafetyBanner`: `visible`, the name and the reset
 * label are all derived from `store.cloudDowngrades[conversationId]` and the
 * account snapshot by `ChatView`, so a dismissal lives in the store and
 * survives this component unmounting.
 *
 * `role="status"` (polite), not `role="alert"`: this is information about how
 * the reply was served, not something failing.
 *
 * Three shapes, never a placeholder: the model and the reset time, the model
 * alone (the backend doesn't send `resetsAt` yet, or the cached instant is in
 * the past), or neither — an unknown reason still announces itself, it just
 * can't name the model. */
export default function CloudDowngradeNotice({
  visible,
  servedModelName,
  resetLabel,
  onDismiss,
}: {
  visible: boolean;
  /** The served model's catalog display name, or `null` when unknown — the
   * notice then says "a different model" rather than naming the wrong one. */
  servedModelName: string | null;
  /** The formatted reset instant, passed only when it is still in the future. */
  resetLabel: string | null;
  onDismiss: () => void;
}) {
  const { t } = useTranslation();

  if (!visible) {
    return null;
  }

  const body = servedModelName
    ? resetLabel
      ? t("chatView.cloudDowngrade.withModelAndTime", {
          model: servedModelName,
          time: resetLabel,
        })
      : t("chatView.cloudDowngrade.withModel", { model: servedModelName })
    : t("chatView.cloudDowngrade.generic");

  return (
    <div
      className="engine-banner engine-banner-neutral engine-banner-inline cloud-downgrade"
      role="status"
    >
      <div className="engine-banner-inner">
        <div className="engine-banner-text">{body}</div>
        <button
          type="button"
          // Same WKWebView keyboard path as AlertHost's dismiss: an explicit
          // tabindex is what makes Tab reach it on a default Mac.
          tabIndex={0}
          className="icon-btn cloud-downgrade-dismiss"
          aria-label={t("chatView.cloudDowngrade.dismissAriaLabel")}
          title={t("chatView.cloudDowngrade.dismiss")}
          onClick={onDismiss}
        >
          <CloseIcon />
        </button>
      </div>
    </div>
  );
}
