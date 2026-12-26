//! What the user does to an item: its checks run again, merged, closed, assigned, reviewed.

use std::sync::Arc;
use std::sync::atomic::Ordering;

use gargouille_model::{Action, ItemType, Reason, Section};
use gpui_kit::test::{TestQueryExt as _, TestWindowExt as _};
use gpui_kit::{AnyWindowHandle, AppContext as _, Role, TestAppContext};

use super::{closing_links, issue_actions, open_issue, write_comment};
use crate::support::{
    Fake, SOURCES, TempDir, actionable_details, check_menu, child_of, choose, click, comment_written, confirm,
    dialog_action, entries, entry, forge_actions, key, label_of, labels, menu_entries, menu_items, open,
    open_with_actions, performed, press, row_id, said, said_by, setup, shown, squash, tab_to, wait_until,
};

#[gpui_kit::test]
fn an_items_actions_show_where_the_mockup_puts_them(cx: &mut TestAppContext) {
    let (dir, fake) = (TempDir::new(), Arc::new(Fake::default()));
    let window = open_with_actions(cx, &dir, &fake);
    cx.update_window(window, |_, window, _| {
        let within = |outer: &str, id: &str| {
            window
                .find(id.to_owned())
                .path()
                .iter()
                .any(|part| part == &gpui_kit::ElementId::from(outer.to_owned()))
        };
        // The merge box holds merging, and merging when ready.
        let merge = window.find("item-action-merge-squash");
        assert_eq!(merge.role(), Some(Role::Button));
        assert_eq!(merge.label(), Some("Squash and merge"));
        assert_ne!(merge.disabled(), Some(true), "it can merge");
        assert!(within("item-merge", "item-action-merge-squash"));
        assert_eq!(
            window.find("item-action-auto_merge-on").label(),
            Some("Merge when ready")
        );
        assert!(within("item-merge", "item-action-auto_merge-on"));
        // The checks rerun their failed ones; the header marks it ready.
        assert_eq!(
            window.find("item-action-rerun_failed").label(),
            Some("Run the failed ones again")
        );
        assert!(within("item-checks", "item-action-rerun_failed"));
        assert_eq!(
            window.find("item-action-ready_for_review").label(),
            Some("Ready for review")
        );
        assert!(within("item-header", "item-action-ready_for_review"));
        // The discussion starts with where a comment is written.
        assert!(within("item-discussion", "item-comment"));
        assert_eq!(window.find("item-comment").role(), Some(Role::Form));
        // Done has its own button; a review is the code review's, not here.
        assert!(window.try_find("item-action-mark_done").is_none());
        assert!(window.try_find("item-action-review").is_none());
    })
    .unwrap();
    assert_eq!(performed(&fake), [], "nothing is written before a click");
}

#[gpui_kit::test]
fn merging_asks_first_then_merges_the_head_commit_seen_and_reads_the_item_again(cx: &mut TestAppContext) {
    let (dir, fake) = (TempDir::new(), Arc::new(Fake::default()));
    let window = open_with_actions(cx, &dir, &fake);

    click(cx, window, "item-action-merge-squash");
    wait_until(cx, window, |window, _| window.try_find(dialog_action(1)).is_some());
    assert_eq!(performed(&fake), [], "asked, not merged");
    click(cx, window, dialog_action(0));
    wait_until(cx, window, |window, _| window.try_find(dialog_action(1)).is_none());
    assert_eq!(performed(&fake), [], "cancelled");

    let read = fake.details_read.load(Ordering::SeqCst);
    click(cx, window, "item-action-merge-squash");
    wait_until(cx, window, |window, _| window.try_find(dialog_action(1)).is_some());
    click(cx, window, dialog_action(1));
    wait_until(cx, window, |_, _| performed(&fake) == [squash()]);
    wait_until(cx, window, |_, _| fake.details_read.load(Ordering::SeqCst) > read);
    // The result, in the margin.
    wait_until(cx, window, |window, _| {
        said_by(window, "item-action-result").as_deref() == Some("Merged")
    });
    cx.update_window(window, |_, window, _| {
        assert_eq!(window.find("item-action-result").role(), Some(Role::Status));
    })
    .unwrap();
}

