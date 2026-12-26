//! What the agents say as they work: what each session is doing, what it asks the user.

use std::collections::{HashMap, HashSet};
use std::sync::Arc;

use gargouille_engine::{Engine, RecvError, TryRecvError};
use gargouille_model::agent::{RequestId, SessionKey, SessionState, Update, Window};
use gpui_kit::{Context, Task, WeakEntity};

use super::super::TRANSCRIPT_PAGE;
use super::{Ask, Bridge, Interrupt};

impl Bridge {
    /// A request opened (told, once) or closed.
    fn apply_request(&mut self, request: Request, cx: &mut Context<Self>) {
        match request {
            Request::Asked(interrupt) => {
                if let Interrupt::Asks { session, request, .. } = &interrupt
                    && self.asking.insert(*request, *session).is_none()
                {
                    cx.emit(interrupt);
                    cx.notify();
                }
            }
            Request::Closed(request) => {
                if self.asking.remove(&request).is_some() {
                    cx.notify();
                }
            }
            Request::Over(over) => self.forget_asking(|session| session == over, cx),
        }
    }

    /// Forgets the requests of the sessions `of` holds.
    fn forget_asking(&mut self, of: impl Fn(SessionKey) -> bool, cx: &mut Context<Self>) {
        let before = self.asking.len();
        self.asking.retain(|_, session| !of(*session));
        if self.asking.len() != before {
            cx.notify();
        }
    }

    /// What `session`'s agent says it is doing now.
    fn set_state(&mut self, session: SessionKey, state: SessionState, cx: &mut Context<Self>) {
        self.states.insert(session, state.clone());
        if let Some(model) = self.open_sessions.get(&session).and_then(WeakEntity::upgrade) {
            model.update(cx, |model, cx| model.set_state(Some(state), cx));
        }
    }
}

/// A request of an agent's opened or closed, in the order the agents told.
enum Request {
    Asked(Interrupt),
    Closed(RequestId),
    /// The session's turn ended: nothing of it waits any more.
    Over(SessionKey),
}

impl Request {
    /// The request `update` of `session` opens or closes, if it is one.
    fn of(session: SessionKey, update: &Update) -> Option<Self> {
        let asked = |request, ask, what: Option<&str>| {
            Self::Asked(Interrupt::Asks {
                session,
                request,
                ask,
                what: what.unwrap_or_default().to_owned().into(),
            })
        };
        Some(match update {
            Update::PermissionRequested(request) => {
                let what = request
                    .title
                    .as_deref()
                    .or_else(|| request.tool_call.as_ref().and_then(|call| call.title.as_deref()))
                    .or_else(|| request.command.as_ref().map(|command| command.command.as_str()));
                asked(request.id, Ask::Permission, what)
            }
            Update::QuestionAsked(question) => asked(question.id, Ask::Question, Some(&question.message)),
            Update::RequestClosed { id, .. } => Self::Closed(*id),
            _ => return None,
        })
    }
}

