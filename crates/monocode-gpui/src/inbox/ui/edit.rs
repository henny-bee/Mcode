//! Editing a GitHub item in place: its title and text, labels and assignees,
//! and the comments GitHub lets the signed-in user change.
use super::*;
use monocode_core::integrations::inbox::{Edit, Label, Person};

#[derive(Clone, PartialEq)]
enum Target {
    /// The title and the description, edited together like on GitHub.
    Item,
    /// A comment, by id.
    Comment(String),
}

#[derive(Clone, Copy, PartialEq)]
enum Picker {
    Labels,
    Assignees,
}

/// What is being edited, and the label and assignee pickers.
#[derive(Default)]
pub(in crate::inbox) struct Editing {
    open: Option<Target>,
    title: Option<Entity<Input>>,
    body: Option<Entity<Input>>,
    saving: bool,
    error: Option<String>,
    picker: Option<Picker>,
    anchor: AnchorSlot,
    labels: Option<Result<Vec<Label>, String>>,
    people: Option<Result<Vec<Person>, String>>,
}

/// The labels or assignees to add and remove to reach `wanted` from `had`.
fn changes(had: &[String], wanted: &[String]) -> (Vec<String>, Vec<String>) {
    let add = wanted
        .iter()
        .filter(|n| !had.contains(n))
        .cloned()
        .collect();
    let remove = had
        .iter()
        .filter(|n| !wanted.contains(n))
        .cloned()
        .collect();
    (add, remove)
}

impl Inbox {
    /// GitHub says the signed-in user may change this item.
    pub(in crate::inbox) fn can_edit(&self, item: &Item) -> bool {
        item.provider == "github" && self.details.as_ref().is_some_and(|d| d.editable)
    }

    /// Closes any editor and picker, e.g. when another item opens.
    pub(in crate::inbox) fn reset_editing(&mut self) {
        let anchor = self.editing.anchor.clone();
        self.editing = Editing {
            anchor,
            ..Default::default()
        };
    }

    fn start_edit(&mut self, target: Target, cx: &mut Context<Self>) {
        let (title, body) = match &target {
            Target::Item => (
                self.item().map(|item| item.title),
                self.details.as_ref().map(|d| d.body.clone()),
            ),
            Target::Comment(id) => (
                None,
                self.comments
                    .iter()
                    .find(|(comment, _)| &comment.id == id)
                    .map(|(comment, _)| comment.body.clone()),
            ),
        };
        let Some(body) = body else {
            return;
        };
        self.editing.title = title.map(|title| {
            cx.new(|cx| {
                let mut input = Input::field("Title", "Title", content(0.4), cx);
                input.set_text(title, cx);
                input
            })
        });
        self.editing.body = Some(cx.new(|cx| {
            let mut input = Input::markdown_editor("Description", cx);
            input.set_text(body, cx);
            input
        }));
        self.editing.open = Some(target);
        self.editing.error = None;
        self.summary_scroll.remeasure();
        cx.notify();
    }

    fn cancel_edit(&mut self, cx: &mut Context<Self>) {
        if self.editing.saving {
            return;
        }
        self.editing.open = None;
        self.editing.title = None;
        self.editing.body = None;
        self.editing.error = None;
        self.summary_scroll.remeasure();
        cx.notify();
    }

    fn save_edit(&mut self, cx: &mut Context<Self>) {
        let (Some(target), Some(item), Some(body)) = (
            self.editing.open.clone(),
            self.item(),
            self.editing.body.clone(),
        ) else {
            return;
        };
        if self.editing.saving {
            return;
        }
        let body = body.read(cx).content.to_string();
        let title = self
            .editing
            .title
            .as_ref()
            .map(|title| title.read(cx).content.trim().to_string());
        let comment = match &target {
            Target::Comment(id) => self
                .comments
                .iter()
                .find(|(comment, _)| &comment.id == id)
                .map(|(comment, _)| comment.clone()),
            Target::Item => None,
        };
        self.editing.saving = true;
        self.editing.error = None;
        let service = self.service.clone();
        let task = cx.background_executor().spawn({
            let (item, body, title) = (item.clone(), body.clone(), title.clone());
            async move {
                match comment {
                    Some(comment) => service.edit_comment(&item, &comment, &body),
                    None => service.edit(
                        &item,
                        &Edit {
                            title,
                            body: Some(body),
                            ..Default::default()
                        },
                    ),
                }
            }
        });
        cx.spawn(async move |this, cx| {
            let result = task.await;
            let _ = this.update(cx, |this, cx| {
                this.editing.saving = false;
                if this.item().map(|i| i.key()) != Some(item.key()) {
                    return;
                }
                match result {
                    Ok(()) => {
                        if target == Target::Item {
                            if let Some(title) = title {
                                this.set_item(&item.key(), |item| item.title = title);
                            }
                            if let Some(details) = this.details.as_mut() {
                                details.body = body;
                            }
                            // The reload below parses the new text again.
                            this.document = None;
                        }
                        this.recent.forget(&item.key());
                        this.editing.open = None;
                        this.editing.title = None;
                        this.editing.body = None;
                        this.load_detail(false, cx);
                    }
                    Err(error) => this.editing.error = Some(error),
                }
                this.summary_scroll.remeasure();
                cx.notify();
            });
        })
        .detach();
        cx.notify();
    }