#[gpui_kit::test]
fn the_failed_checks_run_again_without_asking(cx: &mut TestAppContext) {
    let (dir, fake) = (TempDir::new(), Arc::new(Fake::default()));
    let window = open_with_actions(cx, &dir, &fake);
    click(cx, window, "item-action-rerun_failed");
    wait_until(cx, window, |_, _| {
        performed(&fake) == [Action::RerunFailed { run_id: "900".into() }]
    });
}

/// Opens pull request 1 with [`actionable_details`] changed by `details` and `actions`; its checks
/// are drawn.
fn open_checks(
    cx: &mut TestAppContext,
    dir: &TempDir,
    fake: &Arc<Fake>,
    details: impl Fn(&mut Vec<Section>),
    actions: Vec<Action>,
) -> AnyWindowHandle {
    let mut sections = actionable_details();
    details(&mut sections);
    *fake.entries.lock().unwrap() = vec![entry(1, Reason::ReviewRequested)];
    *fake.details.lock().unwrap() = Some(sections);
    *fake.actions.lock().unwrap() = Some(actions);
    let window = open(cx, setup(dir, fake, SOURCES));
    wait_until(cx, window, |window, _| window.try_find(row_id(1)).is_some());
    click(cx, window, row_id(1));
    wait_until(cx, window, |window, _| window.try_find("check-0").is_some());
    window
}

/// A check's menu (a right click, or Shift+F10 on it) runs it again, after asking, or its run's
/// failed jobs, through the engine; and opens its page.
#[gpui_kit::test]
fn a_checks_menu_runs_it_again_or_its_failed_jobs(cx: &mut TestAppContext) {
    let (dir, fake) = (TempDir::new(), Arc::new(Fake::default()));
    let rerun = Action::Rerun {
        run_id: "900".into(),
        job_id: None,
    };
    let window = open_checks(
        cx,
        &dir,
        &fake,
        |_| {},
        forge_actions().into_iter().chain([rerun.clone()]).collect(),
    );
    assert_eq!(
        check_menu(cx, window, "check-0"),
        entries(&[
            ("Re-run", true),
            ("Re-run failed jobs", true),
            ("Open in the browser", true)
        ])
    );
    choose(cx, window, "Re-run");
    wait_until(cx, window, |window, _| window.try_find("ok").is_some());
    assert_eq!(performed(&fake), [], "asked first");
    confirm(cx, window);
    wait_until(cx, window, |_, _| performed(&fake) == [rerun.clone()]);
    wait_until(cx, window, |window, _| {
        said_by(window, "item-action-result").as_deref() == Some("The check runs again")
    });

    // The keyboard: Shift+F10 on the check gives the same menu.
    tab_to(cx, window, &"check-0".into());
    cx.simulate_keystrokes(window, "shift-f10");
    wait_until(cx, window, |window, _| !menu_entries(window).is_empty());
    choose(cx, window, "Re-run failed jobs");
    wait_until(cx, window, |_, _| {
        performed(&fake) == [rerun.clone(), Action::RerunFailed { run_id: "900".into() }]
    });

    // A check with no run its source knows (a commit status) is only opened.
    cx.run_until_parked();
    assert_eq!(
        check_menu(cx, window, "check-1"),
        entries(&[("Open in the browser", true)])
    );
}

