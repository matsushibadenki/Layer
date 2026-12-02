// SQLite bookmarks and transfer checkpoints adapted from FTP-client's BookmarkStore.
use crate::remote::RemoteState;
use anyhow::{anyhow, ensure, Result};
use rusqlite::{params, Connection, OptionalExtension, TransactionBehavior};
use serde::{de::DeserializeOwned, Deserialize, Serialize};
use std::{
    fmt::Write as _,
    fs::{File, OpenOptions},
    path::{Path, PathBuf},
    sync::Mutex,
    time::Duration,
};
use tauri::{AppHandle, Emitter, State};

#[derive(Clone, Default, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct ServerProfile {
    pub protocol: String,
    pub host: String,
    pub port: u16,
    pub username: String,
    pub start_path: String,
    pub fingerprint: Option<String>,
    pub key_path: Option<String>,
    pub share: String,
    pub domain: String,
    pub guest: bool,
    pub allow_plain: bool,
    pub bucket: String,
    pub region: String,
    pub endpoint: Option<String>,
    pub force_path_style: bool,
    pub account: Option<String>,
}

impl ServerProfile {
    pub fn identity(&self) -> String {
        let mut profile = self.clone();
        profile.start_path.clear();
        profile.key_path = None;
        if profile.protocol != "smb" {
            profile.share.clear();
            profile.domain.clear();
        }
        if !matches!(profile.protocol.as_str(), "sftp" | "cloudFtp") {
            profile.fingerprint = None;
        }
        if !matches!(profile.protocol.as_str(), "ftp" | "ftps" | "smb") {
            profile.guest = false;
        }
        if profile.protocol != "ftp" {
            profile.allow_plain = false;
        }
        let mut hex = String::with_capacity(64);
        let digest =
            openssl::sha::sha256(&serde_json::to_vec(&profile).expect("serializable profile"));
        for byte in digest {
            let _ = write!(hex, "{byte:02x}");
        }
        hex
    }
}

#[derive(Clone, Serialize, Deserialize)]
pub struct Bookmark {
    id: String,
    name: String,
    pub(crate) profile: ServerProfile,
}

#[derive(Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Transfer {
    pub name: String,
    pub server: String,
    pub local: String,
    pub remote: String,
    pub upload: bool,
    pub folder: bool,
}

#[derive(Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Job {
    pub id: String,
    #[serde(flatten)]
    pub transfer: Transfer,
    pub state: String,
    pub detail: String,
    pub completed: usize,
    pub total: usize,
    pub bytes: u64,
    pub current_bytes: u64,
    pub total_bytes: u64,
    pub can_resume: bool,
}

#[derive(Clone, Serialize, Deserialize)]
pub struct Step {
    pub source: String,
    pub name: String,
    pub parent: Option<usize>,
    pub directory: bool,
    pub size: Option<u64>,
    pub modified: Option<u64>,
}

pub struct StepRecord {
    pub step: Step,
    pub output: Option<String>,
    pub bytes: u64,
}

pub struct Store {
    database: Mutex<Connection>,
    lock_path: PathBuf,
    pub worker: tokio::sync::Mutex<()>,
}

fn json(value: &impl Serialize) -> Result<String> {
    Ok(serde_json::to_string(value)?)
}

fn decode<T: DeserializeOwned>(value: String) -> rusqlite::Result<T> {
    serde_json::from_str(&value).map_err(|error| {
        rusqlite::Error::FromSqlConversionFailure(0, rusqlite::types::Type::Text, Box::new(error))
    })
}

fn job_from_row(row: &rusqlite::Row<'_>, identity: Option<&str>) -> rusqlite::Result<Job> {
    let state: String = row.get(2)?;
    Ok(Job {
        id: row.get(0)?,
        transfer: decode(row.get(1)?)?,
        can_resume: matches!(state.as_str(), "failed" | "interrupted" | "queued")
            && identity.is_some_and(|key| row.get::<_, String>(9).is_ok_and(|saved| key == saved)),
        state,
        detail: row.get(3)?,
        completed: row.get(4)?,
        total: row.get(5)?,
        bytes: row.get(6)?,
        current_bytes: row.get(7)?,
        total_bytes: row.get(8)?,
    })
}

const JOB_COLUMNS: &str =
    "id, task, state, detail, completed, total, bytes, current_bytes, total_bytes, server_key";

