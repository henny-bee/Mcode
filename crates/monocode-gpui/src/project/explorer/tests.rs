use super::{Explorer, changed_range, typed_folder};
use crate::runtime::git_status::ProjectGit;
use gpui::{AppContext, TestAppContext};
use std::path::Path;

#[gpui::test]
fn a_refresh_rereads_an_open_folder_under_the_root(cx: &mut TestAppContext) {
    // On Windows the temp folder has `\`, the form that broke matching.
    let dir = std::env::temp_dir().join(format!("monocode-explorer-{}", std::process::id()));
    std::fs::create_dir_all(dir.join("sub")).unwrap();
    let window = cx.update(|cx| {
        cx.open_window(Default::default(), |window, cx| {
            let git = cx.new(|cx| ProjectGit::new(dir.to_string_lossy().into_owned(), cx));
            cx.new(|cx| Explorer::new(git, window, cx))
        })
        .unwrap()
    });
    let sub = monocode_core::files::join_path(&dir.to_string_lossy(), "sub");
    window
        .update(cx, |explorer, _, cx| {
            explorer.set_enabled(true, cx);
            explorer.toggle(&sub, cx);
        })
        .unwrap();
    cx.run_until_parked();
    std::fs::write(dir.join("sub/new.txt"), "").unwrap();
    window
        .update(cx, |explorer, _, cx| explorer.refresh_loaded(cx))
        .unwrap();
    cx.run_until_parked();
    window
        .update(cx, |explorer, _, _| {
            let names: Vec<_> = match explorer.dirs.get(&sub) {
                Some(Ok(entries)) => entries.iter().map(|e| e.name.as_str()).collect(),
                other => panic!("{sub} not read: {other:?}"),
            };
            assert_eq!(names, ["new.txt"]);
        })
        .unwrap();
    std::fs::remove_dir_all(&dir).unwrap();
}

#[test]
fn typed_folders_resolve_home_relative_and_absolute_paths() {
    assert_eq!(
        typed_folder("~/code", "/p", "/home/u"),
        Path::new("/home/u/code")
    );
    assert_eq!(
        typed_folder("sub/dir", "/p", "/home/u"),
        Path::new("/p/sub/dir")
    );
    assert_eq!(typed_folder("/mnt", "/p", "/home/u"), Path::new("/mnt"));
}

#[test]
fn expanding_a_folder_only_touches_the_inserted_rows() {
    let old = [1, 2, 3, 4];
    let new = [1, 2, 9, 9, 3, 4];
    assert_eq!(changed_range(&old, &new), (2, 2, 4));
}

#[test]
fn collapsing_and_flipping_a_row() {
    let old = [1, 2, 5, 6, 3];
    let new = [1, 7, 3];
    assert_eq!(changed_range(&old, &new), (1, 4, 2));
    assert_eq!(changed_range(&old, &old), (5, 5, 5));
    assert_eq!(changed_range::<i32>(&[], &[1]), (0, 0, 1));
}
