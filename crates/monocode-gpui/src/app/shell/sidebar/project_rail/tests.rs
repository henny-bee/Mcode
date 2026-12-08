use super::*;
use gpui::{EntityInputHandler, TestAppContext, VisualTestContext, size};

#[gpui::test]
fn original_layout_keeps_project_icons_when_sessions_are_hidden(cx: &mut TestAppContext) {
    cx.update(|cx| cx.set_reduce_motion(true));
    let (window, _, _) = crate::app::shell::tests::window(cx);
    let visual = &mut VisualTestContext::from_window(window.into(), cx);
    visual.simulate_resize(size(px(1500.), px(900.)));
    window
        .update(visual, |shell, _, cx| shell.toggle_layout(cx))
        .unwrap();
    visual.run_until_parked();
    let projects = visual.debug_bounds("project-rail-frame").unwrap();
    let sessions = visual.debug_bounds("sidebar-frame").unwrap();
    let main = visual.debug_bounds("main-pane-frame").unwrap();
    assert_eq!(projects.left(), px(0.));
    // The workspace sidebar holds the window's right edge.
    assert_eq!(main.left(), projects.right());
    assert_eq!(sessions.left(), main.right());
    let grip = visual.debug_bounds("project-rail-resize").unwrap().center();
    let end = grip + gpui::point(px(28.), px(0.));
    visual.simulate_mouse_down(grip, MouseButton::Left, Default::default());
    visual.simulate_mouse_move(end, MouseButton::Left, Default::default());
    visual.simulate_mouse_up(end, MouseButton::Left, Default::default());
    visual.run_until_parked();
    assert_eq!(
        visual
            .debug_bounds("project-rail-frame")
            .unwrap()
            .size
            .width,
        projects.size.width + px(28.)
    );
    assert_eq!(
        visual.debug_bounds("sidebar-frame").unwrap().size.width,
        sessions.size.width
    );
    let toggle = visual.debug_bounds("toggle-sidebar").unwrap();
    visual.simulate_click(toggle.center(), Default::default());
    visual.run_until_parked();
    assert_eq!(
        visual
            .debug_bounds("project-rail-frame")
            .unwrap()
            .size
            .width,
        px(48.)
    );
    assert!(visual.debug_bounds("sidebar-frame").is_some());
    window
        .update(visual, |shell, w, cx| shell.toggle_sidebar(w, cx))
        .unwrap();
    visual.run_until_parked();
    assert!(visual.debug_bounds("sidebar-frame").is_none());
    assert_eq!(
        visual
            .debug_bounds("project-rail-frame")
            .unwrap()
            .size
            .width,
        px(48.)
    );
    assert_eq!(
        visual.debug_bounds("main-pane-frame").unwrap().left(),
        px(48.)
    );
    window
        .update(visual, |shell, w, cx| {
            shell.open_settings(crate::settings::Section::Appearance, w, cx);
        })
        .unwrap();
    visual.run_until_parked();
    assert!(visual.debug_bounds("sidebar-frame").is_none());
    assert!(visual.debug_bounds("settings-nav-appearance").is_some());
    window
        .update(visual, |shell, w, cx| shell.close_settings(w, cx))
        .unwrap();
    visual.run_until_parked();
    assert_eq!(
        visual
            .debug_bounds("project-rail-frame")
            .unwrap()
            .size
            .width,
        px(48.)
    );
}

