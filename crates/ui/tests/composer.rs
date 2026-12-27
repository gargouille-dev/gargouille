//! The composer, typed into and clicked in a window: Enter sends, Shift+Enter starts a line, Stop
//! stops, an attachment is removed; a pasted image or dropped files are attached, pasted text is
//! written; the placeholder changes; its owner accepts or refuses a message, blocks Send with a
//! reason, and Enter sends nothing while a turn runs.

use std::cell::Cell;
use std::path::PathBuf;
use std::rc::Rc;
use std::sync::Arc;

use gargouille_ui::test_support::press;
use gargouille_ui::{
    Attached, AttachmentChip, Button, ChipFoldLabels, Composer, ComposerChip, ComposerEvent, ComposerState,
    ComposerStatus, ContextChip,
};
use gpui_kit::component::input::{InlineToken, InputContent, Paste};
use gpui_kit::component::theme::ThemeMode;
use gpui_kit::prelude::*;
use gpui_kit::test::{TestQueryExt as _, TestWindowExt as _};
use gpui_kit::{
    ClipboardEntry, ClipboardItem, ClipboardString, Context, ElementId, Entity, ExternalPaths, FileDropEvent, Image,
    ImageFormat, ImageSource, TestAppContext, TestSupportExt as _, Window, div,
};

/// Where the session stands, as the composer is told.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Turn {
    Ready,
    Working,
    /// The agent waits for an answer.
    Waiting,
    /// The owner is busy before a message can go.
    Progress,
    /// The owner is busy, and what it does can be stopped.
    Stoppable,
    /// The agent can't be written to.
    Unavailable,
}

struct Session {
    composer: Entity<ComposerState>,
    turn: Turn,
    /// Whether it takes what is sent: refused, the message stays in the composer.
    accepts: bool,
    /// Why nothing can be sent, if so.
    blocked: Option<&'static str>,
    /// Its chip is an item it is about, not a file attached to the message.
    about: bool,
    events: Vec<ComposerEvent>,
    removed: Rc<Cell<bool>>,
}

impl Session {
    fn new(window: &mut Window, cx: &mut Context<Self>) -> Self {
        let composer = cx.new(|cx| ComposerState::new("Ask Claude", window, cx));
        cx.subscribe_in(
            &composer,
            window,
            |session, composer, event: &ComposerEvent, window, cx| {
                session.events.push(event.clone());
                if let ComposerEvent::Send(prompt) = event
                    && session.accepts
                {
                    composer.update(cx, |composer, cx| composer.accept(prompt, window, cx));
                }
            },
        )
        .detach();
        Self {
            composer,
            turn: Turn::Ready,
            accepts: true,
            blocked: None,
            about: false,
            events: Vec::new(),
            removed: Rc::default(),
        }
    }
}

impl Render for Session {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        let removed = self.removed.clone();
        div().size_full().child(
            Composer::new("composer", &self.composer, "Message to Claude", "Send", "Stop")
                .status(match self.turn {
                    Turn::Ready => ComposerStatus::Ready,
                    Turn::Working => ComposerStatus::Working,
                    Turn::Waiting => ComposerStatus::Waiting("Claude waits for your answer above".into()),
                    Turn::Progress => ComposerStatus::progress("Starting the session…"),
                    Turn::Stoppable => {
                        ComposerStatus::stoppable("Cloning podman-desktop/podman-desktop…", "Stop cloning")
                    }
                    Turn::Unavailable => ComposerStatus::Unavailable {
                        reason: "Claude isn't signed in".into(),
                        action: None,
                    },
                })
                .when_some(self.blocked, Composer::send_blocked)
                .attachments(
                    labels(),
                    [if self.about {
                        ComposerChip::from(
                            ContextChip::new("item", "acme/infra!88")
                                .on_remove("Leave out acme/infra!88", move |_, _, _| removed.set(true)),
                        )
                    } else {
                        ComposerChip::from(
                            AttachmentChip::file("file", "release.yaml")
                                .on_remove("Remove release.yaml", move |_, _, _| removed.set(true)),
                        )
                    }],
                ),
        )
    }
}

fn open(cx: &mut TestAppContext) -> (Entity<Session>, &mut gpui_kit::VisualTestContext) {
    cx.update(|cx| {
        gpui_kit::init(cx);
        gargouille_ui::theme::set_mode(ThemeMode::Light, cx);
    });
    let (session, cx) = cx.add_window_view(Session::new);
    cx.update(|window, cx| {
        let input = session.read(cx).composer.read(cx).input().clone();
        input.update(cx, |input, cx| input.focus(window, cx));
    });
    cx.run_until_parked();
    (session, cx)
}

#[gpui_kit::test]
fn enter_sends_and_shift_enter_starts_a_line(cx: &mut TestAppContext) {
    let (session, cx) = open(cx);
    cx.simulate_input("first line");
    cx.simulate_keystrokes("shift-enter");
    cx.simulate_input("second");
    cx.run_until_parked();
    cx.read(|cx| {
        assert!(session.read(cx).events.is_empty(), "Shift+Enter sends nothing");
        let text = session.read(cx).composer.read(cx).input().read(cx).value();
        assert_eq!(text.as_ref(), "first line\nsecond");
    });

    key(cx, "enter");
    cx.read(|cx| {
        let session = session.read(cx);
        let [ComposerEvent::Send(prompt)] = session.events.as_slice() else {
            panic!("one message sent: {:?}", session.events);
        };
        assert_eq!(prompt.text, "first line\nsecond");
        assert_eq!(prompt.items.len(), 0, "no mention");
        assert!(session.composer.read(cx).is_empty(cx), "accepted, the field is empty");
    });
}

/// The item mentioned in [`mention`].
const MENTIONED: &str = "github:github.com/acme/infra!88";

/// Writes "Rebase acme/infra!88 on main" in the field, the reference an item, the caret at its end.
fn mention(session: &Entity<Session>, cx: &mut gpui_kit::VisualTestContext) {
    cx.update(|window, cx| {
        let input = session.read(cx).composer.read(cx).input().clone();
        input.update(cx, |input, cx| {
            let text = "Rebase acme/infra!88 on main";
            let content = InputContent::new(text)
                .with_token(7..20, InlineToken::new(MENTIONED, "acme/infra!88"))
                .expect("a token");
            input.set_value(content, window, cx);
            input.set_cursor_position(gpui_kit::base::input::Position::new(0, 28), window, cx);
        });
    });
    cx.run_until_parked();
}

/// The field's text, and the item and text of each of its tokens.
fn field(session: &Entity<Session>, cx: &mut gpui_kit::VisualTestContext) -> (String, Vec<(String, String)>) {
    cx.read(|cx| {
        let input = session.read(cx).composer.read(cx).input().read(cx);
        let content = input.content();
        let tokens = content
            .tokens()
            .iter()
            .map(|span| (span.token().id().to_string(), content.text()[span.range()].to_string()))
            .collect();
        (content.text().to_string(), tokens)
    })
}

#[gpui_kit::test]
fn a_refused_message_keeps_its_text_its_mentions_and_its_chips(cx: &mut TestAppContext) {
    let (session, cx) = open(cx);
    session.update(cx, |session, _| session.accepts = false);
    mention(&session, cx);
    key(cx, "enter");
    cx.update(|window, cx| {
        window.render_frame(cx);
        window.click((ElementId::from("composer"), "send"), cx);
    });
    cx.run_until_parked();

    cx.read(|cx| {
        let events = &session.read(cx).events;
        assert_eq!(events.len(), 2, "Enter and Send each asked: {events:?}");
        let ComposerEvent::Send(prompt) = &events[0] else {
            panic!("a message: {events:?}");
        };
        assert_eq!(prompt.text, "Rebase acme/infra!88 on main");
        assert_eq!(prompt.items, [MENTIONED.parse().expect("a key")]);
    });
    assert_eq!(
        field(&session, cx),
        (
            "Rebase acme/infra!88 on main".to_owned(),
            vec![(MENTIONED.to_owned(), "acme/infra!88".to_owned())]
        ),
        "refused, the text and its mention stay as they were"
    );
    cx.update(|window, _| {
        assert!(window.try_find("file").is_some(), "the chip stays");
    });
}

#[gpui_kit::test]
fn a_message_refused_after_it_was_accepted_comes_back_before_what_was_written_since(cx: &mut TestAppContext) {
    let (session, cx) = open(cx);
    mention(&session, cx);
    key(cx, "enter");
    assert_eq!(field(&session, cx).0, "", "accepted, the field is empty");
    cx.simulate_input("and acme/infra!88 too");
    // Written since: a mention too.
    cx.update(|window, cx| {
        let input = session.read(cx).composer.read(cx).input().clone();
        input.update(cx, |input, cx| {
            input
                .replace_range_with_token(4..17, InlineToken::new(MENTIONED, "acme/infra!88"), window, cx)
                .expect("a token");
        });
    });
    cx.run_until_parked();

    cx.update(|window, cx| {
        let (composer, event) = {
            let session = session.read(cx);
            (session.composer.clone(), session.events[0].clone())
        };
        let ComposerEvent::Send(prompt) = event else {
            panic!("a message");
        };
        composer.update(cx, |composer, cx| composer.restore(&prompt, window, cx));
    });
    cx.run_until_parked();
    let mentioned = (MENTIONED.to_owned(), "acme/infra!88".to_owned());
    assert_eq!(
        field(&session, cx),
        (
            "Rebase acme/infra!88 on main\nand acme/infra!88 too".to_owned(),
            vec![mentioned.clone(), mentioned]
        ),
        "given back first, its mention an item; what was written since after it"
    );
}

