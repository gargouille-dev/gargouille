//! An open item: its details, read and drawn.

mod actions;
mod discussion;
mod page;

use std::sync::Arc;
use std::sync::atomic::Ordering;

use gargouille_model::{Action, Discussion, ItemKey, ItemType, Reason, Section, Timestamp};
use gpui_kit::test::{TestQueryExt as _, TestWindowExt as _};
use gpui_kit::{AnyWindowHandle, AppContext as _, Role, TestAppContext};

use crate::support::{
    Fake, SOURCES, TempDir, actionable_details, child_of, click, entry, forge_actions, key, leave, open,
    open_workspace, painted, pull_request_details, review_changes, row_id, settle, setup, tab_to, texts_in, wait_until,
};

#[gpui_kit::test]
fn a_pull_requests_changes_read_in_the_diff_colours_first_among_its_details(cx: &mut TestAppContext) {
    let (dir, fake) = (TempDir::new(), Arc::new(Fake::default()));
    *fake.entries.lock().unwrap() = vec![entry(1, Reason::ReviewRequested)];
    *fake.details.lock().unwrap() = Some(pull_request_details());
    let window = open(cx, setup(&dir, &fake, SOURCES));
    wait_until(cx, window, |window, _| window.try_find(row_id(1)).is_some());
    cx.update_window(window, |_, window, cx| window.click(row_id(1), cx))
        .unwrap();
    wait_until(cx, window, |window, _| window.try_find("item-changes").is_some());
    cx.update_window(window, |_, window, _| {
        // One row of the details: lines added (green), removed (red), and in how many files,
        // said in words.
        let row = window.find("item-changes");
        assert_eq!(row.role(), Some(Role::Group));
        assert_eq!(row.label(), Some("145 lines added, 26 removed, in 5 files"));
        let parts = texts_in(window, &"item-changes".into());
        assert_eq!(parts, ["+145", "−26", "in 5 files"]);
        assert!(window.try_find("item-changes-added").is_some());
        assert!(window.try_find("item-changes-removed").is_some());
        // Nothing to review here: the files are words, not a link.
        assert_ne!(window.find("item-changes-files").role(), Some(Role::Link));
        // The first fact, as the mockup has it: before the branches.
        let text = painted(window);
        let (changes, base) = (text.find("Changes").unwrap(), text.find("Base").unwrap());
        assert!(changes < base, "{text}");
    })
    .unwrap();
}

#[gpui_kit::test]
fn a_reviewable_changes_files_open_its_review(cx: &mut TestAppContext) {
    let (dir, fake) = (TempDir::new(), Arc::new(Fake::default()));
    *fake.changes.lock().unwrap() = Some(review_changes());
    *fake.entries.lock().unwrap() = vec![entry(1, Reason::ReviewRequested)];
    let mut details = actionable_details();
    details.retain(|section| !matches!(section, Section::Changes(_)));
    details.push(Section::Changes(gargouille_model::ChangeSize {
        added: 3,
        removed: 1,
        files: 1,
    }));
    *fake.details.lock().unwrap() = Some(details);
    *fake.actions.lock().unwrap() = Some(forge_actions());
    let window = open(cx, setup(&dir, &fake, SOURCES));
    wait_until(cx, window, |window, _| window.try_find(row_id(1)).is_some());
    click(cx, window, row_id(1));
    wait_until(cx, window, |window, _| window.try_find("item-changes-files").is_some());
    cx.update_window(window, |_, window, _| {
        assert_eq!(
            window.find("item-changes").label(),
            Some("3 lines added, 1 removed, in 1 file")
        );
        let files = window.find("item-changes-files");
        assert_eq!(files.role(), Some(Role::Link));
        assert_eq!(files.label(), Some("Review the 1 changed file"));
    })
    .unwrap();
    click(cx, window, "item-changes-files");
    wait_until(cx, window, |window, _| window.try_find("review-changes").is_some());
}

