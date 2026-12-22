//! The app-wide SQLCipher database — `<data_dir>/app.sqlite`. Holds every
//! store that used to be a plaintext JSON/raw file: conversations
//! (`crate::store`), projects (`crate::projects`), artifact metadata +
//! payloads (`crate::artifacts`), and the three single-document stores —
//! settings, custom models, plugin records (`crate::settings`/
//! `crate::custom`/`crate::plugin`).
//!
//! One connection, opened once at boot (`crates/app/src/state.rs`'s
//! `finish_unlock`, before the DEK is moved into `AppState`) and held for
//! the process's lifetime — there is exactly one of these, so it lives as a
//! plain `Arc<Mutex<Connection>>` field on `AppState`, not a cache keyed by
//! anything. Nothing here is model-callable, so there's no read-only/
//! writable split to worry about either — every access goes through narrow,
//! fixed-shape functions in the modules named above.
//!
//! Settings/custom-models/plugin-records each get their own singleton-row
//! table (`key TEXT PRIMARY KEY`, one literal `'current'` row,
//! `ON CONFLICT DO UPDATE`) rather than a generic shared key-value table —
//! there are only ever three possible keys, and this crate avoids generic
//! abstraction it doesn't need.
//!
//! Also holds `agent_audit` (`crate::agent::audit`) — the hash-chained
//! tool-call lifecycle log needs no key of its own once it's a table here,
//! since every row rides this connection's already-applied `PRAGMA key`.
//!
//! **Known gap, tracked deliberately rather than silently:** unlike skills
//! (`crate::skills::migrate_legacy_skills`, run from `finish_unlock` when
//! `app_db` is freshly created and a legacy `<data_dir>/skills/` directory
//! is found), **no equivalent migration exists yet for conversations,
//! projects, artifacts, settings, custom models, or plugin records.** An
//! install that already has plaintext `conversations/*.json`,
//! `projects/*.json`, `artifacts/*/*`, `settings.json`,
//! `custom-models.json`, or `plugins.json` on disk from before this store
//! existed will boot into a fresh, empty `app.sqlite` — those files are
//! never read, never migrated, and never deleted. Acceptable pre-launch
//! (no real user data exists to strand yet), but this must be built,
//! mirroring `migrate_legacy_skills`'s pattern for each store, before this
//! ships to anyone with an existing install — otherwise "your data is
//! encrypted" is false for every upgrading user, silently.

use crate::crypto::key::DataKey;
use rusqlite::Connection;
use std::path::Path;

/// Bumped whenever a new step is appended to [`migrate`]. There is
/// deliberately no generic migration framework — see this module's header.
pub const SCHEMA_VERSION: i64 = 15;

/// Failure while opening or migrating `app_db`.
#[derive(Debug, thiserror::Error)]
pub enum OpenError {
    #[error("{0}")]
    Sqlite(#[from] rusqlite::Error),
    /// Filesystem failure while swapping the freshly-exported encrypted
    /// database into place during a legacy portable conversion
    /// ([`encrypt_legacy_plaintext`]).
    #[error("io error: {0}")]
    Io(#[from] std::io::Error),
    /// `PRAGMA user_version` was left at something other than
    /// [`SCHEMA_VERSION`] after running every step in [`migrate`]'s ladder —
    /// in practice this means the database was already migrated by a newer
    /// build of the app (or a dev database left over from one), and this
    /// build has no ladder step to reconcile the gap. This used to be a
    /// `debug_assert_eq!`, which panicked instead of erroring — harmless in
    /// most contexts, but `app_db::open` runs inside a Tauri `setup()`
    /// callback that cannot unwind (see `crates/app/src/lib.rs`'s crash
    /// handler), so that panic used to abort the whole process with no
    /// message at all.
    #[error(
        "the database's schema version ({found}) doesn't match what this build of OpenPal \
         supports ({supported}). It was likely created by a different version of the app"
    )]
    SchemaVersionMismatch { found: i64, supported: i64 },
}

