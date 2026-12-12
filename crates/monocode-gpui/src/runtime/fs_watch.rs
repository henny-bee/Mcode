//! Recursive file-system change signals for a checkout, so Git status and the
//! Explorer read again when something on disk changed instead of on a fixed
//! timer.
//!
//! Every relevant event collapses into one pending signal; build output,
//! dependency folders and Git's object store never wake a reader, and on Linux
//! are not watched at all.
use notify::{EventKind, RecursiveMode, Watcher, event::ModifyKind};
use std::{
    path::{Component, Path, PathBuf},
    sync::{Arc, Mutex, mpsc},
};

/// Folders whose churn never changes what Git status shows.
const IGNORED_DIRS: &[&str] = &[
    "node_modules",
    "target",
    ".next",
    ".turbo",
    ".cache",
    "__pycache__",
    ".venv",
    "DerivedData",
];
/// Parts of a Git directory that change without changing status.
const IGNORED_GIT_DIRS: &[&str] = &["objects", "logs", "lfs", "hooks"];

pub(crate) struct Watch {
    _watcher: Arc<Mutex<notify::RecommendedWatcher>>,
}

/// Watches each existing root and every folder below it. The receiver holds at
/// most one pending signal however many files changed. None if the platform
/// watcher can't start, so callers fall back to polling.
pub(crate) fn watch(roots: &[PathBuf]) -> Option<(Watch, async_channel::Receiver<()>)> {
    let (tx, rx) = async_channel::bounded(1);
    // Folders created or moved in, which Linux must watch one by one.
    let (new_dirs, created) = mpsc::channel::<PathBuf>();
    let handler = move |event: notify::Result<notify::Event>| {
        let relevant = match event {
            Ok(event) => {
                if cfg!(target_os = "linux")
                    && matches!(
                        event.kind,
                        EventKind::Create(_) | EventKind::Modify(ModifyKind::Name(_))
                    )
                {
                    for path in event.paths.iter().filter(|p| relevant(p) && is_dir(p)) {
                        let _ = new_dirs.send(path.clone());
                    }
                }
                !event.kind.is_access() && event.paths.iter().any(|p| relevant(p))
            }
            // A dropped or overflowed event stream: read again to be safe.
            Err(_) => true,
        };
        if relevant {
            let _ = tx.try_send(());
        }
    };
    // Symlinks can lead outside the root or back into it without end (pnpm's
    // node_modules); backends that walk folders must not follow them.
    let config = notify::Config::default().with_follow_symlinks(false);
    let mut watcher = notify::RecommendedWatcher::new(handler, config).ok()?;
    let mut watching = false;
    for root in roots {
        if root.exists() && add_root(&mut watcher, root) {
            watching = true;
        }
    }
    if !watching {
        return None;
    }
    let watcher = Arc::new(Mutex::new(watcher));
    follow_new_dirs(&watcher, created);
    Some((Watch { _watcher: watcher }, rx))
}

/// A real folder, not a symlink to one.
fn is_dir(path: &Path) -> bool {
    path.symlink_metadata().is_ok_and(|m| m.is_dir())
}

/// FSEvents and ReadDirectoryChangesW watch a whole tree in one handle.
#[cfg(not(target_os = "linux"))]
fn add_root(watcher: &mut notify::RecommendedWatcher, root: &Path) -> bool {
    watcher.watch(root, RecursiveMode::Recursive).is_ok()
}

#[cfg(not(target_os = "linux"))]
fn follow_new_dirs(_: &Arc<Mutex<notify::RecommendedWatcher>>, _: mpsc::Receiver<PathBuf>) {}

/// inotify needs one watch per folder, and notify's recursive mode would also
/// walk build output and dependencies. Walk here instead, skipping folders
/// whose changes never matter.
#[cfg(target_os = "linux")]
fn add_root(watcher: &mut notify::RecommendedWatcher, root: &Path) -> bool {
    let mut folders = vec![root.to_path_buf()];
    let mut watching = false;
    while let Some(folder) = folders.pop() {
        if watcher.watch(&folder, RecursiveMode::NonRecursive).is_err() {
            continue;
        }
        watching = true;
        let Ok(entries) = std::fs::read_dir(&folder) else {
            continue;
        };
        for entry in entries.flatten() {
            // file_type doesn't follow symlinks.
            if entry.file_type().is_ok_and(|t| t.is_dir()) {
                let path = entry.path();
                if relevant(&path) {
                    folders.push(path);
                }
            }
        }
    }
    watching
}

/// Watches folders as they appear. The thread ends with the Watch: dropping
/// the watcher drops its handler, the only sender.
#[cfg(target_os = "linux")]
fn follow_new_dirs(
    watcher: &Arc<Mutex<notify::RecommendedWatcher>>,
    created: mpsc::Receiver<PathBuf>,
) {
    let watcher = Arc::downgrade(watcher);
    let _ = std::thread::Builder::new()
        .name("fs-watch-dirs".into())
        .spawn(move || {
            for folder in created {
                let Some(watcher) = watcher.upgrade() else {
                    break;
                };
                if let Ok(mut watcher) = watcher.lock() {
                    add_root(&mut watcher, &folder);
                }
            }
        });
}