#[gpui::test]
fn original_project_rail_reorders_groups_and_projects(cx: &mut TestAppContext) {
    cx.update(crate::app::shell::commands::bind_keys);
    cx.update(|cx| cx.set_reduce_motion(true));
    let (window, _, _) = crate::app::shell::tests::window(cx);
    let visual = &mut VisualTestContext::from_window(window.into(), cx);
    visual.simulate_resize(size(px(1500.), px(900.)));
    window
        .update(visual, |shell, _, cx| {
            shell.workspace.classic_layout = true;
            shell.workspace.project_rail_open = true;
            shell.workspace.preferences.monos = false;
            shell.workspace.project = "/rail/a".into();
            shell.workspace.projects = ["/rail/a", "/rail/b", "/rail/c", "/rail/d"]
                .into_iter()
                .map(str::to_owned)
                .collect();
            shell.workspace.project_rail_groups = [("first", "First"), ("second", "Second")]
                .into_iter()
                .map(|(id, name)| workspace::ProjectRailGroup {
                    id: id.into(),
                    name: name.into(),
                    ..Default::default()
                })
                .collect();
            shell.workspace.project_rail_assignments = [
                ("/rail/a", "first"),
                ("/rail/b", "first"),
                ("/rail/c", "second"),
                ("/rail/d", "second"),
            ]
            .into_iter()
            .map(|(p, g)| (p.into(), g.into()))
            .collect();
            shell.invalidate_chrome(cx);
            cx.notify();
        })
        .unwrap();
    visual.run_until_parked();
    let first = visual.debug_bounds("rail-group-first").unwrap();
    let second = visual.debug_bounds("rail-group-second").unwrap();
    let member = visual.debug_bounds("rail-project-button-0").unwrap();
    let delta = second.top() - first.top();
    visual.simulate_mouse_down(first.center(), MouseButton::Left, Default::default());
    window
        .update(visual, |shell, _, _| {
            let drag = shell
                .project_rail_drag
                .as_ref()
                .expect("pressing a group header starts its reorder");
            assert_eq!(drag.path, "first");
            assert_eq!(drag.order, vec!["first", "second"]);
        })
        .unwrap();
    visual.simulate_mouse_move(second.center(), MouseButton::Left, Default::default());
    window
        .update(visual, |shell, _, _| {
            let drag = shell
                .project_rail_drag
                .as_ref()
                .expect("drag survives pointer movement");
            assert!(drag.active);
            assert_eq!(drag.offset, delta);
        })
        .unwrap();
    visual.run_until_parked();
    assert_eq!(
        visual.debug_bounds("rail-group-first").unwrap().top(),
        first.top() + delta
    );
    let moved = visual.debug_bounds("rail-project-button-0").unwrap();
    assert_eq!(
        moved.top(),
        member.top() + delta,
        "the group's members must travel with its header"
    );
    visual.simulate_mouse_up(second.center(), MouseButton::Left, Default::default());
    visual.run_until_parked();
    window
        .update(visual, |shell, w, cx| {
            assert_eq!(
                shell
                    .workspace
                    .project_rail_groups
                    .iter()
                    .map(|g| g.id.as_str())
                    .collect::<Vec<_>>(),
                vec!["second", "first"]
            );
            assert!(
                !shell.project_rail_animating(),
                "reduced motion must settle immediately"
            );
            assert!(shell.project_rail_drag.is_none());
            assert_eq!(shell.workspace.project_rail_assignments["/rail/a"], "first");
            let saved = locked(&shell.store).unwrap().ui_state().unwrap().unwrap();
            let restored = workspace::Workspace::restore(Some(&saved), &[], "/rail/a");
            assert_eq!(restored.project_rail_groups[0].id, "second");
            shell.focus_workspace(w, cx);
        })
        .unwrap();
    let a = visual.debug_bounds("rail-project-button-0").unwrap();
    let b = visual.debug_bounds("rail-project-button-1").unwrap();
    visual.simulate_mouse_down(a.center(), MouseButton::Left, Default::default());
    visual.simulate_mouse_move(b.center(), MouseButton::Left, Default::default());
    visual.simulate_mouse_up(b.center(), MouseButton::Left, Default::default());
    visual.run_until_parked();
    window
        .update(visual, |shell, _, _| {
            assert_eq!(
                shell.workspace.projects,
                vec!["/rail/b", "/rail/a", "/rail/c", "/rail/d"]
            );
            let saved = locked(&shell.store).unwrap().ui_state().unwrap().unwrap();
            let restored = workspace::Workspace::restore(Some(&saved), &[], "/rail/a");
            assert_eq!(restored.projects, shell.workspace.projects);
        })
        .unwrap();
    let second = visual.debug_bounds("rail-group-second").unwrap();
    let first = visual.debug_bounds("rail-group-first").unwrap();
    visual.simulate_mouse_down(second.center(), MouseButton::Left, Default::default());
    visual.simulate_mouse_move(first.center(), MouseButton::Left, Default::default());
    visual.simulate_keystrokes("escape");
    visual.simulate_mouse_up(first.center(), MouseButton::Left, Default::default());
    visual.run_until_parked();
    window
        .update(visual, |shell, _, _| {
            assert_eq!(
                shell
                    .workspace
                    .project_rail_groups
                    .iter()
                    .map(|g| g.id.as_str())
                    .collect::<Vec<_>>(),
                vec!["second", "first"]
            );
            assert!(shell.project_rail_drag.is_none());
        })
        .unwrap();
}