const SCHEMA_V1: &str = "
    CREATE TABLE conversations (
        id             TEXT PRIMARY KEY,
        title          TEXT NOT NULL,
        created_at_ms  INTEGER NOT NULL,
        updated_at_ms  INTEGER NOT NULL,
        message_count  INTEGER NOT NULL,
        task_type      TEXT NOT NULL,
        project_id     TEXT,
        -- Full serde_json::to_string_pretty(&Conversation) — see crate::store's
        -- own doc comment for why this stays a blob rather than being
        -- normalized: Conversation/ChatMessage are large, deeply nested, and
        -- have accumulated #[serde(default)] fields over years. The other
        -- columns are a read-optimization cache re-derived on every save();
        -- there is exactly one write path (crate::store::save) that is
        -- allowed to touch either the blob or the cache columns.
        data           TEXT NOT NULL
    );
    CREATE INDEX conversations_by_updated ON conversations (updated_at_ms DESC);
    CREATE INDEX conversations_by_project ON conversations (project_id);

    CREATE TABLE projects (
        id             TEXT PRIMARY KEY,
        name           TEXT NOT NULL,
        created_at_ms  INTEGER NOT NULL,
        updated_at_ms  INTEGER NOT NULL
    );

    -- artifact_id is only unique within one conversation, not globally
    -- (crate::artifacts's own doc comment) — composite key matches that.
    CREATE TABLE artifacts (
        conversation_id TEXT NOT NULL,
        id              TEXT NOT NULL,
        filename        TEXT NOT NULL,
        -- Always UTF-8 text, capped at crate::artifacts::MAX_ARTIFACT_BYTES,
        -- never streamed — TEXT, not BLOB, matches the actual data shape.
        content         TEXT NOT NULL,
        size_bytes      INTEGER NOT NULL,
        PRIMARY KEY (conversation_id, id)
    );

    CREATE TABLE settings       (key TEXT PRIMARY KEY, json TEXT NOT NULL);
    CREATE TABLE custom_models  (key TEXT PRIMARY KEY, json TEXT NOT NULL);
    CREATE TABLE plugin_records (key TEXT PRIMARY KEY, json TEXT NOT NULL);
    PRAGMA user_version = 1;";

/// Added by `crate::skills`'s move onto this database — see that module's
/// own header for why this is two tables rather than a `data` blob column.
const SCHEMA_V2: &str = "
    CREATE TABLE skills (
        slug        TEXT PRIMARY KEY,
        name        TEXT NOT NULL,
        description TEXT NOT NULL,
        body        TEXT NOT NULL
    );

    -- skill_slug is a plain TEXT column, not a SQL FOREIGN KEY — this
    -- codebase's established convention (see artifacts.conversation_id for
    -- the same choice): cascades are done explicitly in application code,
    -- not via ON DELETE CASCADE / PRAGMA foreign_keys, which nothing else
    -- in app_db turns on.
    CREATE TABLE skill_files (
        skill_slug  TEXT NOT NULL,
        path        TEXT NOT NULL,
        content     TEXT NOT NULL,
        PRIMARY KEY (skill_slug, path)
    );
    CREATE INDEX skill_files_by_skill ON skill_files (skill_slug);
    PRAGMA user_version = 2;";

/// Added by `crate::agent::audit`'s move onto this database — see that
/// module's own header for why the hash-chained log needs no key of its
/// own once it's a table here. `line` carries the same JSON-with-`prevHash`
/// shape `AuditLog::append` built for the old standalone file; `id`
/// (not `ts_ms`) is the chain's ordering column, since two events in the
/// same millisecond must still have an unambiguous order.
const SCHEMA_V3: &str = "
    CREATE TABLE agent_audit (
        id     INTEGER PRIMARY KEY AUTOINCREMENT,
        ts_ms  INTEGER NOT NULL,
        line   TEXT NOT NULL
    );
    CREATE INDEX agent_audit_by_ts ON agent_audit (ts_ms);
    PRAGMA user_version = 3;";

/// Added by `crate::remote`'s Remote Access feature (Settings → Devices):
/// `remote_access_config` is a fourth singleton-row store (see this module's
/// own header on why settings/custom-models/plugin-records each get their
/// own row rather than a generic key-value table) holding the gateway's
/// enabled flag, persisted port, and self-signed TLS cert/key — persisted
/// (unlike the engine's per-start random port) because a remote client
/// needs a *stable* address to reconnect to across desktop restarts/wakes,
/// especially over a port-forward or overlay-network path where re-running
/// LAN discovery isn't an option. `paired_devices` is a real multi-row
/// table, one row per device a pairing session has completed for; the
/// token itself is never stored, only a salted hash (`crate::remote::store`
/// mirrors `applock.rs`'s `hash_pin`/`new_salt` shape) so a stolen database
/// backup can't be replayed as a bearer token.
const SCHEMA_V4: &str = "
    CREATE TABLE remote_access_config (key TEXT PRIMARY KEY, json TEXT NOT NULL);

    CREATE TABLE paired_devices (
        id             TEXT PRIMARY KEY,
        name           TEXT NOT NULL,
        token_hash     TEXT NOT NULL,
        token_salt     TEXT NOT NULL,
        created_at_ms  INTEGER NOT NULL,
        last_seen_ms   INTEGER
    );
    PRAGMA user_version = 4;";