#[gpui_kit::test]
fn a_checks_menu_says_why_it_cannot_run_it_again(cx: &mut TestAppContext) {
    let (dir, fake) = (TempDir::new(), Arc::new(Fake::default()));
    // The forge offers neither running it again nor its failed jobs.
    let offered = forge_actions()
        .into_iter()
        .filter(|action| !matches!(action, Action::RerunFailed { .. }))
        .collect();
    let window = open_checks(cx, &dir, &fake, |_| {}, offered);
    assert_eq!(
        check_menu(cx, window, "check-0")[0],
        ("Re-run (not offered by its source)".to_owned(), false)
    );
    cx.update_window(window, |_, window, _| {
        assert_eq!(window.find("item-action-rerun_failed").disabled(), Some(true));
    })
    .unwrap();
    cx.update_window(window, |_, window, cx| window.press("escape", cx))
        .unwrap();

    // While its run still runs, neither: the source refuses until the run ends.
    let (dir, fake) = (TempDir::new(), Arc::new(Fake::default()));
    let running = |sections: &mut Vec<Section>| {
        for section in sections {
            if let Section::Checks(checks) = section {
                checks[1].run_id = Some("900".into());
            }
        }
    };
    let window = open_checks(cx, &dir, &fake, running, forge_actions());
    assert_eq!(
        check_menu(cx, window, "check-0"),
        entries(&[
            ("Re-run (its run is still running)", false),
            ("Re-run failed jobs (its run is still running)", false),
            ("Open in the browser", true)
        ])
    );
    assert_eq!(
        check_menu(cx, window, "check-1")[0],
        ("Re-run (still running)".to_owned(), false)
    );
    cx.update_window(window, |_, window, cx| window.press("escape", cx))
        .unwrap();

    // Who may not push to the repository: neither.
    let (dir, fake) = (TempDir::new(), Arc::new(Fake::default()));
    let no_push = |sections: &mut Vec<Section>| {
        for section in sections {
            if let Section::Merge(merge) = section {
                merge.can_push = Some(false);
            }
        }
    };
    let window = open_checks(cx, &dir, &fake, no_push, forge_actions());
    cx.update_window(window, |_, window, _| {
        assert_eq!(
            window.find("item-action-rerun_failed").disabled(),
            Some(true),
            "the checks' own button too"
        );
    })
    .unwrap();
    assert_eq!(
        check_menu(cx, window, "check-0"),
        entries(&[
            ("Re-run (no write access)", false),
            ("Re-run failed jobs (no write access)", false),
            ("Open in the browser", true)
        ])
    );
}

#[gpui_kit::test]
fn what_the_source_refused_shows_in_the_margin_and_a_comment_stays_written(cx: &mut TestAppContext) {
    let (dir, fake) = (TempDir::new(), Arc::new(Fake::default()));
    *fake.refuse_writes.lock().unwrap() = Some("Head branch was modified".into());
    let window = open_with_actions(cx, &dir, &fake);
    click(cx, window, "item-action-merge-squash");
    wait_until(cx, window, |window, _| window.try_find(dialog_action(1)).is_some());
    click(cx, window, dialog_action(1));
    wait_until(cx, window, |window, _| {
        said_by(window, "item-error").is_some_and(|error| error.contains("Head branch was modified"))
    });
    cx.update_window(window, |_, window, _| {
        assert_eq!(window.find("item-error").role(), Some(Role::Alert));
    })
    .unwrap();

    write_comment(cx, window, "Not lost");
    cx.update_window(window, |_, window, cx| window.press("secondary-enter", cx))
        .unwrap();
    wait_until(cx, window, |_, _| performed(&fake).len() == 2);
    wait_until(cx, window, |window, _| {
        comment_written(window).as_deref() == Some("Not lost")
    });
}

#[gpui_kit::test]
fn the_actions_wait_for_the_item_read_again_after_a_write(cx: &mut TestAppContext) {
    let (dir, fake) = (TempDir::new(), Arc::new(Fake::default()));
    let window = open_with_actions(cx, &dir, &fake);
    let (release, held) = futures::channel::oneshot::channel();
    *fake.held_details.lock().unwrap() = Some(held);
    click(cx, window, "item-action-rerun_failed");
    wait_until(cx, window, |window, _| {
        said_by(window, "item-action-result").as_deref() == Some("The failed checks run again")
    });
    cx.update_window(window, |_, window, cx| {
        window.render_frame(cx);
        assert_eq!(
            window.find("item-action-merge-squash").disabled(),
            Some(true),
            "what the item was before the write is not offered while it is read again"
        );
    })
    .unwrap();
    release.send(()).unwrap();
    wait_until(cx, window, |window, _| {
        window.find("item-action-merge-squash").disabled() != Some(true)
    });
}