#[gpui_kit::test]
fn a_message_accepted_later_keeps_what_was_written_meanwhile(cx: &mut TestAppContext) {
    let (session, cx) = open(cx);
    session.update(cx, |session, _| session.accepts = false);
    mention(&session, cx);
    key(cx, "enter");
    // Written while the owner waits (a session starting): a line, a mention.
    cx.simulate_keystrokes("shift-enter");
    cx.simulate_input("then acme/infra!88");
    cx.update(|window, cx| {
        let input = session.read(cx).composer.read(cx).input().clone();
        input.update(cx, |input, cx| {
            input
                .replace_range_with_token(34..47, InlineToken::new(MENTIONED, "acme/infra!88"), window, cx)
                .expect("a token");
        });
    });
    cx.run_until_parked();

    cx.update(|window, cx| {
        let (composer, event) = {
            let session = session.read(cx);
            (session.composer.clone(), session.events[0].clone())
        };
        let ComposerEvent::Send(prompt) = event else {
            panic!("a message");
        };
        composer.update(cx, |composer, cx| composer.accept(&prompt, window, cx));
    });
    cx.run_until_parked();
    assert_eq!(
        field(&session, cx),
        (
            "then acme/infra!88".to_owned(),
            vec![(MENTIONED.to_owned(), "acme/infra!88".to_owned())]
        ),
        "the message goes, what was written after it stays"
    );
    cx.read(|cx| {
        let input = session.read(cx).composer.read(cx).input().read(cx);
        assert_eq!(
            input.selected_range(),
            18..18,
            "the caret stays where the user was typing, at the end"
        );
    });
}

/// Sends `text`, refused: it stays in the field, the caret at its end.
fn refused(session: &Entity<Session>, cx: &mut gpui_kit::VisualTestContext, text: &str) -> ComposerEvent {
    session.update(cx, |session, _| session.accepts = false);
    cx.simulate_input(text);
    key(cx, "enter");
    cx.read(|cx| session.read(cx).events.last().cloned().expect("a message"))
}

/// Accepts `event`'s message, as an owner done waiting does.
fn accept(session: &Entity<Session>, cx: &mut gpui_kit::VisualTestContext, event: &ComposerEvent) {
    let ComposerEvent::Send(prompt) = event else {
        panic!("a message: {event:?}");
    };
    cx.update(|window, cx| {
        let composer = session.read(cx).composer.clone();
        composer.update(cx, |composer, cx| composer.accept(prompt, window, cx));
    });
    cx.run_until_parked();
}

#[gpui_kit::test]
fn a_message_changed_while_the_owner_waits_stays_as_the_user_left_it(cx: &mut TestAppContext) {
    let (session, cx) = open(cx);
    // Its last word made longer.
    let sent = refused(&session, cx, "Fix the test");
    cx.simulate_input("s");
    accept(&session, cx, &sent);
    assert_eq!(field(&session, cx).0, "Fix the tests", "not cut to \"s\"");

    // A word taken out.
    cx.update(|window, cx| {
        let input = session.read(cx).composer.read(cx).input().clone();
        input.update(cx, |input, cx| input.set_value("Fix the flaky test", window, cx));
    });
    let sent = refused(&session, cx, "");
    cx.update(|window, cx| {
        let input = session.read(cx).composer.read(cx).input().clone();
        input.update(cx, |input, cx| input.set_value("Fix the test", window, cx));
    });
    accept(&session, cx, &sent);
    assert_eq!(field(&session, cx).0, "Fix the test", "changed, it stays");
}

#[gpui_kit::test]
fn up_writes_the_last_message_accepted_again_with_its_mentions(cx: &mut TestAppContext) {
    let (session, cx) = open(cx);
    // Refused, then written over: never sent, never recalled.
    refused(&session, cx, "draft");
    cx.update(|window, cx| {
        let input = session.read(cx).composer.read(cx).input().clone();
        input.update(cx, |input, cx| input.set_value("", window, cx));
    });
    key(cx, "up");
    assert_eq!(field(&session, cx).0, "", "a refused message isn't written again");

    session.update(cx, |session, _| session.accepts = true);
    mention(&session, cx);
    key(cx, "enter");
    assert_eq!(field(&session, cx).0, "", "accepted");
    key(cx, "up");
    assert_eq!(
        field(&session, cx),
        (
            "Rebase acme/infra!88 on main".to_owned(),
            vec![(MENTIONED.to_owned(), "acme/infra!88".to_owned())]
        ),
        "written again, its mention an item"
    );
}

/// Finds `!88` in any text, as `acme/infra!88`.
struct FindsBang88;

impl gargouille_ui::live::ReferenceResolver for FindsBang88 {
    fn find(
        &self,
        text: &str,
        _: Option<&gargouille_model::Container>,
    ) -> Vec<(std::ops::Range<usize>, gargouille_model::ItemKey)> {
        text.match_indices("acme/infra!88")
            .map(|(start, found)| (start..start + found.len(), MENTIONED.parse().expect("a key")))
            .collect()
    }
}

#[gpui_kit::test]
fn a_reference_ending_the_message_is_sent_as_an_item(cx: &mut TestAppContext) {
    let (session, cx) = open(cx);
    cx.update(|_, cx| cx.set_global(gargouille_ui::live::References(Rc::new(FindsBang88))));
    session.update(cx, |session, _| session.accepts = false);
    cx.simulate_input("Look at acme/infra!88");
    key(cx, "enter");
    cx.read(|cx| {
        let ComposerEvent::Send(prompt) = &session.read(cx).events[0] else {
            panic!("a message");
        };
        assert_eq!(
            prompt.items,
            [MENTIONED.parse().expect("a key")],
            "the reference at its end too"
        );
    });
}

/// The messages `session` was given, their text.
fn sent(session: &Entity<Session>, cx: &mut gpui_kit::VisualTestContext) -> Vec<String> {
    cx.read(|cx| {
        session
            .read(cx)
            .events
            .iter()
            .filter_map(|event| match event {
                ComposerEvent::Send(prompt) => Some(prompt.text.clone()),
                _ => None,
            })
            .collect()
    })
}

/// Whether the composer's Send can be clicked, as last drawn.
fn send_enabled(cx: &mut gpui_kit::VisualTestContext) -> bool {
    cx.update(|window, cx| {
        window.render_frame(cx);
        window.find((ElementId::from("composer"), "send")).disabled() != Some(true)
    })
}

#[gpui_kit::test]
fn an_attachment_goes_without_text_and_an_item_it_is_about_does_not(cx: &mut TestAppContext) {
    let (session, cx) = open(cx);
    // Only an item it is about: nothing to send with blank text.
    session.update(cx, |session, cx| {
        session.about = true;
        cx.notify();
    });
    cx.run_until_parked();
    key(cx, "enter");
    assert!(!send_enabled(cx), "blank, an item only: Send is disabled");
    assert!(sent(&session, cx).is_empty(), "Enter sent nothing");

    // A file attached: it goes alone, from Enter and from Send.
    session.update(cx, |session, cx| {
        session.about = false;
        cx.notify();
    });
    cx.run_until_parked();
    key(cx, "enter");
    assert!(send_enabled(cx), "a file attached: Send sends");
    cx.update(|window, cx| window.click((ElementId::from("composer"), "send"), cx));
    cx.run_until_parked();
    cx.read(|cx| {
        let events = &session.read(cx).events;
        assert_eq!(events.len(), 2, "Enter and Send each sent: {events:?}");
        for event in events {
            let ComposerEvent::Send(prompt) = event else {
                panic!("a message: {event:?}");
            };
            assert_eq!(prompt.text, "", "the attachment alone");
            assert_eq!(prompt.items.len(), 0);
        }
    });

    // Spaces only: sent as they are, the owner leaves them out.
    cx.simulate_input("  ");
    key(cx, "enter");
    assert_eq!(sent(&session, cx).last().map(String::as_str), Some("  "));
}

#[gpui_kit::test]
fn an_attachment_alone_waits_for_the_turn_and_the_block_like_text(cx: &mut TestAppContext) {
    let (session, cx) = open(cx);
    for turn in [Turn::Working, Turn::Waiting, Turn::Progress] {
        session.update(cx, |session, cx| {
            session.turn = turn;
            cx.notify();
        });
        cx.run_until_parked();
        key(cx, "enter");
        assert!(sent(&session, cx).is_empty(), "Enter sends nothing while busy");
    }
    session.update(cx, |session, cx| {
        session.turn = Turn::Ready;
        session.blocked = Some("A file can't be sent: this agent doesn't take files");
        cx.notify();
    });
    cx.run_until_parked();
    key(cx, "enter");
    assert!(!send_enabled(cx), "blocked: Send is disabled");
    cx.update(|window, cx| {
        window.render_frame(cx);
        assert!(window.try_find("composer-blocked-tip").is_some(), "Enter says why");
    });
    assert!(sent(&session, cx).is_empty(), "and sends nothing");

    session.update(cx, |session, cx| {
        session.blocked = None;
        cx.notify();
    });
    cx.run_until_parked();
    cx.simulate_keystrokes("shift-enter");
    cx.run_until_parked();
    assert!(sent(&session, cx).is_empty(), "Shift+Enter sends nothing");
    assert_eq!(field(&session, cx).0, "\n", "it starts a line");
}