/// Added by `crate::sync::roster`'s move onto this database —
/// `docs/SYNC_PAIRING_PROTOCOL.md`'s "Group creation" step 5: the local
/// record of every device in this device's sync group, including itself
/// (`is_self`). Covered by this database's existing SQLCipher/DEK
/// encryption — no new wrap file needed, this is local metadata, not shared
/// secret material. `is_self` follows this crate's existing convention for
/// a SQL boolean column (`INTEGER`, `0`/`1` — same as every other integer
/// column here; nothing in `app_db` uses SQLite's nonstandard `BOOLEAN`
/// affinity name). Numbered V5 (not V4) because `crate::remote`'s Remote
/// Access feature independently claimed V4 for `remote_access_config`/
/// `paired_devices` on `main` first — same underlying pattern (a new
/// device/pairing-adjacent table), different feature, reconciled here by
/// simply ordering sync's migrations after Remote Access's rather than
/// picking a colliding number.
const SCHEMA_V5: &str = "
    CREATE TABLE sync_devices (
        device_id          TEXT PRIMARY KEY,
        identity_sign_pub  BLOB NOT NULL,
        box_pub            BLOB NOT NULL,
        label              TEXT NOT NULL,
        gen_added          INTEGER NOT NULL,
        is_self            INTEGER NOT NULL DEFAULT 0
    );
    PRAGMA user_version = 5;";

/// Phase 3 conversation-data sync (`docs/design/MULTI_DEVICE_SYNC.md`'s Phase 3,
/// the plan behind `crate::sync::conversations`/`crate::sync::field_versions`).
///
/// `sync_field_versions`: generic last-writer-wins version tracking, one
/// row per `(scope, row_key)` — `scope` names which table/field is being
/// versioned (`"projects"`/`"artifacts"`/`"settings"`/`"custom_models"` for
/// whole-row LWW on those existing tables; `"conversation_title"`/
/// `"conversation_project"` as two INDEPENDENT registers so editing one
/// never clobbers a concurrent edit to the other; `"conversation_snapshot"`
/// as the whole-conversation LWW fallback used when a rewrite/truncation is
/// detected). `row_key` is the row's own primary key (`"current"` for the
/// singleton settings/custom_models tables).
///
/// `sync_message_ops`: the per-message append-log conversations' messages
/// merge through instead of LWW-replacing — `op_id` is
/// `"{hlc_ms}-{hlc_counter}-{hlc_device_id}"`, `tombstoned` excludes an op
/// from the canonical-order recompute (set when a rewrite supersedes it).
///
/// `sync_outbox`: locally-queued encrypted envelopes waiting to be pushed
/// to the relay, written in the SAME transaction as the local write that
/// produced them (see `crate::sync::conversations::apply`'s doc comment)
/// so a crash between \"saved locally\" and \"queued to send\" can't happen.
const SCHEMA_V6: &str = "
    CREATE TABLE sync_field_versions (
        scope         TEXT NOT NULL,
        row_key       TEXT NOT NULL,
        hlc_ms        INTEGER NOT NULL,
        hlc_counter   INTEGER NOT NULL,
        hlc_device_id TEXT NOT NULL,
        PRIMARY KEY (scope, row_key)
    );
    CREATE TABLE sync_message_ops (
        op_id           TEXT PRIMARY KEY,
        conversation_id TEXT NOT NULL,
        hlc_ms          INTEGER NOT NULL,
        hlc_counter     INTEGER NOT NULL,
        hlc_device_id   TEXT NOT NULL,
        message_json    TEXT NOT NULL,
        tombstoned      INTEGER NOT NULL DEFAULT 0
    );
    CREATE INDEX sync_message_ops_by_conv
        ON sync_message_ops (conversation_id, tombstoned, hlc_ms, hlc_counter, hlc_device_id);
    CREATE TABLE sync_outbox (
        envelope_id   TEXT PRIMARY KEY,
        mailbox_id    TEXT NOT NULL,
        ciphertext    BLOB NOT NULL,
        created_at_ms INTEGER NOT NULL
    );
    PRAGMA user_version = 6;";

/// Adds a bearer-token expiry to `paired_devices` (`crate::remote::store`).
/// Previously a paired device's token never expired — a captured/logged
/// token granted indefinite access. Backfills existing rows to
/// `created_at_ms + 90d` (`crate::remote::store::TOKEN_LIFETIME_MS`) so an
/// upgrading install doesn't retroactively lock out devices paired before
/// this column existed.
const SCHEMA_V7: &str = "
    ALTER TABLE paired_devices ADD COLUMN expires_at_ms INTEGER NOT NULL DEFAULT 0;
    UPDATE paired_devices SET expires_at_ms = created_at_ms + 7776000000 WHERE expires_at_ms = 0;
    PRAGMA user_version = 7;";

