//! Tabs of a frame before this one (Gargouille closed, its window, or its engine restarted), kept
//! until they are looked at. Each knows only what it shows ([`Opened`]): it reads its name from
//! the lists the frame reads anyway, and its page is made, what it shows read, once it is the
//! active tab ([`Shell::wake`]). Making a page never starts an agent.
//!
//! A tab whose target is gone meanwhile (a session or a view deleted, an item's connection removed)
//! closes by itself, as soon as that is known.

use gargouille_engine::Engine;
use gargouille_model::ItemState;
use gargouille_model::agent::{SessionAbout, SessionKey, SessionSummary, Window as Entries};
use gargouille_ui::{IconName, ItemIcon, ItemMark, Tab};
use gpui_kit::prelude::*;
use gpui_kit::{App, Context, SharedString, Task, Window};

use super::{OpenTab, Shell, review_tab_name, with_status};
use crate::config::open_tabs::Opened;
use crate::pages::sessions::StartedSession;
use crate::state::session_title;

/// A tab not looked at yet.
pub(super) struct Waiting {
    pub(super) opened: Opened,
    /// For a session the list does not hold (a sub-agent's, or one deleted), what the store says.
    unlisted: Unlisted,
}

/// What the store says of a session the list does not hold.
enum Unlisted {
    NotAsked,
    Asking(#[expect(dead_code, reason = "held until it answers")] Task<()>),
    /// The session, `None` when it could not be read: its page says why, once made.
    Read(Option<Box<SessionSummary>>),
}

impl Waiting {
    pub(super) fn new(opened: Opened) -> Self {
        Self {
            opened,
            unlisted: Unlisted::NotAsked,
        }
    }

    /// The session, as the store said when the list does not hold it.
    fn unlisted(&self) -> Option<&SessionSummary> {
        match &self.unlisted {
            Unlisted::Read(summary) => summary.as_deref(),
            Unlisted::NotAsked | Unlisted::Asking(_) => None,
        }
    }
}

impl Shell {
    /// What the lists say now of the tabs waiting: those whose target is gone close, the sessions
    /// not listed are asked for, and the active one is made if it could not be before.
    pub(super) fn settle_waiting(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let gone: Vec<usize> = self
            .waiting()
            .filter(|(_, waiting)| self.is_gone(&waiting.opened, cx))
            .map(|(index, _)| index)
            .collect();
        self.close_with(window, cx, |tabs| {
            gone.into_iter().rev().filter_map(|index| tabs.close(index)).count() > 0
        });
        self.ask_unlisted(window, cx);
        self.wake(window, cx);
    }

    /// The tabs waiting, each with its place.
    fn waiting(&self) -> impl Iterator<Item = (usize, &Waiting)> {
        self.tabs.iter().enumerate().filter_map(|(index, tab)| match tab {
            OpenTab::Waiting(waiting) => Some((index, waiting)),
            _ => None,
        })
    }

    /// Whether what `opened` shows is known to be gone; a list not read yet does not say.
    fn is_gone(&self, opened: &Opened, cx: &App) -> bool {
        let bridge = self.bridge.read(cx);
        match opened {
            Opened::Item(key) | Opened::Review(key) => !bridge.engine().has_connection_for(key),
            Opened::View(id) => {
                let views = bridge.views().read(cx);
                views.loaded() && views.get(id).is_none()
            }
            // Its answer closes it: the list does not hold every session.
            Opened::Session(_) => false,
        }
    }

    /// Asks the store for the sessions waiting that the list, once read, does not hold: a
    /// sub-agent's is there, one deleted is not and its tab closes.
    fn ask_unlisted(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let bridge = self.bridge.read(cx);
        let (engine, list) = (std::sync::Arc::clone(bridge.engine()), bridge.sessions().clone());
        if !list.read(cx).loaded() {
            return;
        }
        for tab in self.tabs.iter_mut() {
            let OpenTab::Waiting(waiting) = tab else { continue };
            let Opened::Session(key) = waiting.opened else {
                continue;
            };
            if !matches!(waiting.unlisted, Unlisted::NotAsked) || list.read(cx).summary(key).is_some() {
                continue;
            }
            // The task holds the answer, never the engine: a restart waits for no read.
            let read = engine.session_window(key, Entries::Last(0));
            waiting.unlisted = Unlisted::Asking(cx.spawn_in(window, async move |shell, cx| {
                let read = read.await;
                let _ = shell.update_in(cx, |shell, window, cx| {
                    let summary = match read {
                        Ok(Some(transcript)) => Some(Box::new(transcript.summary)),
                        Ok(None) => {
                            shell.close_waiting(&Opened::Session(key), window, cx);
                            return;
                        }
                        Err(error) => {
                            tracing::warn!(session = %key, "cannot read the session of a tab: {error}");
                            None
                        }
                    };
                    for tab in shell.tabs.iter_mut() {
                        if let OpenTab::Waiting(waiting) = tab
                            && waiting.opened == Opened::Session(key)
                        {
                            waiting.unlisted = Unlisted::Read(summary);
                            break;
                        }
                    }
                    shell.wake(window, cx);
                    cx.notify();
                });
            }));
        }
    }

