import { useTranslation } from "react-i18next";
import { isStartingModelDiskSlow } from "../lib/format";
import { activeChatBackend, useStore } from "../state/store";
import type { EngineStatus } from "../lib/types";

export type ComposerState = "cloud" | "running" | "startingSlow" | "startingNormal" | "stopped";

/** Collapses the cloud/running/starting(-slow)/stopped branching used by both
 * the composer's placeholder and the status phrase below the input, so the
 * two can't drift out of sync with each other. */
export function composerState(
  cloudMode: boolean,
  engineType: EngineStatus["type"],
  diskSlow: boolean,
): ComposerState {
  if (cloudMode) return "cloud";
  if (engineType === "running") return "running";
  if (engineType === "starting") return diskSlow ? "startingSlow" : "startingNormal";
  return "stopped";
}

/**
 * The status phrase New chat shows under its composer: "Warming up…" while the
 * model starts, or "Pick a model to get started" when nothing is loaded. Null
 * while the model is ready (or on the cloud backend), matching the composer's
 * blank hint slot. Shared with Writing Tools so all of them describe the
 * engine with exactly the same words as New chat.
 */
export function useModelStatusHint(): string | null {
  const { t } = useTranslation();
  const settings = useStore((s) => s.settings);
  const account = useStore((s) => s.account);
  const engine = useStore((s) => s.engine);
  const models = useStore((s) => s.models);

  const cloudMode = activeChatBackend(settings, account) === "cloud";
  const state = composerState(
    cloudMode,
    engine.type,
    engine.type === "starting" && isStartingModelDiskSlow(models, engine.data.modelId),
  );

  if (state === "startingSlow") return t("chatView.composer.startingSlow");
  if (state === "startingNormal") return t("chatView.composer.startingNormal");
  if (state === "stopped") return t("chatView.composer.hintStopped");
  return null; // cloud/running: the hint slot stays empty
}