    /// Changes the listed copy of the item, which the page and list draw from.
    fn set_item(&mut self, key: &str, change: impl FnOnce(&mut Item)) {
        if let Some(item) = self.snapshot.items.iter_mut().find(|i| i.key() == key) {
            change(item);
        }
    }

    fn open_picker(&mut self, picker: Picker, cx: &mut Context<Self>) {
        let Some(item) = self.item() else {
            return;
        };
        self.editing.picker = Some(picker);
        let loaded = match picker {
            Picker::Labels => self.editing.labels.is_some(),
            Picker::Assignees => self.editing.people.is_some(),
        };
        if !loaded {
            let service = self.service.clone();
            cx.spawn(async move |this, cx| {
                let found = cx
                    .background_executor()
                    .spawn(async move {
                        match picker {
                            Picker::Labels => (Some(service.labels(&item)), None),
                            Picker::Assignees => (None, Some(service.assignable(&item))),
                        }
                    })
                    .await;
                let _ = this.update(cx, |this, cx| {
                    if let Some(labels) = found.0 {
                        this.editing.labels = Some(labels);
                    }
                    if let Some(people) = found.1 {
                        this.editing.people = Some(people);
                    }
                    cx.notify();
                });
            })
            .detach();
        }
        cx.notify();
    }

    /// Adds or removes one label or assignee at once, undone if GitHub refuses.
    fn toggle(&mut self, picker: Picker, name: String, cx: &mut Context<Self>) {
        let Some(item) = self.item() else {
            return;
        };
        let had: Vec<String> = match picker {
            Picker::Labels => item.labels.iter().map(|l| l.name.clone()).collect(),
            Picker::Assignees => item.assignees.iter().map(|p| p.login.clone()).collect(),
        };
        let mut wanted = had.clone();
        if let Some(at) = wanted.iter().position(|n| *n == name) {
            wanted.remove(at);
        } else {
            wanted.push(name.clone());
        }
        let (add, remove) = changes(&had, &wanted);
        let edit = match picker {
            Picker::Labels => Edit {
                add_labels: add,
                remove_labels: remove,
                ..Default::default()
            },
            Picker::Assignees => Edit {
                add_assignees: add,
                remove_assignees: remove,
                ..Default::default()
            },
        };
        let before = item.clone();
        let key = item.key();
        match picker {
            Picker::Labels => {
                let known = match &self.editing.labels {
                    Some(Ok(labels)) => labels.clone(),
                    _ => vec![],
                };
                self.set_item(&key, |item| {
                    if let Some(at) = item.labels.iter().position(|l| l.name == name) {
                        item.labels.remove(at);
                    } else {
                        item.labels
                            .push(known.into_iter().find(|l| l.name == name).unwrap_or(Label {
                                name: name.clone(),
                                color: String::new(),
                            }));
                    }
                });
            }
            Picker::Assignees => self.set_item(&key, |item| {
                if let Some(at) = item.assignees.iter().position(|p| p.login == name) {
                    item.assignees.remove(at);
                } else {
                    item.assignees.push(Person {
                        avatar_url: format!("https://avatars.githubusercontent.com/{name}?s=64"),
                        login: name.clone(),
                    });
                }
            }),
        }
        self.editing.error = None;
        let service = self.service.clone();
        cx.spawn(async move |this, cx| {
            let result = cx
                .background_executor()
                .spawn({
                    let item = before.clone();
                    async move { service.edit(&item, &edit) }
                })
                .await;
            let _ = this.update(cx, |this, cx| {
                if let Err(error) = result {
                    this.set_item(&key, |item| {
                        item.labels = before.labels.clone();
                        item.assignees = before.assignees.clone();
                    });
                    this.editing.error = Some(error);
                }
                cx.notify();
            });
        })
        .detach();
        cx.notify();
    }

    /// "Edit" beside the page's other actions, while the item can be changed.
    pub(in crate::inbox) fn edit_button(
        &self,
        item: &Item,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        (self.can_edit(item) && self.editing.open != Some(Target::Item)).then(|| {
            action("inbox-edit-item", "Edit")
                .on_click(cx.listener(|this, _, _, cx| this.start_edit(Target::Item, cx)))
                .into_any_element()
        })
    }