#[gpui_kit::test]
fn an_opened_pull_request_shows_its_checks_merge_box_reviewers_and_discussion(cx: &mut TestAppContext) {
    let (dir, fake) = (TempDir::new(), Arc::new(Fake::default()));
    *fake.entries.lock().unwrap() = vec![entry(1, Reason::ReviewRequested)];
    *fake.details.lock().unwrap() = Some(pull_request_details());
    let window = open(cx, setup(&dir, &fake, SOURCES));
    wait_until(cx, window, |window, _| window.try_find(row_id(1)).is_some());
    cx.update_window(window, |_, window, cx| window.click(row_id(1), cx))
        .unwrap();
    wait_until(cx, window, |window, _| window.try_find("item-merge").is_some());
    cx.update_window(window, |_, window, _| {
        // The header: the reference, the state, the title, what can be done.
        let header = window.find("item-header");
        assert_eq!(header.role(), Some(Role::Group));
        assert_eq!(header.label(), Some("Change 1"));
        // Its state in its mark's colour, said by the mark: no word beside it.
        let state = window.find("item-state");
        assert_eq!(
            (state.role(), state.label()),
            (Some(Role::Image), Some("Open pull request"))
        );
        assert_eq!(window.find("item-more").label(), Some("More"));
        assert_eq!(window.find("item-done").label(), Some("Done"));
        assert_eq!(
            window.find(child_of("item-header", "reference")).label(),
            Some("acme/widget#1"),
            "its reference"
        );

        // The checks, each a link to its log, saying how it stands.
        let checks = window.find_by_label("Checks");
        assert_eq!(checks.expanded(), Some(true), "the checks show open");
        let failed = window.find("check-0");
        assert_eq!(failed.role(), Some(Role::Link));
        assert_eq!(failed.label(), Some("test, failed"));
        assert_eq!(window.find("check-1").label(), Some("visual, running"));

        // The merge box says why it cannot merge.
        let merge = window.find("item-merge");
        assert_eq!(merge.role(), Some(Role::Group));
        assert_eq!(merge.label(), Some("Blocked"));
        assert!(
            window.try_find_by_label("Checks: 1 failed").is_some(),
            "the checks, as a requirement"
        );

        // The reviewers, each with where they stand.
        assert!(window.try_find_by_label("grace, approved").is_some());
        assert!(window.try_find_by_label("alan, requested").is_some());

        // The discussion: one comment per entry, a bot said so.
        let comments = window.find_all_by_role(Role::Comment);
        let authors: Vec<_> = comments.iter().filter_map(|comment| comment.label()).collect();
        assert_eq!(authors, ["ci-bot", "grace"], "newest first");
        assert_eq!(window.find(child_of("comment-1", "role")).label(), Some("Bot"));

        // The facts stay; the links are on top of the margin, with how they relate.
        assert!(window.try_find_by_label("Facts").is_some());
        assert_eq!(
            window
                .find(format!(
                    "link-{}",
                    ItemKey::issue("fake", "example.com", "acme/widget", 7)
                ))
                .label(),
            Some("acme/widget#7, fixed by this"),
            "an item nobody read: no title yet"
        );
    })
    .unwrap();
    cx.update_window(window, |_, window, _| {
        assert!(
            window.try_find("item-comment").is_none(),
            "no editor where the source takes no comment"
        );
    })
    .unwrap();
    // The keyboard reaches a check, as the pointer does.
    tab_to(cx, window, &"check-0".into());
}

/// Writes `text` in the comment editor, reached with Tab.
fn write_comment(cx: &mut TestAppContext, window: AnyWindowHandle, text: &str) {
    tab_to(cx, window, &"item-comment".into());
    cx.update_window(window, |_, window, cx| window.input(text, cx))
        .unwrap();
    cx.run_until_parked();
}

/// Opens item 1 as an issue, with `details` and `actions`.
fn open_issue(
    cx: &mut TestAppContext,
    dir: &TempDir,
    fake: &Arc<Fake>,
    details: Vec<Section>,
    actions: Vec<Action>,
) -> AnyWindowHandle {
    let mut issue = entry(1, Reason::Assigned);
    issue.item.item_type = ItemType::Issue;
    *fake.entries.lock().unwrap() = vec![issue];
    *fake.details.lock().unwrap() = Some(details);
    *fake.actions.lock().unwrap() = Some(actions);
    let window = open(cx, setup(dir, fake, SOURCES));
    wait_until(cx, window, |window, _| window.try_find(row_id(1)).is_some());
    click(cx, window, row_id(1));
    wait_until(cx, window, |window, _| window.try_find("item-header").is_some());
    window
}

