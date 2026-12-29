//! Code review: the changes, their threads, the drafts and the verdict.

use std::sync::Arc;
use std::sync::atomic::Ordering;

use gargouille::Workspace;
use gargouille_model::{Action, Reason, Section, Timestamp};
use gpui_kit::test::{TestQueryExt as _, TestWindowExt as _};
use gpui_kit::{AnyWindowHandle, AppContext as _, Pixels, Role, TestAppContext};

use crate::support::{
    FIRST_COMMIT, Fake, HEAD_COMMIT, SOURCES, TempDir, actionable_details, click, comment_written, dialog_action,
    engine, entry, forge_actions, header_in_view, key, long_file, open, open_review_with, open_workspace, painted,
    performed, prompts_received, review_changes, review_part, review_states, row_id, said, settle, setup, tab_to, tabs,
    view_entry, view_row, wait_until, with_shell, write_agents,
};

/// Types `text` into the text area labelled `label`.
fn type_in_textarea(cx: &mut TestAppContext, window: AnyWindowHandle, label: &str, text: &str) {
    let mut field = None;
    wait_until(cx, window, |window, _| {
        field = gpui_kit::base::test_support::snapshots(window)
            .into_iter()
            .find(|element| element.role() == Some(Role::MultilineTextInput) && element.label() == Some(label))
            .and_then(|element| {
                element
                    .path()
                    .iter()
                    .rev()
                    .find(|id| matches!(id, gpui_kit::ElementId::NamedInteger(name, _) if name.as_ref() == "input"))
                    .cloned()
            });
        field.is_some()
    });
    let field = field.unwrap();
    cx.update_window(window, |_, window, cx| {
        window.render_frame(cx);
        window.click(field, cx);
        window.input(text, cx);
    })
    .unwrap();
    cx.run_until_parked();
}

/// Opens pull request 1 and its review, once its changes are shown.
fn open_review(cx: &mut TestAppContext, dir: &TempDir, fake: &Arc<Fake>) -> AnyWindowHandle {
    open_review_in(cx, dir, fake).0
}

/// A pull request's reviews that say something are in its Discussion, as their reviewers'
/// entries: the review's words, or its verdict when it has none, and a way to its comments on
/// the code, the review.
#[gpui_kit::test]
fn a_review_in_the_discussion_says_its_verdict_and_leads_to_its_comments_on_the_code(cx: &mut TestAppContext) {
    let (dir, fake) = (TempDir::new(), Arc::new(Fake::default()));
    let review = |id: &str, author: &str, body: &str, state, on_code, at| gargouille_model::Comment {
        id: id.into(),
        author: author.into(),
        author_is_bot: false,
        body: body.into(),
        at: Timestamp(at),
        avatar: None,
        review: Some(gargouille_model::CommentReview { state, on_code }),
        on_code: false,
    };
    let details: Vec<Section> = actionable_details()
        .into_iter()
        .map(|section| match section {
            Section::Discussion(mut discussion) => {
                discussion.comments.push(review(
                    "review-502",
                    "benoitf",
                    "A few things on the parser.",
                    gargouille_model::ReviewState::Commented,
                    2,
                    3000,
                ));
                discussion.comments.push(review(
                    "review-503",
                    "bob",
                    "",
                    gargouille_model::ReviewState::ChangesRequested,
                    1,
                    4000,
                ));
                Section::Discussion(discussion)
            }
            other => other,
        })
        .collect();
    *fake.changes.lock().unwrap() = Some(review_changes());
    *fake.entries.lock().unwrap() = vec![entry(1, Reason::ReviewRequested)];
    *fake.details.lock().unwrap() = Some(details);
    *fake.actions.lock().unwrap() = Some(forge_actions());
    let window = open(cx, setup(&dir, &fake, SOURCES));
    // Tall enough for the whole Discussion in sight.
    cx.simulate_window_resize(window, gpui_kit::size(Pixels::from(1500.0), Pixels::from(2400.0)));
    wait_until(cx, window, |window, _| window.try_find(row_id(1)).is_some());
    click(cx, window, row_id(1));
    wait_until(cx, window, |window, _| window.try_find("comment-3-on-code").is_some());
    cx.update_window(window, |_, window, cx| {
        window.render_frame(cx);
        let text = painted(window);
        assert!(text.contains("A few things on the parser."), "its words: {text}");
        assert!(
            text.contains("requested changes"),
            "a review with no words says its verdict: {text}"
        );
        let on_code = window.find("comment-2-on-code");
        assert_eq!(on_code.role(), Some(Role::Link), "a link inside the app, to the review");
        assert_eq!(on_code.label(), Some("2 comments on the code"));
        assert_eq!(window.find("comment-3-on-code").label(), Some("1 comment on the code"));
        assert!(
            window.try_find("comment-3-body").is_none(),
            "no words, no body: the verdict right under who and when"
        );
    })
    .unwrap();
    // A reply to a review without words: no empty quote, the reviewer mentioned.
    cx.update_window(window, |_, window, cx| {
        window.render_frame(cx);
        window.hover("comment-3", cx);
        window.render_frame(cx);
        window.click("comment-3-reply", cx);
    })
    .unwrap();
    wait_until(cx, window, |window, _| {
        comment_written(window).as_deref() == Some("@bob ")
    });
    // From the keyboard too: the review opens.
    tab_to(cx, window, &"comment-2-on-code".into());
    cx.update_window(window, |_, window, cx| window.press("enter", cx))
        .unwrap();
    wait_until(cx, window, |window, _| window.try_find("review-changes").is_some());
}