impl Store {
    pub fn open(path: &Path) -> Result<Self> {
        std::fs::create_dir_all(path)?;
        let file = path.join("remote.sqlite3");
        #[cfg(unix)]
        {
            use std::os::unix::fs::OpenOptionsExt;
            OpenOptions::new()
                .write(true)
                .create(true)
                .truncate(false)
                .mode(0o600)
                .open(&file)?;
        }
        let connection = Connection::open(file)?;
        connection.busy_timeout(Duration::from_secs(8))?;
        connection.execute_batch(
            "
            PRAGMA journal_mode=WAL;
            PRAGMA synchronous=FULL;
            PRAGMA foreign_keys=ON;
            CREATE TABLE IF NOT EXISTS bookmarks (
                id TEXT PRIMARY KEY NOT NULL, name TEXT NOT NULL, profile TEXT NOT NULL
            );
            CREATE TABLE IF NOT EXISTS transfer_jobs (
                id TEXT PRIMARY KEY NOT NULL, server_key TEXT NOT NULL, task TEXT NOT NULL,
                state TEXT NOT NULL DEFAULT 'queued', detail TEXT NOT NULL DEFAULT '',
                completed INTEGER NOT NULL DEFAULT 0, total INTEGER NOT NULL DEFAULT 0,
                bytes INTEGER NOT NULL DEFAULT 0, current_bytes INTEGER NOT NULL DEFAULT 0,
                total_bytes INTEGER NOT NULL DEFAULT 0
            );
            CREATE INDEX IF NOT EXISTS jobs_by_server_and_state ON transfer_jobs(server_key, state);
            CREATE TABLE IF NOT EXISTS transfer_steps (
                job_id TEXT NOT NULL REFERENCES transfer_jobs(id) ON DELETE CASCADE,
                position INTEGER NOT NULL, step TEXT NOT NULL, output TEXT,
                bytes INTEGER NOT NULL DEFAULT 0, PRIMARY KEY(job_id, position)
            );
            CREATE TABLE IF NOT EXISTS s3_uploads (
                job_id TEXT NOT NULL, position INTEGER NOT NULL, upload_id TEXT NOT NULL,
                PRIMARY KEY(job_id, position),
                FOREIGN KEY(job_id, position) REFERENCES transfer_steps(job_id, position) ON DELETE CASCADE
            );
        ",
        )?;
        let store = Self {
            database: Mutex::new(connection),
            lock_path: path.join("remote-transfers.lock"),
            worker: Default::default(),
        };
        if let Some(_lease) = store.try_lease()? {
            store.recover()?;
        }
        Ok(store)
    }

    pub fn try_lease(&self) -> Result<Option<File>> {
        let file = OpenOptions::new()
            .read(true)
            .write(true)
            .create(true)
            .truncate(false)
            .open(&self.lock_path)?;
        match file.try_lock() {
            Ok(()) => Ok(Some(file)),
            Err(std::fs::TryLockError::WouldBlock) => Ok(None),
            Err(std::fs::TryLockError::Error(error)) => Err(error.into()),
        }
    }

    pub fn recover(&self) -> Result<()> {
        self.database.lock().unwrap().execute(
            "UPDATE transfer_jobs SET state='interrupted', detail='remoteQueueInterrupted'
             WHERE state='running'",
            [],
        )?;
        Ok(())
    }

    pub fn bookmarks(&self) -> Result<Vec<Bookmark>> {
        let db = self.database.lock().unwrap();
        let mut query =
            db.prepare("SELECT id, name, profile FROM bookmarks ORDER BY rowid DESC")?;
        let rows = query.query_map([], |row| {
            Ok(Bookmark {
                id: row.get(0)?,
                name: row.get(1)?,
                profile: decode(row.get(2)?)?,
            })
        })?;
        Ok(rows.collect::<rusqlite::Result<_>>()?)
    }

    pub fn bookmark(&self, id: &str) -> Result<Bookmark> {
        self.database
            .lock()
            .unwrap()
            .query_row(
                "SELECT id, name, profile FROM bookmarks WHERE id=?1",
                [id],
                |row| {
                    Ok(Bookmark {
                        id: row.get(0)?,
                        name: row.get(1)?,
                        profile: decode(row.get(2)?)?,
                    })
                },
            )
            .optional()?
            .ok_or_else(|| anyhow!("remoteBookmarkMissing"))
    }

    fn save_bookmark(&self, name: &str, profile: &ServerProfile) -> Result<()> {
        self.database.lock().unwrap().execute(
            "INSERT INTO bookmarks VALUES (?1, ?2, ?3)",
            params![uuid::Uuid::new_v4().to_string(), name, json(profile)?],
        )?;
        Ok(())
    }

    pub fn enqueue(&self, key: &str, tasks: &[Transfer]) -> Result<()> {
        let mut db = self.database.lock().unwrap();
        let transaction = db.transaction_with_behavior(TransactionBehavior::Immediate)?;
        for task in tasks {
            transaction.execute(
                "INSERT INTO transfer_jobs (id, server_key, task) VALUES (?1, ?2, ?3)",
                params![uuid::Uuid::new_v4().to_string(), key, json(task)?],
            )?;
        }
        transaction.commit()?;
        Ok(())
    }