#[gpui_kit::test]
fn up_after_an_attachment_sent_alone_writes_the_last_message_written(cx: &mut TestAppContext) {
    let (session, cx) = open(cx);
    cx.simulate_input("Fix the test");
    key(cx, "enter");
    key(cx, "enter");
    assert_eq!(sent(&session, cx), ["Fix the test", ""], "then the file alone");
    key(cx, "up");
    assert_eq!(field(&session, cx).0, "Fix the test", "the message written comes back");
}

#[gpui_kit::test]
fn what_is_typed_after_enter_is_undone_apart_from_the_message(cx: &mut TestAppContext) {
    let (session, cx) = open(cx);
    session.update(cx, |session, _| session.accepts = false);
    cx.simulate_input("Fix");
    key(cx, "enter");
    cx.simulate_input(" more");
    cx.run_until_parked();
    // The platform's undo: Cmd+Z on macOS, Ctrl+Z elsewhere.
    cx.simulate_keystrokes("secondary-z");
    cx.run_until_parked();
    assert_eq!(field(&session, cx).0, "Fix", "only what followed Enter is undone");
}

#[gpui_kit::test]
fn a_blocked_send_is_disabled_and_says_why_and_enter_sends_nothing(cx: &mut TestAppContext) {
    let (session, cx) = open(cx);
    session.update(cx, |session, cx| {
        session.blocked = Some("A file can't be sent: this agent doesn't take images");
        cx.notify();
    });
    cx.simulate_input("Why does it overflow?");
    cx.run_until_parked();
    cx.update(|window, cx| {
        window.render_frame(cx);
        let send = window.find((ElementId::from("composer"), "send"));
        assert_eq!(send.disabled(), Some(true), "Send can't be clicked");
        assert_eq!(send.label(), Some("Send"));
        assert_eq!(
            send.description(),
            Some("A file can't be sent: this agent doesn't take images"),
            "its reason is its description, and its tooltip"
        );
        assert!(
            window.try_find("composer-blocked-tip").is_none(),
            "not shown before Enter"
        );
        window.click((ElementId::from("composer"), "send"), cx);
    });
    key(cx, "enter");
    cx.update(|window, cx| {
        window.render_frame(cx);
        assert!(
            session.read(cx).events.is_empty(),
            "nothing sent: {:?}",
            session.read(cx).events
        );
        assert!(
            window.find("composer-blocked-tip").visible(),
            "Enter shows why over Send"
        );
        let painted: Vec<String> = gpui_kit::base::test_support::texts(window)
            .into_iter()
            .filter(|text| text.path().contains(&ElementId::from("composer-blocked-tip")))
            .map(|text| text.text().to_owned())
            .collect();
        assert!(
            !painted.is_empty()
                && painted
                    .iter()
                    .all(|text| text == "A file can't be sent: this agent doesn't take images"),
            "its reason painted in it: {painted:?}"
        );
        let said: Vec<String> = gpui_kit::base::test_support::texts(window)
            .into_iter()
            .filter(|text| {
                text.path()
                    .contains(&ElementId::from((ElementId::from("composer"), "blocked-said")))
            })
            .map(|text| text.text().to_owned())
            .collect();
        assert_eq!(
            said.last().map(String::as_str),
            Some("A file can't be sent: this agent doesn't take images"),
            "and said, to a screen reader in the field: {said:?}"
        );
    });
    assert_eq!(field(&session, cx).0, "Why does it overflow?", "Enter wrote no line");

    key(cx, "escape");
    cx.update(|window, cx| {
        window.render_frame(cx);
        assert!(window.try_find("composer-blocked-tip").is_none(), "Escape hides it");
    });
    // Away and back once hidden: not shown again before Enter.
    cx.update(|window, cx| {
        window.focus_prev(cx);
        window.render_frame(cx);
    });
    cx.run_until_parked();

    cx.update(|window, cx| {
        let input = session.read(cx).composer.read(cx).input().clone();
        input.update(cx, |input, cx| input.focus(window, cx));
        window.render_frame(cx);
        assert!(
            window.try_find("composer-blocked-tip").is_none(),
            "the field left, it isn't shown on coming back"
        );
    });

    // Enter on a button of the composer is that button's: the chip's × removes it.
    cx.update(|window, cx| window.focus_prev(cx));
    key(cx, "enter");
    cx.read(|cx| {
        assert!(session.read(cx).removed.get(), "Enter on the chip's × removes it");
        assert!(session.read(cx).events.is_empty(), "and sends nothing");
    });

    session.update(cx, |session, cx| {
        session.blocked = None;
        cx.notify();
    });
    cx.update(|window, cx| {
        let input = session.read(cx).composer.read(cx).input().clone();
        input.update(cx, |input, cx| input.focus(window, cx));
    });
    cx.run_until_parked();
    key(cx, "enter");
    cx.read(|cx| assert_eq!(session.read(cx).events.len(), 1, "unblocked, Enter sends"));
}

#[gpui_kit::test]
fn enter_sends_nothing_while_a_turn_runs_or_a_question_waits(cx: &mut TestAppContext) {
    let (session, cx) = open(cx);
    cx.simulate_input("next");
    session.update(cx, |session, cx| {
        session.turn = Turn::Working;
        cx.notify();
    });
    cx.run_until_parked();
    key(cx, "enter");
    key(cx, "ctrl-enter");
    session.update(cx, |session, cx| {
        session.turn = Turn::Waiting;
        cx.notify();
    });
    cx.run_until_parked();
    key(cx, "enter");
    session.update(cx, |session, cx| {
        session.turn = Turn::Progress;
        cx.notify();
    });
    cx.run_until_parked();
    key(cx, "enter");
    // Nothing to stop: Escape in the field stops nothing either.
    key(cx, "escape");
    cx.update(|window, cx| {
        window.render_frame(cx);
        let send = window.find((ElementId::from("composer"), "send"));
        assert_eq!(send.disabled(), Some(true), "in progress, Send can't be clicked");
        assert!(
            window.try_find((ElementId::from("composer"), "stop")).is_none(),
            "nothing to stop"
        );
        assert!(window.find((ElementId::from("composer"), "progress-spinner")).visible());
    });
    cx.read(|cx| {
        assert!(
            session.read(cx).events.is_empty(),
            "nothing sent: {:?}",
            session.read(cx).events
        );
    });
    assert_eq!(field(&session, cx).0, "next", "the text stays, no line added");
    cx.simulate_keystrokes("shift-enter");
    cx.run_until_parked();
    assert_eq!(field(&session, cx).0, "next\n", "Shift+Enter still starts a line");

    session.update(cx, |session, cx| {
        session.turn = Turn::Unavailable;
        cx.notify();
    });
    cx.run_until_parked();
    key(cx, "enter");
    cx.read(|cx| assert_eq!(session.read(cx).events.len(), 0, "unavailable, nothing sent"));
}

#[gpui_kit::test]
fn stop_stops_the_running_turn_and_a_chip_is_removed(cx: &mut TestAppContext) {
    let (session, cx) = open(cx);
    session.update(cx, |session, cx| {
        session.turn = Turn::Working;
        cx.notify();
    });
    cx.run_until_parked();
    cx.update(|window, cx| {
        window.render_frame(cx);
        window.click((ElementId::from("composer"), "stop"), cx);
        window.click((ElementId::from("file"), "remove"), cx);
    });
    cx.run_until_parked();
    cx.read(|cx| {
        assert_eq!(session.read(cx).events, [ComposerEvent::Stop]);
        assert!(session.read(cx).removed.get(), "the chip's remove button was clicked");
    });
}

/// A story, drawn in a window as the gallery draws it: at the base rem, with its padding.
struct StoryView {
    render: fn(&mut Window, &mut gpui_kit::App) -> gpui_kit::AnyElement,
}

impl Render for StoryView {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        window.set_rem_size(gargouille_ui::tokens::base_font_size());
        div()
            .size_full()
            .p(gargouille_ui::tokens::Space::Sm)
            .child((self.render)(window, cx))
    }
}

#[gpui_kit::test]
fn the_mention_list_stays_over_a_narrow_composer(cx: &mut TestAppContext) {
    cx.update(|cx| {
        gpui_kit::init(cx);
        gargouille_ui::theme::set_mode(ThemeMode::Light, cx);
    });
    let story = gargouille_ui::stories::stories()
        .into_iter()
        .find(|story| story.name == "composer-mention-narrow")
        .expect("the story");
    let window = cx.add_window(|window, cx| {
        let view = cx.new(|_| StoryView { render: story.render });
        gpui_kit::base::Root::new(view, window, cx)
    });
    let cx = &mut gpui_kit::VisualTestContext::from_window(window.into(), cx);
    for _ in 0..3 {
        cx.update(|window, cx| {
            window.refresh();
            window.render_frame(cx);
        });
        cx.run_until_parked();
    }
    cx.update(|window, _| {
        let composer = window.find("composer-mention-narrow").bounds();
        let list = window
            .find(ElementId::from((
                ElementId::from("composer-mention-narrow"),
                "suggestion-list",
            )))
            .bounds();
        // The popover's surface around the list: gpui-kit's padding (0.75 rem) and its border.
        let around = window.rem_size() * 0.75 + gpui_kit::Pixels::from(1.);
        assert!(
            list.left() - around >= composer.left() && list.right() + around <= composer.right(),
            "the popover around {list:?} stays over the composer {composer:?}"
        );
    });
}