#[gpui::test]
fn project_rail_virtualizes_projects_without_loading_their_sessions(cx: &mut TestAppContext) {
    cx.update(|cx| cx.set_reduce_motion(true));
    let (window, _, _) = crate::app::shell::tests::window(cx);
    let count = window
        .update(cx, |shell, _, cx| {
            for i in 0..1000 {
                shell
                    .workspace
                    .add_project(&format!("/projects/project-{i}"));
            }
            shell.toggle_layout(cx);
            shell.sessions.len()
        })
        .unwrap();
    let visual = &mut VisualTestContext::from_window(window.into(), cx);
    visual.run_until_parked();
    assert!(visual.debug_bounds("rail-project-0").is_some());
    assert!(visual.debug_bounds("rail-project-999").is_none());
    window
        .update(visual, |shell, _, _| {
            assert_eq!(shell.sessions.len(), count)
        })
        .unwrap();
}

#[gpui::test]
fn project_rail_and_transcript_stay_cached_during_independent_updates(cx: &mut TestAppContext) {
    cx.update(|cx| cx.set_reduce_motion(true));
    let (window, _, active) = crate::app::shell::tests::window(cx);
    let visual = &mut VisualTestContext::from_window(window.into(), cx);
    visual.simulate_resize(size(px(1500.), px(900.)));
    window
        .update(visual, |shell, _, cx| shell.toggle_layout(cx))
        .unwrap();
    visual.run_until_parked();
    for compact in [false, true] {
        window
            .update(visual, |shell, _, cx| {
                shell.workspace.project_rail_open = !compact;
                shell.invalidate_chrome(cx);
                cx.notify();
            })
            .unwrap();
        visual.run_until_parked();
        let (projects, sidebar, tabs, transcript) = window
            .update(visual, |shell, _, cx| {
                (
                    shell.projects_frame.clone(),
                    shell.sidebar_frame.clone(),
                    shell.tabs_frame.clone(),
                    shell.sessions[&active].read(cx).transcript.clone(),
                )
            })
            .unwrap();
        let before = [
            projects.read_with(visual, |v, _| v.renders),
            sidebar.read_with(visual, |v, _| v.renders),
            tabs.read_with(visual, |v, _| v.renders),
        ];
        assert!(before.iter().all(|count| *count > 0));
        window
            .update(visual, |shell, w, cx| {
                shell.sessions[&active].update(cx, |view, cx| {
                    view.input.update(cx, |input, cx| {
                        input.replace_text_in_range(None, "typing", w, cx)
                    });
                    view.transcript.update(cx, |t, cx| {
                        t.patch(
                            0,
                            vec![monocode_core::session::transcript::Row {
                                role: "assistant".into(),
                                text: "Streaming output".into(),
                                first: true,
                                sent_at: None,
                            }],
                            cx,
                        )
                    });
                    cx.notify();
                });
            })
            .unwrap();
        visual.refresh().unwrap();
        visual.run_until_parked();
        assert_eq!(
            projects.read_with(visual, |v, _| v.renders),
            before[0],
            "streaming must reuse the project rail"
        );
        assert_eq!(sidebar.read_with(visual, |v, _| v.renders), before[1]);
        assert_eq!(tabs.read_with(visual, |v, _| v.renders), before[2]);
        let before = transcript.read_with(visual, |v, _| v.render_passes);
        if !compact {
            let inbox = visual.debug_bounds("sidebar-navigation-Inbox").unwrap();
            visual.simulate_mouse_move(inbox.center(), None, Default::default());
            visual.run_until_parked();
            let notes = visual.debug_bounds("sidebar-navigation-Notes").unwrap();
            visual.simulate_mouse_move(notes.center(), None, Default::default());
            visual.run_until_parked();
            assert_eq!(
                transcript.read_with(visual, |v, _| v.render_passes),
                before,
                "rail hover must not rebuild the chat"
            );
        }
    }
}

#[gpui::test]
fn new_boxy_style_is_independent_of_the_navigation_layout(cx: &mut TestAppContext) {
    let (window, _, active) = crate::app::shell::tests::window(cx);
    window
        .update(cx, |shell, w, cx| {
            shell.open_settings(crate::settings::Section::Appearance, w, cx);
            shell.settings.clone().unwrap().update(cx, |_, cx| {
                cx.emit(crate::settings::SettingsEvent::NewLayoutBoxy(true))
            });
        })
        .unwrap();
    cx.run_until_parked();
    window
        .update(cx, |shell, _, cx| {
            assert!(!shell.workspace.classic_layout);
            assert!(shell.workspace.new_layout_boxy);
            shell.toggle_layout(cx);
            assert!(shell.workspace.classic_layout);
            shell.toggle_layout(cx);
            assert!(!shell.workspace.classic_layout && shell.workspace.new_layout_boxy);
            assert!(shell.sessions.contains_key(&active));
        })
        .unwrap();
}