    pub fn jobs(&self, key: Option<&str>) -> Result<Vec<Job>> {
        let db = self.database.lock().unwrap();
        let mut query = db.prepare(&format!(
            "SELECT {JOB_COLUMNS} FROM transfer_jobs ORDER BY
             CASE state WHEN 'running' THEN 0 WHEN 'queued' THEN 1 WHEN 'interrupted' THEN 2 WHEN 'failed' THEN 3 ELSE 4 END,
             rowid DESC LIMIT 1000"
        ))?;
        let rows = query.query_map([], |row| job_from_row(row, key))?;
        Ok(rows.collect::<rusqlite::Result<_>>()?)
    }

    pub fn resume(&self, id: &str, key: &str) -> Result<()> {
        let count = self.database.lock().unwrap().execute(
            "UPDATE transfer_jobs SET state='queued', detail='' WHERE id=?1 AND server_key=?2
             AND state IN ('queued','interrupted','failed')",
            params![id, key],
        )?;
        ensure!(count == 1, "remoteQueueMatchingServer");
        Ok(())
    }

    pub fn next(&self, key: &str) -> Result<Option<Job>> {
        let db = self.database.lock().unwrap();
        let row = db.query_row(&format!(
            "SELECT {JOB_COLUMNS} FROM transfer_jobs WHERE state='queued' AND server_key=?1 ORDER BY rowid LIMIT 1"
        ), [key], |row| job_from_row(row, Some(key))).optional()?;
        if let Some(job) = &row {
            db.execute(
                "UPDATE transfer_jobs SET state='running', current_bytes=0, detail='' WHERE id=?1",
                [&job.id],
            )?;
        }
        Ok(row)
    }

    pub fn state(&self, id: &str, state: &str, detail: &str) -> Result<()> {
        self.database.lock().unwrap().execute(
            "UPDATE transfer_jobs SET state=?2, detail=?3 WHERE id=?1",
            params![id, state, detail],
        )?;
        Ok(())
    }

    pub fn set_plan(&self, id: &str, steps: &[Step]) -> Result<()> {
        let mut db = self.database.lock().unwrap();
        let transaction = db.transaction()?;
        for (index, step) in steps.iter().enumerate() {
            transaction.execute(
                "INSERT INTO transfer_steps (job_id, position, step) VALUES (?1, ?2, ?3)",
                params![id, index, json(step)?],
            )?;
        }
        let total_bytes = steps
            .iter()
            .filter_map(|step| step.size)
            .fold(0_u64, u64::saturating_add);
        transaction.execute(
            "UPDATE transfer_jobs SET total=?2, total_bytes=?3 WHERE id=?1",
            params![id, steps.len(), total_bytes.min(i64::MAX as u64)],
        )?;
        transaction.commit()?;
        Ok(())
    }

    pub fn steps(&self, id: &str) -> Result<Vec<StepRecord>> {
        let db = self.database.lock().unwrap();
        let mut query = db.prepare(
            "SELECT step, output, bytes FROM transfer_steps WHERE job_id=?1 ORDER BY position",
        )?;
        let rows = query.query_map([id], |row| {
            Ok(StepRecord {
                step: decode(row.get(0)?)?,
                output: row.get(1)?,
                bytes: row.get(2)?,
            })
        })?;
        Ok(rows.collect::<rusqlite::Result<_>>()?)
    }

    pub fn checkpoint(&self, id: &str, index: usize, output: &str, bytes: u64) -> Result<()> {
        let mut db = self.database.lock().unwrap();
        let transaction = db.transaction()?;
        let changed = transaction.execute(
            "UPDATE transfer_steps SET output=?3, bytes=?4 WHERE job_id=?1 AND position=?2 AND output IS NULL",
            params![id, index, output, bytes],
        )?;
        ensure!(changed == 1, "remoteQueueStorage");
        transaction.execute(
            "DELETE FROM s3_uploads WHERE job_id=?1 AND position=?2",
            params![id, index],
        )?;
        transaction.execute(
            "UPDATE transfer_jobs SET completed=completed+1, bytes=bytes+?2, current_bytes=0 WHERE id=?1",
            params![id, bytes],
        )?;
        transaction.commit()?;
        Ok(())
    }

    pub fn upload_id(&self, id: &str, index: usize) -> Result<Option<String>> {
        Ok(self
            .database
            .lock()
            .unwrap()
            .query_row(
                "SELECT upload_id FROM s3_uploads WHERE job_id=?1 AND position=?2",
                params![id, index],
                |row| row.get(0),
            )
            .optional()?)
    }

