// Directory traversal and file-level checkpoints follow FTP-client's transfer jobs.
use crate::{
    filesystem::rename_exclusive,
    remote::{checked_path, Client, RemoteState},
    remote_store::{Job, Step, Store, Transfer},
    remote_transfer::{check_unused, local_suggestion, remote_child, valid_component, UploadState},
    sftp_client::{FileEntry, FileEntryType},
};
use anyhow::{anyhow, ensure, Result};
use std::{
    collections::HashSet,
    path::{Path, PathBuf},
    time::{Duration, Instant, UNIX_EPOCH},
};
use tauri::{AppHandle, Emitter, Manager, State, WebviewWindow};

const MAX_ENTRIES: usize = 50_000;
const MAX_DEPTH: usize = 96;
const PROGRESS_INTERVAL: Duration = Duration::from_millis(750);
const PROGRESS_BYTES: u64 = 4 * 1024 * 1024;

fn failure(error: &anyhow::Error) -> &'static str {
    match error.to_string().as_str() {
        "invalidPath" => "invalidPath",
        "invalidName" => "invalidName",
        "remoteTimeout" => "remoteTimeout",
        "remoteDisconnected" => "remoteDisconnected",
        "remoteTransferExists" => "remoteTransferExists",
        "remoteUploadChanged" => "remoteUploadChanged",
        "remoteUploadRegularFile" => "remoteUploadRegularFile",
        "remoteDownloadIntegrity" => "remoteDownloadIntegrity",
        "remoteDriveReadOnly" => "remoteDriveReadOnly",
        "remoteDriveExportUnavailable" => "remoteDriveExportUnavailable",
        "remoteDownloadMissing" => "remoteDownloadMissing",
        "remoteQueueLimit" => "remoteQueueLimit",
        "remoteQueueStageMissing" => "remoteQueueStageMissing",
        "remoteS3AbortPending" => "remoteS3AbortPending",
        _ => "remoteQueueFailed",
    }
}

fn path_text(path: &Path) -> Result<String> {
    path.to_str()
        .map(str::to_owned)
        .ok_or_else(|| anyhow!("invalidPath"))
}

fn modified(meta: &std::fs::Metadata) -> Option<u64> {
    let elapsed = meta.modified().ok()?.duration_since(UNIX_EPOCH).ok()?;
    u64::try_from(elapsed.as_nanos()).ok()
}

async fn entries(client: &mut Client, path: &str) -> Result<Vec<FileEntry>> {
    Ok(
        tokio::time::timeout(Duration::from_secs(25), client.list(path))
            .await
            .map_err(|_| anyhow!("remoteTimeout"))??,
    )
}

fn local_plan(task: &Transfer) -> Result<Vec<Step>> {
    let mut plan = Vec::new();
    let mut pending = vec![(PathBuf::from(&task.local), task.name.clone(), None, 0)];
    while let Some((source, name, parent, depth)) = pending.pop() {
        ensure!(
            plan.len() < MAX_ENTRIES && depth <= MAX_DEPTH,
            "remoteQueueLimit"
        );
        ensure!(valid_component(&name), "invalidName");
        let metadata = std::fs::symlink_metadata(&source)?;
        let directory = metadata.is_dir();
        if !directory && !metadata.is_file() {
            ensure!(parent.is_some(), "remoteUploadRegularFile");
            continue;
        }
        if parent.is_none() {
            ensure!(directory == task.folder, "remoteUploadChanged");
        }
        let index = plan.len();
        plan.push(Step {
            source: path_text(&source)?,
            name,
            parent,
            directory,
            size: metadata.is_file().then_some(metadata.len()),
            modified: metadata.is_file().then(|| modified(&metadata)).flatten(),
        });
        if directory {
            let mut children = std::fs::read_dir(&source)?.collect::<std::io::Result<Vec<_>>>()?;
            ensure!(
                pending.len() + plan.len() + children.len() <= MAX_ENTRIES,
                "remoteQueueLimit"
            );
            children.sort_by_key(|entry| entry.file_name());
            for entry in children.into_iter().rev() {
                if entry.file_type()?.is_symlink() {
                    continue;
                }
                let name = entry
                    .file_name()
                    .into_string()
                    .map_err(|_| anyhow!("invalidName"))?;
                pending.push((entry.path(), name, Some(index), depth + 1));
            }
        }
    }
    Ok(plan)
}