/// Follows what the agents say they are doing: the sessions' rows and open sessions show it.
/// When some of what they said was missed, what the sessions said to run or wait is read again.
/// What they ask the user in a session is told once per request, and counted until closed.
pub(super) fn follow_agent_events(engine: &Engine, cx: &mut Context<Bridge>) -> Task<()> {
    let mut events = engine.agent_events();
    cx.spawn(async move |bridge, cx| {
        loop {
            let mut states = Vec::new();
            let mut requests = Vec::new();
            let mut take = |event: gargouille_model::agent::SessionEvent| {
                let Some(session) = event.session else { return };
                if let Update::State(state) = &*event.update {
                    if matches!(state, SessionState::Idle { .. }) {
                        requests.push(Request::Over(session));
                    }
                    states.push((session, state.clone()));
                } else if let Some(request) = Request::of(session, &event.update) {
                    requests.push(request);
                }
            };
            let mut missed = false;
            match events.recv().await {
                Ok(event) => take(event),
                Err(RecvError::Lagged(_)) => missed = true,
                Err(RecvError::Closed) => return,
            }
            // What arrived meanwhile is applied together.
            loop {
                match events.try_recv() {
                    Ok(event) => take(event),
                    Err(TryRecvError::Lagged(_)) => missed = true,
                    Err(_) => break,
                }
            }
            if states.is_empty() && requests.is_empty() && !missed {
                continue;
            }
            let applied = bridge.update(cx, |bridge, cx| {
                for request in requests {
                    bridge.apply_request(request, cx);
                }
                let told: HashSet<SessionKey> = states.iter().map(|(session, _)| *session).collect();
                for (session, state) in states {
                    bridge.set_state(session, state, cx);
                }
                let states = &bridge.states;
                bridge.sessions.update(cx, |list, cx| list.states_changed(states, cx));
                // A turn's end may be among what was missed: the sessions still said to run or
                // wait, and told nothing since, are read again.
                let stale: Vec<(SessionKey, SessionState)> = if missed {
                    bridge
                        .states
                        .iter()
                        .filter(|(session, state)| {
                            !told.contains(session)
                                && matches!(state, SessionState::Running | SessionState::RequiresAction)
                        })
                        .map(|(session, state)| (*session, state.clone()))
                        .collect()
                } else {
                    Vec::new()
                };
                // Their closing may be among what was missed too: every session's requests still
                // counted are read again, whatever it told since.
                let asked: HashMap<SessionKey, Vec<RequestId>> = if missed {
                    bridge
                        .asking
                        .iter()
                        .fold(HashMap::new(), |mut asked, (request, session)| {
                            asked.entry(*session).or_insert_with(Vec::new).push(*request);
                            asked
                        })
                } else {
                    HashMap::new()
                };
                (stale, asked, Arc::clone(&bridge.engine))
            });
            let Ok((stale, asked, engine)) = applied else { return };
            for (session, was) in stale {
                let Ok(read) = bridge.update(cx, |_, cx| resync_state(&engine, session, was, cx)) else {
                    return;
                };
                read.await;
            }
            for (session, requests) in asked {
                let Ok(read) = bridge.update(cx, |_, cx| resync_asking(&engine, session, requests, cx)) else {
                    return;
                };
                read.await;
            }
        }
    })
}

/// Reads again what session `session`, said to be `was`, is doing, after its events were missed:
/// its transcript says whether it waits for the user; otherwise what it does is not known (a turn
/// that still runs says so with its next event). Nothing changes when the session told something
/// meanwhile.
fn resync_state(engine: &Engine, session: SessionKey, was: SessionState, cx: &mut Context<Bridge>) -> Task<()> {
    let read = engine.session_window(session, Window::Last(TRANSCRIPT_PAGE));
    cx.spawn(async move |bridge, cx| {
        let Ok(Some(transcript)) = read.await else { return };
        let waits = transcript.entries.iter().any(|entry| {
            matches!(
                entry.entry,
                gargouille_model::agent::Entry::Permission {
                    answer: None,
                    closed: None,
                    ..
                } | gargouille_model::agent::Entry::Question {
                    answer: None,
                    closed: None,
                    ..
                }
            )
        });
        let state = if waits {
            SessionState::RequiresAction
        } else {
            SessionState::Unknown
        };
        let _ = bridge.update(cx, |bridge, cx| {
            if bridge.states.get(&session) == Some(&was) {
                if !waits {
                    // What it asked was closed meanwhile, unseen.
                    bridge.forget_asking(|asking| asking == session, cx);
                }
                bridge.set_state(session, state, cx);
                let states = &bridge.states;
                bridge.sessions.update(cx, |list, cx| list.states_changed(states, cx));
            }
        });
    })
}

/// Reads again what session `session` asked (`requests`, counted when its events were missed):
/// those its transcript says are answered or closed are no longer counted. One it does not show
/// so (not written yet, or out of the page read) stays, until it closes or its turn ends.
fn resync_asking(engine: &Engine, session: SessionKey, requests: Vec<RequestId>, cx: &mut Context<Bridge>) -> Task<()> {
    use gargouille_model::agent::Entry;

    let read = engine.session_window(session, Window::Last(TRANSCRIPT_PAGE));
    cx.spawn(async move |bridge, cx| {
        let Ok(Some(transcript)) = read.await else { return };
        let over: HashSet<RequestId> = transcript
            .entries
            .iter()
            .filter_map(|entry| match &entry.entry {
                Entry::Permission {
                    request,
                    answer,
                    closed,
                    ..
                } if answer.is_some() || closed.is_some() => Some(request.id),
                Entry::Question {
                    question,
                    answer,
                    closed,
                } if answer.is_some() || closed.is_some() => Some(question.id),
                _ => None,
            })
            .collect();
        let _ = bridge.update(cx, |bridge, cx| {
            for request in requests.into_iter().filter(|request| over.contains(request)) {
                bridge.apply_request(Request::Closed(request), cx);
            }
        });
    })
}