/// A review the item cannot open (a merged change, a source without reviews here) says its
/// comments on the code as text, not as a dimmed control; a bot's review without words folds to
/// its verdict and its comments on the code, not to an empty line.
#[gpui_kit::test]
fn a_review_that_cannot_be_opened_says_its_comments_on_the_code_and_folds_to_its_verdict(cx: &mut TestAppContext) {
    let (dir, fake) = (TempDir::new(), Arc::new(Fake::default()));
    let review = |id: &str, author: &str, bot, body: &str, state, on_code, at| gargouille_model::Comment {
        id: id.into(),
        author: author.into(),
        author_is_bot: bot,
        body: body.into(),
        at: Timestamp(at),
        avatar: None,
        review: Some(gargouille_model::CommentReview { state, on_code }),
        on_code: false,
    };
    *fake.entries.lock().unwrap() = vec![entry(1, Reason::ReviewRequested)];
    *fake.details.lock().unwrap() = Some(vec![Section::Discussion(gargouille_model::Discussion {
        comments: vec![
            review(
                "review-1",
                "benoitf",
                false,
                "On the parser.",
                gargouille_model::ReviewState::Commented,
                2,
                1000,
            ),
            review(
                "review-2",
                "coderabbitai[bot]",
                true,
                "",
                gargouille_model::ReviewState::ChangesRequested,
                1,
                2000,
            ),
        ],
        total: Some(2),
    })]);
    let window = open(cx, setup(&dir, &fake, SOURCES));
    cx.simulate_window_resize(window, gpui_kit::size(Pixels::from(1500.0), Pixels::from(2400.0)));
    wait_until(cx, window, |window, _| window.try_find(row_id(1)).is_some());
    click(cx, window, row_id(1));
    wait_until(cx, window, |window, _| window.try_find("comment-0-on-code").is_some());
    cx.update_window(window, |_, window, cx| {
        window.render_frame(cx);
        let on_code = window.find("comment-0-on-code");
        assert_ne!(on_code.role(), Some(Role::Link), "nothing to open: not a link");
        assert_ne!(on_code.role(), Some(Role::Button));
        assert_eq!(on_code.label(), Some("2 comments on the code"), "said all the same");
        let text = painted(window);
        assert!(
            text.contains("requested changes · 1 comment on the code"),
            "the bot's review, folded, says what it is: {text}"
        );
    })
    .unwrap();
}

/// [`open_review`], with the window's workspace.
fn open_review_in(
    cx: &mut TestAppContext,
    dir: &TempDir,
    fake: &Arc<Fake>,
) -> (AnyWindowHandle, gpui_kit::Entity<Workspace>) {
    open_review_with(cx, dir, fake, |_, _| {})
}

/// Selects `start` to `end` of `src/lib.rs` after the change in the review's diff, and presses
/// C there: what commenting from the keyboard does.
fn comment_on_lines(
    cx: &mut TestAppContext,
    window: AnyWindowHandle,
    workspace: &gpui_kit::Entity<Workspace>,
    start: u32,
    end: u32,
) {
    let state = cx.update(|cx| {
        let shell = workspace.read(cx).shell().unwrap().read(cx);
        let page = shell.review(&key(1)).expect("the review is open").read(cx);
        page.changes_state().expect("the changes are shown").clone()
    });
    cx.update_window(window, |_, window, cx| {
        state.update(cx, |state, cx| {
            let lines = gargouille_ui::ReviewLines::new("src/lib.rs", gargouille_model::Side::New, start, end);
            state.select_lines(Some(lines), cx);
        });
        let focus = gpui_kit::Focusable::focus_handle(state.read(cx), cx);
        window.focus(&focus, cx);
        window.render_frame(cx);
        window.press("c", cx);
    })
    .unwrap();
    cx.run_until_parked();
}

#[gpui_kit::test]
fn review_code_opens_the_changes_in_a_tab_with_their_files_and_threads(cx: &mut TestAppContext) {
    let (dir, fake) = (TempDir::new(), Arc::new(Fake::default()));
    let window = open_review(cx, &dir, &fake);
    cx.update_window(window, |_, window, _| {
        // One diff for every file, its thread under its line, Viewed in each file's header.
        assert_eq!(window.find("review-changes").role(), Some(Role::Group));
        assert!(window.try_find("review-thread-t1").is_some());
        assert!(
            window
                .try_find(review_part("review-changes", "viewed-src/lib.rs"))
                .is_some()
        );
        assert_eq!(window.find("review-left-out").role(), Some(Role::Alert));
        // The files at the left, as the kit's tree.
        assert_eq!(
            said(window, review_part("review-files", "viewed")).as_deref(),
            Some("0 of 2 viewed")
        );
        assert!(window.try_find(review_part("review-files", "src/lib.rs")).is_some());
    })
    .unwrap();
    assert_eq!(*fake.changes_read.lock().unwrap(), [gargouille_model::ChangeRange::All]);
    assert_eq!(performed(&fake), [], "reading writes nothing");
}

/// A view's, an item's and a review's tab heads are the same height, so the page under them
/// starts at the same place whichever tab is shown (#580). A Settings tab's head has nothing
/// under its tabs: it is only its tabs and its rule (#829).
#[gpui_kit::test]
fn a_views_an_items_and_a_reviews_heads_are_the_same_height(cx: &mut TestAppContext) {
    let (dir, fake) = (TempDir::new(), Arc::new(Fake::default()));
    let window = open_review(cx, &dir, &fake);
    click(cx, window, "place-views");
    wait_until(cx, window, |window, _| {
        window.try_find(view_entry("review_requests")).is_some()
    });
    click(cx, window, view_entry("review_requests"));
    wait_until(cx, window, |window, _| window.try_find(view_row(1)).is_some());
    let mut heads = Vec::new();
    for (tab, kind) in [("tabs-tab-0", "item"), ("tabs-tab-1", "review"), ("tabs-tab-2", "view")] {
        click(cx, window, tab);
        wait_until(cx, window, |window, _| window.find(tab).selected() == Some(true));
        let bounds = cx
            .update_window(window, |_, window, cx| {
                window.render_frame(cx);
                // The row under the tabs is a small control tall whatever it holds: what it
                // holds is no taller, or it would spill over the head's rule.
                let small = gargouille_ui::tokens::ControlSize::Sm
                    .height()
                    .to_pixels(window.rem_size());
                let (head, tabs) = (gpui_kit::ElementId::from("head"), gpui_kit::ElementId::from("tabs"));
                // The row itself has its padding; what it holds is checked.
                let row = gpui_kit::ElementId::from((head.clone(), "row"));
                let tall: Vec<String> = window
                    .elements()
                    .iter()
                    .filter(|element| {
                        let path = element.path();
                        path.contains(&head)
                            && path.last() != Some(&head)
                            && path.last() != Some(&row)
                            && !path.contains(&tabs)
                    })
                    .filter(|element| element.bounds().size.height > small)
                    .map(|element| format!("{:?}", element.path().last()))
                    .collect();
                assert_eq!(tall, Vec::<String>::new(), "the {kind}'s head: only small controls");
                window.find("head").bounds()
            })
            .unwrap();
        heads.push((kind, bounds));
    }
    let (_, first) = heads[0];
    for (kind, bounds) in &heads[1..] {
        assert_eq!(
            (bounds.top(), bounds.size.height),
            (first.top(), first.size.height),
            "the {kind}'s head: as tall as the item's, from the same top"
        );
    }
}

