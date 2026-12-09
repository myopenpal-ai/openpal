import { useEffect, useRef } from "react";
import { activeChatBackend, useStore } from "../state/store";

/**
 * Typing is a strong "about to use the model" signal: while the smart
 * load/unload feature is on, it counts as activity (pausing the idle-unload
 * countdown — see `EngineManager::touch_activity`) and, if the model's asleep,
 * starts waking it up now instead of waiting for Send, so the first answer
 * feels faster. Shared by the New chat composer and the Writing Tools screens
 * (Translate/Correct/Improve) so every place the user types warms the model on
 * the same terms.
 *
 * Reads fresh store state on every keystroke rather than closing over
 * subscribed values, so a setting flipped mid-type takes effect at once
 * without needing to list every field as an effect dependency. Throttled so a
 * fast typist doesn't spam the backend.
 *
 * `suppressPreloadRef` — not "have I already preloaded this burst" (that's
 * already covered: once `useModel` kicks in, `engine.type` flips away from
 * "stopped" to "starting", so the condition below stops matching on its own)
 * — instead remembers "the user just explicitly unloaded the model mid-burst,
 * so don't undo that by reloading it on the next keystroke". It consumes (and
 * clears) the store's `userStoppedModel` flag the first time it observes it,
 * and itself resets once the draft empties — a later, fresh burst of typing
 * preloads normally again. The flag only suppresses when the draft was already
 * non-empty on the previous run: an unload made with an empty composer
 * happened before this burst started, so the first keystroke of the new draft
 * preloads as usual.
 */
export function useTypingModelPreload(draft: string) {
  const typingTouchRef = useRef(0);
  const suppressPreloadRef = useRef(false);
  const draftWasEmptyRef = useRef(true);

  useEffect(() => {
    const draftWasEmpty = draftWasEmptyRef.current;
    draftWasEmptyRef.current = draft.trim() === "";
    if (draft.trim() === "") {
      suppressPreloadRef.current = false;
      return;
    }
    const s = useStore.getState();
    if (!(s.settings?.autoUnloadEnabled ?? true) || activeChatBackend(s.settings, s.account) === "cloud")
      return;

    const now = Date.now();
    if (s.engine.type === "running" && now - typingTouchRef.current > 5_000) {
      typingTouchRef.current = now;
      void s.snoozeAutoUnload();
    }

    if (s.userStoppedModel) {
      if (!draftWasEmpty) suppressPreloadRef.current = true;
      useStore.setState({ userStoppedModel: false });
    }

    if (s.engine.type === "stopped" && !s.engineBusy && !suppressPreloadRef.current) {
      const selected = s.settings?.selectedModelId;
      const installed =
        !!selected && s.models.find((m) => m.spec.id === selected)?.status.type === "installed";
      if (installed) void s.useModel(selected as string);
    }
  }, [draft]);
}
