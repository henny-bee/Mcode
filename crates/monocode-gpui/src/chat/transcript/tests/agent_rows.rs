use super::super::*;
use gpui::TestAppContext;

fn tool(name: &str) -> Row {
    Row {
        role: "tool".into(),
        text: serde_json::to_string(&ToolCall::new("t", name)).unwrap(),
        first: true,
        sent_at: None,
    }
}

#[gpui::test]
fn agent_tool_check_follows_a_rewritten_row(cx: &mut TestAppContext) {
    let view = cx.new(|_| TranscriptView::new());
    view.update(cx, |view, _| {
        view.source = vec![tool("Bash")];
        assert!(!view.agent_tool_row(0));
        // Same index, new text: the kept answer must not stick.
        view.source[0] = tool("Task");
        assert!(view.agent_tool_row(0));
        assert!(view.agent_tool_row(0));
    });
}