#[gpui_kit::test]
fn a_line_comment_is_a_draft_until_the_review_is_submitted(cx: &mut TestAppContext) {
    let (dir, fake) = (TempDir::new(), Arc::new(Fake::default()));
    let (window, workspace) = open_review_in(cx, &dir, &fake);
    // Lines picked in the diff, C: a comment on them, kept as a draft under them.
    comment_on_lines(cx, window, &workspace, 3, 4);
    type_in_textarea(cx, window, "Your comment", "Is `c` used?");
    click(cx, window, dialog_action(1));
    wait_until(cx, window, |window, _| window.try_find("review-draft-1").is_some());
    assert_eq!(performed(&fake), [], "a draft stays here");

    click(cx, window, review_part("review-finish", "trigger"));
    type_in_textarea(cx, window, "Summary", "Thanks!");
    let mut approve = None;
    wait_until(cx, window, |window, _| {
        approve = window
            .find_all_by_role(Role::RadioButton)
            .into_iter()
            .find(|radio| radio.label() == Some("Approve"))
            .and_then(|radio| radio.path().last().cloned());
        approve.is_some()
    });
    click(cx, window, approve.unwrap());
    click(cx, window, review_part("review-finish", "submit"));
    wait_until(cx, window, |_, _| !performed(&fake).is_empty());
    assert_eq!(
        performed(&fake),
        [Action::Review {
            verdict: gargouille_model::Verdict::Approve,
            body: "Thanks!".into(),
            comments: vec![gargouille_model::LineComment {
                path: "src/lib.rs".into(),
                side: gargouille_model::Side::New,
                start_line: Some(3),
                line: 4,
                body: "Is `c` used?".into(),
            }],
            head: Some(HEAD_COMMIT.into()),
        }]
    );
    // Sent: no longer a draft.
    wait_until(cx, window, |window, _| window.try_find("review-draft-1").is_none());
}

/// An approval from the review tab shows in the item's session, as the user's own event.
#[gpui_kit::test]
fn an_approval_from_the_review_shows_in_the_items_session(cx: &mut TestAppContext) {
    let (dir, fake) = (TempDir::new(), Arc::new(Fake::default()));
    let (window, workspace) = open_review_with(cx, &dir, &fake, |dir, _| write_agents(dir, &[]));
    let engine = engine(cx, &workspace);
    let options = gargouille_model::agent::StartOptions {
        about: Some(gargouille_model::agent::SessionAbout::Item(key(1))),
        ..Default::default()
    };
    let session = futures::executor::block_on(engine.start_session("fake".into(), dir.0.clone(), options)).unwrap();
    wait_until(cx, window, |_, cx| {
        let shell = workspace.read(cx).shell().unwrap().read(cx);
        shell.sessions().read(cx).list().read(cx).summary(session).is_some()
    });

    click(cx, window, review_part("review-finish", "trigger"));
    let mut approve = None;
    wait_until(cx, window, |window, _| {
        approve = window
            .find_all_by_role(Role::RadioButton)
            .into_iter()
            .find(|radio| radio.label() == Some("Approve"))
            .and_then(|radio| radio.path().last().cloned());
        approve.is_some()
    });
    click(cx, window, approve.unwrap());
    click(cx, window, review_part("review-finish", "submit"));
    wait_until(cx, window, |_, _| !performed(&fake).is_empty());

    cx.update_window(window, |_, window, cx| {
        let shell = workspace.read(cx).shell().unwrap().clone();
        shell.update(cx, |shell, cx| shell.open_session(session, window, cx));
    })
    .unwrap();
    wait_until(cx, window, |window, _| window.try_find("session-panel").is_some());
    // A line of its own, saying what the user did, and when.
    wait_until(cx, window, |window, _| {
        window
            .find_all_by_role(Role::Group)
            .iter()
            .any(|marker| marker.label() == Some("You approved"))
            && painted(window).contains("now")
    });
}

/// Opens "Send to agent" in the review's head, once the agents are read.
fn open_send_to_agent(cx: &mut TestAppContext, window: AnyWindowHandle, workspace: &gpui_kit::Entity<Workspace>) {
    wait_until(cx, window, |_, cx| {
        let shell = workspace.read(cx).shell().unwrap().read(cx);
        !shell.sessions().read(cx).list().read(cx).agents().is_empty()
    });
    click(cx, window, "review-send");
    wait_until(cx, window, |window, _| window.try_find("review-send-all").is_some());
}