async fn remote_plan(client: &mut Client, task: &Transfer) -> Result<Vec<Step>> {
    let mut plan = Vec::new();
    let mut pending = vec![(
        Step {
            source: task.remote.clone(),
            name: task.name.clone(),
            parent: None,
            directory: task.folder,
            size: None,
            modified: None,
        },
        0,
    )];
    while let Some((step, depth)) = pending.pop() {
        ensure!(
            plan.len() < MAX_ENTRIES && depth <= MAX_DEPTH,
            "remoteQueueLimit"
        );
        if step.directory {
            let parent = plan.len();
            let mut children = entries(client, &step.source).await?;
            ensure!(
                pending.len() + plan.len() + children.len() <= MAX_ENTRIES,
                "remoteQueueLimit"
            );
            children.sort_by(|a, b| a.name.cmp(&b.name));
            let mut names = HashSet::new();
            for entry in children.into_iter().rev() {
                if matches!(entry.name.as_str(), "." | "..")
                    || !matches!(
                        entry.file_type,
                        FileEntryType::Directory | FileEntryType::File
                    )
                {
                    continue;
                }
                let component = entry.path_component.as_deref().unwrap_or(&entry.name);
                ensure!(valid_component(component), "invalidName");
                let name = entry.download_name.as_ref().unwrap_or(&entry.name);
                ensure!(!local_suggestion(name).is_empty(), "invalidName");
                #[cfg(any(target_os = "macos", windows))]
                let unique = names.insert(name.to_lowercase());
                #[cfg(not(any(target_os = "macos", windows)))]
                let unique = names.insert(name.clone());
                ensure!(unique, "remoteTransferExists");
                pending.push((
                    Step {
                        source: remote_child(&step.source, component),
                        name: name.clone(),
                        parent: Some(parent),
                        directory: entry.file_type == FileEntryType::Directory,
                        size: (entry.file_type == FileEntryType::File
                            && entry.download_name.is_none()
                            && entry.size != 0)
                            .then_some(entry.size),
                        modified: None,
                    },
                    depth + 1,
                ));
            }
        }
        plan.push(step);
    }
    Ok(plan)
}

fn existing(path: &Path) -> Result<Option<std::fs::Metadata>> {
    match std::fs::symlink_metadata(path) {
        Ok(metadata) => Ok(Some(metadata)),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(None),
        Err(error) => Err(error.into()),
    }
}

fn ensure_directory(path: &Path) -> Result<()> {
    match std::fs::create_dir(path) {
        Ok(()) => Ok(()),
        Err(error) if error.kind() == std::io::ErrorKind::AlreadyExists => {
            ensure!(
                existing(path)?.is_some_and(|value| value.is_dir()),
                "remoteQueueStageMissing"
            );
            Ok(())
        }
        Err(error) => Err(error.into()),
    }
}

fn publish(source: &Path, target: &Path) -> Result<()> {
    rename_exclusive(source, target).map_err(|error| {
        if error.kind() == std::io::ErrorKind::AlreadyExists {
            anyhow!("remoteTransferExists")
        } else {
            error.into()
        }
    })
}

async fn make_directory(
    client: &mut Client,
    parent: &str,
    name: &str,
    owner: &str,
    owned_parent: bool,
) -> Result<String> {
    let path = remote_child(parent, name);
    if let Client::GoogleDrive(drive) = client {
        if let Some(entry) = drive.find_transfer_item(parent, name, owner, true).await? {
            let component = entry
                .path_component
                .as_deref()
                .filter(|value| valid_component(value))
                .ok_or_else(|| anyhow!("invalidPath"))?;
            return Ok(remote_child(parent, component));
        }
    }
    if let Client::S3(s3) = client {
        if s3.owns_directory(&path, owner).await? {
            return Ok(path);
        }
    }
    let list = entries(client, parent).await?;
    if owned_parent
        && list
            .iter()
            .any(|entry| entry.name == name && entry.file_type == FileEntryType::Directory)
    {
        return Ok(path);
    }
    check_unused(name, &list, matches!(client, Client::Smb(_)))?;
    let result = match client {
        Client::Ftp(ftp) => {
            if owned_parent && ftp.directory_exists(&path).await? {
                return Ok(path);
            }
            ftp.create_dir(&path).await
        }
        Client::Sftp(sftp) => sftp.create_dir(&path).await,
        Client::Smb(smb) => smb.create_dir(&path).await,
        Client::WebDav(dav) => dav.create_dir(&path).await,
        Client::S3(s3) => s3.create_directory(&path, owner).await,
        Client::GoogleDrive(drive) => {
            let component = drive.create_directory(parent, name, owner).await?;
            return Ok(remote_child(parent, &component));
        }
    };
    result?;
    Ok(path)
}

