use super::*;
use gpui::{TestAppContext, VisualTestContext};
use monocode_core::session::agent::{QuestionItem, QuestionOption};
use std::{cell::RefCell, rc::Rc};

type Replies = Rc<RefCell<Vec<Option<Vec<Vec<String>>>>>>;

fn option(label: &str) -> QuestionOption {
    QuestionOption {
        id: label.to_lowercase(),
        label: label.into(),
        description: String::new(),
    }
}
fn card(cx: &mut TestAppContext) -> (gpui::WindowHandle<QuestionCard>, Replies, Subscription) {
    cx.update(|cx| cx.set_reduce_motion(true));
    let request = Question {
        id: "r".into(),
        title: "A question".into(),
        auto_resolve_at: None,
        items: vec![
            QuestionItem {
                id: "one".into(),
                prompt: "Choose one".into(),
                multiple: false,
                allow_custom: true,
                options: vec![option("First"), option("Second")],
            },
            QuestionItem {
                id: "many".into(),
                prompt: "Choose several".into(),
                multiple: true,
                allow_custom: true,
                options: vec![option("A"), option("B")],
            },
        ],
    };
    let window = cx.update(|cx| {
        cx.open_window(Default::default(), |_, cx| {
            cx.new(|cx| QuestionCard::new(request, std::env::temp_dir(), cx))
        })
        .unwrap()
    });
    let replies = Rc::new(RefCell::new(Vec::new()));
    let output = replies.clone();
    let events = window
        .update(cx, |_, _, cx| {
            cx.subscribe(&cx.entity(), move |_, _, reply: &Answered, _| {
                output.borrow_mut().push(reply.answers.clone())
            })
        })
        .unwrap();
    (window, replies, events)
}
fn click(visual: &mut VisualTestContext, selector: &'static str) {
    visual.refresh().unwrap();
    let bounds = visual.debug_bounds(selector).unwrap();
    visual.simulate_click(bounds.center(), Default::default());
    visual.refresh().unwrap();
}
#[gpui::test]
fn single_choices_advance_and_multiple_choices_submit_together(cx: &mut TestAppContext) {
    let (window, replies, _events) = card(cx);
    let visual = &mut VisualTestContext::from_window(window.into(), cx);
    click(visual, "question-option-0-1");
    window
        .update(visual, |card, _, _| assert_eq!(card.step, 1))
        .unwrap();
    assert!(visual.debug_bounds("question-continue").is_none());
    click(visual, "question-option-1-0");
    click(visual, "question-option-1-1");
    click(visual, "question-prev");
    window
        .update(visual, |card, _, cx| {
            assert_eq!(card.step, 0);
            assert_eq!(card.answers(cx), vec![vec!["Second"], vec!["A", "B"]]);
        })
        .unwrap();
    click(visual, "question-next");
    assert!(replies.borrow().is_empty());
    click(visual, "question-continue");
    assert_eq!(
        *replies.borrow(),
        vec![Some(vec![
            vec!["Second".to_owned()],
            vec!["A".to_owned(), "B".to_owned()]
        ])]
    );
}
#[gpui::test]
fn typed_answers_replace_single_choices_and_skipping_everything_declines(cx: &mut TestAppContext) {
    let (window, replies, _events) = card(cx);
    let visual = &mut VisualTestContext::from_window(window.into(), cx);
    click(visual, "question-option-0-0");
    click(visual, "question-prev");
    window
        .update(visual, |card, _, cx| {
            card.fields[0].update(cx, |field, cx| field.set_text("Custom one".into(), cx));
            card.fields[1].update(cx, |field, cx| field.set_text("Custom extra".into(), cx));
            card.selected[1] = vec!["A".into()];
            assert_eq!(
                card.answers(cx),
                vec![vec!["Custom one"], vec!["A", "Custom extra"]]
            );
            card.selected = vec![Vec::new(); 2];
            card.fields[0].update(cx, |field, cx| field.set_text(String::new(), cx));
            card.fields[1].update(cx, |field, cx| field.set_text(String::new(), cx));
        })
        .unwrap();
    click(visual, "question-skip");
    click(visual, "question-skip");
    assert_eq!(*replies.borrow(), vec![None]);
}
#[gpui::test]
fn a_typed_answer_submits_after_the_field_loses_focus(cx: &mut TestAppContext) {
    let (window, replies, _events) = card(cx);
    let visual = &mut VisualTestContext::from_window(window.into(), cx);
    // Pressing the mouse on Next or Submit blurs the field first; the
    // fields here are never focused, as at that moment.
    for (ix, text) in ["Typed", "Extra"].into_iter().enumerate() {
        window
            .update(visual, |card, _, cx| {
                card.fields[ix].update(cx, |field, cx| field.set_text(text.into(), cx))
            })
            .unwrap();
        click(visual, "question-continue");
    }
    assert_eq!(
        *replies.borrow(),
        vec![Some(vec![
            vec!["Typed".to_owned()],
            vec!["Extra".to_owned()]
        ])]
    );
}
#[gpui::test]
fn an_image_alone_answers_and_goes_in_as_its_path(cx: &mut TestAppContext) {
    let (window, replies, _events) = card(cx);
    let visual = &mut VisualTestContext::from_window(window.into(), cx);
    let shot = PathBuf::from("/tmp/shot.png");
    window
        .update(visual, |card, _, cx| {
            card.attach(0, Ok(vec![shot.clone(), "/tmp/notes.txt".into()]), cx);
            assert!(card.image_error.is_some(), "a non-image is refused");
        })
        .unwrap();
    click(visual, "question-continue");
    window
        .update(visual, |card, _, cx| {
            card.attach(1, Ok(vec![shot.clone()]), cx);
            card.fields[1].update(cx, |field, cx| field.set_text("Extra".into(), cx));
        })
        .unwrap();
    click(visual, "question-continue");
    let image = format!("[Image: {}]", shot.display());
    assert_eq!(
        *replies.borrow(),
        vec![Some(vec![
            vec![image.clone()],
            vec!["Extra".to_owned(), image]
        ])]
    );
}

