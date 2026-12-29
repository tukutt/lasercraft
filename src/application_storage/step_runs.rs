//! What is known of the steps of designs that need a change of tool, one row
//! for each sheet of a project. The session decides what a row holds; the key
//! is a digest, so no file name is stored in clear.
use super::*;
use sha2::{Digest, Sha256};

/// Runs kept; the ones written longest ago go first.
const MAX_RUNS: usize = 200;
const MAX_BYTES: usize = 1024 * 1024;

/// The row for a sheet of the project saved at `path`, or of the unsaved
/// project `document_id`. A copy of the file has another path: another row.
pub(crate) fn step_run_key(path: Option<&str>, document_id: &str, sheet: u64) -> String {
    let project = match path {
        Some(path) => dunce::canonicalize(path)
            .unwrap_or_else(|_| PathBuf::from(path))
            .to_string_lossy()
            .into_owned(),
        None => format!("unsaved\0{document_id}"),
    };
    format!(
        "step_run:{:x}",
        Sha256::digest(format!("{project}\0{sheet}"))
    )
}

/// The row as it was written; damage is an error, never another content.
pub(crate) fn step_run(path: &Path, key: &str) -> Result<Option<Vec<u8>>, StorageError> {
    let stored: Option<Option<Vec<u8>>> = open(path)?
        .query_row(
            "SELECT CASE WHEN length(value)<=?1 THEN CAST(value AS BLOB) END FROM settings WHERE key=?2",
            params![MAX_BYTES + 64, key],
            |row| row.get(0),
        )
        .optional()?;
    let Some(stored) = stored else {
        return Ok(None);
    };
    let mut stored = stored.ok_or("Step record exceeds size limit")?;
    if stored.len() < 64 {
        return Err("Step record is damaged".into());
    }
    let run = stored.split_off(64);
    if format!("{:x}", Sha256::digest(&run)).as_bytes() != stored {
        return Err("Step record is damaged".into());
    }
    Ok(Some(run))
}

/// Replaces the row, or removes it for `None`. Committed when this returns.
pub(crate) fn save_step_run(
    path: &Path,
    key: &str,
    run: Option<&[u8]>,
) -> Result<(), StorageError> {
    let mut connection = open(path)?;
    let tx = connection.transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)?;
    tx.execute("DELETE FROM settings WHERE key=?1", [key])?;
    if let Some(run) = run {
        if run.len() > MAX_BYTES {
            return Err("Step record exceeds size limit".into());
        }
        let mut stored = format!("{:x}", Sha256::digest(run)).into_bytes();
        stored.extend_from_slice(run);
        tx.execute(
            "INSERT INTO settings(key,value) VALUES(?1,?2)",
            params![key, stored],
        )?;
        tx.execute(
            "DELETE FROM settings WHERE key GLOB 'step_run:*' AND rowid NOT IN
             (SELECT rowid FROM settings WHERE key GLOB 'step_run:*' ORDER BY rowid DESC LIMIT ?1)",
            [MAX_RUNS],
        )?;
    }
    Ok(tx.commit()?)
}

/// The project goes by another name now: its rows follow, and whatever was
/// known of a project it replaces is dropped.
pub(crate) fn move_step_runs(path: &Path, keys: &[(String, String)]) -> Result<(), StorageError> {
    let mut connection = open(path)?;
    let tx = connection.transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)?;
    for (from, to) in keys.iter().filter(|(from, to)| from != to) {
        tx.execute("DELETE FROM settings WHERE key=?1", [to])?;
        tx.execute("UPDATE settings SET key=?2 WHERE key=?1", params![from, to])?;
    }
    Ok(tx.commit()?)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rows_survive_move_with_their_project_and_show_damage() {
        let directory = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
            .join("target/storage-tests")
            .join(format!("step-runs-{:032x}", rand::random::<u128>()));
        let db = directory.join("library.sqlite3");
        let read = |key: &str| step_run(&db, key).map_err(|error| error.to_string());
        let unsaved = step_run_key(None, "one", 1);
        assert_ne!(unsaved, step_run_key(None, "one", 2));
        assert_eq!(read(&unsaved), Ok(None));
        save_step_run(&db, &unsaved, Some(b"first")).unwrap();
        save_step_run(&db, &unsaved, Some(b"second")).unwrap();
        assert_eq!(read(&unsaved), Ok(Some(b"second".to_vec())));

        let saved = step_run_key(Some("/projects/box.lcraft"), "one", 1);
        assert!(!saved.contains("box"));
        assert_ne!(saved, step_run_key(Some("/projects/copy.lcraft"), "one", 1));
        save_step_run(&db, &saved, Some(b"replaced")).unwrap();
        move_step_runs(&db, &[(unsaved.clone(), saved.clone())]).unwrap();
        assert_eq!(read(&unsaved), Ok(None));
        assert_eq!(read(&saved), Ok(Some(b"second".to_vec())));
        // The same name is no move.
        move_step_runs(&db, &[(saved.clone(), saved.clone())]).unwrap();
        assert_eq!(read(&saved), Ok(Some(b"second".to_vec())));

        for damage in [
            "UPDATE settings SET value=CAST(replace(CAST(value AS TEXT),'second','s3cond') AS BLOB) WHERE key=?1",
            "UPDATE settings SET value=x'00' WHERE key=?1",
            "UPDATE settings SET value=zeroblob(2000000) WHERE key=?1",
        ] {
            Connection::open(&db)
                .unwrap()
                .execute(damage, [&saved])
                .unwrap();
            assert!(read(&saved).is_err(), "{damage}");
        }
        save_step_run(&db, &saved, None).unwrap();
        assert_eq!(read(&saved), Ok(None));

        for number in 0..MAX_RUNS + 1 {
            save_step_run(&db, &format!("step_run:{number}"), Some(b"run")).unwrap();
        }
        assert_eq!(read("step_run:0"), Ok(None));
        assert_eq!(read("step_run:1"), Ok(Some(b"run".to_vec())));
        std::fs::remove_dir_all(directory).unwrap();
    }
}