/// Sessions in `project` with messages, newest last, live like opened chats.
fn add_sessions(
    shell: &mut Shell,
    project: &str,
    count: usize,
    cx: &mut Context<Shell>,
) -> Vec<i64> {
    (0..count)
        .map(|_| {
            let mut summary = locked(&shell.store)
                .unwrap()
                .create("codex", project)
                .unwrap();
            summary.has_messages = true;
            let id = summary.id;
            shell.add(summary, cx);
            if let Some(chat) = shell.sessions.get(&id) {
                chat.update(cx, |chat, _| chat.summary.has_messages = true);
            }
            id
        })
        .collect()
}

#[gpui::test]
fn open_projects_list_their_sessions_and_page_with_show_more(cx: &mut TestAppContext) {
    cx.update(|cx| cx.set_reduce_motion(true));
    let (window, a, _) = crate::app::shell::tests::window(cx);
    let visual = &mut VisualTestContext::from_window(window.into(), cx);
    visual.simulate_resize(size(px(1500.), px(900.)));
    let other = "/work/another-project";
    let ids = window
        .update(visual, |shell, _, cx| {
            shell.workspace.classic_layout = true;
            shell.workspace.project_rail_open = true;
            shell.workspace.project_rail_expanded.clear();
            let ids = add_sessions(shell, other, tree::PAGE + 2, cx);
            shell.session_summaries.get_mut(&a).unwrap().pinned = true;
            shell.sessions[&a].update(cx, |chat, _| chat.summary.pinned = true);
            shell.groups.insert(
                other.into(),
                monocode_core::session::groups::Groups {
                    folders: vec![monocode_core::session::groups::Folder {
                        id: "fixes".into(),
                        name: "Fixes".into(),
                        session_ids: vec![ids[0]],
                        ..Default::default()
                    }],
                    ..Default::default()
                },
            );
            shell.layout_changed(cx);
            ids
        })
        .unwrap();
    visual.run_until_parked();

    // Pinned first, then folders, then a page of the newest loose sessions.
    window
        .update(visual, |shell, _, cx| {
            let tree = shell.project_tree(other, tree::PAGE, cx);
            assert_eq!(tree[0], TreeRow::Session(a));
            assert_eq!(
                tree[1],
                TreeRow::Group {
                    key: "folder:fixes".into(),
                    open: true,
                    count: 1
                }
            );
            assert_eq!(tree[2], TreeRow::Member(ids[0]));
            assert_eq!(tree[3], TreeRow::Session(*ids.last().unwrap()));
            assert_eq!(tree.len(), 3 + tree::PAGE + 1);
            assert_eq!(tree.last(), Some(&TreeRow::ShowMore));
        })
        .unwrap();

    let row = |cx: &mut VisualTestContext, id: i64| {
        cx.debug_bounds(Box::leak(format!("sidebar-session-{id}").into_boxed_str()))
    };
    assert!(visual.debug_bounds("rail-project-tree").is_none());
    let chevron = visual.debug_bounds("rail-project-chevron-0").unwrap();
    visual.simulate_click(chevron.center(), Default::default());
    visual.run_until_parked();
    assert!(visual.debug_bounds("rail-project-tree").is_some());
    let project = visual.debug_bounds("rail-project-button-0").unwrap();
    let pinned = row(visual, a).expect("the open project lists its sessions");
    assert!(pinned.top() >= project.bottom());
    assert!(pinned.left() > project.left(), "sessions sit indented");
    // The oldest loose session waits behind Show more.
    assert!(row(visual, ids[1]).is_none());
    let more = visual.debug_bounds("rail-tree-show-more").unwrap();
    visual.simulate_click(more.center(), Default::default());
    visual.run_until_parked();
    assert!(row(visual, ids[1]).is_some());
    assert!(visual.debug_bounds("rail-tree-show-more").is_none());
    window
        .update(visual, |shell, _, _| {
            assert!(shell.workspace.project_rail_expanded.contains(other));
            assert_eq!(
                shell.workspace.project, "/work/monocode",
                "the chevron only opens"
            );
        })
        .unwrap();

    // A tree row opens its session and shows its project.
    let target = row(visual, ids[3]).unwrap();
    visual.simulate_click(target.center(), Default::default());
    visual.run_until_parked();
    window
        .update(visual, |shell, _, _| {
            assert_eq!(shell.workspace.active, Some(ids[3]));
            assert_eq!(shell.workspace.project, other);
        })
        .unwrap();

    let chevron = visual.debug_bounds("rail-project-chevron-0").unwrap();
    visual.simulate_click(chevron.center(), Default::default());
    visual.run_until_parked();
    assert!(row(visual, a).is_none());
    window
        .update(visual, |shell, _, _| {
            assert!(!shell.workspace.project_rail_expanded.contains(other));
        })
        .unwrap();
}

