import { useTranslation } from "react-i18next";
import { cloudRetentionSentence } from "../i18n/optional";

/** The standing cloud-mode line above the composer.
 *
 * Not dismissible, and deliberately not per-conversation: it is a statement
 * about the backend that is answering, so it belongs to the surface rather
 * than to one chat's state (`store.safetyAlerts` is per-conversation and must
 * not be reused for it). The disclosure's permanent home is Settings → Your
 * data (`YourDataSection`); this line is the pointer a user actually sees
 * while using it.
 *
 * The retention sentence is published copy owned by the privacy workstream,
 * so it can legitimately be absent: the line then shows the beta label alone,
 * with no click target pointing at a page that doesn't exist yet. When the
 * sentence is supplied, this line and the Settings block pick it up with no
 * code change — the resource is empty, not missing. */
export default function CloudBetaNotice({ visible }: { visible: boolean }) {
  const { t } = useTranslation();

  if (!visible) {
    return null;
  }

  const retention = cloudRetentionSentence();

  return (
    <p className="cloud-beta-notice" role="note">
      <strong className="cloud-beta-label">{t("chatView.cloudBeta.label")}</strong>
      {retention !== "" && <span className="cloud-beta-retention"> {retention}</span>}
    </p>
  );
}
