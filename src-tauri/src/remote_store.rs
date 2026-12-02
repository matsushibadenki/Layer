// SQLite bookmarks and transfer checkpoints adapted from FTP-client's BookmarkStore.
use crate::{remote::RemoteState, remote_bookmark_file::BookmarkOptions};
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
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(crate) bookmark_options: Option<BookmarkOptions>,
}

impl ServerProfile {
    pub fn identity(&self) -> String {
        let mut profile = self.clone();
        profile.start_path.clear();
        profile.key_path = None;
        profile.bookmark_options = None;
        if matches!(profile.protocol.as_str(), "s3" | "googleDrive") {
            profile.port = 0;
            profile.username.clear();
        }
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
    pub(crate) id: String,
    pub(crate) name: String,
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

const ORDERED_BOOKMARKS: &str = "FROM bookmarks b LEFT JOIN bookmark_positions p ON b.id = p.id
     ORDER BY p.position IS NULL DESC, p.position DESC, b.rowid DESC";
const INSERT_BOOKMARK: &str = "INSERT INTO bookmarks (id, name, profile) VALUES (?1, ?2, ?3)";

fn bookmark_from_row(row: &rusqlite::Row<'_>) -> rusqlite::Result<Bookmark> {
    Ok(Bookmark {
        id: row.get(0)?,
        name: row.get(1)?,
        profile: decode(row.get(2)?)?,
    })
}

fn import_target(profile: &ServerProfile) -> String {
    let mut profile = profile.clone();
    profile.allow_plain = false;
    profile.account = None;
    if matches!(profile.protocol.as_str(), "ftp" | "ftps") {
        profile.guest = false;
    }
    profile.identity()
}

fn same_import_target(previous: &ServerProfile, incoming: &ServerProfile, target: &str) -> bool {
    import_target(previous) == target
        && (previous.protocol != "googleDrive"
            || previous.username.is_empty()
            || incoming.username.is_empty()
            || previous.username.eq_ignore_ascii_case(&incoming.username))
}

fn job_from_row(row: &rusqlite::Row<'_>, can_use: impl Fn(&str) -> bool) -> rusqlite::Result<Job> {
    let state: String = row.get(2)?;
    Ok(Job {
        id: row.get(0)?,
        transfer: decode(row.get(1)?)?,
        can_resume: matches!(state.as_str(), "failed" | "interrupted" | "queued")
            && row.get::<_, String>(9).is_ok_and(|saved| can_use(&saved)),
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
            CREATE TABLE IF NOT EXISTS bookmark_positions (
                id TEXT PRIMARY KEY NOT NULL REFERENCES bookmarks(id) ON DELETE CASCADE,
                position INTEGER NOT NULL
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

    fn read_bookmarks(db: &Connection) -> Result<Vec<Bookmark>> {
        let mut query = db.prepare(&format!(
            "SELECT b.id, b.name, b.profile {ORDERED_BOOKMARKS}"
        ))?;
        let rows = query.query_map([], bookmark_from_row)?;
        Ok(rows.collect::<rusqlite::Result<_>>()?)
    }

    pub fn bookmarks(&self) -> Result<Vec<Bookmark>> {
        Self::read_bookmarks(&self.database.lock().unwrap())
    }

    pub(crate) fn bookmark_export(&self) -> Result<(Vec<Bookmark>, String)> {
        let db = self.database.lock().unwrap();
        let date = db.query_row("SELECT strftime('%Y-%m-%dT%H:%M:%fZ','now')", [], |row| {
            row.get(0)
        })?;
        Ok((Self::read_bookmarks(&db)?, date))
    }

    pub(crate) fn merge_bookmarks(&self, bookmarks: Vec<Bookmark>) -> Result<()> {
        let mut db = self.database.lock().unwrap();
        let transaction = db.transaction_with_behavior(TransactionBehavior::Immediate)?;
        {
            let mut select =
                transaction.prepare("SELECT id, name, profile FROM bookmarks WHERE id=?1")?;
            let mut delete = transaction.prepare("DELETE FROM bookmarks WHERE id=?1")?;
            let mut insert = transaction.prepare(INSERT_BOOKMARK)?;

            for Bookmark {
                mut id,
                name,
                mut profile,
            } in bookmarks.into_iter().rev()
            {
                let target = import_target(&profile);
                let mut existing = select.query_row([&id], bookmark_from_row).optional()?;
                if existing
                    .as_ref()
                    .is_some_and(|old| !same_import_target(&old.profile, &profile, &target))
                {
                    // Retrying a file should update its earlier copy of a conflicting bookmark.
                    let digest = openssl::sha::sha256(
                        format!("{id}\0{target}\0{}", profile.username.to_lowercase()).as_bytes(),
                    );
                    id = uuid::Builder::from_custom_bytes(digest[..16].try_into().unwrap())
                        .into_uuid()
                        .to_string();
                    existing = select.query_row([&id], bookmark_from_row).optional()?;
                    while existing
                        .as_ref()
                        .is_some_and(|old| !same_import_target(&old.profile, &profile, &target))
                    {
                        id = uuid::Uuid::new_v4().to_string();
                        existing = select.query_row([&id], bookmark_from_row).optional()?;
                    }
                }
                if let Some(old) = existing {
                    profile.allow_plain = old.profile.allow_plain;
                    profile.account = old.profile.account;
                    if matches!(profile.protocol.as_str(), "ftp" | "ftps") {
                        profile.guest = old.profile.guest;
                    }
                    if profile.protocol == "googleDrive" && profile.username.is_empty() {
                        profile.username = old.profile.username;
                    }
                    delete.execute([&id])?;
                }
                insert.execute(params![id, name, json(&profile)?])?;
            }
        }
        transaction.commit()?;
        Ok(())
    }

    pub fn bookmark(&self, id: &str) -> Result<Bookmark> {
        self.database
            .lock()
            .unwrap()
            .query_row(
                "SELECT id, name, profile FROM bookmarks WHERE id=?1",
                [id],
                bookmark_from_row,
            )
            .optional()?
            .ok_or_else(|| anyhow!("remoteBookmarkMissing"))
    }

    fn save_bookmark(&self, name: &str, profile: &ServerProfile) -> Result<()> {
        self.database.lock().unwrap().execute(
            INSERT_BOOKMARK,
            params![uuid::Uuid::new_v4().to_string(), name, json(profile)?],
        )?;
        Ok(())
    }

    fn put_bookmark(
        &self,
        id: Option<&str>,
        name: &str,
        draft: ServerProfile,
    ) -> Result<(), String> {
        let mut db = self.database.lock().unwrap();
        let result = db
            .transaction_with_behavior(TransactionBehavior::Immediate)
            .map_err(|_| "remoteQueueStorage")?;
        let previous = id
            .map(|id| {
                result
                    .query_row("SELECT profile FROM bookmarks WHERE id=?1", [id], |row| {
                        decode(row.get(0)?)
                    })
                    .optional()
                    .map_err(|_| "remoteQueueStorage")?
                    .ok_or("remoteBookmarkMissing")
            })
            .transpose()?;
        let profile = normalized_bookmark(draft, previous)?;
        let data = json(&profile).map_err(|_| "remoteQueueStorage")?;
        if let Some(id) = id {
            result.execute(
                "UPDATE bookmarks SET name=?2, profile=?3 WHERE id=?1",
                params![id, name, data],
            )
        } else {
            result.execute(
                INSERT_BOOKMARK,
                params![uuid::Uuid::new_v4().to_string(), name, data],
            )
        }
        .map_err(|_| "remoteQueueStorage")?;
        result.commit().map_err(|_| "remoteQueueStorage".to_owned())
    }

    fn reorder_bookmark(&self, source: &str, target: &str, after: bool) -> Result<(), String> {
        let mut db = self.database.lock().unwrap();
        let transaction = db
            .transaction_with_behavior(TransactionBehavior::Immediate)
            .map_err(|_| "remoteQueueStorage")?;
        {
            let mut ids = transaction
                .prepare(&format!("SELECT b.id {ORDERED_BOOKMARKS}"))
                .map_err(|_| "remoteQueueStorage")?;
            let mut order = ids
                .query_map([], |row| row.get(0))
                .and_then(|rows| rows.collect::<rusqlite::Result<Vec<String>>>())
                .map_err(|_| "remoteQueueStorage")?;
            if !crate::launcher::move_in_order(&mut order, source, target, after) {
                return Err("remoteBookmarkMissing".into());
            }
            let mut update = transaction
                .prepare(
                    "INSERT INTO bookmark_positions (id, position) VALUES (?1, ?2)
                 ON CONFLICT(id) DO UPDATE SET position=excluded.position",
                )
                .map_err(|_| "remoteQueueStorage")?;
            for (index, id) in order.iter().rev().enumerate() {
                update
                    .execute(params![id, index + 1])
                    .map_err(|_| "remoteQueueStorage")?;
            }
        }
        transaction
            .commit()
            .map_err(|_| "remoteQueueStorage".to_owned())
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

    pub fn jobs(&self, can_use: impl Fn(&str) -> bool) -> Result<Vec<Job>> {
        let db = self.database.lock().unwrap();
        let mut query = db.prepare(&format!(
            "SELECT {JOB_COLUMNS} FROM transfer_jobs ORDER BY
             CASE state WHEN 'running' THEN 0 WHEN 'queued' THEN 1 WHEN 'interrupted' THEN 2 WHEN 'failed' THEN 3 ELSE 4 END,
             rowid DESC LIMIT 1000"
        ))?;
        let rows = query.query_map([], |row| job_from_row(row, &can_use))?;
        Ok(rows.collect::<rusqlite::Result<_>>()?)
    }

    pub fn job_server(&self, id: &str) -> Result<String> {
        Ok(self.database.lock().unwrap().query_row(
            "SELECT server_key FROM transfer_jobs WHERE id=?1",
            [id],
            |row| row.get(0),
        )?)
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
        ), [key], |row| job_from_row(row, |saved| saved == key)).optional()?;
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

fn normalized_bookmark(
    draft: ServerProfile,
    previous: Option<ServerProfile>,
) -> Result<ServerProfile, String> {
    let path = draft.start_path.trim();
    let path = if draft.protocol == "smb" {
        path.replace('\\', "/")
    } else {
        path.to_owned()
    };
    let path = if path.starts_with('/') {
        path
    } else {
        format!("/{path}")
    };
    let start_path = crate::remote::checked_path(&path)?.to_owned();
    let mut profile = ServerProfile {
        start_path,
        protocol: draft.protocol,
        ..Default::default()
    };
    match profile.protocol.as_str() {
        "s3" => {
            if draft.bucket.trim().is_empty() || draft.region.trim().is_empty() {
                return Err("remoteS3BookmarkFields".into());
            }
            profile.bucket = draft.bucket.trim().to_owned();
            profile.region = draft.region.trim().to_owned();
            profile.endpoint = draft
                .endpoint
                .as_deref()
                .map(str::trim)
                .filter(|value| !value.is_empty())
                .map(crate::s3_client::validated_endpoint)
                .transpose()
                .map_err(|error| error.to_string())?
                .map(|value| value.to_string());
            profile.force_path_style = draft.force_path_style;
        }
        "googleDrive" => {}
        "sftp" | "cloudFtp" | "ftp" | "ftps" | "webdav" | "smb" => {
            profile.host = crate::remote::checked_host(&draft.host, draft.port)
                .map_err(|error| error.to_string())?
                .to_ascii_lowercase();
            profile.port = draft.port;
            profile.username = draft.username.trim().to_owned();
            let ftp = matches!(profile.protocol.as_str(), "ftp" | "ftps");
            profile.guest = (ftp || profile.protocol == "smb") && draft.guest;
            profile.allow_plain = profile.protocol == "ftp" && draft.allow_plain;
            if profile.username.is_empty() && !profile.guest {
                return Err("remoteBookmarkUsername".into());
            }
            if profile.username.is_empty() && ftp {
                profile.username = "anonymous".into();
            }
            if profile.protocol == "smb" {
                profile.share = draft.share.trim().to_owned();
                profile.domain = draft.domain.trim().to_owned();
                if profile.share.is_empty() {
                    return Err("remoteBookmarkShare".into());
                }
            }
            if matches!(profile.protocol.as_str(), "sftp" | "cloudFtp") {
                profile.key_path = draft.key_path.filter(|path| !path.trim().is_empty());
                profile.fingerprint = draft
                    .fingerprint
                    .map(|value| value.trim().to_owned())
                    .filter(|value| !value.is_empty());
            }
        }
        _ => return Err("unsupported".into()),
    }
    if let Some(old) = previous {
        if profile.protocol == old.protocol
            && matches!(profile.protocol.as_str(), "googleDrive" | "s3")
        {
            profile.account = old.account;
            profile.username = old.username;
            profile.port = old.port;
        }
        if (profile.host != old.host || profile.port != old.port)
            && profile.fingerprint == old.fingerprint
        {
            profile.fingerprint = None;
        }
        profile.bookmark_options = old.bookmark_options;
    }
    let bounded = |value: &str| value.encode_utf16().count() <= 4096 && !value.contains('\0');
    if [
        &profile.username,
        &profile.start_path,
        &profile.bucket,
        &profile.region,
    ]
    .into_iter()
    .any(|value| !bounded(value))
        || [
            profile.key_path.as_deref(),
            profile.fingerprint.as_deref(),
            profile.endpoint.as_deref(),
        ]
        .into_iter()
        .flatten()
        .any(|value| !bounded(value))
        || [&profile.share, &profile.domain]
            .into_iter()
            .any(|value| value.encode_utf16().count() > 255 || value.chars().any(char::is_control))
    {
        return Err("invalidName".into());
    }
    Ok(profile)
}

#[tauri::command]
pub fn remote_bookmark_put(
    app: AppHandle,
    store: State<'_, Store>,
    id: Option<String>,
    name: String,
    profile: ServerProfile,
) -> Result<(), String> {
    store.put_bookmark(id.as_deref(), bookmark_name(&name)?, profile)?;
    let _ = app.emit("remote-bookmarks-changed", ());
    Ok(())
}

#[tauri::command]
pub fn remote_bookmark_move(
    app: AppHandle,
    store: State<'_, Store>,
    source: String,
    target: String,
    after: bool,
) -> Result<(), String> {
    store.reorder_bookmark(&source, &target, after)?;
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
    fn server_bookmark_edit_and_order_survive_database_migration() -> Result<()> {
        let temp = tempfile::tempdir()?;
        let legacy = Connection::open(temp.path().join("remote.sqlite3"))?;
        legacy.execute_batch("CREATE TABLE bookmarks (id TEXT PRIMARY KEY NOT NULL, name TEXT NOT NULL, profile TEXT NOT NULL);")?;
        for id in ["legacy-a", "legacy-b"] {
            legacy.execute(
                "INSERT INTO bookmarks VALUES (?1,?1,?2)",
                params![id, json(&ServerProfile::default())?],
            )?;
        }
        drop(legacy);
        let store = Store::open(temp.path())?;
        let original = store.bookmarks()?;
        assert_eq!(
            original.iter().map(|b| b.id.as_str()).collect::<Vec<_>>(),
            ["legacy-b", "legacy-a"]
        );
        let setup = |host: &str, start: &str| ServerProfile {
            protocol: "sftp".into(),
            host: host.into(),
            port: 22,
            username: "test".into(),
            start_path: start.into(),
            fingerprint: Some("SHA256:key".into()),
            ..Default::default()
        };
        let result = |value: Result<(), String>| value.map_err(|error| anyhow!(error));
        result(store.put_bookmark(None, "New", setup("SFTP.test", "/start/")))?;
        let id = store.bookmarks()?[0].id.clone();
        result(store.reorder_bookmark(&id, "legacy-a", true))?;
        result(store.put_bookmark(Some(&id), "Updated", setup("other.test", "/new")))?;
        assert!(store
            .put_bookmark(Some(&id), "Invalid", setup("other.test", "/a/../b"))
            .is_err());
        drop(store);
        let reopened = Store::open(temp.path())?;
        let saved = reopened.bookmarks()?;
        assert_eq!(
            saved.iter().map(|b| b.id.as_str()).collect::<Vec<_>>(),
            ["legacy-b", "legacy-a", id.as_str()]
        );
        assert_eq!(saved[2].name, "Updated");
        assert_eq!(saved[2].profile.start_path, "/new");
        assert_eq!(saved[2].profile.host, "other.test");
        assert!(saved[2].profile.fingerprint.is_none());
        Ok(())
    }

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
            assert_eq!(other.jobs(|_| false)?[0].state, "running");
            job.id
        };
        let store = Store::open(temp.path())?;
        let jobs = store.jobs(|key| key == "server-b")?;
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