#[gpui::test]
fn a_split_holding_two_projects_shows_and_opens_under_both(cx: &mut TestAppContext) {
    let (window, a, b) = crate::app::shell::tests::window(cx);
    let other = "/work/another-project";
    window
        .update(cx, |shell, window, cx| {
            shell.sessions[&b].update(cx, |chat, _| chat.summary.has_messages = true);
            // `b` (this project) dropped beside `a` (the other project).
            shell
                .workspace
                .place(b, a, crate::runtime::pane_layout::Edge::Right);
            let tab = shell.workspace.tab_of(a).unwrap();
            assert_eq!(shell.workspace.tab_of(b), Some(tab));
            assert_eq!(shell.workspace.active, Some(b));
            assert!(shell.visible_tabs(cx).contains(&TitleTab::Session(tab)));
            assert_eq!(shell.tab_scope_pane(tab, cx), Some(b));

            shell.select_project(other.into(), window, cx);
            assert!(shell.visible_tabs(cx).contains(&TitleTab::Session(tab)));
            assert_eq!(shell.workspace.project, other);
            assert_eq!(
                shell.workspace.active,
                Some(a),
                "the other project opens on its own pane of the split"
            );
            shell.open_title_tab(&TitleTab::Session(tab), window, cx);
            assert_eq!(shell.workspace.active, Some(a));
            assert_eq!(shell.workspace.project, other);
        })
        .unwrap();
}

#[gpui::test]
fn the_original_title_bar_lists_every_projects_tabs_with_their_icons(cx: &mut TestAppContext) {
    cx.update(|cx| cx.set_reduce_motion(true));
    let (window, a, b) = crate::app::shell::tests::window(cx);
    let visual = &mut VisualTestContext::from_window(window.into(), cx);
    visual.simulate_resize(size(px(1500.), px(900.)));
    let other = "/work/another-project";
    let (tab_a, tab_b) = window
        .update(visual, |shell, window, cx| {
            shell.sessions[&b].update(cx, |chat, _| chat.summary.has_messages = true);
            let (tab_a, tab_b) = (
                shell.workspace.tab_of(a).unwrap(),
                shell.workspace.tab_of(b).unwrap(),
            );
            shell.open(a, window, cx);
            shell.open(b, window, cx);
            assert_eq!(
                shell.visible_tabs(cx),
                [TitleTab::Session(tab_b)],
                "the new layout keeps per-project tabs"
            );
            shell.workspace.classic_layout = true;
            shell.invalidate_chrome(cx);
            (tab_a, tab_b)
        })
        .unwrap();
    visual.run_until_parked();
    window
        .update(visual, |shell, _, cx| {
            let tabs = shell.visible_tabs(cx);
            assert!(tabs.contains(&TitleTab::Session(tab_a)));
            assert!(tabs.contains(&TitleTab::Session(tab_b)));
        })
        .unwrap();
    let icon = |cx: &mut VisualTestContext, tab: i64| {
        cx.debug_bounds(Box::leak(
            format!("title-tab-project-{tab}").into_boxed_str(),
        ))
    };
    assert!(icon(visual, tab_a).is_some() && icon(visual, tab_b).is_some());

    // The other project's tab opens it, and the rail follows.
    let plate = visual
        .debug_bounds(Box::leak(format!("title-tab-{tab_a}").into_boxed_str()))
        .unwrap();
    visual.simulate_click(plate.center(), Default::default());
    visual.run_until_parked();
    window
        .update(visual, |shell, _, cx| {
            assert_eq!(shell.workspace.active, Some(a));
            assert_eq!(shell.workspace.project, other);
            assert!(shell.visible_tabs(cx).contains(&TitleTab::Session(tab_b)));
        })
        .unwrap();
}