/// A composer whose owner attaches whatever is pasted or dropped, each as a removable chip.
struct Attaching {
    composer: Entity<ComposerState>,
    attached: Vec<Attached>,
    /// Whether it takes attachments at all.
    takes: bool,
    /// Whether the agent can be written to.
    unavailable: bool,
    /// Whether an image's thumbnail opens it, and those opened.
    opens: bool,
    opened: Vec<usize>,
}

impl Attaching {
    fn new(window: &mut Window, cx: &mut Context<Self>) -> Self {
        let composer = cx.new(|cx| ComposerState::new("Write to the agent", window, cx));
        cx.subscribe(&composer, |owner, _, event: &ComposerEvent, cx| {
            if let ComposerEvent::Attach(attached) = event {
                owner.attached.extend(attached.iter().cloned());
                cx.notify();
            }
        })
        .detach();
        Self {
            composer,
            attached: Vec::new(),
            takes: true,
            unavailable: false,
            opens: false,
            opened: Vec::new(),
        }
    }
}

impl Render for Attaching {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let chips = self.attached.iter().enumerate().map(|(index, attached)| {
            let chip = match attached {
                Attached::Image(image) => {
                    AttachmentChip::image(("chip", index), "Pasted image", ImageSource::Image(image.clone()))
                        .problem("This agent doesn't take images")
                }
                Attached::File(path) => {
                    AttachmentChip::file(("chip", index), path.display().to_string()).detail("YAML · 2 KB")
                }
            };
            let chip = if self.opens {
                chip.on_open(
                    format!("Preview attachment {index}"),
                    cx.listener(move |owner, _, _, _| owner.opened.push(index)),
                )
            } else {
                chip
            };
            chip.on_remove(
                format!("Remove attachment {index}"),
                cx.listener(move |owner, _, _, cx| {
                    owner.attached.remove(index);
                    cx.notify();
                }),
            )
        });
        let composer = Composer::new("composer", &self.composer, "Message to Claude", "Send", "Stop")
            .takes_attachments(self.takes)
            .status(if self.unavailable {
                ComposerStatus::Unavailable {
                    reason: "Claude isn't signed in".into(),
                    action: None,
                }
            } else {
                ComposerStatus::Ready
            });
        div().size_full().child(composer.attachments(labels(), chips))
    }
}

fn attaching(cx: &mut TestAppContext) -> (Entity<Attaching>, &mut gpui_kit::VisualTestContext) {
    cx.update(|cx| {
        gpui_kit::init(cx);
        gargouille_ui::theme::set_mode(ThemeMode::Light, cx);
    });
    let (owner, cx) = cx.add_window_view(Attaching::new);
    cx.update(|window, cx| {
        let input = owner.read(cx).composer.read(cx).input().clone();
        input.update(cx, |input, cx| input.focus(window, cx));
    });
    cx.run_until_parked();
    (owner, cx)
}

/// An image's thumbnail is a button where its owner opens it: a click leaves the field its focus,
/// Enter works once Tab is on it; a file's icon never is.
#[gpui_kit::test]
fn an_attached_images_thumbnail_opens_it_where_its_owner_says(cx: &mut TestAppContext) {
    let (owner, cx) = attaching(cx);
    cx.update(|_, cx| {
        owner.update(cx, |owner, cx| {
            owner.attached = vec![Attached::Image(Arc::new(png())), Attached::File("release.yaml".into())];
            cx.notify();
        });
    });
    cx.run_until_parked();
    let thumbnail = |index: usize| ElementId::from((ElementId::from(("chip", index)), "open"));
    let drawn = |cx: &mut gpui_kit::VisualTestContext, index: usize| {
        cx.update(|window, cx| {
            window.render_frame(cx);
            window
                .try_find(thumbnail(index))
                .map(|found| (found.label().map(str::to_owned), found.bounds().center()))
        })
    };
    assert_eq!(drawn(cx, 0), None, "no handler, no button");
    owner.update(cx, |owner, cx| {
        owner.opens = true;
        cx.notify();
    });
    assert_eq!(drawn(cx, 1), None, "a file");
    let (label, at) = drawn(cx, 0).expect("the image's thumbnail");
    assert_eq!(label.as_deref(), Some("Preview attachment 0"));
    cx.simulate_click(at, gpui_kit::Modifiers::none());
    cx.run_until_parked();
    let field = |cx: &mut gpui_kit::VisualTestContext| {
        cx.update(|window, cx| {
            let input = owner.read(cx).composer.read(cx).input().clone();
            gpui_kit::Focusable::focus_handle(input.read(cx), cx).is_focused(window)
        })
    };
    assert_eq!(owner.read_with(cx, |owner, _| owner.opened.clone()), [0]);
    assert!(field(cx), "the field keeps the focus");
    for _ in 0..12 {
        let on_it = cx.update(|window, cx| {
            window.render_frame(cx);
            window.find(thumbnail(0)).focused() == Some(true)
        });
        if on_it {
            break;
        }
        cx.update(|window, cx| window.focus_next(cx));
    }
    press(cx, "enter");
    assert_eq!(owner.read_with(cx, |owner, _| owner.opened.clone()), [0, 0]);
}

fn png() -> Image {
    Image::from_bytes(
        ImageFormat::Png,
        include_bytes!("../assets/samples/screenshot.png").to_vec(),
    )
}

#[gpui_kit::test]
fn a_pasted_image_is_attached_not_written(cx: &mut TestAppContext) {
    let (owner, cx) = attaching(cx);
    cx.write_to_clipboard(ClipboardItem::new_image(&png()));
    cx.dispatch_action(Paste);
    cx.run_until_parked();
    cx.read(|cx| {
        let owner = owner.read(cx);
        assert_eq!(owner.attached, [Attached::Image(Arc::new(png()))]);
        assert!(owner.composer.read(cx).is_empty(cx), "nothing written");
    });
    cx.update(|window, cx| {
        window.render_frame(cx);
        let painted: Vec<String> = gpui_kit::base::test_support::texts(window)
            .iter()
            .map(|text| text.text().to_owned())
            .collect();
        assert!(
            painted.iter().any(|text| text == "This agent doesn't take images"),
            "what keeps it from being sent is said on it: {painted:?}"
        );
    });
}

#[gpui_kit::test]
fn pasted_text_is_written_and_attaches_nothing(cx: &mut TestAppContext) {
    let (owner, cx) = attaching(cx);
    cx.write_to_clipboard(ClipboardItem::new_string("release notes".into()));
    cx.dispatch_action(Paste);
    cx.run_until_parked();
    cx.read(|cx| {
        let owner = owner.read(cx);
        assert!(owner.attached.is_empty(), "nothing attached");
        assert_eq!(
            owner.composer.read(cx).input().read(cx).value().as_ref(),
            "release notes"
        );
    });
}

#[gpui_kit::test]
fn dropped_files_are_attached_and_a_chip_s_button_removes_one(cx: &mut TestAppContext) {
    let (owner, cx) = attaching(cx);
    drop_files(cx, &["release.yaml", "notes.md"]);
    cx.read(|cx| {
        assert_eq!(
            owner.read(cx).attached,
            [
                Attached::File(PathBuf::from("release.yaml")),
                Attached::File(PathBuf::from("notes.md"))
            ]
        );
    });
    cx.update(|window, cx| {
        window.render_frame(cx);
        let remove = window.find(ElementId::from((ElementId::from(("chip", 0usize)), "remove")));
        assert_eq!(remove.role(), Some(gpui_kit::Role::Button));
        assert_eq!(remove.label(), Some("Remove attachment 0"));
        window.click(ElementId::from((ElementId::from(("chip", 0usize)), "remove")), cx);
    });
    cx.run_until_parked();
    cx.read(|cx| assert_eq!(owner.read(cx).attached, [Attached::File(PathBuf::from("notes.md"))]));
}

#[gpui_kit::test]
fn the_placeholder_changes_once_the_agent_is_known(cx: &mut TestAppContext) {
    let (owner, cx) = attaching(cx);
    cx.update(|window, cx| {
        let composer = owner.read(cx).composer.clone();
        composer.update(cx, |composer, cx| composer.set_placeholder("Ask Claude", window, cx));
    });
    cx.read(|cx| {
        let input = owner.read(cx).composer.read(cx).input().clone();
        assert_eq!(input.read(cx).presentation().placeholder().as_ref(), "Ask Claude");
    });
}

/// Drops `paths` in the middle of the composer.
fn drop_files(cx: &mut gpui_kit::VisualTestContext, paths: &[&str]) {
    let position = cx.update(|window, _| window.find("composer").bounds().center());
    let paths = ExternalPaths(paths.iter().map(PathBuf::from).collect());
    cx.simulate_event(FileDropEvent::Entered { position, paths });
    cx.simulate_event(FileDropEvent::Submit { position });
    cx.run_until_parked();
}

#[gpui_kit::test]
fn text_with_a_picture_of_it_is_written_not_attached(cx: &mut TestAppContext) {
    let (owner, cx) = attaching(cx);
    // As Windows gives cells copied from a spreadsheet: their text and a picture of them.
    cx.write_to_clipboard(ClipboardItem {
        entries: vec![
            ClipboardEntry::String(ClipboardString::new("A1 B1".into())),
            ClipboardEntry::Image(png()),
        ],
    });
    cx.dispatch_action(Paste);
    cx.run_until_parked();
    cx.read(|cx| {
        let owner = owner.read(cx);
        assert!(owner.attached.is_empty(), "nothing attached");
        assert_eq!(owner.composer.read(cx).input().read(cx).value().as_ref(), "A1 B1");
    });
}