#[gpui_kit::test]
fn an_item_not_read_again_after_a_write_says_so(cx: &mut TestAppContext) {
    let (dir, fake) = (TempDir::new(), Arc::new(Fake::default()));
    let window = open_with_actions(cx, &dir, &fake);
    *fake.refuse_details.lock().unwrap() = Some("the forge is down".into());
    click(cx, window, "item-action-rerun_failed");
    wait_until(cx, window, |window, _| {
        said_by(window, "item-error").is_some_and(|error| error.contains("the forge is down"))
    });
}

#[gpui_kit::test]
fn done_takes_the_last_actions_result_away(cx: &mut TestAppContext) {
    let (dir, fake) = (TempDir::new(), Arc::new(Fake::default()));
    let window = open_with_actions(cx, &dir, &fake);
    click(cx, window, "item-action-rerun_failed");
    wait_until(cx, window, |window, _| said_by(window, "item-action-result").is_some());
    wait_until(cx, window, |window, _| {
        window.find("item-action-merge-squash").disabled() != Some(true)
    });
    click(cx, window, "item-done");
    wait_until(cx, window, |window, _| said_by(window, "item-action-result").is_none());
}

#[gpui_kit::test]
fn the_merge_commits_message_is_edited_before_merging(cx: &mut TestAppContext) {
    let (dir, fake) = (TempDir::new(), Arc::new(Fake::default()));
    let window = open_with_actions(cx, &dir, &fake);
    click(cx, window, "item-action-merge-squash");
    let mut message = None;
    wait_until(cx, window, |window, _| {
        message = gpui_kit::base::test_support::snapshots(window)
            .into_iter()
            .find(|element| {
                element.role() == Some(Role::MultilineTextInput) && element.label() == Some("Commit message")
            })
            .and_then(|element| {
                element
                    .path()
                    .iter()
                    .rev()
                    .find(|id| matches!(id, gpui_kit::ElementId::NamedInteger(name, _) if name.as_ref() == "input"))
                    .cloned()
            });
        message.is_some()
    });
    let message = message.unwrap();
    cx.update_window(window, |_, window, cx| {
        window.render_frame(cx);
        window.click(message, cx);
        window.input("Cache the reader (#1)", cx);
    })
    .unwrap();
    cx.run_until_parked();
    click(cx, window, dialog_action(1));
    wait_until(cx, window, |_, _| {
        performed(&fake)
            == [Action::Merge {
                method: gargouille_model::MergeMethod::Squash,
                head_sha: "abc".into(),
                message: Some("Cache the reader (#1)".into()),
                delete_branch: None,
            }]
    });
}

#[gpui_kit::test]
fn merge_when_ready_is_not_offered_where_the_source_does_not_offer_it(cx: &mut TestAppContext) {
    let (dir, fake) = (TempDir::new(), Arc::new(Fake::default()));
    *fake.entries.lock().unwrap() = vec![entry(1, Reason::ReviewRequested)];
    *fake.details.lock().unwrap() = Some(actionable_details());
    // The repository does not allow it: the kind leaves it out.
    *fake.actions.lock().unwrap() = Some(vec![Action::MarkDone, squash()]);
    let window = open(cx, setup(&dir, &fake, SOURCES));
    wait_until(cx, window, |window, _| window.try_find(row_id(1)).is_some());
    click(cx, window, row_id(1));
    wait_until(cx, window, |window, _| {
        window.try_find("item-action-merge-squash").is_some()
    });
    assert!(!shown(cx, window, "item-action-auto_merge-on"));
}