async fn ensure_unused(client: &mut Client, parent: &str, name: &str) -> Result<()> {
    let contents = entries(client, parent).await?;
    check_unused(name, &contents, matches!(client, Client::Smb(_)))?;
    if let Client::Ftp(ftp) = client {
        let path = remote_child(parent, name);
        ensure!(
            !ftp.path_exists(&path).await? && !ftp.directory_exists(&path).await?,
            "remoteTransferExists"
        );
    }
    Ok(())
}

async fn upload_step(
    client: &mut Client,
    store: &Store,
    job: &Job,
    index: usize,
    step: &Step,
    parent: &str,
    staged: bool,
    report: impl FnMut(u64, u64),
) -> Result<(String, u64)> {
    let tag = format!("{}-{index}", job.id);
    if step.directory {
        let name = if staged && step.parent.is_none() {
            format!(".layer-folder-{}.part", job.id)
        } else {
            step.name.clone()
        };
        let output = make_directory(client, parent, &name, &tag, staged).await?;
        return Ok((output, 0));
    }
    let source = Path::new(&step.source);
    if job.transfer.folder {
        let root = crate::local_path::canonical(Path::new(&job.transfer.local))?;
        ensure!(
            crate::local_path::canonical(source)?.starts_with(root),
            "remoteUploadChanged"
        );
    }
    let metadata = std::fs::symlink_metadata(source)?;
    ensure!(
        metadata.is_file()
            && Some(metadata.len()) == step.size
            && modified(&metadata) == step.modified,
        "remoteUploadChanged"
    );
    let upload = UploadState {
        tag: &tag,
        staged_parent: staged,
        s3_upload_id: if matches!(client, Client::S3(_)) {
            store.upload_id(&job.id, index)?
        } else {
            None
        },
    };
    let count = client
        .upload(
            source,
            parent,
            &step.name,
            upload,
            |upload_id| store.save_upload_id(&job.id, index, upload_id),
            report,
        )
        .await?;
    Ok((remote_child(parent, &step.name), count))
}

async fn download_step(
    client: &mut Client,
    step: &Step,
    target: &Path,
    staging: &Path,
    mut report: impl FnMut(u64, u64),
) -> Result<(String, u64)> {
    if step.directory {
        ensure_directory(target)?;
        return Ok((path_text(target)?, 0));
    }
    if let Some(old) = existing(target)? {
        ensure!(old.is_file(), "remoteQueueStageMissing");
        std::fs::remove_file(target)?;
    }

    let temporary = tempfile::tempdir_in(staging)?;
    let file_path = temporary.path().join("file");
    let mut remote_total = 0;
    let count = client
        .download(&step.source, &file_path, |bytes, total| {
            remote_total = total;
            report(bytes, total);
        })
        .await?;
    ensure!(
        step.size.is_none_or(|size| size == count) && (remote_total == 0 || remote_total == count),
        "remoteDownloadIntegrity"
    );
    let output = tokio::fs::OpenOptions::new()
        .write(true)
        .open(&file_path)
        .await?;
    ensure!(
        output.metadata().await?.len() == count,
        "remoteDownloadIntegrity"
    );
    output.sync_all().await?;
    drop(output);
    publish(&file_path, target)?;
    Ok((path_text(target)?, count))
}