#[gpui_kit::test]
fn copied_files_are_attached_not_their_names(cx: &mut TestAppContext) {
    let (owner, cx) = attaching(cx);
    // As macOS gives copied files: their paths, and their names as text.
    cx.write_to_clipboard(ClipboardItem {
        entries: vec![
            ClipboardEntry::ExternalPaths(ExternalPaths(vec![PathBuf::from("release.yaml")].into())),
            ClipboardEntry::String(ClipboardString::new("release.yaml".into())),
        ],
    });
    cx.dispatch_action(Paste);
    cx.run_until_parked();
    cx.read(|cx| {
        let owner = owner.read(cx);
        assert_eq!(owner.attached, [Attached::File(PathBuf::from("release.yaml"))]);
        assert!(owner.composer.read(cx).is_empty(cx), "nothing written");
    });
}

#[gpui_kit::test]
fn a_composer_that_takes_no_attachments_writes_a_paste_and_takes_no_drop(cx: &mut TestAppContext) {
    let (owner, cx) = attaching(cx);
    cx.update(|_, cx| {
        owner.update(cx, |owner, cx| {
            owner.takes = false;
            cx.notify();
        });
    });
    cx.run_until_parked();
    cx.write_to_clipboard(ClipboardItem {
        entries: vec![
            ClipboardEntry::ExternalPaths(ExternalPaths(vec![PathBuf::from("release.yaml")].into())),
            ClipboardEntry::String(ClipboardString::new("release.yaml".into())),
        ],
    });
    cx.dispatch_action(Paste);
    drop_files(cx, &["notes.md"]);
    cx.read(|cx| {
        let owner = owner.read(cx);
        assert!(owner.attached.is_empty(), "nothing taken that would be lost");
        assert_eq!(
            owner.composer.read(cx).input().read(cx).value().as_ref(),
            "release.yaml"
        );
    });
}

#[gpui_kit::test]
fn nothing_is_dropped_on_an_unavailable_composer(cx: &mut TestAppContext) {
    let (owner, cx) = attaching(cx);
    cx.update(|_, cx| {
        owner.update(cx, |owner, cx| {
            owner.unavailable = true;
            cx.notify();
        });
    });
    cx.run_until_parked();
    drop_files(cx, &["notes.md"]);
    cx.read(|cx| assert!(owner.read(cx).attached.is_empty(), "nothing attached"));
}

/// A composer with items attached, `width` wide, at the window's foot: a × removes its item.
struct Items {
    composer: Entity<ComposerState>,
    attached: Vec<usize>,
    width: gargouille_ui::tokens::Width,
    labels: ChipFoldLabels,
}

/// The reference of the `index`-th attached item: real and public, long ones among them.
fn item_reference(index: usize) -> String {
    match index % 3 {
        0 => format!("podman-desktop/podman-desktop#{}", 20500 + index),
        1 => format!("podman-desktop/extension-kubernetes-dashboard#{}", 1600 + index),
        _ => format!("containers/podman#{}", 30400 + index),
    }
}

impl Render for Items {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let this = cx.entity().downgrade();
        let chips = self.attached.iter().copied().map(|index| {
            let reference = item_reference(index);
            let this = this.clone();
            ComposerChip::from(
                gargouille_ui::ContextChip::new(("item", index), reference.clone()).on_remove(
                    format!("Leave out {reference}"),
                    move |_, _, cx| {
                        this.update(cx, |items, cx| {
                            items.attached.retain(|item| *item != index);
                            cx.notify();
                        })
                        .ok();
                    },
                ),
            )
        });
        let composer = Composer::new("composer", &self.composer, "Message to Claude", "Send", "Stop")
            .attachments(self.labels.clone(), chips);
        div()
            .size_full()
            .flex()
            .flex_col()
            .justify_end()
            .child(div().w(self.width).child(composer))
    }
}

/// The fold's words, as an app gives them: English here.
fn labels() -> ChipFoldLabels {
    ChipFoldLabels {
        more: Rc::new(|hidden| format!("+{hidden} more").into()),
        fewer: "Show fewer".into(),
    }
}

fn items(
    cx: &mut TestAppContext,
    count: usize,
    width: gargouille_ui::tokens::Width,
) -> (Entity<Items>, &mut gpui_kit::VisualTestContext) {
    cx.update(|cx| {
        gpui_kit::init(cx);
        gargouille_ui::theme::set_mode(ThemeMode::Light, cx);
    });
    let (view, cx) = cx.add_window_view(move |window, cx| Items {
        composer: cx.new(|cx| ComposerState::new("Ask Claude", window, cx)),
        attached: (0..count).collect(),
        width,
        labels: labels(),
    });
    cx.run_until_parked();
    (view, cx)
}

/// The attached items drawn, by index.
fn drawn_items(cx: &mut gpui_kit::VisualTestContext, count: usize) -> Vec<usize> {
    cx.update(|window, _| {
        (0..count)
            .filter(|&index| window.try_find(ElementId::from(("item", index))).is_some())
            .collect()
    })
}

/// The tops of the lines the items and the fold's button are drawn on.
fn line_tops(cx: &mut gpui_kit::VisualTestContext, count: usize) -> Vec<gpui_kit::Pixels> {
    cx.update(|window, _| {
        let mut tops: Vec<_> = (0..count)
            .filter_map(|index| window.try_find(ElementId::from(("item", index))))
            .map(|item| item.bounds().top())
            .chain(
                window
                    .try_find("composer-attachments-more")
                    .map(|more| more.bounds().top()),
            )
            .collect();
        tops.sort_by(|a, b| a.partial_cmp(b).unwrap_or(std::cmp::Ordering::Equal));
        tops.dedup();
        tops
    })
}

/// The name of the fold's button, if it shows.
fn fold_button(cx: &mut gpui_kit::VisualTestContext) -> Option<String> {
    cx.update(|window, _| {
        window
            .try_find("composer-attachments-more")
            .and_then(|button| button.label().map(str::to_owned))
    })
}

/// Tab, as the keyboard does: the focus to the next tab stop of the frame drawn, which draws
/// again by itself.
fn tab(cx: &mut gpui_kit::VisualTestContext) {
    cx.update(|window, cx| window.focus_next(cx));
    // A key, so the keyboard is what was used last.
    key(cx, "shift");
}

/// `name` pressed and let go, from the frame drawn.
fn key(cx: &mut gpui_kit::VisualTestContext, name: &'static str) {
    let keystroke = gpui_kit::Keystroke::parse(name).expect("a keystroke");
    cx.simulate_event(gpui_kit::KeyDownEvent {
        keystroke: keystroke.clone(),
        is_held: false,
        prefer_character_input: false,
    });
    cx.simulate_event(gpui_kit::KeyUpEvent { keystroke });
    cx.run_until_parked();
}

/// The name of what has the focus.
fn focused_name(cx: &mut gpui_kit::VisualTestContext) -> Option<String> {
    cx.update(|window, _| {
        window
            .elements()
            .into_iter()
            .find(|element| element.focused() == Some(true) && element.label().is_some())
            .and_then(|element| element.label().map(str::to_owned))
    })
}

#[gpui_kit::test]
fn a_few_items_all_show_without_a_fold(cx: &mut TestAppContext) {
    let (_, cx) = items(cx, 3, gargouille_ui::tokens::Width::Reading);
    assert_eq!(drawn_items(cx, 3), [0, 1, 2], "all three");
    assert_eq!(fold_button(cx), None, "nothing folded");
}

#[gpui_kit::test]
fn thirty_items_fold_past_two_lines_and_unfold(cx: &mut TestAppContext) {
    let (_, cx) = items(cx, 30, gargouille_ui::tokens::Width::Reading);
    let shown = drawn_items(cx, 30);
    assert!(!shown.is_empty() && shown.len() < 30, "some fold: {shown:?}");
    assert_eq!(shown, (0..shown.len()).collect::<Vec<_>>(), "the first ones show");
    assert_eq!(line_tops(cx, 30).len(), 2, "two lines, the button on the second");
    let more = format!("+{} more", 30 - shown.len());
    assert_eq!(fold_button(cx).as_deref(), Some(more.as_str()), "the count in its name");
    // From the field, Tab passes the × of the chips shown, then reaches the button: the folded
    // ones are no tab stops.
    let mut passed = Vec::new();
    for _ in 0..40 {
        tab(cx);
        match focused_name(cx) {
            Some(name) if name == more => break,
            Some(name) => passed.push(name),
            None => {}
        }
    }
    let removes = passed.iter().filter(|name| name.starts_with("Leave out ")).count();
    assert_eq!(removes, shown.len(), "a × for each chip shown: {passed:?}");
    assert_eq!(focused_name(cx).as_deref(), Some(more.as_str()), "Tab reaches it");
    key(cx, "enter");
    assert_eq!(drawn_items(cx, 30).len(), 30, "Enter shows them all");
    assert_eq!(fold_button(cx).as_deref(), Some("Show fewer"));
    assert_eq!(focused_name(cx).as_deref(), Some("Show fewer"), "the focus stays on it");
    key(cx, "space");
    assert_eq!(drawn_items(cx, 30), shown, "Space folds them back");
}