    /// The title box, while the item is being edited.
    pub(in crate::inbox) fn title_editor(&self) -> Option<AnyElement> {
        if self.editing.open != Some(Target::Item) {
            return None;
        }
        let title = self.editing.title.clone()?;
        Some(field_box().child(title).into_any_element())
    }

    /// The description box with Save and Cancel, while the item is edited.
    pub(in crate::inbox) fn body_editor(&self, cx: &mut Context<Self>) -> Option<AnyElement> {
        (self.editing.open == Some(Target::Item)).then(|| self.editor("item", cx))
    }

    /// The comment's box with Save and Cancel, while it is being edited.
    pub(in crate::inbox) fn comment_editor(
        &self,
        id: &str,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        (self.editing.open.as_ref() == Some(&Target::Comment(id.to_string())))
            .then(|| self.editor(id, cx))
    }

    /// "Edit" on a comment GitHub lets the signed-in user change.
    pub(in crate::inbox) fn comment_edit_button(
        &self,
        item: &Item,
        comment: &model::Comment,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        if item.provider != "github" || !comment.editable || self.editing.open.is_some() {
            return None;
        }
        let id = comment.id.clone();
        Some(
            plain_action(format!("inbox-edit-comment-{}", comment.id), "Edit")
                .h(px(22.))
                .px(px(6.))
                .text_size(px(12.))
                .hover(|s| s.bg(content(0.07)).text_color(content(1.)))
                .on_click(cx.listener(move |this, _, _, cx| {
                    this.start_edit(Target::Comment(id.clone()), cx)
                }))
                .into_any_element(),
        )
    }

    fn editor(&self, id: &str, cx: &mut Context<Self>) -> AnyElement {
        let saving = self.editing.saving;
        div()
            .w_full()
            .flex()
            .flex_col()
            .gap(px(8.))
            .children(
                self.editing
                    .body
                    .clone()
                    .map(|body| field_box().child(body)),
            )
            .when_some(self.editing.error.clone(), |d, text| d.child(error(text)))
            .child(
                div()
                    .flex()
                    .justify_end()
                    .gap(px(8.))
                    .child(
                        action(format!("inbox-edit-cancel-{id}"), "Cancel")
                            .on_click(cx.listener(|this, _, _, cx| this.cancel_edit(cx))),
                    )
                    .child(
                        action(
                            format!("inbox-edit-save-{id}"),
                            if saving { "Saving…" } else { "Save" },
                        )
                        .bg(content(0.1))
                        .when(saving, |d| d.opacity(0.6))
                        .on_click(cx.listener(|this, _, _, cx| this.save_edit(cx))),
                    ),
            )
            .into_any_element()
    }

    /// Labels and Assignees buttons that open their pickers.
    pub(in crate::inbox) fn meta_pickers(
        &self,
        item: &Item,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        if !self.can_edit(item) {
            return None;
        }
        let button = |picker: Picker, id: &'static str, label: &'static str| {
            plain_action(id, label)
                .h(px(22.))
                .px(px(8.))
                .gap(px(4.))
                .text_size(px(12.))
                .hover(|s| s.bg(content(0.07)).text_color(content(1.)))
                .when(self.editing.picker == Some(picker), |d| {
                    d.child(self.editing.anchor.probe())
                })
                .on_click(cx.listener(move |this, _, _, cx| this.open_picker(picker, cx)))
        };
        Some(
            div()
                .flex()
                .items_center()
                .gap(px(4.))
                .child(button(Picker::Labels, "inbox-edit-labels", "Labels"))
                .child(button(
                    Picker::Assignees,
                    "inbox-edit-assignees",
                    "Assignees",
                ))
                .when(
                    self.editing.open.is_none() && self.editing.error.is_some(),
                    |d| d.child(error(self.editing.error.clone().unwrap_or_default())),
                )
                .into_any_element(),
        )
    }