fn closing_links() -> Vec<Section> {
    vec![
        Section::Links(vec![gargouille_model::Link {
            relation: gargouille_model::Relation::ClosedBy,
            key: key(2),
        }]),
        Section::Discussion(Discussion {
            comments: vec![gargouille_model::Comment {
                id: "201".into(),
                author: "grace".into(),
                author_is_bot: false,
                body: "It crashes on start.\nEvery time.".into(),
                at: Timestamp(1000),
                avatar: None,
                review: None,
                on_code: false,
            }],
            total: Some(1),
        }),
    ]
}

fn issue_actions() -> Vec<Action> {
    vec![
        Action::MarkDone,
        Action::Comment { body: String::new() },
        Action::AssignToMe,
        Action::Close { with: Some(key(2)) },
        Action::Close { with: None },
    ]
}

#[gpui_kit::test]
fn an_items_empty_sections_are_left_out(cx: &mut TestAppContext) {
    let (dir, fake) = (TempDir::new(), Arc::new(Fake::default()));
    *fake.entries.lock().unwrap() = vec![entry(1, Reason::ReviewRequested)];
    // As GitHub and GitLab give them: every section, some of them empty.
    *fake.details.lock().unwrap() = Some(vec![
        Section::Facts(vec![gargouille_model::Fact {
            label: "base".into(),
            value: "main".into(),
            branch: Some(gargouille_model::Branch::Base),
        }]),
        Section::Description(" \n\n".into()),
        Section::Checks(Vec::new()),
        Section::Reviews(gargouille_model::Reviews::default()),
        Section::Discussion(Discussion::default()),
        Section::Links(Vec::new()),
    ]);
    let window = open(cx, setup(&dir, &fake, SOURCES));
    wait_until(cx, window, |window, _| window.try_find(row_id(1)).is_some());
    cx.update_window(window, |_, window, cx| window.click(row_id(1), cx))
        .unwrap();
    wait_until(cx, window, |window, _| window.try_find_by_label("Facts").is_some());
    cx.update_window(window, |_, window, _| {
        for title in ["Description", "Checks", "Reviews", "Discussion", "Links"] {
            assert!(
                window.try_find_by_label(title).is_none(),
                "an empty {title} is left out"
            );
        }
        assert!(window.try_find_by_label("None").is_none(), "nor said to be empty");
    })
    .unwrap();
}

#[gpui_kit::test]
fn a_description_and_its_comments_read_as_safe_markdown(cx: &mut TestAppContext) {
    let (dir, fake) = (TempDir::new(), Arc::new(Fake::default()));
    *fake.entries.lock().unwrap() = vec![entry(1, Reason::ReviewRequested), entry(2, Reason::Author)];
    // What anyone may write on a forge: Markdown, a link to an item (the fake kind reads no bare
    // `#2`), and what must not run or load.
    *fake.details.lock().unwrap() = Some(vec![
        Section::Description(
            "## Why\n\nKeeps **what was read** last, after https://example.com/acme/widget/pull/2.\n\n\
             - [the docs](https://example.com/docs)\n\
             - [run me](javascript:alert(1))\n\
             - ![tracker](https://example.com/pixel.png)\n\n\
             <img src=x onerror=alert(1)>"
                .into(),
        ),
        Section::Discussion(Discussion {
            comments: vec![gargouille_model::Comment {
                id: "301".into(),
                author: "grace".into(),
                author_is_bot: false,
                body: "Can it be **dropped** on each round, as in https://example.com/acme/widget/pull/2?".into(),
                at: Timestamp(1000),
                avatar: None,
                review: None,
                on_code: false,
            }],
            total: Some(1),
        }),
    ]);
    let window = open(cx, setup(&dir, &fake, SOURCES));
    wait_until(cx, window, |window, _| window.try_find(row_id(1)).is_some());
    click(cx, window, row_id(1));
    // The references are the items, live, in the description and in the comment.
    wait_until(cx, window, |window, _| {
        window
            .find_all_by_role(Role::Link)
            .iter()
            .filter(|link| link.label() == Some("acme/widget#2, Open, Change 2"))
            .count()
            == 2
    });
    cx.update_window(window, |_, window, cx| {
        window.render_frame(cx);
        let description = texts_in(window, &gpui_kit::ElementId::from(("item-description", 0_usize))).join("\n");
        assert!(description.contains("Why"), "the heading: {description}");
        assert!(description.contains("what was read"), "the strong words: {description}");
        assert!(!description.contains("**"), "Markdown, not its marks: {description}");
        assert!(!description.contains("##"), "a heading, not its marks: {description}");
        assert!(description.contains("the docs"), "a link's words: {description}");
        assert!(
            description.contains("run me"),
            "a link that may not open, as its words: {description}"
        );
        assert!(!description.contains("javascript"), "its address hidden: {description}");
        assert!(
            description.contains("tracker"),
            "an image is its words, never fetched: {description}"
        );
        assert!(description.contains("<img"), "HTML is the text written: {description}");

        let comment = texts_in(window, &gpui_kit::ElementId::from("comment-0")).join("\n");
        assert!(comment.contains("dropped"), "the comment: {comment}");
        assert!(!comment.contains("**"), "Markdown, not its marks: {comment}");
    })
    .unwrap();
}

