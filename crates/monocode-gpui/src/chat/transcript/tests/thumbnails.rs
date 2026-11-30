//! A transcript showing more thumbnails than its cache holds (#27).
use super::super::*;
use gpui::TestAppContext;
use monocode_core::session::transcript::Row;

#[gpui::test]
fn more_thumbnails_than_the_cache_holds_are_not_rebuilt_on_redraw(cx: &mut TestAppContext) {
    cx.update(|cx| cx.set_reduce_motion(true));
    let dir = std::env::temp_dir().join(format!("mcode-many-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let window = cx.update(|cx| {
        cx.open_window(Default::default(), |_, cx| {
            cx.new(|_| TranscriptView::new())
        })
        .unwrap()
    });
    // 12 folded groups of 4 screenshots: 48 thumbnails on screen at once.
    window
        .update(cx, |view, _, cx| {
            let row = |role: &str, text: String| Row {
                role: role.into(),
                text,
                first: true,
                sent_at: None,
            };
            let mut rows = Vec::new();
            for turn in 0..12 {
                rows.push(row("user", format!("Look {turn}")));
                for shot in 0..4 {
                    let picture = dir.join(format!("shot-{turn}-{shot}.png"));
                    std::fs::write(&picture, b"not decoded in this test").unwrap();
                    let mut read = ToolCall::new(&format!("read-{turn}-{shot}"), "Read");
                    read.input = serde_json::json!({"file_path": picture}).to_string();
                    read.state = ToolState::Completed;
                    rows.push(row("tool", serde_json::to_string(&read).unwrap()));
                }
                rows.push(row("assistant", "Done".into()));
            }
            view.patch(0, rows, cx);
            for turn in 0..12 {
                view.work_folds.insert(turn * 6 + 1, true);
                view.phases.insert(turn * 6 + 1, false);
            }
            view.rebuild(0, cx);
        })
        .unwrap();
    let visual = &mut gpui::VisualTestContext::from_window(window.into(), cx);
    visual.simulate_resize(gpui::size(px(900.), px(4000.)));
    visual.run_until_parked();
    let photos = |visual: &mut gpui::VisualTestContext| {
        window
            .update(visual, |view, _, _| {
                let mut ids: Vec<_> = view
                    .attachment_images
                    .iter()
                    .map(|(key, (photo, _))| (key.clone(), photo.entity_id()))
                    .collect();
                ids.sort();
                ids
            })
            .unwrap()
    };
    let drawn = photos(visual);
    assert!(drawn.len() > 32, "only {} thumbnails drawn", drawn.len());
    for _ in 0..3 {
        window.update(visual, |_, _, cx| cx.notify()).unwrap();
        visual.run_until_parked();
        assert_eq!(photos(visual), drawn, "a thumbnail was decoded again");
    }
    std::fs::remove_dir_all(&dir).ok();
}