#[gpui_kit::test]
fn removing_an_item_while_folded_updates_the_count(cx: &mut TestAppContext) {
    let (_, cx) = items(cx, 30, gargouille_ui::tokens::Width::Reading);
    let shown = drawn_items(cx, 30);
    // The × of the first chip, from the keyboard.
    let first = format!("Leave out {}", item_reference(0));
    for _ in 0..10 {
        tab(cx);
        if focused_name(cx).as_deref() == Some(first.as_str()) {
            break;
        }
    }
    key(cx, "enter");
    let now = drawn_items(cx, 30);
    assert!(!now.contains(&0), "removed");
    let more = format!("+{} more", 29 - now.len());
    assert_eq!(
        fold_button(cx).as_deref(),
        Some(more.as_str()),
        "the count follows: {shown:?} then {now:?}"
    );
}

/// Tab until the × of the `index`-th item has the focus.
fn tab_to_remove(cx: &mut gpui_kit::VisualTestContext, index: usize) {
    let remove = format!("Leave out {}", item_reference(index));
    for _ in 0..40 {
        tab(cx);
        if focused_name(cx).as_deref() == Some(remove.as_str()) {
            return;
        }
    }
    panic!("Tab never reached {remove}");
}

/// Whether the field of the composer of `view` has the focus.
fn field_focused(view: &Entity<Items>, cx: &mut gpui_kit::VisualTestContext) -> bool {
    cx.update(|window, cx| {
        let input = view.read(cx).composer.read(cx).input().clone();
        gpui_kit::Focusable::focus_handle(input.read(cx), cx).is_focused(window)
    })
}

#[gpui_kit::test]
fn removing_a_chip_moves_the_focus_to_the_previous_ones_remove(cx: &mut TestAppContext) {
    let (_, cx) = items(cx, 3, gargouille_ui::tokens::Width::Reading);
    tab_to_remove(cx, 1);
    key(cx, "delete");
    assert_eq!(drawn_items(cx, 3), [0, 2], "removed");
    let previous = format!("Leave out {}", item_reference(0));
    assert_eq!(focused_name(cx).as_deref(), Some(previous.as_str()));
}

#[gpui_kit::test]
fn removing_the_first_chip_moves_the_focus_to_the_next_ones_remove(cx: &mut TestAppContext) {
    let (_, cx) = items(cx, 3, gargouille_ui::tokens::Width::Reading);
    tab_to_remove(cx, 0);
    key(cx, "enter");
    assert_eq!(drawn_items(cx, 3), [1, 2], "removed");
    let next = format!("Leave out {}", item_reference(1));
    assert_eq!(focused_name(cx).as_deref(), Some(next.as_str()));
}

#[gpui_kit::test]
fn removing_the_last_chip_left_moves_the_focus_to_the_field(cx: &mut TestAppContext) {
    let (view, cx) = items(cx, 1, gargouille_ui::tokens::Width::Reading);
    tab_to_remove(cx, 0);
    key(cx, "backspace");
    assert!(drawn_items(cx, 1).is_empty(), "removed");
    assert!(field_focused(&view, cx), "the field has the focus");
}

#[gpui_kit::test]
fn a_click_on_a_remove_leaves_the_focus_where_it_was(cx: &mut TestAppContext) {
    // A click doesn't focus the ×: the field keeps the focus, nothing moves it.
    let (view, cx) = items(cx, 3, gargouille_ui::tokens::Width::Reading);
    cx.update(|window, cx| {
        let input = view.read(cx).composer.read(cx).input().clone();
        input.update(cx, |input, cx| input.focus(window, cx));
    });
    cx.run_until_parked();
    let remove = cx.update(|window, _| {
        window
            .find((ElementId::from(("item", 2usize)), "remove"))
            .bounds()
            .center()
    });
    cx.simulate_click(remove, gpui_kit::Modifiers::none());
    cx.run_until_parked();
    assert_eq!(drawn_items(cx, 3), [0, 1], "removed");
    assert!(field_focused(&view, cx), "the field keeps the focus");
}

#[gpui_kit::test]
fn removing_the_last_chip_shown_while_folded_keeps_the_focus_among_those_shown(cx: &mut TestAppContext) {
    // As #715 found it: 30 items folded, the × of the last one shown from the keyboard, Delete:
    // the next one slides in, the count changes, the focus goes to the one before.
    let (_, cx) = items(cx, 30, gargouille_ui::tokens::Width::Reading);
    let shown = drawn_items(cx, 30);
    let last = *shown.last().expect("some show");
    let more = fold_button(cx);
    tab_to_remove(cx, last);
    key(cx, "delete");
    let now = drawn_items(cx, 30);
    assert!(!now.contains(&last), "removed: {now:?}");
    assert!(
        now.contains(&(last + 1)),
        "the next one slid in: {shown:?} then {now:?}"
    );
    assert_ne!(fold_button(cx), more, "the count changed");
    let previous = format!("Leave out {}", item_reference(last - 1));
    assert_eq!(focused_name(cx).as_deref(), Some(previous.as_str()));
}

#[gpui_kit::test]
fn removing_an_attached_file_moves_the_focus_to_the_previous_ones_remove(cx: &mut TestAppContext) {
    let (owner, cx) = attaching(cx);
    drop_files(cx, &["release.yaml", "notes.md"]);
    for _ in 0..10 {
        tab(cx);
        if focused_name(cx).as_deref() == Some("Remove attachment 1") {
            break;
        }
    }
    assert_eq!(
        focused_name(cx).as_deref(),
        Some("Remove attachment 1"),
        "Tab reaches it"
    );
    key(cx, "delete");
    cx.read(|cx| assert_eq!(owner.read(cx).attached, [Attached::File(PathBuf::from("release.yaml"))]));
    assert_eq!(focused_name(cx).as_deref(), Some("Remove attachment 0"));
}

/// A composer given its chips in two calls: what the user attached, then the items.
struct TwoCalls {
    composer: Entity<ComposerState>,
}

impl Render for TwoCalls {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        let composer = Composer::new("composer", &self.composer, "Message to Claude", "Send", "Stop")
            .attachments(labels(), [AttachmentChip::file("file", "release.yaml")])
            .attachments(
                labels(),
                [gargouille_ui::ContextChip::new(("item", 0usize), item_reference(0))],
            );
        div().size_full().child(composer)
    }
}

#[gpui_kit::test]
fn attachments_given_twice_add_up_in_their_order(cx: &mut TestAppContext) {
    cx.update(|cx| {
        gpui_kit::init(cx);
        gargouille_ui::theme::set_mode(ThemeMode::Light, cx);
    });
    let (_, cx) = cx.add_window_view(|window, cx| TwoCalls {
        composer: cx.new(|cx| ComposerState::new("Ask Claude", window, cx)),
    });
    cx.run_until_parked();
    cx.update(|window, _| {
        let file = window.find("file").bounds();
        let item = window.find(ElementId::from(("item", 0usize))).bounds();
        assert!(file.left() < item.left(), "the file, then the item: {file:?} {item:?}");
    });
}

#[gpui_kit::test]
fn the_fold_says_what_its_owner_gives_it(cx: &mut TestAppContext) {
    let (view, cx) = items(cx, 30, gargouille_ui::tokens::Width::Reading);
    view.update(cx, |items, cx| {
        items.labels = ChipFoldLabels {
            more: Rc::new(|hidden| format!("{hidden} de plus").into()),
            fewer: "Afficher moins".into(),
        };
        cx.notify();
    });
    cx.run_until_parked();
    let hidden = 30 - drawn_items(cx, 30).len();
    assert_eq!(
        fold_button(cx),
        Some(format!("{hidden} de plus")),
        "the count passed in"
    );
    let button = cx.update(|window, _| window.find("composer-attachments-more").bounds().center());
    cx.simulate_click(button, gpui_kit::Modifiers::none());
    cx.run_until_parked();
    assert_eq!(fold_button(cx).as_deref(), Some("Afficher moins"));
}

#[gpui_kit::test]
fn a_narrower_row_folds_more(cx: &mut TestAppContext) {
    let (view, cx) = items(cx, 30, gargouille_ui::tokens::Width::Reading);
    let wide = drawn_items(cx, 30).len();
    view.update(cx, |items, cx| {
        items.width = gargouille_ui::tokens::Width::Side;
        cx.notify();
    });
    cx.run_until_parked();
    let narrow = drawn_items(cx, 30).len();
    assert!(
        narrow < wide,
        "{narrow} shown at the side width, {wide} at the reading width"
    );
    assert_eq!(line_tops(cx, 30).len(), 2, "still two lines");
}

#[gpui_kit::test]
fn a_click_on_a_chip_leaves_the_focus_in_the_field(cx: &mut TestAppContext) {
    let (view, cx) = items(cx, 3, gargouille_ui::tokens::Width::Reading);
    cx.update(|window, cx| {
        let input = view.read(cx).composer.read(cx).input().clone();
        input.update(cx, |input, cx| input.focus(window, cx));
    });
    cx.run_until_parked();
    let label = cx.update(|window, _| {
        window
            .find((ElementId::from(("item", 1usize)), "label"))
            .bounds()
            .center()
    });
    cx.simulate_click(label, gpui_kit::Modifiers::none());
    cx.run_until_parked();
    cx.update(|window, cx| {
        let input = view.read(cx).composer.read(cx).input().clone();
        assert!(
            gpui_kit::Focusable::focus_handle(input.read(cx), cx).is_focused(window),
            "the field keeps the focus"
        );
    });
}