#[gpui_kit::test]
fn a_running_check_updates_while_its_item_is_shown_and_is_left_alone_once_its_tab_closes(cx: &mut TestAppContext) {
    use gargouille_model::{CheckConclusion, CheckStatus, CheckStep};
    let (dir, fake) = (TempDir::new(), Arc::new(Fake::default()));
    *fake.entries.lock().unwrap() = vec![entry(1, Reason::ReviewRequested), entry(3, Reason::Mention)];
    let details = pull_request_details();
    let mut checks = details
        .iter()
        .find_map(|section| match section {
            Section::Checks(checks) => Some(checks.clone()),
            _ => None,
        })
        .unwrap();
    checks[1].steps = vec![
        CheckStep {
            name: "Set up".into(),
            status: CheckStatus::Completed,
            conclusion: Some(CheckConclusion::Success),
        },
        CheckStep {
            name: "Compare the images".into(),
            status: CheckStatus::InProgress,
            conclusion: None,
        },
    ];
    *fake.details.lock().unwrap() = Some(details);
    *fake.live_checks.lock().unwrap() = Some(checks);
    let (window, workspace) = open_workspace(cx, setup(&dir, &fake, SOURCES));
    let engine = cx.update(|cx| Arc::clone(workspace.read(cx).engine().unwrap()));
    wait_until(cx, window, |window, _| window.try_find(row_id(1)).is_some());
    click(cx, window, row_id(1));

    // Shown: its running check is read again, and its row says the step it is at.
    wait_until(cx, window, |window, _| {
        gpui_kit::base::test_support::texts(window)
            .iter()
            .any(|text| text.text().starts_with("Compare the images · "))
    });
    assert!(fake.live_read.load(Ordering::SeqCst) > 0);
    assert!(engine.watching(&key(1)));

    // Another tab in front: no longer shown.
    click(cx, window, row_id(3));
    wait_until(cx, window, |_, _| !engine.watching(&key(1)));
    click(cx, window, row_id(1));
    wait_until(cx, window, |_, _| engine.watching(&key(1)));

    // Its tab closed: left alone.
    click(cx, window, "tabs-close-0");
    wait_until(cx, window, |_, _| !engine.watching(&key(1)));
}

/// An item opened reads its details once, though its tab both opens it and shows it (#926).
#[gpui_kit::test]
fn an_item_opened_reads_its_details_once(cx: &mut TestAppContext) {
    let (dir, fake) = (TempDir::new(), Arc::new(Fake::default()));
    *fake.entries.lock().unwrap() = vec![entry(1, Reason::ReviewRequested)];
    let window = open(cx, setup(&dir, &fake, SOURCES));
    wait_until(cx, window, |window, _| window.try_find(row_id(1)).is_some());
    let read = fake.details_read.load(Ordering::SeqCst);
    let (release, held) = futures::channel::oneshot::channel::<()>();
    *fake.held_details.lock().unwrap() = Some(held);

    click(cx, window, row_id(1));
    wait_until(cx, window, |_, _| fake.details_read.load(Ordering::SeqCst) > read);
    settle(cx);
    release.send(()).unwrap();
    wait_until(cx, window, |window, _| window.try_find_by_label("Facts").is_some());
    settle(cx);
    assert_eq!(fake.details_read.load(Ordering::SeqCst), read + 1, "one read, joined");
}