/// A conversation's column in miniature: a transcript over the composer slot.
struct Column {
    overlay: Overlay,
    card: Entity<QuestionCard>,
    focus: FocusHandle,
}
impl Render for Column {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let composer = div().h(px(40.)).into_any_element();
        let (card, focus) = (self.card.clone(), self.focus.clone());
        div()
            .size_full()
            .flex()
            .flex_col()
            .child(div().flex_1().debug_selector(|| "transcript".into()))
            .child(self.overlay.wrap(composer, Some(&card), &focus, window, cx))
    }
}
#[gpui::test]
fn an_open_card_ends_the_transcript_above_it(cx: &mut TestAppContext) {
    cx.update(|cx| cx.set_reduce_motion(true));
    let request = Question {
        id: "r".into(),
        title: "A question".into(),
        auto_resolve_at: None,
        items: vec![QuestionItem {
            id: "one".into(),
            prompt: "Choose one".into(),
            multiple: false,
            allow_custom: true,
            options: vec![option("First"), option("Second")],
        }],
    };
    let window = cx.update(|cx| {
        cx.open_window(Default::default(), |_, cx| {
            cx.new(|cx| Column {
                overlay: Overlay::default(),
                card: cx.new(|cx| QuestionCard::new(request, std::env::temp_dir(), cx)),
                focus: cx.focus_handle(),
            })
        })
        .unwrap()
    });
    let visual = &mut VisualTestContext::from_window(window.into(), cx);
    visual.refresh().unwrap();
    let transcript = visual.debug_bounds("transcript").unwrap();
    let first = visual.debug_bounds("question-option-0-0").unwrap();
    // The card is taller than the composer it replaces; none of it may sit
    // over the transcript's last lines.
    assert!(
        transcript.bottom() <= first.top(),
        "transcript {transcript:?} overlaps the card's option {first:?}"
    );
}