#[gpui_kit::test]
fn a_long_reference_is_cut_to_the_row_and_named_whole(cx: &mut TestAppContext) {
    // Narrower than the long reference: its chip takes the row, its label what is left.
    let (_, cx) = items(cx, 2, gargouille_ui::tokens::Width::RowSummary);
    let long = item_reference(1);
    cx.update(|window, _| {
        let chip = window.find(ElementId::from(("item", 1usize)));
        assert_eq!(chip.label(), Some(long.as_str()), "named whole");
        // Cut (in its middle: the goldens show it), its × whole inside the row.
        let row = window.find("composer").bounds();
        let remove = window.find((ElementId::from(("item", 1usize)), "remove")).bounds();
        assert!(
            chip.bounds().right() <= row.right(),
            "inside the row: {:?} in {row:?}",
            chip.bounds()
        );
        assert!(
            remove.left() >= chip.bounds().left() && remove.right() <= chip.bounds().right(),
            "its × shows: {remove:?} in {:?}",
            chip.bounds()
        );
        assert!(window.try_find("item-1-label-tip").is_none(), "no tooltip at rest");
    });
    // The keyboard on its ×: the whole reference in its tooltip, Escape hides it.
    let remove = format!("Leave out {long}");
    for _ in 0..10 {
        tab(cx);
        if focused_name(cx).as_deref() == Some(remove.as_str()) {
            break;
        }
    }
    assert_eq!(focused_name(cx).as_deref(), Some(remove.as_str()), "Tab reaches its ×");
    cx.update(|window, _| {
        let tip = window.find("item-1-label-tip");
        let painted: Vec<String> = gpui_kit::base::test_support::texts(window)
            .into_iter()
            .filter(|text| text.path().contains(&ElementId::from("item-1-label-tip")))
            .map(|text| text.text().to_owned())
            .collect();
        assert!(tip.visible(), "its tooltip shows");
        assert!(
            !painted.is_empty() && painted.iter().all(|text| *text == long),
            "its whole reference painted in it: {painted:?}"
        );
    });
    key(cx, "escape");
    cx.update(|window, _| assert!(window.try_find("item-1-label-tip").is_none(), "Escape hides it"));
}

#[gpui_kit::test]
fn enter_picks_a_command_and_the_next_enter_sends_it_with_what_follows(cx: &mut TestAppContext) {
    let (session, cx) = open(cx);
    cx.update(|_, cx| {
        let composer = session.read(cx).composer.clone();
        composer.update(cx, |state, cx| {
            state.set_commands(
                vec![gargouille_model::agent::Command {
                    name: "echo".into(),
                    description: "Say it again".into(),
                    input_hint: None,
                }],
                cx,
            );
        });
    });
    cx.simulate_input("/");
    cx.run_until_parked();
    // The keys come before the field's events are told: the second Enter sees the pick.
    cx.update(|window, cx| {
        window.dispatch_keystroke(gpui_kit::Keystroke::parse("enter").expect("a keystroke"), cx);
        window.dispatch_keystroke(gpui_kit::Keystroke::parse("h").expect("a keystroke"), cx);
        window.dispatch_keystroke(gpui_kit::Keystroke::parse("i").expect("a keystroke"), cx);
        window.dispatch_keystroke(gpui_kit::Keystroke::parse("enter").expect("a keystroke"), cx);
    });
    cx.run_until_parked();
    cx.read(|cx| {
        let sent: Vec<String> = session
            .read(cx)
            .events
            .iter()
            .filter_map(|event| match event {
                ComposerEvent::Send(prompt) => Some(prompt.text.clone()),
                _ => None,
            })
            .collect();
        assert_eq!(sent, ["/echo hi"], "picked, then sent with what follows");
    });
}

#[gpui_kit::test]
fn a_progress_that_can_be_stopped_offers_stop_and_tells_its_owner(cx: &mut TestAppContext) {
    let (session, cx) = open(cx);
    session.update(cx, |session, cx| {
        session.turn = Turn::Stoppable;
        cx.notify();
    });
    cx.run_until_parked();
    let stop = (ElementId::from("composer"), "stop");
    cx.update(|window, cx| {
        window.render_frame(cx);
        assert!(
            window.find((ElementId::from("composer"), "progress-spinner")).visible(),
            "it says what it does"
        );
        assert!(
            window.try_find((ElementId::from("composer"), "send")).is_none(),
            "Stop in Send's place"
        );
        assert_eq!(
            window.find(stop.clone()).label(),
            Some("Stop cloning"),
            "named by what it stops"
        );
    });
    // Enter in the field sends nothing and stops nothing.
    key(cx, "enter");
    cx.read(|cx| assert!(session.read(cx).events.is_empty(), "Enter does nothing"));
    // The keyboard reaches Stop and presses it: its owner is told.
    cx.update(|window, cx| window.focus_next(cx));
    cx.run_until_parked();
    cx.update(|window, cx| {
        window.render_frame(cx);
        assert_eq!(window.find(stop.clone()).focused(), Some(true), "Tab reaches Stop");
    });
    gargouille_ui::test_support::press(cx, "enter");
    cx.run_until_parked();
    cx.read(|cx| assert_eq!(session.read(cx).events, [ComposerEvent::Stop], "its owner told"));
    gargouille_ui::test_support::press(cx, "space");
    cx.run_until_parked();
    let at = cx.update(|window, _| window.find(stop.clone()).bounds().center());
    cx.simulate_click(at, gpui_kit::Modifiers::none());
    cx.run_until_parked();
    cx.read(|cx| {
        assert_eq!(
            session.read(cx).events,
            [ComposerEvent::Stop, ComposerEvent::Stop, ComposerEvent::Stop],
            "Space on it and a click tell it too"
        );
    });
    session.update(cx, |session, _| session.events.clear());
    // Escape in the field stops it too, as a turn.
    cx.update(|window, cx| {
        let input = session.read(cx).composer.read(cx).input().clone();
        input.update(cx, |input, cx| input.focus(window, cx));
    });
    cx.run_until_parked();
    key(cx, "escape");
    cx.read(|cx| assert_eq!(session.read(cx).events, [ComposerEvent::Stop], "Escape tells it too"));
}

/// Reads a bare `#<n>` in its home, as a source does.
struct ReadsBare;

impl gargouille_ui::live::ReferenceResolver for ReadsBare {
    fn find(
        &self,
        text: &str,
        home: Option<&gargouille_model::Container>,
    ) -> Vec<(std::ops::Range<usize>, gargouille_model::ItemKey)> {
        let (Some(home), Some(start)) = (home, text.find('#')) else {
            return Vec::new();
        };
        let digits = text[start + 1..].bytes().take_while(u8::is_ascii_digit).count();
        let end = start + 1 + digits;
        // A `#` alone, its number still being typed.
        let Ok(number) = text[start + 1..end].parse() else {
            return Vec::new();
        };
        vec![(
            start..end,
            gargouille_model::ItemKey::issue(&home.kind, &home.host, &home.path, number),
        )]
    }
}

/// A home known, or changed, after the composer is made (where its session runs) is the one bare
/// references are read in; without one they are words.
#[gpui_kit::test]
fn a_bare_reference_is_read_in_the_home_set_last(cx: &mut TestAppContext) {
    let (session, cx) = open(cx);
    cx.update(|_, cx| cx.set_global(gargouille_ui::live::References(Rc::new(ReadsBare))));
    let widget: gargouille_model::ItemKey = "github:github.com/acme/widget#12".parse().expect("a key");
    for (home, named) in [
        (None, Vec::new()),
        (Some((&widget).into()), vec![widget.clone()]),
        (None, Vec::new()),
    ] {
        session.update(cx, |session, cx| {
            session.events.clear();
            session.composer.update(cx, |composer, _| composer.set_home(home));
        });
        cx.simulate_input("Look at #12");
        key(cx, "enter");
        cx.read(|cx| {
            let ComposerEvent::Send(prompt) = &session.read(cx).events[0] else {
                panic!("a message");
            };
            assert_eq!(prompt.items, named);
        });
    }
}

/// Why the agent can't be written to, longer than its card is wide, and what fixes it.
const LONG_REASON: &str = "A sub-agent takes no messages of its own. Write to the session that started it.";

/// The composer of an agent that can't be written to, in a narrow column.
struct Unwritable {
    composer: Entity<ComposerState>,
}

impl Render for Unwritable {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        let composer = Composer::new("composer", &self.composer, "Message to Claude", "Send", "Stop").status(
            ComposerStatus::Unavailable {
                reason: LONG_REASON.into(),
                action: Some(Button::new("parent", "Open its parent").into_any_element()),
            },
        );
        div().size_full().child(
            div()
                .id("column")
                .test_support()
                .w(gargouille_ui::tokens::Width::Dock.rems())
                .child(composer),
        )
    }
}

#[gpui_kit::test]
fn a_long_reason_gives_way_to_what_fixes_it(cx: &mut TestAppContext) {
    cx.update(|cx| {
        gpui_kit::init(cx);
        gargouille_ui::theme::set_mode(ThemeMode::Light, cx);
    });
    let (_, cx) = cx.add_window_view(|window, cx| Unwritable {
        composer: cx.new(|cx| ComposerState::new("Ask Claude", window, cx)),
    });
    cx.update(|window, cx| {
        window.render_frame(cx);
        let column = window.find("column").bounds();
        let action = window.find("parent").bounds();
        let reason = window.find((ElementId::from("composer"), "reason"));
        assert!(
            action.right() < column.right(),
            "the button stays inside: {action:?} in {column:?}"
        );
        assert!(
            reason.bounds().right() <= action.left(),
            "the reason ends before it: {:?}, {action:?}",
            reason.bounds()
        );
    });
}

