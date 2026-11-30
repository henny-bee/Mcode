//! Selecting and copying an item's title, description and comments, with the
//! chat's selection. One selection stays inside one of them.
use super::*;
use crate::chat::transcript::selection::{MENU_DELAY, TextSelection};
use crate::ui::popover::{Anchor, Side, popover};
use gpui::{ClipboardItem, StyledText};

/// Selection responses: the title, the description, then each comment.
const TITLE: usize = 0;
const BODY: usize = 1;
const FIRST_COMMENT: usize = 2;

impl Inbox {
    fn selection_at(&self, response: usize, cx: &Context<Self>) -> TextSelection {
        self.selection.context(
            cx.entity_id(),
            Some(self.selection_focus.clone()),
            (0, 0),
            response,
        )
    }

    pub(in crate::inbox) fn body_selection(&self, cx: &Context<Self>) -> TextSelection {
        self.selection_at(BODY, cx)
    }

    /// The selection for the comment at `index` in `self.comments`.
    pub(in crate::inbox) fn comment_selection(
        &self,
        index: usize,
        cx: &Context<Self>,
    ) -> TextSelection {
        self.selection_at(FIRST_COMMENT + index, cx)
    }

    /// The title as selectable text.
    pub(in crate::inbox) fn selectable_title(
        &self,
        title: String,
        cx: &Context<Self>,
    ) -> AnyElement {
        let text: SharedString = title.into();
        let styled = StyledText::new(text.clone());
        let layout = styled.layout().clone();
        self.selection_at(TITLE, cx)
            .wrap(text, layout, styled.into_any_element())
    }

    pub(in crate::inbox) fn selected_text(&self, cx: &App) -> Option<String> {
        let mut rows: Vec<((usize, usize), usize, String)> = vec![];
        if let Some(item) = self.item() {
            rows.push(((0, 0), TITLE, item.title));
        }
        if let Some(document) = &self.document {
            rows.extend(
                document
                    .read(cx)
                    .selection_rows()
                    .map(|(key, text)| (key, BODY, text)),
            );
        }
        for (index, (_, document)) in self.comments.iter().enumerate() {
            rows.extend(
                document
                    .read(cx)
                    .selection_rows()
                    .map(|(key, text)| (key, FIRST_COMMENT + index, text)),
            );
        }
        self.selection.text_of(rows)
    }

    /// Wraps the detail pane: drag to select, Ctrl+C or the menu to copy,
    /// Esc or a click elsewhere to clear.
    pub(in crate::inbox) fn selection_host(
        &mut self,
        detail: AnyElement,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        self.selection.begin_frame();
        div()
            .id("inbox-selection")
            .key_context("TranscriptSelection")
            .track_focus(&self.selection_focus)
            .size_full()
            .on_action(cx.listener(|this, _: &crate::ui::input::Copy, _, cx| {
                if let Some(text) = this.selected_text(cx) {
                    cx.write_to_clipboard(ClipboardItem::new_string(text));
                    cx.stop_propagation();
                }
            }))
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(|this, _, _, cx| {
                    this.selection.clear_if_not_dragging();
                    cx.notify();
                }),
            )
            .on_key_down(cx.listener(|this, event: &gpui::KeyDownEvent, _, cx| {
                if event.keystroke.key == "escape" && this.selection.active() {
                    this.selection.clear();
                    cx.notify();
                    cx.stop_propagation();
                }
            }))
            .on_mouse_move(cx.listener(|this, event: &gpui::MouseMoveEvent, _, cx| {
                if this.selection.drag(event) {
                    cx.notify();
                }
            }))
            .on_mouse_up(MouseButton::Left, cx.listener(Self::finish_selection))
            .on_mouse_up_out(MouseButton::Left, cx.listener(Self::finish_selection))
            .child(detail)
            .children(self.copy_menu(cx))
            .into_any_element()
    }

    fn finish_selection(
        &mut self,
        event: &gpui::MouseUpEvent,
        _: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(marks) = self.selection.finish() else {
            return;
        };
        cx.notify();
        let fallback = event.position;
        cx.spawn(async move |this, cx| {
            cx.background_executor().timer(MENU_DELAY).await;
            let _ = this.update(cx, |this, cx| {
                if this.selection.open_menu(marks, fallback) {
                    cx.notify();
                }
            });
        })
        .detach();
    }

    fn copy_menu(&self, cx: &mut Context<Self>) -> Option<AnyElement> {
        let position = self.selection.menu()?;
        let text = self.selected_text(cx)?;
        let weak = cx.weak_entity();
        Some(
            popover("inbox-selection-menu", Anchor::Point(position))
                .allow_outside_press()
                .side(Side::Top)
                .align(crate::ui::popover::Align::Center)
                .child(
                    div()
                        .id("inbox-selection-copy")
                        .role(Role::Button)
                        .aria_label("Copy")
                        .m_1()
                        .flex()
                        .items_center()
                        .gap_2()
                        .h(px(32.))
                        .px_2p5()
                        .rounded(px(8.))
                        .text_size(px(13.))
                        .cursor_pointer()
                        .hover(|s| s.bg(content(0.05)))
                        .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                        .child(icon("copy", 14.))
                        .child("Copy")
                        .on_click(cx.listener(move |this, _, _, cx| {
                            cx.write_to_clipboard(ClipboardItem::new_string(text.clone()));
                            this.selection.hide_menu();
                            cx.notify();
                        })),
                )
                .on_dismiss(move |_, cx| {
                    let _ = weak.update(cx, |this, cx| {
                        this.selection.hide_menu();
                        cx.notify()
                    });
                })
                .into_any_element(),
        )
    }
}
