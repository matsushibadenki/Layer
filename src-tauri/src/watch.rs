use notify::{
    event::{AccessKind, AccessMode, MetadataKind, ModifyKind},
    Event, EventKind, RecommendedWatcher, RecursiveMode, Watcher,
};
use std::{
    collections::HashSet,
    path::PathBuf,
    sync::{mpsc, Arc, Mutex},
    time::Duration,
};

#[derive(Default)]
struct Scope {
    displayed: HashSet<PathBuf>,
    replaced: HashSet<PathBuf>,
}

fn relevant(event: &Event, scope: &mut Scope) -> bool {
    if matches!(event.kind, EventKind::Access(kind) if kind != AccessKind::Close(AccessMode::Write))
        || matches!(
            event.kind,
            EventKind::Modify(ModifyKind::Metadata(MetadataKind::AccessTime))
        )
    {
        return false;
    }
    let replacement = matches!(
        event.kind,
        EventKind::Remove(_) | EventKind::Create(_) | EventKind::Modify(ModifyKind::Name(_))
    );
    let mut changed = event.need_rescan() || event.paths.is_empty();
    for path in &event.paths {
        if scope.displayed.contains(path) {
            changed = true;
            if replacement {
                scope.replaced.insert(path.clone());
            }
        } else if path
            .parent()
            .is_some_and(|parent| scope.displayed.contains(parent))
        {
            changed = true;
        }
    }
    changed
}

pub struct DirectoryWatch {
    native: RecommendedWatcher,
    registered: HashSet<PathBuf>,
    scope: Arc<Mutex<Scope>>,
}

impl DirectoryWatch {
    pub fn new(invalidate: impl Fn() + Send + 'static) -> notify::Result<Self> {
        let scope = Arc::new(Mutex::new(Scope::default()));
        let observed = Arc::clone(&scope);
        let (tx, rx) = mpsc::sync_channel(1);
        let native = notify::recommended_watcher(move |result: notify::Result<Event>| {
            let changed = match result {
                Ok(event) => observed
                    .lock()
                    .is_ok_and(|mut scope| relevant(&event, &mut scope)),
                Err(_) => true,
            };
            if changed {
                let _ = tx.try_send(());
            }
        })?;
        std::thread::Builder::new()
            .name("layer-folder-events".into())
            .spawn(move || {
                while rx.recv().is_ok() {
                    std::thread::sleep(Duration::from_millis(160));
                    if matches!(rx.try_recv(), Err(mpsc::TryRecvError::Disconnected)) {
                        break;
                    }
                    invalidate();
                }
            })?;
        Ok(Self {
            native,
            registered: HashSet::new(),
            scope,
        })
    }

    pub fn update(&mut self, displayed: HashSet<PathBuf>) -> bool {
        let (changed, replaced) = {
            let mut scope = self.scope.lock().unwrap();
            let changed = scope.displayed != displayed;
            scope.displayed.clone_from(&displayed);
            (changed, std::mem::take(&mut scope.replaced))
        };
        // A name can survive the replacement of the underlying directory object.
        self.registered.retain(|path| {
            if displayed.contains(path) && !replaced.contains(path) {
                return true;
            }
            let _ = self.native.unwatch(path);
            false
        });
        let mut added = false;
        for path in displayed {
            if !self.registered.contains(&path)
                && self
                    .native
                    .watch(&path, RecursiveMode::NonRecursive)
                    .is_ok()
            {
                self.registered.insert(path);
                added = true;
            }
        }
        changed || added
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use notify::event::{CreateKind, DataChange};
    #[test]
    fn filters_access_and_neighbors_but_keeps_edits() {
        let dir = PathBuf::from("/test/open");
        let mut scope = Scope {
            displayed: HashSet::from([dir.clone()]),
            ..Default::default()
        };
        let file = dir.join("a");
        assert!(!relevant(
            &Event::new(EventKind::Access(AccessKind::Read)).add_path(file.clone()),
            &mut scope
        ));
        assert!(relevant(
            &Event::new(EventKind::Modify(ModifyKind::Data(DataChange::Any))).add_path(file),
            &mut scope
        ));
        let create = Event::new(EventKind::Create(CreateKind::Folder));
        assert!(!relevant(
            &create.clone().add_path(PathBuf::from("/test/other")),
            &mut scope
        ));
        assert!(relevant(&create.add_path(dir.clone()), &mut scope));
        assert!(scope.replaced.contains(&dir));
    }

    #[test]
    fn native_watcher_observes_a_real_file_creation() {
        let root = tempfile::tempdir().unwrap();
        let path = std::fs::canonicalize(root.path()).unwrap();
        let (tx, rx) = mpsc::channel();
        let mut watcher = DirectoryWatch::new(move || {
            let _ = tx.send(());
        })
        .unwrap();
        assert!(watcher.update(HashSet::from([path.clone()])));
        std::fs::write(path.join("external.txt"), "new").unwrap();
        rx.recv_timeout(Duration::from_secs(10))
            .expect("external file notification");
    }
}