fn relevant(path: &Path) -> bool {
    if path
        .file_name()
        .is_some_and(|name| name == "index.lock" || name == ".DS_Store")
    {
        return false;
    }
    let mut in_git = false;
    for component in path.components() {
        let Component::Normal(name) = component else {
            continue;
        };
        let Some(name) = name.to_str() else {
            continue;
        };
        if in_git && IGNORED_GIT_DIRS.contains(&name) {
            return false;
        }
        if IGNORED_DIRS.contains(&name) {
            return false;
        }
        // A main checkout's `.git`, or a common dir such as `repo.git`.
        in_git = name == ".git" || name.ends_with(".git");
    }
    true
}

#[cfg(test)]
mod tests {
    use super::relevant;
    use std::path::Path;

    #[test]
    fn source_index_and_refs_wake_readers_but_build_output_does_not() {
        assert!(relevant(Path::new("/repo/src/main.rs")));
        assert!(relevant(Path::new("/repo/.git/index")));
        assert!(relevant(Path::new("/repo/.git/HEAD")));
        assert!(relevant(Path::new("/repo/.git/refs/heads/main")));
        assert!(!relevant(Path::new("/repo/.git/objects/ab/cdef")));
        assert!(!relevant(Path::new("/repo/.git/index.lock")));
        assert!(!relevant(Path::new("/repo/target/debug/app")));
        assert!(!relevant(Path::new("/repo/web/node_modules/x/index.js")));
    }

    #[test]
    fn an_edit_signals_once_and_build_output_stays_quiet() {
        use std::time::Duration;
        let root = std::env::temp_dir().join(format!("monocode-fs-watch-{}", std::process::id()));
        std::fs::create_dir_all(root.join("target")).unwrap();
        // Canonical, as FSEvents reports /private/var for /var.
        let root = root.canonicalize().unwrap();
        let (_watch, changes) = super::watch(std::slice::from_ref(&root)).unwrap();
        // FSEvents starts delivering shortly after the stream opens.
        std::thread::sleep(Duration::from_millis(300));
        while changes.try_recv().is_ok() {}

        std::fs::write(root.join("target/out.o"), "build").unwrap();
        std::thread::sleep(Duration::from_millis(800));
        assert!(
            changes.try_recv().is_err(),
            "build output must not wake readers"
        );

        for n in 0..5 {
            std::fs::write(root.join("main.rs"), format!("fn main() {{ {n} }}")).unwrap();
        }
        let deadline = std::time::Instant::now() + Duration::from_secs(5);
        while changes.is_empty() && std::time::Instant::now() < deadline {
            std::thread::sleep(Duration::from_millis(20));
        }
        assert_eq!(
            changes.len(),
            1,
            "a burst of edits leaves one pending signal"
        );
        std::fs::remove_dir_all(&root).unwrap();
    }

    /// Waits briefly for a signal, then drains so the next check starts empty.
    #[cfg(target_os = "linux")]
    fn signalled(changes: &async_channel::Receiver<()>) -> bool {
        std::thread::sleep(std::time::Duration::from_millis(500));
        let got = changes.try_recv().is_ok();
        while changes.try_recv().is_ok() {}
        got
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn a_symlinked_folder_is_not_followed() {
        let base = std::env::temp_dir().join(format!("monocode-fs-link-{}", std::process::id()));
        let (root, outside) = (base.join("repo"), base.join("outside"));
        std::fs::create_dir_all(&root).unwrap();
        std::fs::create_dir_all(&outside).unwrap();
        std::os::unix::fs::symlink(&outside, root.join("linked")).unwrap();
        let (_watch, changes) = super::watch(std::slice::from_ref(&root)).unwrap();
        signalled(&changes);

        std::fs::write(outside.join("lib.rs"), "fn f() {}").unwrap();
        assert!(
            !signalled(&changes),
            "a folder behind a symlink must not be watched"
        );
        std::fs::remove_dir_all(&base).unwrap();
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn a_folder_made_after_the_start_is_watched() {
        let root = std::env::temp_dir().join(format!("monocode-fs-new-{}", std::process::id()));
        std::fs::create_dir_all(&root).unwrap();
        let (_watch, changes) = super::watch(std::slice::from_ref(&root)).unwrap();
        signalled(&changes);

        std::fs::create_dir_all(root.join("src/deep")).unwrap();
        assert!(signalled(&changes), "a new folder is a change");
        std::fs::write(root.join("src/deep/main.rs"), "fn main() {}").unwrap();
        assert!(
            signalled(&changes),
            "an edit inside a new folder must wake readers"
        );
        std::fs::remove_dir_all(&root).unwrap();
    }
}