#[gpui_kit::test]
fn picked_review_comments_go_to_the_items_session_whose_tab_comes_forward(cx: &mut TestAppContext) {
    let (dir, fake) = (TempDir::new(), Arc::new(Fake::default()));
    let recorded = dir.0.join("prompts.jsonl");
    let recording = recorded.display().to_string();
    let (window, workspace) = open_review_with(cx, &dir, &fake, |dir, _| {
        write_agents(dir, &["--prompts-to", &recording]);
    });
    std::fs::create_dir_all(dir.0.join("src")).unwrap();
    std::fs::write(dir.0.join("src/lib.rs"), "fn a() {}\n").unwrap();
    // The item's session, started already.
    let engine = engine(cx, &workspace);
    let options = gargouille_model::agent::StartOptions {
        about: Some(gargouille_model::agent::SessionAbout::Item(key(1))),
        ..Default::default()
    };
    let session = futures::executor::block_on(engine.start_session("fake".into(), dir.0.clone(), options)).unwrap();
    wait_until(cx, window, |_, cx| {
        let shell = workspace.read(cx).shell().unwrap().read(cx);
        shell.sessions().read(cx).list().read(cx).summary(session).is_some()
    });
    // A draft beside the thread.
    comment_on_lines(cx, window, &workspace, 3, 4);
    type_in_textarea(cx, window, "Your comment", "Is `c` used?");
    click(cx, window, dialog_action(1));
    wait_until(cx, window, |window, _| window.try_find("review-draft-1").is_some());

    open_send_to_agent(cx, window, &workspace);
    cx.update_window(window, |_, window, _| {
        // Every unresolved comment picked to start with: the thread, the draft.
        assert_eq!(window.find("review-send-all").checked(), Some(true));
        assert_eq!(window.find("review-send-thread-t1").checked(), Some(true));
        assert_eq!(window.find("review-send-draft-1").checked(), Some(true));
    })
    .unwrap();
    cx.update_window(window, |_, window, _| {
        // Each named by its path, enough to tell two files of one name apart.
        assert_eq!(
            window.find("review-send-draft-1").label(),
            Some("src/lib.rs, lines 3–4 · You: Is `c` used?")
        );
    })
    .unwrap();
    // The draft left out: some of them, not all.
    click(cx, window, "review-send-draft-1");
    cx.update_window(window, |_, window, cx| {
        window.render_frame(cx);
        assert_eq!(window.find("review-send-draft-1").checked(), Some(false));
        assert_eq!(window.find("review-send-all").indeterminate(), Some(true));
    })
    .unwrap();
    click(cx, window, dialog_action(1));

    // Into the session there is: no form to start one.
    wait_until(cx, window, |_, _| !prompts_received(&recorded).is_empty());
    let prompt = prompts_received(&recorded).remove(0);
    // As JSON: its quotes and line ends escaped.
    for said in [
        "## Comment 1: line 2 (new side: after the change), in the file",
        r#"<untrusted kind=\"comment\" author=\"ada\">\nWhy `u8`?\n</untrusted>"#,
        r#""type":"resource_link""#,
        r#""name":"src/lib.rs""#,
    ] {
        assert!(prompt.contains(said), "{said} in {prompt}");
    }
    assert!(!prompt.contains("Is `c` used?"), "the draft left out: {prompt}");
    cx.update_window(window, |_, window, _| {
        assert!(
            window.try_find("new-session-folder-input").is_none(),
            "no session started"
        );
    })
    .unwrap();
    // Its tab forward, showing it.
    wait_until(cx, window, |_, cx| {
        workspace.read(cx).shell().unwrap().read(cx).active_session() == Some(session)
    });
    assert!(
        tabs(cx, window).contains(&("Work on acme/widget#1".to_owned(), true)),
        "the item's tab"
    );
}

#[gpui_kit::test]
fn review_comments_wait_for_the_agents_turn_to_end(cx: &mut TestAppContext) {
    let (dir, fake) = (TempDir::new(), Arc::new(Fake::default()));
    let recorded = dir.0.join("prompts.jsonl");
    let recording = recorded.display().to_string();
    let (window, workspace) = open_review_with(cx, &dir, &fake, |dir, _| {
        write_agents(dir, &["--prompts-to", &recording]);
    });
    let engine = engine(cx, &workspace);
    let options = gargouille_model::agent::StartOptions {
        about: Some(gargouille_model::agent::SessionAbout::Item(key(1))),
        ..Default::default()
    };
    let session = futures::executor::block_on(engine.start_session("fake".into(), dir.0.clone(), options)).unwrap();
    // A turn running.
    let turn = engine.prompt_text(session, "wait".into());
    wait_until(cx, window, |_, cx| {
        let shell = workspace.read(cx).shell().unwrap().read(cx);
        let list = shell.sessions().read(cx).list().read(cx);
        let row = list.rows().iter().find(|row| row.key == session);
        row.and_then(|row| row.state.clone()) == Some(gargouille_model::agent::SessionState::Running)
    });

    open_send_to_agent(cx, window, &workspace);
    click(cx, window, dialog_action(1));
    // Its tab forward, the comments waiting for the turn to end, as the composer would.
    wait_until(cx, window, |_, cx| {
        let shell = workspace.read(cx).shell().unwrap().read(cx);
        shell.active_session() == Some(session)
            && shell
                .session_panel(session)
                .is_some_and(|panel| panel.read(cx).has_queued())
    });
    assert!(
        prompts_received(&recorded)
            .iter()
            .all(|prompt| !prompt.contains("Why `u8`?")),
        "nothing sent while the turn runs"
    );

    futures::executor::block_on(engine.cancel_turn(session)).unwrap();
    futures::executor::block_on(turn).unwrap();
    wait_until(cx, window, |_, _| {
        prompts_received(&recorded)
            .iter()
            .any(|prompt| prompt.contains("Why `u8`?"))
    });
    let queued = cx.update(|cx| {
        let shell = workspace.read(cx).shell().unwrap().read(cx);
        shell.session_panel(session).unwrap().read(cx).has_queued()
    });
    assert!(!queued, "sent");
}