/// The authoritative, persisted "current sync-key generation" register
/// (`crate::sync::key_state`) — previously nothing played this role.
/// `crate::sync::pairing::next_gen_n` recomputed `max(sync_devices.gen_added)`,
/// which is write-once pairing metadata, not a live counter, so it never
/// actually advanced after a device-removal key rotation. Singleton row
/// (`CHECK (id = 1)`, same idiom as `remote_access_config`'s
/// `key = 'current'`, but typed integer columns since this needs arithmetic
/// comparison, not just blob storage). `envelopes_since_rotation` backs the
/// count-based half of the periodic-rotation trigger (see
/// `docs/SYNC_PAIRING_PROTOCOL.md`'s \"Revocation and rotation\").
const SCHEMA_V8: &str = "
    CREATE TABLE sync_key_state (
        id                       INTEGER PRIMARY KEY CHECK (id = 1),
        current_gen_n            INTEGER NOT NULL DEFAULT 0,
        key_installed_at_ms      INTEGER NOT NULL DEFAULT 0,
        envelopes_since_rotation INTEGER NOT NULL DEFAULT 0
    );
    PRAGMA user_version = 8;";

/// Phase 4 artifact sync's local dedup cache (`crate::sync::
/// artifact_push_state`) — one row per `(conversation_id, artifact_id)`
/// recording the SHA-256 hex digest of the content that was last *enqueued*
/// for sync, so the periodic reconciliation sweep
/// (`crate::sync::artifact_sweep`) can tell \"already pushed, nothing
/// changed\" from \"new or edited since last sweep\" without re-sending
/// unchanged content every pass. Deliberately a separate table from
/// `sync_field_versions`: that table answers \"who wins a cross-device
/// conflict\" (an `Hlc`), this one answers \"is the current content the
/// same thing I already queued\" (a content hash) — a local-only dedup
/// cache never itself synced or compared against a remote value, not a
/// version register.
const SCHEMA_V9: &str = "
    CREATE TABLE sync_artifact_push_state (
        conversation_id TEXT NOT NULL,
        artifact_id     TEXT NOT NULL,
        content_hash    TEXT NOT NULL,
        PRIMARY KEY (conversation_id, artifact_id)
    );
    PRAGMA user_version = 9;";

/// The sidebar's "Pin" conversation-row action. It rides along in
/// `crate::store::save`'s row the same way `sampling`/`context_length`/
/// `task_type` already do, and is synced through its own
/// `sync_field_versions` register (`"conversation_pinned"`, like
/// `conversation_title`/`conversation_project`) so a pin keeps the
/// conversation out of every paired device's "Delete old conversations"
/// cleanup. It was device-local when this step shipped; a pin made before
/// that changed syncs the next time it is toggled. Same `INTEGER 0/1` convention as
/// `sync_devices.is_self` (SCHEMA_V5) — nothing in `app_db` uses SQLite's
/// nonstandard `BOOLEAN` affinity name.
const SCHEMA_V10: &str = "
    ALTER TABLE conversations ADD COLUMN pinned INTEGER NOT NULL DEFAULT 0;
    PRAGMA user_version = 10;";

/// A pure version-ladder marker — `ChatMessage.id`/`Conversation.branches`
/// (edit/retry history) ride inside the existing `conversations.data` JSON
/// blob, so no `ALTER TABLE`/new column is needed here. This step exists
/// solely so [`open`] can tell `crate::state::finish_unlock` "a
/// pre-existing (non-fresh) database just crossed this version," gating a
/// one-time call to `crate::store::backfill_message_ids` the same way
/// `app_db_was_fresh` already gates `crate::skills::migrate_legacy_skills`
/// — see `backfill_message_ids`'s doc comment for why a random
/// `#[serde(default)]` id isn't safe to rely on without this explicit,
/// persisted, run-exactly-once backfill.
const SCHEMA_V11: &str = "PRAGMA user_version = 11;";

/// The sidebar's "New reply" hint: a reply finished while its conversation
/// wasn't in front of the user. A column only, never inside the `data` JSON
/// blob — `crate::store::save` writes every other cache column from the
/// `Conversation` it is handed, and the frontend saves its in-memory copy of
/// a conversation at points that have nothing to do with being read, so a
/// field there would be flipped back by whichever stale copy saved last.
/// `crate::store::set_unread` is its only writer (`store::save` leaves it
/// alone). Like `pinned` (SCHEMA_V10) it is synced, as its own
/// independent LWW register — see `crate::sync::field_versions`'s
/// `"conversation_unread"` scope. `DEFAULT 0`, so every conversation that
/// existed before this step upgrades as read.
const SCHEMA_V12: &str = "
    ALTER TABLE conversations ADD COLUMN unread INTEGER NOT NULL DEFAULT 0;
    PRAGMA user_version = 12;";

/// Settings → Your data's automatic backup (`crate::backup`): a fifth
/// singleton-row store holding the user's choices (on/off, folder, how
/// often) and how the last run went. Its own table rather than fields on
/// `settings` because it describes *this* device — a folder path on this
/// disk — so it must never travel inside an export or come back with a
/// restore, and because the background job writes its status while the UI
/// may be saving `Settings` wholesale.
const SCHEMA_V13: &str = "
    CREATE TABLE backup_config (key TEXT PRIMARY KEY, json TEXT NOT NULL);
    PRAGMA user_version = 13;";