/// Reads each `#7` and `#8` of a text as an item.
struct ReadsSevenAndEight;

impl gargouille_ui::live::ReferenceResolver for ReadsSevenAndEight {
    fn find(
        &self,
        text: &str,
        _: Option<&gargouille_model::Container>,
    ) -> Vec<(std::ops::Range<usize>, gargouille_model::ItemKey)> {
        let mut found: Vec<_> = ["#7", "#8"]
            .into_iter()
            .flat_map(|reference| text.match_indices(reference))
            .map(|(at, reference)| {
                let key = format!("github:github.com/acme/widget{reference}");
                (at..at + reference.len(), key.parse().expect("an item"))
            })
            .collect();
        found.sort_by_key(|(range, _)| range.start);
        found
    }
}

/// A composer that reads references, with `text` pasted in it.
fn pasted<'a>(text: &str, cx: &'a mut TestAppContext) -> (Entity<Session>, &'a mut gpui_kit::VisualTestContext) {
    let (session, cx) = open(cx);
    cx.update(|_, cx| cx.set_global(gargouille_ui::live::References(Rc::new(ReadsSevenAndEight))));
    paste_text(text, cx);
    (session, cx)
}

fn paste_text(text: &str, cx: &mut gpui_kit::VisualTestContext) {
    cx.write_to_clipboard(ClipboardItem::new_string(text.to_owned()));
    cx.dispatch_action(Paste);
    cx.run_until_parked();
}

/// The texts of the field's items.
fn mentioned(session: &Entity<Session>, cx: &mut gpui_kit::VisualTestContext) -> Vec<String> {
    field(session, cx).1.into_iter().map(|(_, text)| text).collect()
}

#[gpui_kit::test]
fn the_caret_stays_after_a_paste_whose_references_become_items(cx: &mut TestAppContext) {
    let (session, cx) = pasted("close #7 and #8 as replaced", cx);
    assert_eq!(mentioned(&session, cx), ["#7", "#8"]);
    cx.simulate_input("!");
    cx.run_until_parked();
    assert_eq!(field(&session, cx).0, "close #7 and #8 as replaced!");
}

#[gpui_kit::test]
fn the_caret_stays_after_a_paste_in_the_middle_of_the_text(cx: &mut TestAppContext) {
    let (session, cx) = pasted("before after", cx);
    cx.update(|_, cx| {
        let input = session.read(cx).composer.read(cx).input().clone();
        input.update(cx, |input, cx| input.set_selected_range(7..7, cx));
    });
    paste_text("#7 and #8 then ", cx);
    assert_eq!(mentioned(&session, cx), ["#7", "#8"]);
    cx.simulate_input("x");
    cx.run_until_parked();
    assert_eq!(field(&session, cx).0, "before #7 and #8 then xafter");
}

#[gpui_kit::test]
fn a_reference_finished_around_the_caret_leaves_it_after_the_item(cx: &mut TestAppContext) {
    let (session, cx) = pasted("", cx);
    cx.update(|window, cx| {
        let input = session.read(cx).composer.read(cx).input().clone();
        input.update(cx, |input, cx| {
            input.set_value("see 7 now", window, cx);
            input.set_selected_range(4..4, cx);
        });
    });
    cx.simulate_input("#");
    cx.run_until_parked();
    assert_eq!(mentioned(&session, cx), ["#7"]);
    cx.simulate_input("x");
    cx.run_until_parked();
    assert_eq!(field(&session, cx).0, "see #7x now");
}

#[gpui_kit::test]
fn undo_takes_out_a_paste_whose_references_became_items(cx: &mut TestAppContext) {
    let (session, cx) = pasted("close #7 and #8 as replaced", cx);
    cx.dispatch_action(gpui_kit::component::input::Undo);
    cx.run_until_parked();
    assert_eq!(field(&session, cx), (String::new(), Vec::new()));
    cx.dispatch_action(gpui_kit::component::input::Redo);
    cx.run_until_parked();
    assert_eq!(field(&session, cx).0, "close #7 and #8 as replaced");
    assert_eq!(mentioned(&session, cx), ["#7", "#8"]);
}

/// Change 7 of acme/widget on the web.
const CHANGE_7: &str = "https://github.com/acme/widget/pull/7";

/// Finds the links to change 7, and reads the comment they point at.
struct ReadsLinks;

impl gargouille_ui::live::ReferenceResolver for ReadsLinks {
    fn find(
        &self,
        text: &str,
        _: Option<&gargouille_model::Container>,
    ) -> Vec<(std::ops::Range<usize>, gargouille_model::ItemKey)> {
        text.match_indices(CHANGE_7)
            .map(|(start, _)| {
                let end = text[start..].find(' ').map_or(text.len(), |end| start + end);
                (start..end, "github:github.com/acme/widget!7".parse().expect("a key"))
            })
            .collect()
    }

    fn link(&self, url: &str) -> Option<gargouille_ui::live::ShownLink> {
        let id = url.strip_prefix(CHANGE_7)?.strip_prefix("#issuecomment-")?;
        Some(gargouille_ui::live::ShownLink {
            link: gargouille_model::ItemLink {
                key: "github:github.com/acme/widget!7".parse().expect("a key"),
                target: Some(gargouille_model::LinkTarget::Comment(id.to_owned())),
                url: url.to_owned(),
            },
            words: Some(format!("(comment {id})").into()),
        })
    }
}

/// Knows change 7.
struct KnowsChange7(Entity<gargouille_ui::live::ItemSnapshot>);

impl gargouille_ui::live::ItemDirectory for KnowsChange7 {
    fn item(
        &self,
        _: &gargouille_model::ItemKey,
        _: &mut gpui_kit::App,
    ) -> Option<Entity<gargouille_ui::live::ItemSnapshot>> {
        Some(self.0.clone())
    }

    fn open(
        &self,
        _: &gargouille_model::ItemKey,
        _: Option<&gargouille_model::ItemLink>,
        _: &mut Window,
        _: &mut gpui_kit::App,
    ) {
    }

    fn menu(
        &self,
        _: &gargouille_model::ItemKey,
        _: Option<&gargouille_model::ItemLink>,
        _: &mut Window,
        _: &mut gpui_kit::App,
    ) -> gargouille_ui::Menu {
        gargouille_ui::Menu::new()
    }
}

/// The names of the items drawn in the field.
fn drawn_mentions(cx: &mut gpui_kit::VisualTestContext) -> Vec<String> {
    cx.update(|window, cx| {
        window.render_frame(cx);
        window
            .find_all_by_role(gpui_kit::Role::Label)
            .into_iter()
            .filter_map(|node| node.label().map(str::to_owned))
            .filter(|name| name.starts_with("acme/widget#7"))
            .collect()
    })
}

#[gpui_kit::test]
fn a_pasted_link_says_what_it_points_at_and_is_sent_as_it_was_pasted(cx: &mut TestAppContext) {
    let (session, cx) = open(cx);
    cx.update(|_, cx| {
        let item = cx.new(|_| gargouille_ui::live::ItemSnapshot {
            key: "github:github.com/acme/widget!7".parse().expect("a key"),
            item_type: gargouille_model::ItemType::PullRequest,
            state: gargouille_model::ItemState::Open,
            title: "Add a cache".into(),
            reference: "acme/widget#7".into(),
            state_label: "Open".into(),
            source: gargouille_ui::samples::GITHUB,
            words: None,
            detail: None,
            progress: None,
        });
        cx.set_global(gargouille_ui::live::Directory(Rc::new(KnowsChange7(item))));
        cx.set_global(gargouille_ui::live::References(Rc::new(ReadsLinks)));
    });
    let text = format!("{CHANGE_7}#issuecomment-1 as {CHANGE_7}#issuecomment-2 says, for {CHANGE_7} too");
    let names = [
        "acme/widget#7 (comment 1), Open, Add a cache",
        "acme/widget#7 (comment 2), Open, Add a cache",
        "acme/widget#7, Open, Add a cache",
    ];
    paste_text(&text, cx);
    assert_eq!(drawn_mentions(cx), names, "each says its own comment");

    cx.dispatch_action(gpui_kit::component::input::Undo);
    cx.run_until_parked();
    assert_eq!(field(&session, cx), (String::new(), Vec::new()), "undone");
    cx.dispatch_action(gpui_kit::component::input::Redo);
    cx.run_until_parked();
    assert_eq!(drawn_mentions(cx), names, "redone");

    // Refused, then written again: the same message.
    session.update(cx, |session, _| session.accepts = false);
    key(cx, "enter");
    let prompt = cx.read(|cx| {
        let Some(ComposerEvent::Send(prompt)) = session.read(cx).events.last() else {
            panic!("a message");
        };
        prompt.clone()
    });
    assert_eq!(prompt.text, text, "sent as pasted");
    let change: gargouille_model::ItemKey = "github:github.com/acme/widget!7".parse().expect("a key");
    assert_eq!(prompt.items, vec![change; 3], "its mentions are the item");
    cx.update(|window, cx| {
        let composer = session.read(cx).composer.clone();
        composer.update(cx, |composer, cx| {
            composer
                .input()
                .clone()
                .update(cx, |input, cx| input.set_value("", window, cx));
            composer.restore(&prompt, window, cx);
        });
    });
    cx.run_until_parked();
    assert_eq!(drawn_mentions(cx), names, "given back");
    assert_eq!(field(&session, cx).0, text);
}