#[gpui_kit::test]
fn without_a_session_the_picked_comments_start_one_about_the_item(cx: &mut TestAppContext) {
    let (dir, fake) = (TempDir::new(), Arc::new(Fake::default()));
    let recorded = dir.0.join("prompts.jsonl");
    let recording = recorded.display().to_string();
    let (window, workspace) = open_review_with(cx, &dir, &fake, |dir, fake| {
        write_agents(dir, &["--prompts-to", &recording]);
        // It links pull request 2.
        fake.entries.lock().unwrap().push(entry(2, Reason::Author));
        let mut details = actionable_details();
        details.push(Section::Links(vec![gargouille_model::Link {
            relation: gargouille_model::Relation::Fixes,
            key: key(2),
        }]));
        *fake.details.lock().unwrap() = Some(details);
    });

    open_send_to_agent(cx, window, &workspace);
    click(cx, window, dialog_action(1));
    // No form: the item's tab comes forward and its session starts as its start says (the
    // default agent), the comments its first message.

    wait_until(cx, window, |_, _| !prompts_received(&recorded).is_empty());
    let prompt = prompts_received(&recorded).remove(0);
    assert!(prompt.contains("Why `u8`?"), "{prompt}");
    // The item itself and the items it links, as a written first message gives them.
    for uri in [
        "https://example.com/acme/widget/pull/1",
        "https://example.com/acme/widget/pull/2",
    ] {
        assert!(prompt.contains(&format!(r#""uri":"{uri}""#)), "{uri} in {prompt}");
    }
    // Its tab forward: a session about the item.
    let item = Some(gargouille_model::agent::SessionAbout::Item(key(1)));
    wait_until(cx, window, |_, cx| {
        let shell = workspace.read(cx).shell().unwrap().read(cx);
        let list = shell.sessions().read(cx).list().read(cx);
        let active = shell.active_session();
        active
            .and_then(|session| list.summary(session))
            .map(|row| row.about.clone())
            == Some(item.clone())
    });
}

#[gpui_kit::test]
fn a_reply_is_sent_into_its_thread(cx: &mut TestAppContext) {
    let (dir, fake) = (TempDir::new(), Arc::new(Fake::default()));
    let window = open_review(cx, &dir, &fake);
    click(cx, window, review_part("review-thread-t1", "reply"));
    type_in_textarea(cx, window, "Reply", "Because.");
    click(cx, window, dialog_action(1));
    wait_until(cx, window, |_, _| !performed(&fake).is_empty());
    assert_eq!(
        performed(&fake),
        [Action::Reply {
            thread: "t1".into(),
            body: "Because.".into(),
        }]
    );
}

#[gpui_kit::test]
fn one_commit_is_reviewed_alone(cx: &mut TestAppContext) {
    let (dir, fake) = (TempDir::new(), Arc::new(Fake::default()));
    let window = open_review(cx, &dir, &fake);
    click(cx, window, review_part("review-commits", "trigger"));
    wait_until(cx, window, |window, _| {
        window.try_find(review_part("review-commits", "menu")).is_some()
    });
    cx.update_window(window, |_, window, _| {
        let titles: Vec<_> = (0..2)
            .map(|at| {
                window
                    .find(review_part("review-commits", &format!("commit-{at}-check")))
                    .label()
                    .map(str::to_owned)
            })
            .collect();
        assert_eq!(
            titles,
            [Some("Release the reference".to_owned()), Some("Add a test".to_owned())]
        );
    })
    .unwrap();
    // The last one unticked: the first alone.
    click(cx, window, review_part("review-commits", "commit-1"));
    let one = gargouille_model::ChangeRange::Commits {
        first: FIRST_COMMIT.into(),
        last: FIRST_COMMIT.into(),
    };
    wait_until(cx, window, |_, _| {
        fake.changes_read.lock().unwrap().last() == Some(&one)
    });
}

#[gpui_kit::test]
fn a_file_marked_viewed_is_counted_and_kept(cx: &mut TestAppContext) {
    let (dir, fake) = (TempDir::new(), Arc::new(Fake::default()));
    let window = open_review(cx, &dir, &fake);
    click(cx, window, review_part("review-files", "src/lib.rs/viewed"));
    wait_until(cx, window, |window, _| {
        said(window, review_part("review-files", "viewed")).as_deref() == Some("1 of 2 viewed")
    });
}

#[gpui_kit::test]
fn a_file_marked_viewed_in_the_diff_is_counted_in_the_tree(cx: &mut TestAppContext) {
    let (dir, fake) = (TempDir::new(), Arc::new(Fake::default()));
    let window = open_review(cx, &dir, &fake);
    click(cx, window, review_part("review-changes", "viewed-src/lib.rs"));
    wait_until(cx, window, |window, _| {
        said(window, review_part("review-files", "viewed")).as_deref() == Some("1 of 2 viewed")
    });
}

#[gpui_kit::test]
fn a_draft_is_deleted_from_under_its_lines(cx: &mut TestAppContext) {
    let (dir, fake) = (TempDir::new(), Arc::new(Fake::default()));
    let (window, workspace) = open_review_in(cx, &dir, &fake);
    comment_on_lines(cx, window, &workspace, 4, 4);
    type_in_textarea(cx, window, "Your comment", "Is `c` used?");
    click(cx, window, dialog_action(1));
    wait_until(cx, window, |window, _| window.try_find("review-draft-1").is_some());
    click(cx, window, review_part("review-draft-1", "delete"));
    wait_until(cx, window, |window, _| window.try_find("review-draft-1").is_none());
    assert_eq!(performed(&fake), [], "a draft is the user's: nothing sent");
}

/// Opens pull request 1's review of `files`, every file listed (none left out), no thread but
/// `threads`.
fn open_review_of(
    cx: &mut TestAppContext,
    dir: &TempDir,
    fake: &Arc<Fake>,
    files: Vec<gargouille_model::ChangedFile>,
    threads: Vec<gargouille_model::ReviewThread>,
) -> (AnyWindowHandle, gpui_kit::Entity<Workspace>) {
    let mut changes = review_changes();
    changes.files = files;
    changes.threads = threads;
    changes.files_left_out = None;
    *fake.changes.lock().unwrap() = Some(changes);
    *fake.entries.lock().unwrap() = vec![entry(1, Reason::ReviewRequested)];
    *fake.details.lock().unwrap() = Some(actionable_details());
    *fake.actions.lock().unwrap() = Some(forge_actions());
    let (window, workspace) = open_workspace(cx, setup(dir, fake, SOURCES));
    wait_until(cx, window, |window, _| window.try_find(row_id(1)).is_some());
    click(cx, window, row_id(1));
    wait_until(cx, window, |window, _| window.try_find("item-review").is_some());
    click(cx, window, "item-review");
    wait_until(cx, window, |window, _| window.try_find("review-changes").is_some());
    (window, workspace)
}

/// A file of one added line, `line`, at `path`.
fn added_line(path: &str, line: &str) -> gargouille_model::ChangedFile {
    gargouille_model::ChangedFile {
        path: path.into(),
        old_path: None,
        status: gargouille_model::FileStatus::Added,
        added: 1,
        removed: 0,
        patch: Some(format!("@@ -0,0 +1 @@\n+{line}\n")),
    }
}

/// A review highlights each file in the language the kit guesses from its path: the app passes
/// none (#503, #653). A Rust file's keywords are highlighted, `Cargo.lock` is read as TOML (the
/// kit's name table: gpui-kit alone says `text`), and a `Dockerfile`, in the change but named for
/// no language (nor is there a grammar for one), stays plain.
#[gpui_kit::test]
fn a_review_highlights_each_file_as_the_kit_guesses_from_its_path(cx: &mut TestAppContext) {
    let (dir, fake) = (TempDir::new(), Arc::new(Fake::default()));
    let files = vec![
        added_line("src/lib.rs", "pub fn new() -> Self { Self }"),
        added_line("Cargo.lock", "version = \"1.0.217\""),
        added_line("Dockerfile", "FROM alpine:3.21"),
    ];
    let (window, workspace) = open_review_of(cx, &dir, &fake, files, Vec::new());
    let (_, state) = review_states(cx, &workspace);
    let words = |cx: &mut TestAppContext, path: &str| {
        cx.update(|cx| {
            state
                .read(cx)
                .highlighted_words(path, gargouille_model::Side::New, 1, cx)
        })
    };
    // The files are parsed, and a line highlighted, as they are set: nothing to wait for.
    let rust = words(cx, "src/lib.rs");
    assert!(
        rust.iter().any(|word| word == "pub") && rust.iter().any(|word| word == "fn"),
        "{rust:?}"
    );
    let lock = words(cx, "Cargo.lock");
    assert!(lock.iter().any(|word| word.contains("1.0.217")), "as TOML: {lock:?}");
    // Empty words also mean "not in the change": it is, its header drawn.
    cx.update_window(window, |_, window, cx| {
        window.render_frame(cx);
        assert!(
            window
                .try_find(review_part("review-changes", "viewed-Dockerfile"))
                .is_some(),
            "the Dockerfile is in the change"
        );
    })
    .unwrap();
    assert_eq!(
        words(cx, "Dockerfile"),
        Vec::<String>::new(),
        "no language guessed for it: plain"
    );
}

#[gpui_kit::test]
fn a_file_opened_from_the_tree_scrolls_the_change_to_its_header_and_focuses_it(cx: &mut TestAppContext) {
    let (dir, fake) = (TempDir::new(), Arc::new(Fake::default()));
    // Three long files: the third far below what the change shows.
    let files = vec![long_file("src/a.rs"), long_file("src/b.rs"), long_file("src/c.rs")];
    let (window, workspace) = open_review_of(cx, &dir, &fake, files, Vec::new());
    cx.update_window(window, |_, window, cx| {
        window.render_frame(cx);
        assert!(!header_in_view(window, "src/c.rs"), "the third file is out of view");
    })
    .unwrap();

    click(cx, window, review_part("review-files", "src/c.rs"));
    let (_, state) = review_states(cx, &workspace);
    cx.update_window(window, |_, window, cx| {
        window.render_frame(cx);
        assert!(header_in_view(window, "src/c.rs"), "the third file's header is in view");
        let focus = gpui_kit::Focusable::focus_handle(state.read(cx), cx);
        assert!(focus.is_focused(window), "the change has the focus");
    })
    .unwrap();
}

#[gpui_kit::test]
fn enter_on_a_file_in_the_tree_scrolls_to_it_and_shows_the_changes_focus(cx: &mut TestAppContext) {
    let (dir, fake) = (TempDir::new(), Arc::new(Fake::default()));
    let files = vec![long_file("src/a.rs"), long_file("src/b.rs"), long_file("src/c.rs")];
    let (window, workspace) = open_review_of(cx, &dir, &fake, files, Vec::new());
    let (tree, state) = review_states(cx, &workspace);
    // The tree focused, its third file selected, as the arrows leave it; then Enter.
    cx.update_window(window, |_, window, cx| {
        tree.update(cx, |tree, cx| tree.select("src/c.rs", cx));
        let focus = gpui_kit::Focusable::focus_handle(tree.read(cx), cx);
        window.focus(&focus, cx);
        window.render_frame(cx);
        window.press("enter", cx);
    })
    .unwrap();
    cx.run_until_parked();
    cx.update_window(window, |_, window, cx| {
        window.render_frame(cx);
        assert!(header_in_view(window, "src/c.rs"), "the third file's header is in view");
        let focus = gpui_kit::Focusable::focus_handle(state.read(cx), cx);
        assert!(focus.is_focused(window), "the change has the focus");
        // What ReviewDiff draws its focus ring on.
        assert!(
            window.last_input_was_keyboard(),
            "the keyboard moved it: its ring shows"
        );
    })
    .unwrap();
}

#[gpui_kit::test]
fn a_file_without_a_patch_keeps_its_header_and_is_opened_like_any_other(cx: &mut TestAppContext) {
    let (dir, fake) = (TempDir::new(), Arc::new(Fake::default()));
    let binary = gargouille_model::ChangedFile {
        path: "src/d.png".into(),
        old_path: None,
        status: gargouille_model::FileStatus::Added,
        added: 0,
        removed: 0,
        patch: None,
    };
    let files = vec![long_file("src/a.rs"), long_file("src/b.rs"), binary];
    let (window, workspace) = open_review_of(cx, &dir, &fake, files, Vec::new());
    cx.update_window(window, |_, window, cx| {
        window.render_frame(cx);
        assert!(
            window.try_find("review-not-shown").is_none(),
            "no alert of its own: the file says it in the change"
        );
    })
    .unwrap();
    click(cx, window, review_part("review-files", "src/d.png"));
    let (_, state) = review_states(cx, &workspace);
    cx.update_window(window, |_, window, cx| {
        window.render_frame(cx);
        assert!(header_in_view(window, "src/d.png"), "its header is in view");
        let focus = gpui_kit::Focusable::focus_handle(state.read(cx), cx);
        assert!(focus.is_focused(window), "the change has the focus");
    })
    .unwrap();
}

#[gpui_kit::test]
fn the_change_lists_its_files_in_the_trees_order(cx: &mut TestAppContext) {
    let (dir, fake) = (TempDir::new(), Arc::new(Fake::default()));
    let short = |path: &str| gargouille_model::ChangedFile {
        path: path.into(),
        old_path: None,
        status: gargouille_model::FileStatus::Modified,
        added: 1,
        removed: 0,
        patch: Some("@@ -1,1 +1,2 @@\n a\n+b\n".into()),
    };
    // In the source's order: neither the tree's nor the list's.
    let files = vec![
        short("src/z.rs"),
        short("README.md"),
        short("docs/a.md"),
        short("src/a/b.rs"),
    ];
    let (window, workspace) = open_review_of(cx, &dir, &fake, files, Vec::new());
    let (tree, _) = review_states(cx, &workspace);
    let order = |cx: &mut TestAppContext| {
        cx.update_window(window, |_, window, cx| {
            window.render_frame(cx);
            let mut headers: Vec<(gpui_kit::Pixels, String)> = ["src/z.rs", "README.md", "docs/a.md", "src/a/b.rs"]
                .into_iter()
                .map(|path| {
                    let at = window
                        .find(review_part("review-changes", &format!("viewed-{path}")))
                        .bounds();
                    (at.top(), path.to_owned())
                })
                .collect();
            headers.sort();
            headers.into_iter().map(|(_, path)| path).collect::<Vec<_>>()
        })
        .unwrap()
    };
    let listed = |cx: &mut TestAppContext| {
        cx.update(|cx| {
            tree.update(cx, |tree, cx| tree.expand_all(cx));
            let listed = tree.read(cx).visible_paths();
            listed
                .into_iter()
                .filter(|path| tree.read(cx).files().iter().any(|file| file.path == *path))
                .map(|path| path.to_string())
                .collect::<Vec<_>>()
        })
    };
    cx.run_until_parked();
    let tree_order = listed(cx);
    assert_eq!(
        tree_order,
        ["docs/a.md", "src/a/b.rs", "src/z.rs", "README.md"],
        "folders first"
    );
    assert_eq!(order(cx), tree_order, "the change follows the tree");
    cx.update(|cx| tree.update(cx, |tree, cx| tree.set_mode(gargouille_ui::FileTreeMode::List, cx)));
    cx.run_until_parked();
    let list_order = listed(cx);
    assert_eq!(
        list_order,
        ["README.md", "docs/a.md", "src/a/b.rs", "src/z.rs"],
        "by path"
    );
    assert_eq!(order(cx), list_order, "and the list");
}

#[gpui_kit::test]
fn a_viewed_file_opened_from_the_tree_unfolds(cx: &mut TestAppContext) {
    let (dir, fake) = (TempDir::new(), Arc::new(Fake::default()));
    let thread = gargouille_model::ReviewThread {
        id: "tc".into(),
        path: "src/c.rs".into(),
        side: gargouille_model::Side::New,
        line: Some(2),
        start_line: None,
        outdated: false,
        resolved: false,
        comments: vec![gargouille_model::Comment {
            id: "501".into(),
            author: "ada".into(),
            author_is_bot: false,
            body: "Why?".into(),
            at: Timestamp(2_000),
            avatar: None,
            review: None,
            on_code: false,
        }],
    };
    let files = vec![long_file("src/a.rs"), long_file("src/b.rs"), long_file("src/c.rs")];
    let (window, _) = open_review_of(cx, &dir, &fake, files, vec![thread]);
    click(cx, window, review_part("review-files", "src/c.rs"));
    wait_until(cx, window, |window, _| window.try_find("review-thread-tc").is_some());
    // Marked viewed: folded, its lines (and the thread under its second) gone.
    click(cx, window, review_part("review-files", "src/c.rs/viewed"));
    wait_until(cx, window, |window, _| {
        said(window, review_part("review-files", "viewed")).as_deref() == Some("1 of 3 viewed")
            && window.try_find("review-thread-tc").is_none()
    });
    click(cx, window, review_part("review-files", "src/c.rs"));
    cx.update_window(window, |_, window, cx| {
        window.render_frame(cx);
        assert!(header_in_view(window, "src/c.rs"), "its header is in view");
        assert!(
            window.try_find("review-thread-tc").is_some(),
            "its lines are shown again"
        );
        assert_eq!(
            said(window, review_part("review-files", "viewed")).as_deref(),
            Some("1 of 3 viewed"),
            "still viewed"
        );
    })
    .unwrap();
}

#[gpui_kit::test]
fn a_review_being_sent_is_not_dropped_by_a_file_marked_viewed_meanwhile(cx: &mut TestAppContext) {
    let (dir, fake) = (TempDir::new(), Arc::new(Fake::default()));
    let (window, workspace) = open_review_in(cx, &dir, &fake);
    comment_on_lines(cx, window, &workspace, 4, 4);
    type_in_textarea(cx, window, "Your comment", "Is `c` used?");
    click(cx, window, dialog_action(1));
    wait_until(cx, window, |window, _| window.try_find("review-draft-1").is_some());
    let (release, held) = futures::channel::oneshot::channel();
    *fake.held_write.lock().unwrap() = Some(held);
    click(cx, window, review_part("review-finish", "trigger"));
    type_in_textarea(cx, window, "Summary", "Thanks!");
    click(cx, window, review_part("review-finish", "submit"));
    wait_until(cx, window, |_, _| !performed(&fake).is_empty());
    // A local write while the review is on its way: it must not drop the review's end.
    click(cx, window, review_part("review-files", "src/lib.rs/viewed"));
    wait_until(cx, window, |window, _| {
        said(window, review_part("review-files", "viewed")).as_deref() == Some("1 of 2 viewed")
    });
    let reads = fake.changes_read.lock().unwrap().len();
    release.send(()).unwrap();
    // Sent: the review's end ran (it reads the changes again: its threads), so the form is
    // closed and its summary emptied; and the draft is gone. Both are waited for: the draft
    // goes with the engine's own news, which may come before the review's end.
    wait_until(cx, window, |window, _| {
        fake.changes_read.lock().unwrap().len() > reads
            && window.try_find(review_part("review-finish", "form")).is_none()
            && window.try_find("review-draft-1").is_none()
    });
    click(cx, window, review_part("review-finish", "trigger"));
    let mut summary = None;
    wait_until(cx, window, |window, _| {
        summary = window
            .find_all_by_role(Role::MultilineTextInput)
            .into_iter()
            .find(|element| element.label() == Some("Summary"))
            .map(|element| element.value().unwrap_or_default().to_owned());
        summary.is_some()
    });
    assert_eq!(summary.as_deref(), Some(""));
    assert_eq!(performed(&fake).len(), 1, "sent once");
}

#[gpui_kit::test]
fn changes_that_cannot_be_read_keep_the_commits_and_offer_a_retry(cx: &mut TestAppContext) {
    let (dir, fake) = (TempDir::new(), Arc::new(Fake::default()));
    let window = open_review(cx, &dir, &fake);
    fake.refuse_changes.store(true, Ordering::SeqCst);
    click(cx, window, review_part("review-commits", "trigger"));
    wait_until(cx, window, |window, _| {
        window.try_find(review_part("review-commits", "menu")).is_some()
    });
    click(cx, window, review_part("review-commits", "commit-1"));
    wait_until(cx, window, |window, _| window.try_find("review-failed").is_some());
    cx.update_window(window, |_, window, _| {
        assert!(
            window.try_find(review_part("review-commits", "trigger")).is_some(),
            "the commits can still be picked"
        );
    })
    .unwrap();
    fake.refuse_changes.store(false, Ordering::SeqCst);
    let reads = fake.changes_read.lock().unwrap().len();
    click(cx, window, "review-retry");
    wait_until(cx, window, |window, _| window.try_find("review-changes").is_some());
    assert_eq!(fake.changes_read.lock().unwrap().len(), reads + 1);
}

#[gpui_kit::test]
fn finish_review_offers_only_the_verdicts_its_source_does(cx: &mut TestAppContext) {
    let (dir, fake) = (TempDir::new(), Arc::new(Fake::default()));
    let window = open_review(cx, &dir, &fake);
    click(cx, window, review_part("review-finish", "trigger"));
    let mut verdicts = Vec::new();
    wait_until(cx, window, |window, _| {
        verdicts = window
            .find_all_by_role(Role::RadioButton)
            .into_iter()
            .filter_map(|radio| radio.label().map(str::to_owned))
            .collect();
        !verdicts.is_empty()
    });
    // The fake source offers an approval only.
    assert_eq!(verdicts, ["Approve"]);
}

/// Opens a review its source refuses, corrects its connection, and waits until it is read; `late`:
/// the refusal comes after the correction, asked with the token of before.
fn corrects_the_connection_of_a_review(cx: &mut TestAppContext, late: bool) {
    let (dir, fake) = (TempDir::new(), Arc::new(Fake::default()));
    *fake.changes.lock().unwrap() = Some(review_changes());
    *fake.entries.lock().unwrap() = vec![entry(1, Reason::ReviewRequested)];
    fake.refuse_changes.store(true, Ordering::SeqCst);
    let (go_on, held) = futures::channel::oneshot::channel();
    *fake.held_changes.lock().unwrap() = late.then_some(held);
    let (window, workspace) = open_workspace(cx, setup(&dir, &fake, SOURCES));
    wait_until(cx, window, |window, _| window.try_find(row_id(1)).is_some());
    with_shell(cx, window, &workspace, |shell, window, cx| {
        shell.open_review(key(1), window, cx);
    });
    if late {
        wait_until(cx, window, |_, _| !fake.changes_read.lock().unwrap().is_empty());
    } else {
        wait_until(cx, window, |window, _| window.try_find("review-failed").is_some());
    }

    fake.refuse_changes.store(false, Ordering::SeqCst);
    futures::executor::block_on(engine(cx, &workspace).token_changed("fake".into())).unwrap();
    settle(cx);
    drop(go_on);
    wait_until(cx, window, |window, _| window.try_find("review-changes").is_some());
}

#[gpui_kit::test]
fn a_review_that_could_not_be_read_is_once_its_connection_changes(cx: &mut TestAppContext) {
    corrects_the_connection_of_a_review(cx, false);
}

#[gpui_kit::test]
fn a_review_refused_as_its_connection_changes_is_read_again(cx: &mut TestAppContext) {
    corrects_the_connection_of_a_review(cx, true);
}