/// Opens item 1, a pull request whose merge box [`actionable_details`] has changed by `edit`,
/// offering `actions`.
fn open_merge_box(
    cx: &mut TestAppContext,
    dir: &TempDir,
    fake: &Arc<Fake>,
    edit: impl Fn(&mut gargouille_model::Mergeability),
    actions: Vec<Action>,
) -> AnyWindowHandle {
    let details = actionable_details()
        .into_iter()
        .map(|section| match section {
            Section::Merge(mut merge) => {
                edit(&mut merge);
                Section::Merge(merge)
            }
            other => other,
        })
        .collect();
    *fake.entries.lock().unwrap() = vec![entry(1, Reason::ReviewRequested)];
    *fake.details.lock().unwrap() = Some(details);
    *fake.actions.lock().unwrap() = Some(actions);
    let window = open(cx, setup(dir, fake, SOURCES));
    wait_until(cx, window, |window, _| window.try_find(row_id(1)).is_some());
    click(cx, window, row_id(1));
    wait_until(cx, window, |window, _| window.try_find("item-merge").is_some());
    window
}

#[gpui_kit::test]
fn the_merge_box_says_each_rule_of_the_branch_and_where_the_change_stands(cx: &mut TestAppContext) {
    use gargouille_model::{MergeRequirement, MergeRule, MergeStatus, RuleState};
    let (dir, fake) = (TempDir::new(), Arc::new(Fake::default()));
    let window = open_merge_box(
        cx,
        &dir,
        &fake,
        |merge| {
            merge.status = MergeStatus::Blocked("alan asked for changes; 1 more approval needed".into());
            merge.can_merge = false;
            merge.requirements = vec![
                MergeRequirement::new(MergeRule::Approvals { have: 1, need: 2 }, RuleState::Unmet),
                MergeRequirement::new(
                    MergeRule::NoChangesRequested {
                        by: vec!["alan".into()],
                    },
                    RuleState::Unmet,
                ),
                MergeRequirement::new(
                    MergeRule::RequiredChecks {
                        total: 3,
                        failed: vec!["test".into()],
                        pending: vec!["visual".into()],
                    },
                    RuleState::Unmet,
                ),
                MergeRequirement::new(MergeRule::ResolvedConversations { unresolved: 2 }, RuleState::Unmet),
                MergeRequirement::new(MergeRule::SignedCommits, RuleState::Unmet),
                MergeRequirement::new(MergeRule::Pipeline, RuleState::Pending),
                MergeRequirement::new(MergeRule::UpToDate { base: "main".into() }, RuleState::Unmet),
                MergeRequirement::new(
                    MergeRule::Other {
                        reason: "another merge request must merge first".into(),
                    },
                    RuleState::Unmet,
                ),
                MergeRequirement::new(MergeRule::NoConflicts { base: "main".into() }, RuleState::Met),
            ];
        },
        vec![squash()],
    );
    cx.update_window(window, |_, window, _| {
        assert_eq!(
            said(window, child_of("item-merge", "description")).as_deref(),
            Some("alan asked for changes; 1 more approval needed"),
            "why, as the source says it"
        );
        for line in [
            "1 of 2 approvals",
            "Changes requested by alan",
            "Required checks: test failed, 1 running",
            "Conversations to resolve: 2",
            "Commits must be signed",
            "The pipeline is running",
            "Behind main",
            "another merge request must merge first",
            "No conflicts with main",
        ] {
            assert!(window.try_find_by_label(line).is_some(), "the merge box says {line:?}");
        }
        assert!(
            window.try_find_by_label("Checks: 1 failed").is_none(),
            "the branch's rules, not every check"
        );
        assert_eq!(window.find("item-action-merge-squash").disabled(), Some(true));
    })
    .unwrap();
}

#[gpui_kit::test]
fn an_administrator_may_merge_past_the_rules_and_is_told_first(cx: &mut TestAppContext) {
    use gargouille_model::MergeStatus;
    let (dir, fake) = (TempDir::new(), Arc::new(Fake::default()));
    let window = open_merge_box(
        cx,
        &dir,
        &fake,
        |merge| {
            merge.status = MergeStatus::Blocked("1 more approval needed".into());
            merge.can_merge = false;
            merge.can_bypass = true;
        },
        vec![squash()],
    );
    cx.update_window(window, |_, window, _| {
        let merge = window.find("item-action-merge-squash");
        assert_ne!(merge.disabled(), Some(true), "an administrator may merge anyway");
        assert_eq!(merge.label(), Some("Squash and merge, bypassing the rules"));
    })
    .unwrap();
    click(cx, window, "item-action-merge-squash");
    wait_until(cx, window, |window, _| {
        gpui_kit::base::test_support::texts(window).iter().any(|text| {
            text.text()
                == "It does not follow the branch's rules: 1 more approval needed. As an administrator, you may merge it anyway."
        })
    });
}