/// Saved-for-later Hugging Face references. Local-only exploration state,
/// deliberately not part of sync/export. Singleton-row JSON like custom_models.
const SCHEMA_V14: &str = "
    CREATE TABLE interest_models (key TEXT PRIMARY KEY, json TEXT NOT NULL);
    PRAGMA user_version = 14;";

/// No schema change: this version is the one-time data-migration marker for
/// installing the default `/create-skill` on existing databases. The actual
/// insert runs in `crate::state::finish_unlock` once settings are loaded, so
/// it can pick the right language. Bumping the version is what keeps that
/// insert from running again after the user deletes the skill.
const SCHEMA_V15: &str = "PRAGMA user_version = 15;";

/// Bring `conn`'s schema up to [`SCHEMA_VERSION`]. Ladder shape (`if
/// version == N { ...; version = N+1 }`) — a fresh install has no existing
/// data to carry forward (the one-time migration of pre-existing plaintext
/// installs is separate, per-store work — see e.g. `crate::skills`'s own
/// `migrate_legacy_skills`).
pub(crate) fn migrate(conn: &Connection) -> Result<(), OpenError> {
    let mut version: i64 = conn.query_row("PRAGMA user_version", [], |row| row.get(0))?;
    if version == 0 {
        conn.execute_batch(SCHEMA_V1)?;
        version = 1;
    }
    if version == 1 {
        conn.execute_batch(SCHEMA_V2)?;
        version = 2;
    }
    if version == 2 {
        conn.execute_batch(SCHEMA_V3)?;
        version = 3;
    }
    if version == 3 {
        conn.execute_batch(SCHEMA_V4)?;
        version = 4;
    }
    if version == 4 {
        conn.execute_batch(SCHEMA_V5)?;
        version = 5;
    }
    if version == 5 {
        conn.execute_batch(SCHEMA_V6)?;
        version = 6;
    }
    if version == 6 {
        conn.execute_batch(SCHEMA_V7)?;
        version = 7;
    }
    if version == 7 {
        conn.execute_batch(SCHEMA_V8)?;
        version = 8;
    }
    if version == 8 {
        conn.execute_batch(SCHEMA_V9)?;
        version = 9;
    }
    if version == 9 {
        conn.execute_batch(SCHEMA_V10)?;
        version = 10;
    }
    if version == 10 {
        conn.execute_batch(SCHEMA_V11)?;
        version = 11;
    }
    if version == 11 {
        conn.execute_batch(SCHEMA_V12)?;
        version = 12;
    }
    if version == 12 {
        conn.execute_batch(SCHEMA_V13)?;
        version = 13;
    }
    if version == 13 {
        conn.execute_batch(SCHEMA_V14)?;
        version = 14;
    }
    if version == 14 {
        conn.execute_batch(SCHEMA_V15)?;
        version = 15;
    }
    if version != SCHEMA_VERSION {
        return Err(OpenError::SchemaVersionMismatch {
            found: version,
            supported: SCHEMA_VERSION,
        });
    }
    Ok(())
}

/// Opens (creating the file and its parent directory if absent) and brings
/// the schema up to date. `dek: Some` keys the connection (`PRAGMA key` —
/// the encrypted, password-protected layout); `dek: None` opens a plaintext
/// database, the "no password = no encryption" layout of an install with no
/// password set (see `crates/app`'s bootstrap for the optional-password
/// model). Returns `(connection, was_fresh, version_before)`:
/// `was_fresh` is whether this was a brand-new database (`user_version`
/// was `0` before migrating) — `crate::state::finish_unlock` uses this to
/// decide whether a legacy on-disk store (e.g. `crate::skills`'s old
/// `<data_dir>/skills/` files) needs a one-time migration into it, versus
/// this being an ordinary steady-state relaunch. `version_before` is the
/// raw `user_version` seen before migrating (not just a freshness bit) —
/// `finish_unlock` also uses it to gate `crate::store::backfill_message_ids`'s
/// one-time run on `version_before < 11`, the same shape as the `was_fresh`
/// gate but for a migration that only pre-existing (not brand-new)
/// databases need.
pub fn open(path: &Path, dek: Option<&DataKey>) -> Result<(Connection, bool, i64), OpenError> {
    if let Some(parent) = path.parent() {
        let _ = std::fs::create_dir_all(parent);
    }
    let conn = Connection::open(path)?;
    if let Some(dek) = dek {
        crate::crypto::sqlcipher::apply_key(&conn, dek)?;
    }
    let version_before: i64 = conn.query_row("PRAGMA user_version", [], |row| row.get(0))?;
    let was_fresh = version_before == 0;
    migrate(&conn)?;
    Ok((conn, was_fresh, version_before))
}

