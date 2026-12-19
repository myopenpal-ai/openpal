import { useId, useState } from "react";
import { createPortal } from "react-dom";
import { useTranslation } from "react-i18next";
import { api } from "../lib/api";
import {
  formatBytes,
  paramsWithActiveLabel,
  contextLengthLabel,
} from "../lib/format";
import { USE_CASE_TASK_OPTIONS } from "../lib/useCases";
import type { CustomModelEdit, CustomModelPrefill, TaskType } from "../lib/types";
import { useStore } from "../state/store";
import { useDialogFocus } from "./useDialogFocus";

const CAPABILITIES = ["reasoning", "toolUse", "multilingual"] as const;

export interface CustomModelMetadataDialogProps {
  prefill: CustomModelPrefill;
  onSaved: (modelId: string, needsDownload: boolean) => void;
  onClose: () => void;
}

/** Shared editor for every custom model entry point: HF download, interest
 * download, local GGUF add, and Customs "Edit info". Read-only fields are
 * rendered as text, never as inputs; Rust enforces the same allowlist. */
export default function CustomModelMetadataDialog({
  prefill: initialPrefill,
  onSaved,
  onClose,
}: CustomModelMetadataDialogProps) {
  const { t } = useTranslation();
  const titleId = useId();
  const subtitleId = useId();
  const visionHintId = useId();
  const dialogRef = useDialogFocus<HTMLDivElement>(onClose);
  const models = useStore((s) => s.models);
  const [prefill, setPrefill] = useState(initialPrefill);
  const [edit, setEdit] = useState<CustomModelEdit>(initialPrefill.editable);
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState<string | null>(null);
  const detected = prefill.detected;

  const change = <K extends keyof CustomModelEdit>(key: K, value: CustomModelEdit[K]) =>
    setEdit((prev) => ({ ...prev, [key]: value }));

  const toggleCapability = (capability: string) => {
    setEdit((prev) => ({
      ...prev,
      capabilityTags: prev.capabilityTags.includes(capability)
        ? prev.capabilityTags.filter((c) => c !== capability)
        : [...prev.capabilityTags, capability],
    }));
  };

  const toggleTask = (task: TaskType) => {
    setEdit((prev) => ({
      ...prev,
      taskTags: prev.taskTags.includes(task)
        ? prev.taskTags.filter((tag) => tag !== task)
        : [...prev.taskTags, task],
    }));
  };

  const attachProjector = async () => {
    if (busy) return;
    setBusy(true);
    setError(null);
    try {
      const next = await api.attachCustomModelMmproj(prefill.draftId);
      if (next) setPrefill(next);
    } catch (err: unknown) {
      setError(String(err));
    } finally {
      setBusy(false);
    }
  };

  const attachMtpFile = async () => {
    if (busy) return;
    setBusy(true);
    setError(null);
    try {
      const next = await api.attachCustomModelMtpFile(prefill.draftId);
      if (next) {
        setPrefill(next);
        setEdit(next.editable);
      }
    } catch (err: unknown) {
      setError(String(err));
    } finally {
      setBusy(false);
    }
  };

  const save = async () => {
    if (busy) return;
    setBusy(true);
    setError(null);
    try {
      const id = await api.saveCustomModel(prefill.draftId, edit);
      onSaved(id, prefill.needsDownload);
    } catch (err: unknown) {
      setError(String(err));
      setBusy(false);
    }
  };

  const title = prefill.editing ? t("customMeta.editTitle") : t("customMeta.title");
  const saveLabel = prefill.needsDownload
    ? t("customMeta.saveAndContinue")
    : t("customMeta.save");

  return createPortal(
    <div
      className="modal-backdrop"
      role="presentation"
      onClick={(event) => {
        if (event.target === event.currentTarget && !busy) onClose();
      }}
    >
      <div
        ref={dialogRef}
        tabIndex={-1}
        className="modal custom-meta-modal"
        role="dialog"
        aria-modal="true"
        aria-labelledby={titleId}
        aria-describedby={subtitleId}
      >
        <h2 id={titleId}>{title}</h2>
        <p id={subtitleId} className="model-confirm-text">
          {t("customMeta.subtitle")}
        </p>

        <section className="custom-meta-detected" aria-labelledby={`${titleId}-detected`}>
          <h3 id={`${titleId}-detected`}>{t("customMeta.readOnly")}</h3>
          <dl>
            {detected.source && (
              <div><dt>{t("customMeta.source")}</dt><dd title={detected.source}>{detected.source}</dd></div>
            )}
            <div><dt>{t("customMeta.size")}</dt><dd>{formatBytes(detected.sizeBytes)}</dd></div>
            <div><dt>{t("customMeta.quant")}</dt><dd>{detected.quant || "—"}</dd></div>
            <div>
              <dt>{t("customMeta.params")}</dt>
              <dd>{paramsWithActiveLabel({ paramsB: detected.paramsB, moe: detected.moe, activeParamsB: detected.activeParamsB ?? undefined })}</dd>
            </div>
            <div><dt>{t("customMeta.context")}</dt><dd>{contextLengthLabel(detected.contextMax)}</dd></div>
            <div><dt>{t("customMeta.architecture")}</dt><dd>{detected.architecture ?? "—"}</dd></div>
            <div><dt>{t("customMeta.sha256")}</dt><dd className="custom-meta-hash">{detected.sha256 ?? t("customMeta.notProvided")}</dd></div>
          </dl>
        </section>

        <div className="custom-meta-fields">
          <label>
            <span>{t("customMeta.displayName")}</span>
            <input type="text" value={edit.name} disabled={busy} onChange={(e) => change("name", e.target.value)} />
          </label>
          <label>
            <span>{t("customMeta.description")}</span>
            <textarea rows={3} value={edit.description} disabled={busy} onChange={(e) => change("description", e.target.value)} />
          </label>
          <div className="custom-meta-two">
            <label>
              <span>{t("customMeta.publisher")}</span>
              <input type="text" value={edit.publisher} disabled={busy} onChange={(e) => change("publisher", e.target.value)} />
            </label>
            <label>
              <span>{t("customMeta.family")}</span>
              <input type="text" value={edit.family} disabled={busy} onChange={(e) => change("family", e.target.value)} />
            </label>
          </div>
          <div className="custom-meta-two">
            <label>
              <span>{t("customMeta.license")}</span>
              <input type="text" value={edit.license} disabled={busy} onChange={(e) => change("license", e.target.value)} />
            </label>
            <label>
              <span>{t("customMeta.releaseDate")}</span>
              <input
                type="text"
                placeholder="2025-03-14"
                value={edit.releaseDate ?? ""}
                disabled={busy}
                onChange={(e) => change("releaseDate", e.target.value || null)}
              />
            </label>
          </div>

          <fieldset className="custom-meta-checks">
            <legend>{t("customMeta.capabilities")}</legend>
            {CAPABILITIES.map((cap) => (
              <label key={cap}>
                <input
                  type="checkbox"
                  checked={edit.capabilityTags.includes(cap)}
                  disabled={busy}
                  onChange={() => toggleCapability(cap)}
                />
                {t(`library.capability.${cap}`)}
              </label>
            ))}
            <label title={prefill.hasMmproj ? undefined : t("customMeta.visionNeedsProjector")}>
              <input
                type="checkbox"
                checked={edit.vision}
                disabled={busy || !prefill.hasMmproj}
                aria-describedby={prefill.hasMmproj ? undefined : visionHintId}
                onChange={(e) => change("vision", e.target.checked)}
              />
              {t("library.capability.vision")}
            </label>
            {!prefill.hasMmproj && (
              <p id={visionHintId} className="settings-hint">{t("customMeta.visionNeedsProjector")}</p>
            )}
            <button className="btn-quiet" type="button" disabled={busy} onClick={() => void attachProjector()}>
              {prefill.hasMmproj
                ? t("customMeta.replaceProjector", { name: prefill.mmprojName ?? "" })
                : t("customMeta.addProjector")}
            </button>
          </fieldset>

          <fieldset className="custom-meta-checks">
            <legend>{t("customMeta.betterAt")}</legend>
            {USE_CASE_TASK_OPTIONS.map((option) => (
              <label key={option.task}>
                <input
                  type="checkbox"
                  checked={edit.taskTags.includes(option.task)}
                  disabled={busy}
                  onChange={() => toggleTask(option.task)}
                />
                {t(option.labelKey)}
              </label>
            ))}
          </fieldset>

          <fieldset className="custom-meta-checks">
            <legend>{t("customMeta.mtpLink")}</legend>
            <label>
              <span>{t("customMeta.mtpModel")}</span>
              <select
                className="settings-select"
                value={edit.mtpUseFile ? "" : edit.mtpModelId ?? ""}
                disabled={busy}
                onChange={(e) =>
                  setEdit((prev) => ({
                    ...prev,
                    mtpModelId: e.target.value || null,
                    mtpUseFile: false,
                  }))
                }
              >
                <option value="">{t("customMeta.mtpNone")}</option>
                {models.map((m) => (
                  <option key={m.spec.id} value={m.spec.id}>{m.spec.name}</option>
                ))}
              </select>
            </label>
            <button className="btn-quiet" type="button" disabled={busy} onClick={() => void attachMtpFile()}>
              {prefill.hasMtpFile
                ? t("customMeta.mtpReplaceFile", { name: prefill.mtpFileName ?? "" })
                : t("customMeta.mtpChooseFile")}
            </button>
            {edit.mtpUseFile && (
              <button
                className="btn-quiet"
                type="button"
                disabled={busy}
                onClick={() =>
                  setEdit((prev) => ({ ...prev, mtpUseFile: false, mtpModelId: null }))
                }
              >
                {t("customMeta.mtpRemoveFile")}
              </button>
            )}
            {(edit.mtpUseFile || edit.mtpModelId) && (
              <>
                <p className="settings-hint">{t("customMeta.mtp.experimental")}</p>
                {prefill.mtpEngineSupported === false && (
                  <p className="settings-hint">{t("customMeta.mtp.engineUnsupported")}</p>
                )}
              </>
            )}
          </fieldset>
        </div>

        {error && <p className="model-error" role="alert">{error}</p>}
        <div className="model-confirm-actions">
          <button className="btn-quiet" type="button" disabled={busy} onClick={onClose}>
            {t("common.cancel")}
          </button>
          <button className="btn" type="button" disabled={busy} onClick={() => void save()}>
            {busy ? t("common.saving") : saveLabel}
          </button>
        </div>
      </div>
    </div>,
    document.body,
  );
}