#[gpui_kit::test]
fn the_merge_dialog_starts_from_the_sources_message_and_branch_choice(cx: &mut TestAppContext) {
    use gargouille_model::{MergeMessage, MergeMethod};
    let (dir, fake) = (TempDir::new(), Arc::new(Fake::default()));
    let window = open_merge_box(
        cx,
        &dir,
        &fake,
        |merge| {
            merge.messages = vec![MergeMessage {
                method: MergeMethod::Squash,
                message: "Cache the reader (#1)\n\n* Keep what was read last".into(),
            }];
            merge.delete_branch = Some(true);
        },
        vec![squash()],
    );
    click(cx, window, "item-action-merge-squash");
    wait_until(cx, window, |window, _| {
        window.try_find("item-merge-delete-branch").is_some()
    });
    cx.update_window(window, |_, window, _| {
        assert_eq!(
            window.find("item-merge-delete-branch").checked(),
            Some(true),
            "the source's default"
        );
        let message = gpui_kit::base::test_support::snapshots(window)
            .into_iter()
            .find(|element| {
                element.role() == Some(Role::MultilineTextInput) && element.label() == Some("Commit message")
            })
            .and_then(|element| element.value().map(str::to_owned));
        assert_eq!(
            message.as_deref(),
            Some("Cache the reader (#1)\n\n* Keep what was read last"),
            "the source's proposed message"
        );
    })
    .unwrap();
    click(cx, window, "item-merge-delete-branch");
    wait_until(cx, window, |window, _| {
        window.find("item-merge-delete-branch").checked() == Some(false)
    });
    click(cx, window, dialog_action(1));
    wait_until(cx, window, |_, _| {
        performed(&fake)
            == [Action::Merge {
                method: MergeMethod::Squash,
                head_sha: "abc".into(),
                message: Some("Cache the reader (#1)\n\n* Keep what was read last".into()),
                delete_branch: Some(false),
            }]
    });
}

#[gpui_kit::test]
fn with_a_merge_queue_merge_when_ready_joins_it(cx: &mut TestAppContext) {
    let (dir, fake) = (TempDir::new(), Arc::new(Fake::default()));
    let window = open_merge_box(
        cx,
        &dir,
        &fake,
        |merge| merge.queue = Some(false),
        vec![Action::MergeQueue { add: true }],
    );
    cx.update_window(window, |_, window, _| {
        assert_eq!(
            window.find("item-action-merge_queue-add").label(),
            Some("Merge when ready")
        );
    })
    .unwrap();
    click(cx, window, "item-action-merge_queue-add");
    confirm(cx, window);
    wait_until(cx, window, |_, _| {
        performed(&fake) == [Action::MergeQueue { add: true }]
    });

    let (dir, fake) = (TempDir::new(), Arc::new(Fake::default()));
    let window = open_merge_box(
        cx,
        &dir,
        &fake,
        |merge| merge.queue = Some(true),
        vec![Action::MergeQueue { add: false }],
    );
    cx.update_window(window, |_, window, _| {
        assert_eq!(
            said(window, child_of("item-merge", "description")).as_deref(),
            Some("In the merge queue"),
            "the merge box says it is queued"
        );
    })
    .unwrap();
}