/// An item shown again reads its details when they are stale (never read, here: the source was
/// down) and not when they are fresh (#926).
#[gpui_kit::test]
fn an_item_shown_again_reads_its_details_only_when_they_are_stale(cx: &mut TestAppContext) {
    let (dir, fake) = (TempDir::new(), Arc::new(Fake::default()));
    *fake.entries.lock().unwrap() = vec![entry(1, Reason::ReviewRequested), entry(3, Reason::Mention)];
    *fake.refuse_details.lock().unwrap() = Some("the forge is down".into());
    let window = open(cx, setup(&dir, &fake, SOURCES));
    wait_until(cx, window, |window, _| window.try_find(row_id(1)).is_some());
    click(cx, window, row_id(1));
    click(cx, window, row_id(3));
    settle(cx);
    *fake.refuse_details.lock().unwrap() = None;

    let read = fake.details_read.load(Ordering::SeqCst);
    click(cx, window, row_id(1));
    wait_until(cx, window, |window, _| window.try_find_by_label("Facts").is_some());
    assert_eq!(fake.details_read.load(Ordering::SeqCst), read + 1, "shown again: read");

    click(cx, window, row_id(3));
    wait_until(cx, window, |_, _| fake.details_read.load(Ordering::SeqCst) == read + 2);
    settle(cx);
    click(cx, window, row_id(1));
    settle(cx);
    assert_eq!(
        fake.details_read.load(Ordering::SeqCst),
        read + 2,
        "read under a minute ago, at the item's version: not again"
    );
}

/// The window coming forward reads the details of the item shown when they are stale, and not
/// when they are fresh (#926).
#[gpui_kit::test]
fn the_window_coming_forward_reads_the_shown_items_details_only_when_they_are_stale(cx: &mut TestAppContext) {
    let (dir, fake) = (TempDir::new(), Arc::new(Fake::default()));
    *fake.entries.lock().unwrap() = vec![entry(1, Reason::ReviewRequested)];
    *fake.refuse_details.lock().unwrap() = Some("the forge is down".into());
    let window = open(cx, setup(&dir, &fake, SOURCES));
    wait_until(cx, window, |window, _| window.try_find(row_id(1)).is_some());
    click(cx, window, row_id(1));
    settle(cx);
    leave(cx, window);
    *fake.refuse_details.lock().unwrap() = None;

    let read = fake.details_read.load(Ordering::SeqCst);
    cx.update_window(window, |_, window, _| window.activate_window())
        .unwrap();
    wait_until(cx, window, |window, _| window.try_find_by_label("Facts").is_some());
    assert_eq!(fake.details_read.load(Ordering::SeqCst), read + 1, "forward: read");

    leave(cx, window);
    cx.update_window(window, |_, window, _| window.activate_window())
        .unwrap();
    settle(cx);
    assert_eq!(
        fake.details_read.load(Ordering::SeqCst),
        read + 1,
        "read under a minute ago, at the item's version: not again"
    );
}

#[gpui_kit::test]
fn a_ticket_says_where_it_lives(cx: &mut TestAppContext) {
    let (dir, fake) = (TempDir::new(), Arc::new(Fake::default()));
    let mut ticket = entry(1, Reason::ReviewRequested);
    ticket.item.key = ItemKey::ticket("fake", "example.com", "PROJ-1");
    ticket.item.item_type = ItemType::Ticket;
    *fake.entries.lock().unwrap() = vec![ticket];
    let window = open(cx, setup(&dir, &fake, SOURCES));
    let row = gpui_kit::ElementId::Name(format!("row-{}", ItemKey::ticket("fake", "example.com", "PROJ-1")).into());
    wait_until(cx, window, |window, _| window.try_find(row.clone()).is_some());
    cx.update_window(window, |_, window, cx| window.click(row.clone(), cx))
        .unwrap();
    wait_until(cx, window, |window, _| window.try_find("head-part-0").is_some());
    cx.update_window(window, |_, window, _| {
        let part = window.find("head-part-0");
        let said = part.value().or(part.label()).unwrap_or_default();
        assert_eq!(said, "example.com", "a ticket has no path: its host");
    })
    .unwrap();
}
