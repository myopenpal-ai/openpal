import { useState } from "react";
import { useTranslation } from "react-i18next";
import UseCaseEditorDialog from "./UseCaseEditorDialog";
import { EMPTY_USE_CASE_PROFILE } from "../lib/types";
import { useCaseLabelKeys, visionSupported } from "../lib/useCases";
import { useStore } from "../state/store";

/**
 * "For you" — what the user told onboarding they use OpenPal for, with the
 * one-click way to change it. Recommendation v2 reads the profile
 * server-side, so this strip is both the explanation of why the pick above
 * changed and the only place on the default path to edit it (Settings → AI
 * model carries the same control for discoverability).
 *
 * A skipped or empty profile is a valid state, not an error: it keeps the
 * pre-v2 ranking and reads as "Choose what you use OpenPal for", so the
 * strip never nags a beginner who is happy with the default.
 *
 * Shared by the Models page (above the curated picker) and the Catalog
 * page's "Best for you" hero, where `showLabel` is false because the hero's
 * own heading already says what the strip is for.
 */
export default function UseCaseProfileStrip({ showLabel = true }: { showLabel?: boolean }) {
  const { t } = useTranslation();
  const settings = useStore((s) => s.settings);
  const models = useStore((s) => s.models);
  const saveSettings = useStore((s) => s.saveSettings);
  const [editing, setEditing] = useState(false);
  const profile = settings?.useCaseProfile ?? EMPTY_USE_CASE_PROFILE;
  const labels = useCaseLabelKeys(profile).map((key) => t(key));

  return (
    <section className="use-case-strip" aria-label={t("catalog.forYou.label")}>
      <div className="use-case-strip-body">
        {showLabel && (
          <span className="use-case-strip-label">{t("catalog.forYou.label")}</span>
        )}
        {labels.length === 0 ? (
          <span className="use-case-strip-none">{t("catalog.forYou.none")}</span>
        ) : (
          <ul className="use-case-strip-chips">
            {labels.map((label) => (
              <li key={label} className="badge badge-neutral">
                {label}
              </li>
            ))}
          </ul>
        )}
      </div>
      <button className="btn-quiet" type="button" onClick={() => setEditing(true)}>
        {t("catalog.forYou.change")}
      </button>
      {editing && (
        <UseCaseEditorDialog
          title={t("onboarding.useCase.title")}
          hint={t("onboarding.useCase.subtitle")}
          value={profile}
          showImages={visionSupported(models)}
          onSave={(next) => saveSettings({ useCaseProfile: next })}
          onClose={() => setEditing(false)}
        />
      )}
    </section>
  );
}
