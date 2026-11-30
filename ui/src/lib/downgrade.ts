import { resetTimeLabel } from "./format";

/** The one model substitution the cloud backend makes, keyed by the value of
 * its `X-OpenPal-Downgraded` response header.
 *
 * The better source is the reply stream's own `model` field
 * (`ChatEvent.cloudDowngraded.servedModelId`), used whenever the backend
 * sends it. This table is the fallback for a backend that only sends the
 * header, and it is why an unknown reason is never silent: the notice still
 * renders, it just doesn't name a model. Ids are catalog ids (stable, finite),
 * never display names — the name is resolved from `cloudModels`.
 *
 * `downgrade.test.ts` checks every id here still exists in the vendored
 * catalog fixture, so a catalog rename can't quietly turn this into a guess. */
export const SERVED_CLOUD_MODEL_BY_REASON: Record<string, string> = {
  "pro-daily-cap": "openpal/fast-cloud",
};

/** The catalog id a downgrade reason maps to, or `null` for a reason this
 * build doesn't know (the notice then renders without a model name). */
export function servedModelIdFor(reason: string | null | undefined): string | null {
  if (!reason) return null;
  return SERVED_CLOUD_MODEL_BY_REASON[reason] ?? null;
}

/** What `CloudDowngradeNotice` can honestly say, from the store's downgrade
 * entry and the account snapshot. Either half may be missing; never both
 * silently, because the component falls back to "a different model" — it
 * always shows *something*.
 *
 * The model name comes from `cloudModels` rather than the id, so a beginner
 * never talks to a machine id — and an id the catalog doesn't know yields
 * `null` instead of displaying it raw. The reset instant is only labelled
 * while it is still in the future: a past one means this client cached a
 * snapshot from before the reset, and a stale time ("resets yesterday") is
 * worse than no time at all. `now` exists so tests can pin the clock. */
export function downgradeNoticeCopy(
  entry: { reason: string; servedModelId: string | null } | undefined,
  cloudModels: { id: string; name: string }[] | null | undefined,
  resetsAt: string | null | undefined,
  now: number = Date.now(),
): { servedModelName: string | null; resetLabel: string | null } {
  if (!entry) return { servedModelName: null, resetLabel: null };

  const servedModelId = entry.servedModelId ?? servedModelIdFor(entry.reason);
  const servedModelName =
    (servedModelId && cloudModels?.find((m) => m.id === servedModelId)?.name) || null;

  const inTheFuture = !!resetsAt && Date.parse(resetsAt) > now;
  const label = inTheFuture ? resetTimeLabel(resetsAt) : "";
  return { servedModelName, resetLabel: label === "" ? null : label };
}