    /// Closes the tab waiting to show `opened`.
    fn close_waiting(&mut self, opened: &Opened, window: &mut Window, cx: &mut Context<Self>) {
        self.close_with(window, cx, |tabs| {
            tabs.find(|tab| matches!(tab, OpenTab::Waiting(waiting) if waiting.opened == *opened))
                .is_some_and(|index| tabs.close(index).is_some())
        });
    }

    /// Makes the page of the active tab when it waits, in its place: at once, or as soon as the
    /// list naming what it shows is read.
    pub(super) fn wake(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(OpenTab::Waiting(waiting)) = self.tabs.active() else {
            return;
        };
        match waiting.opened.clone() {
            Opened::Item(key) => self.load_item(key, window, cx),
            Opened::Review(key) => self.load_review(key, window, cx),
            Opened::View(id) => self.load_view(id, window, cx),
            Opened::Session(key) => {
                // An item's tab came to show it: once is enough.
                if let Some(shown) = self.tabs.find(|tab| tab.session() == Some(key)) {
                    self.activate(shown, window, cx);
                    self.close_waiting(&Opened::Session(key), window, cx);
                    return;
                }
                let known = match &waiting.unlisted {
                    // Listed, its model knows it; the list not read yet, it will say.
                    Unlisted::NotAsked => {
                        if self.bridge.read(cx).sessions().read(cx).summary(key).is_none() {
                            return;
                        }
                        None
                    }
                    Unlisted::Asking(_) => return,
                    Unlisted::Read(summary) => summary.as_ref().map(|summary| StartedSession {
                        key,
                        agent: self.agent_named(&summary.agent, cx),
                        about: summary.about.as_ref().map(|SessionAbout::Item(item)| item.clone()),
                    }),
                };
                self.load_session(key, known, window, cx);
            }
        }
    }

    /// The tab of `waiting`, as it will be once made: its name, its mark, what its agent does.
    pub(super) fn waiting_tab(&self, waiting: &Waiting, cx: &App) -> (SharedString, Tab) {
        let bridge = self.bridge.read(cx);
        let engine = bridge.engine();
        match &waiting.opened {
            Opened::Item(key) => {
                let reference: SharedString = engine.reference(key).into();
                let session = bridge.sessions().read(cx).latest_about(key);
                let (name, about) = match session {
                    Some(session) => (self.session_name(engine, session, None, cx), Some(reference)),
                    None => (reference, None),
                };
                let (item_type, state) = self
                    .listed(key, cx)
                    .unwrap_or_else(|| (key.item_type(), ItemState::Unknown));
                let source = self.source(key);
                let tab = Tab::new(name.clone()).leading(move |_, _| match source {
                    Some(source) => ItemMark::new(item_type, state, source).into_any_element(),
                    None => ItemIcon::new(item_type, state).into_any_element(),
                });
                (name, self.with_listed_status(tab, about, session, cx))
            }
            Opened::Session(key) => {
                let name = self.session_name(engine, *key, waiting.unlisted(), cx);
                let about = bridge
                    .sessions()
                    .read(cx)
                    .summary(*key)
                    .or(waiting.unlisted())
                    .and_then(|summary| summary.about.as_ref())
                    .map(|SessionAbout::Item(item)| engine.reference(item).into());
                let tab = Tab::new(name.clone()).icon(IconName::Bot);
                (name, self.with_listed_status(tab, about, Some(*key), cx))
            }
            Opened::View(id) => {
                let name = self.view_name(id, cx);
                (name.clone(), Tab::new(name).icon(self.view_icon(id, cx)))
            }
            Opened::Review(key) => {
                let name = review_tab_name(engine, key);
                (name.clone(), Tab::new(name).icon(IconName::FileDiff))
            }
        }
    }

    /// What session `key` is called, as listed, else as the store said (`unlisted`).
    fn session_name(
        &self,
        engine: &Engine,
        key: SessionKey,
        unlisted: Option<&SessionSummary>,
        cx: &App,
    ) -> SharedString {
        let sessions = self.bridge.read(cx).sessions().read(cx);
        sessions.summary(key).or(unlisted).map_or_else(
            || {
                rust_i18n::t!("session.title.untitled", number = key.0)
                    .into_owned()
                    .into()
            },
            |summary| session_title(engine, summary).into(),
        )
    }

    /// `tab` with what it is `about` and what the agent of `session` does, as the list says: the
    /// agents may still run when only the window was closed.
    fn with_listed_status(&self, tab: Tab, about: Option<SharedString>, session: Option<SessionKey>, cx: &App) -> Tab {
        let sessions = self.bridge.read(cx).sessions().read(cx);
        let status = session.and_then(|session| {
            let row = sessions.rows().iter().find(|row| row.key == session)?;
            crate::pages::sessions::listed_tab_status(row, sessions.summary(session)?)
        });
        with_status(tab, about, status)
    }
}