#[gpui_kit::test]
fn an_issue_is_assigned_to_me_and_closed_with_the_change_that_closes_it(cx: &mut TestAppContext) {
    let (dir, fake) = (TempDir::new(), Arc::new(Fake::default()));
    let window = open_issue(cx, &dir, &fake, closing_links(), issue_actions());
    wait_until(cx, window, |window, _| {
        window.try_find("item-action-close-with-0").is_some()
    });
    cx.update_window(window, |_, window, _| {
        let in_header = |id: &str| {
            window
                .find(id.to_owned())
                .path()
                .contains(&gpui_kit::ElementId::from("item-header".to_owned()))
        };
        assert_eq!(window.find("item-action-assign_to_me").label(), Some("Assign to me"));
        assert!(in_header("item-action-assign_to_me"));
        assert_eq!(
            window.find("item-action-close-with-0").label(),
            Some("Close with acme/widget#2")
        );
        assert!(in_header("item-action-close-with-0"));
        // Closing without a change is less frequent: in the More menu.
        assert!(window.try_find("item-action-close").is_none());
    })
    .unwrap();

    click(cx, window, "item-action-assign_to_me");
    assert_eq!(performed(&fake), [], "it asks first");
    confirm(cx, window);
    wait_until(cx, window, |_, _| performed(&fake) == [Action::AssignToMe]);
    wait_until(cx, window, |window, _| {
        said_by(window, "item-action-result").as_deref() == Some("Assigned to you")
    });
    wait_until(cx, window, |window, _| {
        window.find("item-action-close-with-0").disabled() != Some(true)
    });

    click(cx, window, "item-action-close-with-0");
    confirm(cx, window);
    wait_until(cx, window, |_, _| {
        performed(&fake) == [Action::AssignToMe, Action::Close { with: Some(key(2)) }]
    });
}

#[gpui_kit::test]
fn the_more_menu_holds_the_less_frequent_actions(cx: &mut TestAppContext) {
    let (dir, fake) = (TempDir::new(), Arc::new(Fake::default()));
    let window = open_issue(cx, &dir, &fake, closing_links(), issue_actions());
    wait_until(cx, window, |window, _| window.try_find("item-more").is_some());
    cx.update_window(window, |_, window, _| {
        assert_eq!(window.find("item-more").label(), Some("More"));
    })
    .unwrap();
    let items = menu_items(cx, window, "item-more");
    // What reads it first, so opening the page is the menu's first entry; what writes after.
    assert_eq!(labels(&items), ["Open in the browser", "Copy link", "Close"]);
    let close = items[2].1.clone();
    cx.update_window(window, |_, window, cx| window.click(close, cx))
        .unwrap();
    confirm(cx, window);
    wait_until(cx, window, |_, _| performed(&fake) == [Action::Close { with: None }]);
}

#[gpui_kit::test]
fn the_more_menu_is_reached_with_the_keyboard(cx: &mut TestAppContext) {
    let (dir, fake) = (TempDir::new(), Arc::new(Fake::default()));
    let window = open_issue(cx, &dir, &fake, closing_links(), issue_actions());
    wait_until(cx, window, |window, _| window.try_find("item-more").is_some());
    tab_to(cx, window, &"item-more".into());
    press(cx, window, "enter");
    wait_until(cx, window, |window, _| {
        !window.find_all_by_role(Role::MenuItem).is_empty()
    });
}