async fn run_job(store: &Store, job: &Job, mut client: Client) -> Result<()> {
    let task = &job.transfer;
    let destination = Path::new(&task.local);
    let staged_upload =
        task.upload && task.folder && !matches!(client, Client::S3(_) | Client::GoogleDrive(_));
    let staging = if task.upload {
        if staged_upload {
            ensure_unused(&mut client, &task.remote, &task.name).await?;
        }
        None
    } else {
        ensure!(existing(destination)?.is_none(), "remoteTransferExists");
        let target_parent = destination.parent().ok_or_else(|| anyhow!("invalidPath"))?;
        let staging = target_parent.join(format!(".layer-transfer-{}.part", job.id));
        #[cfg(unix)]
        {
            use std::os::unix::fs::DirBuilderExt;
            if let Err(error) = std::fs::DirBuilder::new().mode(0o700).create(&staging) {
                if error.kind() != std::io::ErrorKind::AlreadyExists {
                    return Err(error.into());
                }
            }
        }
        ensure_directory(&staging)?;
        Some(staging)
    };

    let mut records = store.steps(&job.id)?;
    if records.is_empty() {
        let plan = if task.upload {
            let task = task.clone();
            tauri::async_runtime::spawn_blocking(move || local_plan(&task)).await??
        } else {
            remote_plan(&mut client, task).await?
        };
        store.set_plan(&job.id, &plan)?;
        records = store.steps(&job.id)?;
    }

    for index in 0..records.len() {
        let record = &records[index];
        if let Some(output) = &record.output {
            if staging.is_some() {
                let metadata = existing(Path::new(output))?
                    .ok_or_else(|| anyhow!("remoteQueueStageMissing"))?;
                let valid = if record.step.directory {
                    metadata.is_dir()
                } else {
                    metadata.is_file() && metadata.len() == record.bytes
                };
                ensure!(valid, "remoteQueueStageMissing");
            }
            continue;
        }
        let step = &record.step;
        let parent = step
            .parent
            .map(|parent| {
                records[parent]
                    .output
                    .as_deref()
                    .ok_or_else(|| anyhow!("remoteQueueStageMissing"))
            })
            .transpose()?;
        let mut last_saved = 0;
        let mut last_update = Instant::now();
        let report = |bytes: u64, _: u64| {
            if bytes.saturating_sub(last_saved) >= PROGRESS_BYTES
                || last_update.elapsed() >= PROGRESS_INTERVAL
            {
                let _ = store.progress(&job.id, bytes);
                last_saved = bytes;
                last_update = Instant::now();
            }
        };
        let (output, bytes) = if let Some(staging) = &staging {
            let target = match parent {
                Some(parent) => Path::new(parent).join(&step.name),
                None => staging.join("payload"),
            };
            download_step(&mut client, step, &target, staging, report).await?
        } else {
            upload_step(
                &mut client,
                store,
                job,
                index,
                step,
                parent.unwrap_or(&task.remote),
                staged_upload,
                report,
            )
            .await?
        };
        store.checkpoint(&job.id, index, &output, bytes)?;
        records[index].output = Some(output);
    }

    if let Some(staging) = &staging {
        publish(&staging.join("payload"), destination)?;
        let _ = std::fs::remove_dir_all(staging);
    } else if staged_upload {
        ensure_unused(&mut client, &task.remote, &task.name).await?;
        let temporary = records
            .first()
            .and_then(|record| record.output.as_deref())
            .ok_or_else(|| anyhow!("remoteQueueStageMissing"))?;
        let target = remote_child(&task.remote, &task.name);
        match &mut client {
            Client::Ftp(ftp) => ftp.rename(temporary, &target).await?,
            Client::Sftp(sftp) => sftp.rename(temporary, &target).await?,
            Client::Smb(smb) => smb.rename(temporary, &target).await?,
            Client::WebDav(dav) => dav.rename(temporary, &target).await?,
            _ => unreachable!(),
        }
    }
    store.state(&job.id, "completed", "")?;
    Ok(())
}

pub(crate) fn schedule(app: AppHandle, session_id: String, key: String) {
    tauri::async_runtime::spawn(async move {
        let store = app.state::<Store>();
        let _worker = store.worker.lock().await;
        let remote = app.state::<RemoteState>();
        let _lease = loop {
            if !remote
                .active()
                .await
                .as_ref()
                .is_some_and(|(active, _)| active == &session_id)
            {
                return;
            }
            match store.try_lease() {
                Ok(Some(lease)) => break lease,
                Ok(None) => tokio::time::sleep(Duration::from_millis(100)).await,
                Err(_) => return,
            }
        };
        if store.recover().is_err() {
            return;
        }
        while remote
            .active()
            .await
            .as_ref()
            .is_some_and(|(active, _)| active == &session_id)
        {
            let Ok(Some(job)) = store.next(&key) else {
                break;
            };
            let _ = app.emit("remote-jobs-changed", ());
            let result = match remote.transfer_client(&session_id).await {
                Ok(client) => run_job(&store, &job, client).await,
                Err(error) => Err(anyhow!(error)),
            };
            if let Err(error) = result {
                let _ = store.state(&job.id, "failed", failure(&error));
            } else if job.transfer.upload {
                remote.refresh_after_upload(&session_id).await;
                let _ = app.emit("remote-upload-finished", &session_id);
            }
            let _ = app.emit("remote-jobs-changed", ());
        }
    });
}

