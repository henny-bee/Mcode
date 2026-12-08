//! The sessions under each open project in the original rail: pinned
//! sessions, then reminders and folders, then the newest loose sessions a
//! page at a time. Rows reuse the sidebar's dense session row, so click,
//! drag onto a pane, right-click and the hover preview work the same.
use super::*;
use crate::app::shell::sessions::groups::{REMINDERS_COLOR, RenameTarget, folder_tint};
use monocode_core::session::groups::{Entry, build_list};

/// Loose sessions a tree shows at first, and adds per Show more.
pub(super) const PAGE: usize = 10;

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum TreeRow {
    Session(i64),
    /// A folder (`folder:<id>`) or the reminders group, and its session count.
    Group {
        key: String,
        open: bool,
        count: usize,
    },
    /// A session inside an open group.
    Member(i64),
    ShowMore,
}

impl Shell {
    pub(super) fn project_tree(&self, project: &str, limit: usize, cx: &App) -> Vec<TreeRow> {
        let ids = self.session_ids_in(project, false, cx);
        let groups = self.groups_of(project);
        let reminders: Vec<_> = self
            .reminders
            .iter()
            .map(|r| (r.session_id, r.due_at))
            .collect();
        let entries = build_list(
            &ids,
            |id| self.session_metadata(id, cx).summary.pinned,
            &groups,
            &reminders,
        );
        let mut rows = Vec::new();
        let mut loose = Vec::new();
        for entry in &entries {
            match entry {
                Entry::Pinned { sessions } => {
                    rows.extend(sessions.iter().map(|id| TreeRow::Session(*id)));
                }
                Entry::Session(id) => loose.push(*id),
                _ => {}
            }
        }
        for entry in &entries {
            let (key, open, sessions) = match entry {
                Entry::Reminders {
                    collapsed,
                    sessions,
                } => ("reminders".to_string(), !collapsed, sessions),
                Entry::Folder { id, sessions } => (
                    format!("folder:{id}"),
                    groups.folder(id).is_none_or(|f| !f.collapsed),
                    sessions,
                ),
                _ => continue,
            };
            rows.push(TreeRow::Group {
                key,
                open,
                count: sessions.len(),
            });
            if open {
                rows.extend(sessions.iter().map(|id| TreeRow::Member(*id)));
            }
        }
        rows.extend(loose.iter().take(limit).map(|id| TreeRow::Session(*id)));
        if loose.len() > limit {
            rows.push(TreeRow::ShowMore);
        }
        rows
    }

    pub(super) fn project_rail_tree(
        &self,
        project: &str,
        tree: &[TreeRow],
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let mut rows = Vec::with_capacity(tree.len());
        for row in tree {
            rows.push(match row {
                TreeRow::Session(id) => self.session_row_with(*id, true, None, cx),
                TreeRow::Member(id) => div()
                    .pl(px(14.))
                    .child(self.session_row_with(*id, true, None, cx))
                    .into_any_element(),
                TreeRow::Group { key, open, count } => {
                    self.project_tree_group(project, key, *open, *count, cx)
                }
                TreeRow::ShowMore => self.project_tree_show_more(project, cx),
            });
        }
        div()
            .debug_selector(|| "rail-project-tree".into())
            .pl(px(24.))
            .pb_1()
            .flex()
            .flex_col()
            .gap_px()
            .children(rows)
            .into_any_element()
    }

