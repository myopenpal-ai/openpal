import i18n from "../i18n";
import type { UpdateCheckError } from "./types";

/** Turn a rejected `checkForUpdate` into the sentence Settings shows.
 *
 * Rust returns `{ code, message }` (see `UpdateCheckError` in
 * `crates/app/src/commands.rs`). Only the cases the UI can translate are
 * mapped; every other failure uses the Rust message, which is already safe to
 * show (offline, malformed feed, Android, not configured). */
export function updateCheckErrorMessage(err: unknown): string {
  if (isUpdateCheckError(err)) {
    if (err.code === "noPackage") {
      return i18n.t("settingsSheet.diagnostics.updates.errors.noPackage");
    }
    return err.message;
  }
  return String(err);
}

function isUpdateCheckError(err: unknown): err is UpdateCheckError {
  return (
    typeof err === "object" &&
    err !== null &&
    "code" in err &&
    typeof (err as { code: unknown }).code === "string" &&
    "message" in err &&
    typeof (err as { message: unknown }).message === "string"
  );
}