    pub fn save_upload_id(&self, id: &str, index: usize, upload_id: &str) -> Result<()> {
        self.database.lock().unwrap().execute(
            "INSERT INTO s3_uploads (job_id, position, upload_id) VALUES (?1, ?2, ?3)
             ON CONFLICT(job_id, position) DO UPDATE SET upload_id=excluded.upload_id",
            params![id, index, upload_id],
        )?;
        Ok(())
    }

    pub fn progress(&self, id: &str, bytes: u64) -> Result<()> {
        self.database.lock().unwrap().execute(
            "UPDATE transfer_jobs SET current_bytes=?2 WHERE id=?1",
            params![id, bytes],
        )?;
        Ok(())
    }
}

#[tauri::command]
pub fn remote_bookmarks(store: State<'_, Store>) -> Result<Vec<Bookmark>, String> {
    store
        .bookmarks()
        .map_err(|_| "remoteQueueStorage".to_owned())
}

#[tauri::command]
pub fn remote_bookmark_get(store: State<'_, Store>, id: String) -> Result<Bookmark, String> {
    store
        .bookmark(&id)
        .map_err(|_| "remoteBookmarkMissing".to_owned())
}

fn bookmark_name(name: &str) -> Result<&str, String> {
    let name = name.trim();
    if name.is_empty() || name.chars().count() > 120 || name.chars().any(char::is_control) {
        return Err("invalidName".into());
    }
    Ok(name)
}

#[tauri::command]
pub async fn remote_bookmark_save(
    app: AppHandle,
    store: State<'_, Store>,
    remote: State<'_, RemoteState>,
    session_id: String,
    path: String,
    name: String,
) -> Result<(), String> {
    let (mut profile, _) = remote.profile(&session_id).await?;
    profile.start_path = crate::remote::checked_path(&path)?.to_owned();
    store
        .save_bookmark(bookmark_name(&name)?, &profile)
        .map_err(|_| "remoteQueueStorage".to_owned())?;
    let _ = app.emit("remote-bookmarks-changed", ());
    Ok(())
}

#[tauri::command]
pub fn remote_bookmark_edit(
    app: AppHandle,
    store: State<'_, Store>,
    id: String,
    name: Option<String>,
) -> Result<(), String> {
    let db = store.database.lock().unwrap();
    let result = if let Some(name) = name.as_deref() {
        db.execute(
            "UPDATE bookmarks SET name=?2 WHERE id=?1",
            params![id, bookmark_name(name)?],
        )
    } else {
        db.execute("DELETE FROM bookmarks WHERE id=?1", [id])
    };
    result.map_err(|_| "remoteQueueStorage".to_owned())?;
    let _ = app.emit("remote-bookmarks-changed", ());
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn interrupted_job_keeps_its_plan_progress_and_server_binding() -> Result<()> {
        let temp = tempfile::tempdir()?;
        let task = Transfer {
            name: "tree".into(),
            server: "host".into(),
            local: "/tmp/tree".into(),
            remote: "/".into(),
            upload: true,
            folder: true,
        };
        let id = {
            let store = Store::open(temp.path())?;
            store.enqueue("server-a", &[task])?;
            let job = store.next("server-a")?.unwrap();
            store.set_plan(
                &job.id,
                &[
                    Step {
                        source: "/tmp/tree".into(),
                        name: "tree".into(),
                        parent: None,
                        directory: true,
                        size: None,
                        modified: None,
                    },
                    Step {
                        source: "/tmp/tree/file".into(),
                        name: "file".into(),
                        parent: Some(0),
                        directory: false,
                        size: Some(20),
                        modified: None,
                    },
                ],
            )?;
            store.checkpoint(&job.id, 0, "/stage", 0)?;
            store.progress(&job.id, 10)?;
            let _lease = store.try_lease()?.unwrap();
            let other = Store::open(temp.path())?;
            assert_eq!(other.jobs(None)?[0].state, "running");
            job.id
        };
        let store = Store::open(temp.path())?;
        let jobs = store.jobs(Some("server-b"))?;
        assert_eq!(jobs[0].state, "interrupted");
        assert_eq!((jobs[0].completed, jobs[0].current_bytes), (1, 10));
        assert!(!jobs[0].can_resume);
        assert!(store.resume(&id, "server-b").is_err());
        store.resume(&id, "server-a")?;
        assert_eq!(store.next("server-a")?.unwrap().id, id);
        let steps = store.steps(&id)?;
        assert_eq!(steps[0].output.as_deref(), Some("/stage"));
        assert!(steps[1].output.is_none());
        Ok(())
    }
}