/// The one plaintext→encrypted conversion left in this crate: reads a
/// **legacy portable** `app.sqlite` that predates encryption (plaintext
/// SQLite, no key hierarchy) — or a current no-password install whose
/// password is being set (SQLCipher-keyed re-creation is the one supported
/// plaintext→encrypted conversion) — so the password-creation migration can
/// adopt its rows in place. An `Err` (a file that's already keyed, or not a
/// SQLite database at all) means "not a plaintext store" — the caller falls
/// through to ordinary `open`.
///
/// SQLCipher cannot re-key a plaintext database in place: as soon as a key
/// is applied, every page is treated as ciphertext and even a bare write
/// fails with "file is not a database". The supported plaintext→encrypted
/// conversion is re-creating the database via `sqlcipher_export`, so this
/// writes a fresh, keyed sibling file next to `path` and swaps it in once
/// it's fully written. Row content is preserved (every table's data is
/// copied verbatim through `sqlcipher_export`); the app's identifiers are
/// text keys, so nothing depends on SQLite rowids surviving.
///
/// Deliberately *not* part of [`open`]'s keyed path: steady-state code
/// opens with a key (or, on a no-password install, with `None`), and this
/// helper is one-shot-and-explicit so the plaintext→encrypted boundary
/// stays honest.
pub fn encrypt_legacy_plaintext(path: &Path, dek: &DataKey) -> Result<(), OpenError> {
    // A sibling path (same directory) so the final swap is a same-filesystem
    // rename. Cleaned up on any failure.
    let tmp = path.with_extension("encrypting.sqlite");
    let conn = Connection::open(path)?;
    // `sqlcipher_export` copies schema and rows but not the attached
    // database's `user_version` (a per-file connection property), so capture
    // the source's and restore it on the new file — otherwise a migrated
    // database would look fresh (version 0) to `open`, which would re-run
    // every `CREATE TABLE` against an already-populated schema and fail.
    let version: i64 = conn.query_row("PRAGMA user_version", [], |row| row.get(0))?;
    let hex = crate::crypto::sqlcipher::attach_key_clause(dek);
    let result = conn.execute_batch(&format!(
        "ATTACH DATABASE '{}' AS encrypted {}; \
         SELECT sqlcipher_export('encrypted'); \
         PRAGMA encrypted.user_version = {version}; \
         DETACH DATABASE encrypted;",
        tmp.display(),
        hex.as_str()
    ));
    drop(conn);
    if let Err(e) = result {
        let _ = std::fs::remove_file(&tmp);
        return Err(OpenError::from(e));
    }
    std::fs::rename(&tmp, path)?;
    Ok(())
}