#[tauri::command]
pub async fn remote_jobs(
    store: State<'_, Store>,
    remote: State<'_, RemoteState>,
) -> Result<Vec<Job>, String> {
    let active = remote.active().await;
    if let Ok(Some(_lease)) = store.try_lease() {
        let _ = store.recover();
    }
    store
        .jobs(active.as_ref().map(|(_, key)| key.as_str()))
        .map_err(|_| "remoteQueueStorage".into())
}

#[tauri::command]
pub async fn remote_resume_job(
    app: AppHandle,
    store: State<'_, Store>,
    remote: State<'_, RemoteState>,
    id: String,
) -> Result<(), String> {
    let (session, key) = remote.active().await.ok_or("remoteQueueMatchingServer")?;
    store.resume(&id, &key).map_err(|error| error.to_string())?;
    schedule(app, session, key);
    Ok(())
}

#[tauri::command]
pub async fn queue_remote_upload(
    app: AppHandle,
    remote: State<'_, RemoteState>,
    store: State<'_, Store>,
    window: WebviewWindow,
    session_id: String,
    path: String,
    folder: bool,
) -> Result<usize, String> {
    let path = checked_path(&path)?;
    let dialog = rfd::AsyncFileDialog::new().set_parent(&window);
    let sources = if folder {
        dialog.pick_folder().await.into_iter().collect::<Vec<_>>()
    } else {
        dialog.pick_files().await.unwrap_or_default()
    };
    if sources.is_empty() {
        return Ok(0);
    }
    let (profile, server) = remote.profile(&session_id).await?;
    let mut tasks = Vec::new();
    for source in sources {
        let local = source.path();
        let name = local
            .file_name()
            .and_then(|name| name.to_str())
            .filter(|name| valid_component(name))
            .ok_or("invalidName")?;
        tasks.push(Transfer {
            name: name.into(),
            server: server.clone(),
            local: path_text(local).map_err(|_| "invalidPath")?,
            remote: path.to_owned(),
            upload: true,
            folder,
        });
    }
    let key = profile.identity();
    store
        .enqueue(&key, &tasks)
        .map_err(|_| "remoteQueueStorage")?;
    schedule(app, session_id, key);
    Ok(tasks.len())
}

#[tauri::command]
pub async fn queue_remote_download(
    app: AppHandle,
    remote: State<'_, RemoteState>,
    store: State<'_, Store>,
    window: WebviewWindow,
    session_id: String,
    path: String,
    component: String,
    folder: bool,
) -> Result<bool, String> {
    let path = checked_path(&path)?;
    if !valid_component(&component) {
        return Err("invalidName".into());
    }
    let mut client = remote.transfer_client(&session_id).await?;
    if matches!(client, Client::GoogleDrive(_)) && path == "/" && folder {
        return Err("invalidPath".into());
    }
    let source = entries(&mut client, path)
        .await
        .map_err(|error| failure(&error).to_owned())?
        .into_iter()
        .find(|entry| {
            entry.path_component.as_deref().unwrap_or(&entry.name) == component
                && entry.file_type
                    == if folder {
                        FileEntryType::Directory
                    } else {
                        FileEntryType::File
                    }
        })
        .ok_or("remoteDownloadMissing")?;
    drop(client);
    let name = source.download_name.as_deref().unwrap_or(&source.name);
    let dialog = rfd::AsyncFileDialog::new().set_parent(&window);
    let target = if folder {
        if local_suggestion(name).is_empty() {
            return Err("invalidName".into());
        }
        dialog
            .pick_folder()
            .await
            .map(|handle| handle.path().join(name))
    } else {
        dialog
            .set_file_name(local_suggestion(name))
            .save_file()
            .await
            .map(|handle| handle.path().to_owned())
    };
    let Some(target) = target else {
        return Ok(false);
    };
    match existing(&target) {
        Ok(None) => {}
        Ok(Some(_)) => return Err("remoteTransferExists".into()),
        Err(error) => return Err(error.to_string()),
    }
    let (profile, server) = remote.profile(&session_id).await?;
    let task = Transfer {
        name: name.to_owned(),
        server,
        local: path_text(&target).map_err(|_| "invalidPath")?,
        remote: remote_child(path, &component),
        upload: false,
        folder,
    };
    let key = profile.identity();
    store
        .enqueue(&key, &[task])
        .map_err(|_| "remoteQueueStorage")?;
    schedule(app, session_id, key);
    Ok(true)
}
