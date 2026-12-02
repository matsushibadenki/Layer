// Key pairing and discovery adapted from FTP-client's SSH Key Manager.
use serde::Serialize;
use std::{collections::HashSet, io, path::Path};

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct SshKeySummary {
    name: String,
    path: String,
    is_public: bool,
    has_pair: bool,
}

fn list_keys(directory: &Path) -> io::Result<Vec<SshKeySummary>> {
    let entries = match std::fs::read_dir(directory) {
        Ok(entries) => entries,
        Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(Vec::new()),
        Err(error) => return Err(error),
    };
    let ignored = [
        "config",
        "environment",
        "authorized_keys",
        "authorized_keys2",
        "known_hosts",
        "known_hosts2",
    ];
    let names = entries
        .filter_map(|entry| {
            let entry = entry.ok()?;
            if !entry.file_type().ok()?.is_file() {
                return None;
            }
            let name = entry.file_name().into_string().ok()?;
            if name.starts_with('.')
                || [".old", ".bak", "~"]
                    .iter()
                    .any(|suffix| name.ends_with(suffix))
                || ignored.contains(&name.as_str())
            {
                return None;
            }
            Some(name)
        })
        .collect::<HashSet<_>>();
    let mut keys = names
        .iter()
        .filter_map(|name| {
            let private_name = name.strip_suffix(".pub");
            let path = directory.join(name).to_str()?.to_owned();
            Some(SshKeySummary {
                name: name.to_owned(),
                path,
                is_public: private_name.is_some(),
                has_pair: match private_name {
                    Some(private) => names.contains(private),
                    None => names.contains(&format!("{name}.pub")),
                },
            })
        })
        .collect::<Vec<_>>();
    keys.sort_by_cached_key(|key| {
        (
            key.name
                .strip_suffix(".pub")
                .unwrap_or(&key.name)
                .to_lowercase(),
            key.is_public,
            key.name.clone(),
        )
    });
    Ok(keys)
}

#[tauri::command]
pub async fn ssh_keys_list() -> Result<Vec<SshKeySummary>, String> {
    let directory = dirs::home_dir()
        .ok_or("remoteSshKeysUnavailable")?
        .join(".ssh");
    tauri::async_runtime::spawn_blocking(move || list_keys(&directory))
        .await
        .map_err(|_| "remoteSshKeysUnavailable")?
        .map_err(|_| "remoteSshKeysUnavailable".into())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn lists_regular_key_files_and_pairs_without_reading_contents() -> io::Result<()> {
        let temp = tempfile::tempdir()?;
        let directory = temp.path();
        for name in [
            "id_layer",
            "id_layer.pub",
            "deploy.ppk",
            "config",
            "known_hosts.old",
        ] {
            std::fs::write(directory.join(name), b"fixture")?;
        }
        std::fs::create_dir(directory.join("directory.pem"))?;
        let keys = list_keys(directory)?;
        assert_eq!(
            keys.iter()
                .map(|key| (key.name.as_str(), key.is_public, key.has_pair))
                .collect::<Vec<_>>(),
            [
                ("deploy.ppk", false, false),
                ("id_layer", false, true),
                ("id_layer.pub", true, true)
            ]
        );
        assert!(list_keys(&directory.join("missing"))?.is_empty());
        Ok(())
    }
}