    fn project_tree_group(
        &self,
        project: &str,
        key: &str,
        open: bool,
        count: usize,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let folder = key.strip_prefix("folder:").map(str::to_string);
        if let Some(row) = folder
            .as_ref()
            .and_then(|id| self.rename_row(&RenameTarget::Folder(id.clone()), cx))
        {
            return row;
        }
        let (name, glyph, color) = match &folder {
            Some(id) => {
                let groups = self.groups_of(project);
                let Some(folder) = groups.folder(id) else {
                    return div().into_any();
                };
                (folder.name.clone(), "folder", folder_tint(folder))
            }
            None => (
                "Reminders".to_string(),
                "clock",
                Some(rgb(REMINDERS_COLOR).into()),
            ),
        };
        let toggle_project = project.to_string();
        let toggle_key = key.to_string();
        div()
            .id(SharedString::from(format!(
                "rail-tree-group-{project}-{key}"
            )))
            .debug_selector({
                let key = key.to_string();
                move || format!("rail-tree-group-{key}")
            })
            .role(Role::Button)
            .aria_label(name.clone())
            .aria_expanded(open)
            .cursor_pointer()
            .h(px(28.))
            .px(px(7.))
            .rounded_md()
            .flex()
            .items_center()
            .gap(px(6.))
            .text_size(px(13.))
            .text_color(content(0.6))
            .hover(|s| s.bg(content(0.05)).text_color(content(1.)))
            .child(
                div()
                    .size(px(14.))
                    .flex_shrink_0()
                    .flex()
                    .items_center()
                    .justify_center()
                    .child(match color {
                        Some(color) => icon(glyph, 14.).text_color(color),
                        None => icon(glyph, 14.),
                    }),
            )
            .child(div().flex_1().min_w_0().truncate().child(name))
            .child(
                div()
                    .flex_shrink_0()
                    .text_size(px(11.))
                    .text_color(content(0.4))
                    .child(count.to_string()),
            )
            .child(icon(
                if open {
                    "chevron-down"
                } else {
                    "chevron-right"
                },
                12.,
            ))
            .on_click(cx.listener(move |this, _, _, cx| {
                let key = toggle_key.clone();
                this.update_groups_in(toggle_project.clone(), cx, |groups| match key.as_str() {
                    "reminders" => groups.reminders_collapsed = !groups.reminders_collapsed,
                    folder => groups.toggle_folder(folder.trim_start_matches("folder:")),
                });
            }))
            .when_some(folder, |d, folder| {
                d.on_mouse_down(
                    MouseButton::Right,
                    cx.listener(move |this, event: &MouseDownEvent, window, cx| {
                        this.open_menu(
                            MenuTarget::Folder(folder.clone()),
                            Anchor::Point(event.position),
                            window,
                            cx,
                        );
                        cx.stop_propagation();
                    }),
                )
            })
            .into_any_element()
    }

    fn project_tree_show_more(&self, project: &str, cx: &mut Context<Self>) -> AnyElement {
        let path = project.to_string();
        div()
            .id(SharedString::from(format!("rail-tree-more-{project}")))
            .debug_selector(|| "rail-tree-show-more".into())
            .role(Role::Button)
            .aria_label("Show more sessions")
            .cursor_pointer()
            .h(px(26.))
            // In line with the session titles.
            .pl(px(27.))
            .rounded_md()
            .flex()
            .items_center()
            .text_size(px(12.))
            .text_color(content(0.45))
            .hover(|s| s.bg(content(0.05)).text_color(content(0.9)))
            .child("Show more")
            .on_click(cx.listener(move |this, _, _, cx| {
                let list = &mut this.project_rail_list;
                *list.limits.entry(path.clone()).or_insert(PAGE) += PAGE;
                list.trees.remove(&path);
                this.projects_frame.update(cx, |_, cx| cx.notify());
            }))
            .into_any_element()
    }

    pub(super) fn toggle_project_rail_expanded(&mut self, path: &str, cx: &mut Context<Self>) {
        if !self.workspace.project_rail_expanded.remove(path) {
            self.workspace.project_rail_expanded.insert(path.into());
        }
        self.persist(cx);
        self.projects_frame.update(cx, |_, cx| cx.notify());
    }

    /// The rail's hover `+`: a new session in `path`, shown there.
    pub(super) fn new_session_in_project(
        &mut self,
        path: String,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.workspace.project != path {
            self.select_project(path, window, cx);
            // A project with no open tab already starts on a blank session.
            if self.workspace.active.is_none() || self.active_session_is_blank(cx) {
                return;
            }
        }
        self.new_chat(cx);
    }
}
