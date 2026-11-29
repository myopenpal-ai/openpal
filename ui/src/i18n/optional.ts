import i18n from ".";

/** The cloud retention sentence — published copy owned by the privacy
 * workstream, so it is allowed not to exist yet.
 *
 * Both locales declare `chatView.cloudBeta.retention` with an empty value
 * today; that keeps `keys.test.ts`'s en/fr parity honest and lets the code
 * that renders the sentence ship without a build flag. `i18n.t` cannot be the
 * presence test on its own — for a missing *or empty* resource it answers with
 * the key itself, so `t(key) !== ""` would put `chatView.cloudBeta.retention`
 * on screen. Callers render the surrounding block (the composer line's second
 * half, the Settings → Your data paragraph) only when this returns text, so
 * filling in the resource is the entire remaining work. */
export function cloudRetentionSentence(): string {
  const key = "chatView.cloudBeta.retention";
  const value = i18n.t(key);
  return value === key ? "" : value;
}
