//! Saved-for-later Hugging Face files. A local interest list only: separate
//! from installed custom models and from settings favorites. Entries are
//! validated references — no sizes, checksums, or URLs are trusted from or
//! stored in this table; downloading always re-resolves them on the server.

use crate::huggingface;
use crate::types::HfFileRef;
use crate::{Error, Result};
use rusqlite::{params, Connection, OptionalExtension};

pub const TABLE: &str = "interest_models";

#[derive(Debug, Clone, Default)]
pub struct InterestList {
    entries: Vec<HfFileRef>,
}

impl InterestList {
    pub fn all(&self) -> &[HfFileRef] {
        &self.entries
    }

    /// Validate, normalize and add a reference. Duplicate repo/revision/file
    /// triples are a no-op. Returns true when the list changed.
    pub fn add(&mut self, mut entry: HfFileRef) -> Result<bool> {
        entry.repo_id = entry.repo_id.trim().to_string();
        entry.revision = entry.revision.trim().to_string();
        entry.file_path = entry.file_path.trim().to_string();
        huggingface::validate_file_ref(&entry.repo_id, &entry.revision, &entry.file_path)?;
        if self.entries.contains(&entry) {
            return Ok(false);
        }
        self.entries.push(entry);
        Ok(true)
    }

    /// Idempotent removal. Returns true when an entry was present.
    pub fn remove(&mut self, entry: &HfFileRef) -> bool {
        let before = self.entries.len();
        self.entries.retain(|e| e != entry);
        self.entries.len() != before
    }

    pub fn contains(&self, entry: &HfFileRef) -> bool {
        self.entries.contains(entry)
    }
}

pub fn load(conn: &Connection) -> InterestList {
    let row: Option<String> = conn
        .query_row(
            "SELECT json FROM interest_models WHERE key = 'current'",
            [],
            |row| row.get(0),
        )
        .optional()
        .unwrap_or(None);
    let Some(raw) = row else {
        return InterestList::default();
    };
    match serde_json::from_str::<Vec<HfFileRef>>(&raw) {
        Ok(entries) => {
            let mut list = InterestList::default();
            for entry in entries {
                if let Err(e) = list.add(entry) {
                    tracing::warn!("dropping invalid interest entry: {e}");
                }
            }
            list
        }
        Err(e) => {
            tracing::warn!("interest list row is corrupt ({e}); starting empty");
            InterestList::default()
        }
    }
}

pub fn save(conn: &Connection, list: &InterestList) -> Result<()> {
    let json = serde_json::to_string_pretty(&list.entries)?;
    conn.execute(
        "INSERT INTO interest_models (key, json) VALUES ('current', ?1)
         ON CONFLICT(key) DO UPDATE SET json = excluded.json",
        params![json],
    )?;
    Ok(())
}

/// Resolve a persisted interest entry to the canonical URL used for matching
/// a downloaded custom model. Only call after validation (entries loaded from
/// the table are validated on load; new ones on add).
pub fn resolved_url(entry: &HfFileRef) -> Result<String> {
    huggingface::validate_file_ref(&entry.repo_id, &entry.revision, &entry.file_path)?;
    Ok(huggingface::resolve_url(
        &entry.repo_id,
        &entry.revision,
        &entry.file_path,
    ))
}

/// Convenience for the load test and callers that want a friendly invalid
/// input error instead of a panic.
pub fn validated(entry: HfFileRef) -> Result<HfFileRef> {
    if entry.repo_id.is_empty() || entry.file_path.is_empty() {
        return Err(Error::Download(
            "That Hugging Face file reference is incomplete.".to_string(),
        ));
    }
    Ok(entry)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::app_db;

    fn entry(path: &str) -> HfFileRef {
        HfFileRef {
            repo_id: "owner/repo".to_string(),
            revision: "main".to_string(),
            file_path: path.to_string(),
        }
    }

    #[test]
    fn add_dedupes_and_remove_is_idempotent() {
        let mut list = InterestList::default();
        assert!(list.add(entry("a.gguf")).unwrap());
        assert!(!list.add(entry("a.gguf")).unwrap());
        assert!(list.contains(&entry("a.gguf")));
        assert!(list.remove(&entry("a.gguf")));
        assert!(!list.remove(&entry("a.gguf")));
    }

    #[test]
    fn add_rejects_traversal_and_unsafe_paths() {
        let mut list = InterestList::default();
        for bad in [
            "../x.gguf",
            "/x.gguf",
            "a//b.gguf",
            "a/./b.gguf",
            "a b.gguf",
        ] {
            assert!(list.add(entry(bad)).is_err(), "{bad:?} should be rejected");
        }
        assert!(list.all().is_empty());
    }

    #[test]
    fn persists_round_trip_and_corrupt_row_is_empty() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("app.sqlite");
        let (conn, _, _) = app_db::open(&path, None).unwrap();
        let mut list = InterestList::default();
        list.add(entry("q4.gguf")).unwrap();
        save(&conn, &list).unwrap();
        assert_eq!(load(&conn).all(), list.all());

        conn.execute(
            "UPDATE interest_models SET json = '{bad' WHERE key = 'current'",
            [],
        )
        .unwrap();
        assert!(load(&conn).all().is_empty());
    }
}