#[gpui_kit::test]
fn a_ticket_moves_to_a_status_its_workflow_offers_and_has_no_done(cx: &mut TestAppContext) {
    let (dir, fake) = (TempDir::new(), Arc::new(Fake::default()));
    let mut ticket = entry(1, Reason::Assigned);
    ticket.item.item_type = ItemType::Ticket;
    *fake.entries.lock().unwrap() = vec![ticket];
    *fake.details.lock().unwrap() = Some(vec![
        Section::Facts(vec![gargouille_model::Fact {
            label: "status".into(),
            value: "In Progress".into(),
            branch: None,
        }]),
        Section::Transitions(vec![
            gargouille_model::Transition {
                id: "21".into(),
                to: "In Review".into(),
            },
            gargouille_model::Transition {
                id: "31".into(),
                to: "Done".into(),
            },
        ]),
    ]);
    // As Jira: no inbox to be done in.
    *fake.actions.lock().unwrap() = Some(vec![
        Action::Comment { body: String::new() },
        Action::AssignToMe,
        Action::Transition {
            id: "21".into(),
            to: "In Review".into(),
        },
        Action::Transition {
            id: "31".into(),
            to: "Done".into(),
        },
    ]);
    let window = open(cx, setup(&dir, &fake, SOURCES));
    wait_until(cx, window, |window, _| window.try_find(row_id(1)).is_some());
    click(cx, window, row_id(1));
    // Where it stands comes with its details.
    wait_until(cx, window, |window, _| {
        window.try_find("item-action-transition").is_some() && window.try_find_by_label("Facts").is_some()
    });
    assert!(!shown(cx, window, "item-done"), "it cannot be done at its source");
    // Its mark says where it stands in its workflow, which its colour can't tell.
    assert_eq!(label_of(cx, window, "item-state"), "In Progress ticket");
    assert_eq!(label_of(cx, window, "item-action-transition"), "Move to");
    let items = menu_items(cx, window, "item-action-transition");
    assert_eq!(labels(&items), ["In Progress", "In Review", "Done"]);
    let review = items[1].1.clone();
    cx.update_window(window, |_, window, cx| window.click(review, cx))
        .unwrap();
    confirm(cx, window);
    wait_until(cx, window, |_, _| {
        performed(&fake)
            == [Action::Transition {
                id: "21".into(),
                to: "In Review".into(),
            }]
    });
    wait_until(cx, window, |window, _| {
        said_by(window, "item-action-result").as_deref() == Some("Moved to In Review")
    });
}

#[gpui_kit::test]
fn a_review_is_asked_of_whom_the_user_names(cx: &mut TestAppContext) {
    let (dir, fake) = (TempDir::new(), Arc::new(Fake::default()));
    let mut actions = forge_actions();
    actions.push(Action::RequestReview {
        reviewer: String::new(),
    });
    *fake.entries.lock().unwrap() = vec![entry(1, Reason::ReviewRequested)];
    *fake.details.lock().unwrap() = Some(actionable_details());
    *fake.actions.lock().unwrap() = Some(actions);
    let window = open(cx, setup(&dir, &fake, SOURCES));
    wait_until(cx, window, |window, _| window.try_find(row_id(1)).is_some());
    click(cx, window, row_id(1));
    wait_until(cx, window, |window, _| {
        window.try_find("item-action-request_review").is_some()
    });
    cx.update_window(window, |_, window, _| {
        let tool = window.find("item-action-request_review");
        assert_eq!(tool.label(), Some("Request a review"));
        assert!(
            tool.path()
                .contains(&gpui_kit::ElementId::from("item-reviews".to_owned())),
            "at the end of the reviews' title"
        );
    })
    .unwrap();
    click(cx, window, "item-action-request_review");
    wait_until(cx, window, |window, _| window.try_find("item-reviewer").is_some());
    cx.update_window(window, |_, window, cx| {
        window.render_frame(cx);
        window.click("item-reviewer", cx);
        window.input("ada", cx);
    })
    .unwrap();
    cx.run_until_parked();
    click(cx, window, dialog_action(1));
    wait_until(cx, window, |_, _| {
        performed(&fake) == [Action::RequestReview { reviewer: "ada".into() }]
    });
}

#[gpui_kit::test]
fn an_items_actions_are_reached_with_the_keyboard(cx: &mut TestAppContext) {
    let (dir, fake) = (TempDir::new(), Arc::new(Fake::default()));
    let window = open_with_actions(cx, &dir, &fake);
    tab_to(cx, window, &"item-action-ready_for_review".into());
    tab_to(cx, window, &"item-action-merge-squash".into());
    press(cx, window, "enter");
    wait_until(cx, window, |window, _| window.try_find(dialog_action(1)).is_some());
    click(cx, window, dialog_action(0));
    tab_to(cx, window, &"item-action-rerun_failed".into());
    write_comment(cx, window, "From the keyboard");
    cx.update_window(window, |_, window, cx| window.press("secondary-enter", cx))
        .unwrap();
    wait_until(cx, window, |_, _| {
        performed(&fake)
            == [Action::Comment {
                body: "From the keyboard".into(),
            }]
    });
}