    /// The open label or assignee checklist.
    pub(in crate::inbox) fn picker_menu(&self, cx: &mut Context<Self>) -> Option<AnyElement> {
        let picker = self.editing.picker?;
        let item = self.item()?;
        let weak = cx.entity().downgrade();
        let menu = popover(
            "inbox-edit-picker",
            Anchor::Slot(self.editing.anchor.clone()),
        )
        .width(260.)
        .padding(4.)
        .on_dismiss(move |_, cx| {
            let _ = weak.update(cx, |this, cx| {
                this.editing.picker = None;
                cx.notify();
            });
        });
        let rows: Result<Vec<(String, bool)>, String> = match picker {
            Picker::Labels => match &self.editing.labels {
                None => Ok(vec![]),
                Some(Err(error)) => Err(error.clone()),
                Some(Ok(labels)) => Ok(labels
                    .iter()
                    .map(|l| {
                        (
                            l.name.clone(),
                            item.labels.iter().any(|on| on.name == l.name),
                        )
                    })
                    .collect()),
            },
            Picker::Assignees => match &self.editing.people {
                None => Ok(vec![]),
                Some(Err(error)) => Err(error.clone()),
                Some(Ok(people)) => Ok(people
                    .iter()
                    .map(|p| {
                        (
                            p.login.clone(),
                            item.assignees.iter().any(|on| on.login == p.login),
                        )
                    })
                    .collect()),
            },
        };
        let loading = match picker {
            Picker::Labels => self.editing.labels.is_none(),
            Picker::Assignees => self.editing.people.is_none(),
        };
        let menu = match rows {
            Err(text) => menu.child(error(text)),
            Ok(_) if loading => menu.child(message("Loading…")),
            Ok(rows) if rows.is_empty() => menu.child(message("Nothing to choose")),
            Ok(rows) => menu.children(rows.into_iter().enumerate().map(|(ix, (name, on))| {
                let toggled = name.clone();
                menu_row(format!("inbox-edit-pick-{ix}"), name, on).on_click(
                    cx.listener(move |this, _, _, cx| this.toggle(picker, toggled.clone(), cx)),
                )
            })),
        };
        Some(menu.into_any_element())
    }
}

fn field_box() -> Div {
    div()
        .w_full()
        .rounded(px(6.))
        .border_1()
        .border_color(content(0.12))
        .bg(content(0.03))
        .px(px(10.))
        .py(px(6.))
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::{Arc, Mutex};

    #[gpui::test]
    fn edit_opens_with_the_current_text_and_only_changeable_comments_offer_it(
        cx: &mut gpui::TestAppContext,
    ) {
        let item = Item {
            provider: "github".into(),
            kind: "issue".into(),
            number: 41,
            title: "Old title".into(),
            ..Default::default()
        };
        let comment = |id: &str, editable| model::Comment {
            id: id.into(),
            body: format!("{id} text"),
            editable,
            ..Default::default()
        };
        let inbox = cx.new(|cx| {
            let store = Arc::new(Mutex::new(
                monocode_core::store::Store::open(std::path::Path::new(":memory:")).unwrap(),
            ));
            let mut view = Inbox::new_inner(store, vec![], "/repo".into(), false, cx);
            view.snapshot.items = vec![item.clone()];
            view.selected = Some(item.key());
            view.details = Some(Details {
                body: "Old body".into(),
                editable: true,
                ..Default::default()
            });
            view.comments = [comment("mine", true), comment("theirs", false)]
                .into_iter()
                .map(|c| {
                    let doc = cx
                        .new(|cx| document::InboxDocument::new(c.body.clone(), "/repo".into(), cx));
                    (c, doc)
                })
                .collect();
            view
        });
        inbox.update(cx, |inbox, cx| {
            assert!(inbox.can_edit(&item));
            assert!(
                inbox
                    .comment_edit_button(&item, &comment("mine", true), cx)
                    .is_some()
            );
            assert!(
                inbox
                    .comment_edit_button(&item, &comment("theirs", false), cx)
                    .is_none()
            );
            let gitlab = Item {
                provider: "gitlab".into(),
                ..item.clone()
            };
            assert!(!inbox.can_edit(&gitlab), "other providers stay read-only");

            inbox.start_edit(Target::Item, cx);
            let title = inbox.editing.title.clone().unwrap();
            let body = inbox.editing.body.clone().unwrap();
            assert_eq!(title.read(cx).content.as_ref(), "Old title");
            assert_eq!(body.read(cx).content.as_ref(), "Old body");
            assert!(
                inbox.edit_button(&item, cx).is_none(),
                "Edit hides while open"
            );
            inbox.cancel_edit(cx);
            assert!(inbox.editing.open.is_none() && inbox.editing.body.is_none());

            inbox.start_edit(Target::Comment("mine".into()), cx);
            assert!(inbox.editing.title.is_none());
            let body = inbox.editing.body.clone().unwrap();
            assert_eq!(body.read(cx).content.as_ref(), "mine text");
            assert!(inbox.comment_editor("mine", cx).is_some());
            assert!(inbox.comment_editor("theirs", cx).is_none());
        });
    }

    #[test]
    fn toggling_turns_into_the_smallest_add_and_remove() {
        let had = vec!["bug".to_string(), "ui".to_string()];
        assert_eq!(
            changes(&had, &["ui".into(), "perf".into()]),
            (vec!["perf".to_string()], vec!["bug".to_string()])
        );
        assert_eq!(changes(&had, &had), (vec![], vec![]));
    }
}