/// The reverse of [`encrypt_legacy_plaintext`]: turns a keyed (`PRAGMA key`)
/// `app.sqlite` back into a plaintext SQLite database, in place, via the
/// same `sqlcipher_export` re-creation trick — used by the remove-password
/// flow (`crates/app`'s `commands::remove_password`) so that "no password =
/// no encryption" holds all the way down to the database file itself.
///
/// Works symmetrically to the encrypting direction: the keyed connection
/// reads the encrypted source and `sqlcipher_export` copies every table into
/// a fresh, unkeyed sibling file (page writes through the attached plaintext
/// connection are plaintext), `user_version` is carried over, and the new
/// file is swapped in over `path` once fully written. Idempotence is the
/// caller's concern: running this against a database that is already
/// plaintext is not meaningful, and the caller must already hold whatever
/// guarantees it needs (in practice the `app_db` lock) that no other writer
/// touches `path` mid-conversion.
pub fn decrypt_to_plaintext(path: &Path, dek: &DataKey) -> Result<(), OpenError> {
    // A sibling path (same directory) so the final swap is a same-filesystem
    // rename. Cleaned up on any failure.
    let tmp = path.with_extension("decrypting.sqlite");
    let conn = Connection::open(path)?;
    crate::crypto::sqlcipher::apply_key(&conn, dek)?;
    // `sqlcipher_export` copies schema and rows but not the attached
    // database's `user_version` (a per-file connection property), so capture
    // the source's and restore it on the new file — otherwise a converted
    // database would look fresh (version 0) to `open`, which would re-run
    // every `CREATE TABLE` against an already-populated schema and fail.
    let version: i64 = conn.query_row("PRAGMA user_version", [], |row| row.get(0))?;
    let result = conn.execute_batch(&format!(
        // `KEY ""` is SQLCipher's plaintext attach: an attached database
        // would otherwise inherit this connection's key (ATTACH + the
        // connection's `PRAGMA key` means "also encrypted under the same
        // key"), and the whole point here is the reverse.
        "ATTACH DATABASE '{}' AS plaintext KEY \"\"; \
         SELECT sqlcipher_export('plaintext'); \
         PRAGMA plaintext.user_version = {version}; \
         DETACH DATABASE plaintext;",
        tmp.display(),
    ));
    drop(conn);
    if let Err(e) = result {
        let _ = std::fs::remove_file(&tmp);
        return Err(OpenError::from(e));
    }
    std::fs::rename(&tmp, path)?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A stable test items key — every test connection below must be keyed.
    fn test_dek() -> DataKey {
        DataKey::from_bytes([0x42; 32])
    }

    #[test]
    fn open_creates_file_and_is_idempotent() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("app.sqlite");
        assert!(!path.exists());

        drop(open(&path, Some(&test_dek())).unwrap());
        assert!(path.exists());

        // Re-opening must not wipe the schema (the CREATE TABLE guard only
        // fires once, on user_version == 0).
        let (conn, _, _) = open(&path, Some(&test_dek())).unwrap();
        let version: i64 = conn
            .query_row("PRAGMA user_version", [], |r| r.get(0))
            .unwrap();
        assert_eq!(version, SCHEMA_VERSION);
    }

    #[test]
    fn open_reports_freshness_correctly() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("app.sqlite");

        let (_conn, was_fresh, _) = open(&path, Some(&test_dek())).unwrap();
        assert!(was_fresh, "a brand-new file must report fresh");

        let (_conn, was_fresh, _) = open(&path, Some(&test_dek())).unwrap();
        assert!(
            !was_fresh,
            "re-opening an existing database must not report fresh"
        );
    }

    #[test]
    fn open_creates_every_table() {
        let dir = tempfile::tempdir().unwrap();
        let (conn, _, _) = open(&dir.path().join("app.sqlite"), Some(&test_dek())).unwrap();
        for table in [
            "conversations",
            "projects",
            "artifacts",
            "settings",
            "custom_models",
            "plugin_records",
            "skills",
            "skill_files",
            "agent_audit",
            "remote_access_config",
            "paired_devices",
            "sync_devices",
            "sync_field_versions",
            "sync_message_ops",
            "sync_outbox",
            "sync_artifact_push_state",
            "backup_config",
        ] {
            conn.query_row(&format!("SELECT COUNT(*) FROM {table}"), [], |r| {
                r.get::<_, i64>(0)
            })
            .unwrap_or_else(|e| panic!("table {table} missing or unqueryable: {e}"));
        }
    }

    #[test]
    fn keyed_open_does_not_produce_a_plaintext_readable_file() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("app.sqlite");
        drop(open(&path, Some(&test_dek())).unwrap());
        let bytes = std::fs::read(&path).unwrap();
        assert!(!bytes.starts_with(b"SQLite format 3\0"));
    }

    #[test]
    fn correct_key_reopens() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("app.sqlite");
        {
            let (conn, _, _) = open(&path, Some(&test_dek())).unwrap();
            conn.execute(
                "INSERT INTO settings (key, json) VALUES ('current', '{}')",
                [],
            )
            .unwrap();
        }
        let (conn, _, _) = open(&path, Some(&test_dek())).unwrap();
        let json: String = conn
            .query_row("SELECT json FROM settings WHERE key = 'current'", [], |r| {
                r.get(0)
            })
            .unwrap();
        assert_eq!(json, "{}");
    }

    #[test]
    fn wrong_key_fails_to_open() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("app.sqlite");
        drop(open(&path, Some(&DataKey::random())).unwrap());
        assert!(open(&path, Some(&DataKey::random())).is_err());
    }

    #[test]
    fn encrypt_legacy_plaintext_keys_a_legacy_plaintext_file_in_place() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("app.sqlite");
        // A legacy portable `app.sqlite`: plaintext SQLite with rows, no
        // key ever applied.
        {
            let conn = Connection::open(&path).unwrap();
            conn.execute_batch(
                "CREATE TABLE t (x INTEGER); INSERT INTO t VALUES (1); PRAGMA user_version = 13;",
            )
            .unwrap();
        }
        let raw = std::fs::read(&path).unwrap();
        assert!(
            raw.starts_with(b"SQLite format 3\0"),
            "legacy file is plaintext"
        );

        encrypt_legacy_plaintext(&path, &test_dek()).unwrap();

        // Now keyed: an ordinary keyed open works and sees the rows.
        let (conn, was_fresh, _) = open(&path, Some(&test_dek())).unwrap();
        assert!(!was_fresh);
        let count: i64 = conn
            .query_row("SELECT COUNT(*) FROM t", [], |r| r.get(0))
            .unwrap();
        assert_eq!(count, 1);
        let bytes = std::fs::read(&path).unwrap();
        assert!(
            !bytes.starts_with(b"SQLite format 3\0"),
            "now encrypted at rest"
        );
    }

    #[test]
    fn encrypt_legacy_plaintext_rejects_a_database_keyed_with_another_key() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("app.sqlite");
        drop(open(&path, Some(&test_dek())).unwrap());
        // The legacy path must not silently re-key (or destroy) a database
        // that's already encrypted under a different key.
        assert!(encrypt_legacy_plaintext(&path, &DataKey::random()).is_err());
    }

    #[test]
    fn unkeyed_open_yields_a_plaintext_readable_database() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("app.sqlite");
        // `None` is the no-password layout: no `PRAGMA key`, so the file is
        // ordinary plaintext SQLite (the Standard Notes "no account, no
        // passcode = device database not encrypted" model).
        let (conn, was_fresh, _) = open(&path, None).unwrap();
        assert!(was_fresh);
        conn.execute(
            "INSERT INTO settings (key, json) VALUES ('current', '{}')",
            [],
        )
        .unwrap();
        drop(conn);

        let bytes = std::fs::read(&path).unwrap();
        assert!(
            bytes.starts_with(b"SQLite format 3\0"),
            "an unkeyed database must be plaintext-readable at rest"
        );
        // And it reopens unkeyed, still seeing the row.
        let (conn, was_fresh, _) = open(&path, None).unwrap();
        assert!(!was_fresh);
        let json: String = conn
            .query_row("SELECT json FROM settings WHERE key = 'current'", [], |r| {
                r.get(0)
            })
            .unwrap();
        assert_eq!(json, "{}");
    }

    #[test]
    fn decrypt_to_plaintext_round_trips_a_keyed_database() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("app.sqlite");
        // A keyed database with a row, exactly as a password-protected
        // install's `app.sqlite` looks.
        {
            let (conn, _, _) = open(&path, Some(&test_dek())).unwrap();
            conn.execute(
                "INSERT INTO settings (key, json) VALUES ('current', '{}')",
                [],
            )
            .unwrap();
        }
        assert!(
            !std::fs::read(&path)
                .unwrap()
                .starts_with(b"SQLite format 3\0"),
            "keyed before the conversion"
        );

        decrypt_to_plaintext(&path, &test_dek()).unwrap();

        // Now plaintext: the row survives, readable without any key, and
        // the schema version is carried over (an already-populated database
        // must not look fresh).
        let (conn, was_fresh, version_before) = open(&path, None).unwrap();
        assert!(
            !was_fresh,
            "user_version must be carried across the conversion"
        );
        assert_eq!(
            version_before, SCHEMA_VERSION,
            "the converted database keeps its schema version"
        );
        let json: String = conn
            .query_row("SELECT json FROM settings WHERE key = 'current'", [], |r| {
                r.get(0)
            })
            .unwrap();
        assert_eq!(json, "{}");
        assert!(
            std::fs::read(&path)
                .unwrap()
                .starts_with(b"SQLite format 3\0"),
            "plaintext after the conversion"
        );
    }

    #[test]
    fn conversations_from_before_v12_upgrade_as_read() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("app.sqlite");
        {
            let conn = Connection::open(&path).unwrap();
            for step in [
                SCHEMA_V1, SCHEMA_V2, SCHEMA_V3, SCHEMA_V4, SCHEMA_V5, SCHEMA_V6, SCHEMA_V7,
                SCHEMA_V8, SCHEMA_V9, SCHEMA_V10, SCHEMA_V11,
            ] {
                conn.execute_batch(step).unwrap();
            }
            conn.execute(
                "INSERT INTO conversations \
                 (id, title, created_at_ms, updated_at_ms, message_count, task_type, project_id, pinned, data) \
                 VALUES ('conv-1', 'Old chat', 1, 2, 0, '\"general\"', NULL, 0, '{}')",
                [],
            )
            .unwrap();
        }
        // A pre-encryption legacy store is plaintext on disk — adopt it
        // under the items key the same way the portable migration does
        // (keychain installs were already keyed; this is the portable half).
        encrypt_legacy_plaintext(&path, &test_dek()).unwrap();

        let (conn, _, version_before) = open(&path, Some(&test_dek())).unwrap();
        assert_eq!(version_before, 11);
        let unread: bool = conn
            .query_row(
                "SELECT unread FROM conversations WHERE id = 'conv-1'",
                [],
                |r| r.get(0),
            )
            .unwrap();
        assert!(
            !unread,
            "a conversation from before the upgrade must not show as unread"
        );
    }

    #[test]
    fn a_schema_version_this_build_does_not_recognize_errors_instead_of_panicking() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("app.sqlite");
        {
            // Bump the version from a keyed connection — a plain `open`
            // without the key can't even read the header of an encrypted
            // database, let alone write to it.
            let (conn, _, _) = open(&path, Some(&test_dek())).unwrap();
            conn.execute_batch(&format!("PRAGMA user_version = {}", SCHEMA_VERSION + 1))
                .unwrap();
        }
        match open(&path, Some(&test_dek())) {
            Err(OpenError::SchemaVersionMismatch { found, supported }) => {
                assert_eq!(found, SCHEMA_VERSION + 1);
                assert_eq!(supported, SCHEMA_VERSION);
            }
            other => panic!("expected SchemaVersionMismatch, got {other:?}"),
        }
    }
}
