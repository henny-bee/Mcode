use super::super::*;
use gpui::{ScrollDelta, ScrollWheelEvent, TestAppContext, WindowBounds, WindowOptions, point};

#[gpui::test]
fn a_long_code_block_scrolls_sideways_as_one(cx: &mut TestAppContext) {
    cx.update(|cx| cx.set_reduce_motion(true));
    let window = cx.update(|cx| {
        cx.open_window(
            WindowOptions {
                window_bounds: Some(WindowBounds::Windowed(Bounds::new(
                    point(px(0.), px(0.)),
                    size(px(600.), px(1600.)),
                ))),
                ..Default::default()
            },
            |_, cx| cx.new(|_| TranscriptView::new()),
        )
        .unwrap()
    });
    // 30 lines: one block drawn as two list rows (lines 0..24 and 24..30).
    let code = format!(
        "```text\n{}```\n",
        format!("{}\n", "wide ".repeat(60)).repeat(30)
    );
    window
        .update(cx, |view, _, cx| {
            view.patch(
                0,
                vec![Row {
                    role: "assistant".into(),
                    text: code,
                    first: true,
                    sent_at: None,
                }],
                cx,
            );
        })
        .unwrap();
    let render = |cx: &mut TestAppContext| {
        window.update(cx, |_, _, cx| cx.notify()).unwrap();
        cx.refresh().unwrap();
        cx.run_until_parked();
    };
    render(cx);
    let visual = &mut gpui::VisualTestContext::from_window(window.into(), cx);
    let top = visual.debug_bounds("code-lines-0").unwrap();
    let rest = visual.debug_bounds("code-lines-24").unwrap();
    assert_eq!(top.left(), rest.left());

    visual.simulate_event(ScrollWheelEvent {
        // The lines are wider than the window: aim inside it, not at their centre.
        position: point(top.left() + px(40.), top.center().y),
        delta: ScrollDelta::Pixels(point(px(-200.), px(0.))),
        ..Default::default()
    });
    render(visual);
    let moved = visual.debug_bounds("code-lines-0").unwrap();
    assert!(moved.left() < top.left(), "the scrolled piece moves");
    assert_eq!(
        visual.debug_bounds("code-lines-24").unwrap().left(),
        moved.left(),
        "the rest of the block moves with it"
    );
}
