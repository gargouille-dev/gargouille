//! The rounds: the changes the engine published, read together off the main thread, applied in one
//! update.

use std::collections::HashSet;
use std::sync::Arc;

use futures::StreamExt as _;
use futures::channel::mpsc;
use futures::future::Either;
use gargouille_engine::{
    Change, Changed, Engine, InboxList, InboxQuery, RecvError, Round, RoundQuery, SessionWindow, TryRecvError, ViewId,
    ViewInfo, ViewRow,
};
use gargouille_model::Revision;
use gargouille_model::agent::SessionKey;
use gpui_kit::{App, Context, SharedString, Task, WeakEntity};

use super::super::LiveQuery;
use super::changes::{
    OpenSession, SessionRead, fetched_reads, items_outside, open_item_reads, session_reads, stack_reads,
    subagent_reads, touches_inbox, touches_references, touches_views_any,
};
use super::{Bridge, ConnectionsChanged};

/// Applies the engine's changes, a batch at a time; reads the window of a session opened
/// (`woken`) in the same task, so that no change is applied before it, nor missed.
pub(super) fn follow_changes(
    engine: Arc<Engine>,
    mut woken: mpsc::UnboundedReceiver<()>,
    cx: &mut Context<Bridge>,
) -> Task<()> {
    let mut changes = engine.changes();
    cx.spawn(async move |bridge, cx| {
        // The first round reads everything: the lists start empty.
        let mut everything = true;
        let mut first_round = true;
        loop {
            let mut touched: Vec<Change> = Vec::new();
            if !everything {
                let next = {
                    let recv = std::pin::pin!(changes.recv());
                    let wake = woken.next();
                    match futures::future::select(recv, wake).await {
                        Either::Left((received, _)) => Either::Left(received),
                        Either::Right((opened, _)) => Either::Right(opened),
                    }
                };
                match next {
                    Either::Left(Ok(commit)) => touched.extend(commit.changes),
                    // Some were missed: read everything again.
                    Either::Left(Err(RecvError::Lagged(_))) => everything = true,
                    Either::Left(Err(RecvError::Closed)) | Either::Right(None) => return,
                    // A session was opened: its window is read below.
                    Either::Right(Some(())) => {}
                }
            }
            while woken.try_recv().is_ok() {}
            // Who waits for what was published before they asked: taken before the batch is
            // drained, so it holds their changes; one who asks later woke the next round.
            let Ok(settling) = bridge.update(cx, |bridge, _| std::mem::take(&mut bridge.settling)) else {
                return;
            };
            // Everything that arrived meanwhile is the same batch.
            everything |= drain(|| changes.try_recv(), &mut touched);
            let Ok((query, open, open_views, searches, (open_sessions, parents), (fetched_keys, stack_keys))) = bridge
                .read_with(cx, |bridge, cx| {
                    (
                        bridge.inbox.read(cx).query().clone(),
                        bridge.items.keys().cloned().collect::<Vec<_>>(),
                        bridge.open_views.keys().cloned().collect::<Vec<_>>(),
                        bridge.open_searches(cx),
                        bridge.open_for_round(cx),
                        (bridge.live.fetched_keys(), bridge.live.stack_keys()),
                    )
                })
            else {
                return;
            };
            let inbox_touched = everything || touched.iter().any(|change| touches_inbox(change.entity));
            let views_touched = everything || touches_views_any(&touched);
            let sessions_touched = everything || touched.iter().any(|change| change.entity == Changed::Session);
            let windows = session_reads(&open_sessions, &touched, everything);
            let searches = if inbox_touched { searches } else { Vec::new() };
            // One read of the store: what the round applies is of one state of it (#675). Read
            // with whether a model briefs the items (`providers.toml` read anew): sorted by the
            // agent once one does.
            let asked = RoundQuery {
                inbox: inbox_touched.then_some(query),
                searches: searches.iter().map(|(_, query)| query.clone()).collect(),
                views: views_touched,
                view_rows: if views_touched { open_views } else { Vec::new() },
                stored_items: fetched_reads(&touched, fetched_keys, everything),
                stacks: stack_reads(&touched, stack_keys, everything),
                reference_context: everything || touched.iter().any(|change| touches_references(change.entity)),
                items: open_item_reads(open, &touched, everything),
                sessions: sessions_touched,
                // Which of them are applied depends on the list read with them: see below.
                subagents: parents
                    .iter()
                    .filter(|(_, due)| *due || everything || sessions_touched)
                    .map(|(key, _)| *key)
                    .collect(),
                windows: windows.iter().map(|(key, read)| (*key, read.window())).collect(),
                // The palette reads its own (#689).
                palette: None,
            };
            let round = engine.round(asked.clone()).await;
            let agents = read_agents(&engine, first_round || everything, &touched).await;
            let missed = everything;
            // A round that could not read the store applied nothing of the changes it took: the
            // next one reads everything again.
            everything = round.is_err();
            first_round = false;
            let applied = bridge.update(cx, |bridge, cx| {
                bridge.apply_agents(agents, cx);
                match round {
                    Ok(round) => bridge.apply_round(round, searches, windows, (&parents, &touched, missed), cx),
                    Err(error) => bridge.apply_failed_round(&asked, &error.to_string(), cx),
                }
                bridge.refresh_git(&touched, missed, cx);
                bridge.refresh_reviews(&touched, missed, cx);
                bridge.refresh_repository_choices(&touched, missed, cx);
                if missed || touched.iter().any(|change| change.entity == Changed::Connections) {
                    bridge.connections_changed(cx);
                }
            });
            if applied.is_err() {
                return;
            }
            for settled in settling {
                let _ = settled.send(());
            }
        }
    })
}

/// Adds the changes waiting (each taken by `next`) to `touched`; whether some were missed.
fn drain(mut next: impl FnMut() -> Result<gargouille_engine::Commit, TryRecvError>, touched: &mut Vec<Change>) -> bool {
    let mut missed = false;
    loop {
        match next() {
            Ok(commit) => touched.extend(commit.changes),
            Err(TryRecvError::Lagged(_)) => missed = true,
            Err(_) => return missed,
        }
    }
}

/// The agents, read again when `agents.toml` changed (a session starts with what it says), or
/// when `always`.
async fn read_agents(
    engine: &Engine,
    always: bool,
    touched: &[Change],
) -> Option<gargouille_engine::Result<Vec<gargouille_model::agent::ConfiguredAgent>>> {
    if always || touched.iter().any(|change| change.entity == Changed::Agents) {
        Some(engine.agents().await)
    } else {
        None
    }
}

impl Bridge {
    /// Applies what a round read, all of it of one state of the store, in this one update: the
    /// lists and the items they show agree (#675). `searches` are those it read, in its order;
    /// `windows` how each window it read was asked; the sub-agents it read are applied as
    /// [`subagent_reads`] says of the list read with them (`changes`: the open parents, the
    /// round's changes, whether some were missed).
    fn apply_round(
        &mut self,
        round: Round,
        searches: Vec<(WeakEntity<LiveQuery>, InboxQuery)>,
        windows: Vec<(SessionKey, SessionRead)>,
        changes: (&[(SessionKey, bool)], &[Change], bool),
        cx: &mut Context<Self>,
    ) {
        let Round {
            revision,
            inbox,
            searches: found,
            views,
            view_rows,
            stored_items,
            stacks,
            reference_context,
            items,
            sessions,
            subagents,
            windows: read,
            // Never asked (see `follow_changes`).
            palette: _,
        } = round;
        // At `debug`: how long the batch held the main thread, and how much it applied.
        let span = tracing::debug_span!(
            "bridge.apply",
            revision = revision.0,
            changes = changes.1.len(),
            inbox_rows = inbox.as_ref().map_or(0, |inbox| inbox.rows.len()),
            view_rows = view_rows
                .iter()
                .map(|(_, rows)| rows.as_ref().map_or(0, Vec::len))
                .sum::<usize>(),
            items = items.len(),
        );
        let _in = span.enter();
        let fetched = match stored_items {
            Ok(stored) => items_outside(stored, inbox.as_ref()),
            Err(error) => {
                tracing::warn!("cannot read the items read by their key: {error}");
                Vec::new()
            }
        };
        match stacks {
            Ok(stacks) => {
                if self.live.set_stacks(stacks, cx) {
                    // Drawn wherever a change of theirs is.
                    cx.refresh_windows();
                }
            }
            Err(error) => tracing::warn!("cannot read what the stacks hold: {error}"),
        }
        self.apply_inbox(revision, inbox, &fetched, reference_context, cx);
        self.apply_views(revision, views, view_rows, cx);
        for ((search, _), list) in searches.into_iter().zip(found) {
            let _ = search.update(cx, |search, cx| search.apply(&self.engine, revision, &list, cx));
        }
        for (key, view) in items {
            if let Some(model) = self.items.get(&key).and_then(WeakEntity::upgrade) {
                model.update(cx, |model, cx| model.apply(revision, view, cx));
            }
        }
        let (parents, touched, missed) = changes;
        let top: Option<HashSet<String>> = match &sessions {
            Some(Ok(summaries)) => Some(summaries.iter().map(|summary| summary.key.0.to_string()).collect()),
            _ => None,
        };
        let applied = subagent_reads(parents, touched, top.as_ref(), missed);
        match sessions {
            Some(Ok(summaries)) => self.apply_session_list(summaries, cx),
            Some(Err(error)) => tracing::warn!("cannot read the sessions: {error}"),
            None => {}
        }
        self.apply_windows(windows.into_iter().map(|(_, how)| how).zip(read).collect(), cx);
        self.apply_subagents(
            subagents
                .into_iter()
                .filter(|(parent, _)| applied.contains(parent))
                .collect(),
            cx,
        );
    }

    /// A round could not read the store at all (`error`): what it read for says so, an item, a
    /// view, a session's window; the lists keep what they show until the next round, which reads
    /// everything again. A part that fails alone is applied to its own model ([`apply_round`]).
    ///
    /// [`apply_round`]: Self::apply_round
    fn apply_failed_round(&mut self, asked: &RoundQuery, error: &str, cx: &mut Context<Self>) {
        tracing::warn!("cannot read what changed: {error}");
        let error = SharedString::from(error.to_owned());
        for key in &asked.items {
            if let Some(model) = self.items.get(key).and_then(WeakEntity::upgrade) {
                model.update(cx, |model, cx| model.set_error(Some(error.clone()), cx));
            }
        }
        for id in &asked.view_rows {
            if let Some(model) = self.open_views.get(id).and_then(WeakEntity::upgrade) {
                model.update(cx, |model, cx| model.set_error(error.clone(), cx));
            }
        }
        for (key, _) in &asked.windows {
            if let Some(model) = self.open_sessions.get(key).and_then(WeakEntity::upgrade) {
                model.update(cx, |model, cx| model.read_failed(error.clone(), cx));
            }
        }
    }

    /// Applies the inbox's rows and the reference context a round read: the list, and in the
    /// same update the items shown live; texts are marked again when what finds references
    /// changed.
    fn apply_inbox(
        &mut self,
        at: Revision,
        rows: Option<InboxList>,
        fetched: &[gargouille_model::Item],
        context: Option<gargouille_engine::ReferenceContext>,
        cx: &mut Context<Self>,
    ) {
        let mut references = false;
        if let Some(list) = rows {
            references |= self.inbox.update(cx, |inbox, cx| {
                inbox.apply_inbox(&self.engine, at, &list, &self.live, cx)
            });
        }
        // Items read by their key, after the rows: an item the inbox holds shows its row.
        references |= self.live.set_fetched(fetched, cx);
        if let Some(context) = context {
            references |= self.live.set_context(context);
        }
        if references {
            self.live.bump();
            // Texts are marked again, and items learned show, wherever they are drawn.
            cx.refresh_windows();
        }
    }

    /// Applies the views' list and the open views' items a round read, in the update the inbox's
    /// rows change in.
    fn apply_views(
        &mut self,
        at: Revision,
        views: Option<gargouille_engine::Result<Vec<ViewInfo>>>,
        rows: Vec<(ViewId, gargouille_engine::Result<Vec<ViewRow>>)>,
        cx: &mut Context<Self>,
    ) {
        match views {
            Some(Ok(views)) => self.views.update(cx, |list, cx| list.set(views, cx)),
            Some(Err(error)) => tracing::warn!("cannot read the views: {error}"),
            None => {}
        }
        for (id, read) in rows {
            let Some(model) = self.open_views.get(&id).and_then(WeakEntity::upgrade) else {
                continue;
            };
            let engine = Arc::clone(&self.engine);
            model.update(cx, |model, cx| model.apply(&engine, at, read, cx));
        }
    }

    /// The searches still held, with what each keeps.
    fn open_searches(&self, cx: &App) -> Vec<(WeakEntity<LiveQuery>, InboxQuery)> {
        self.searches
            .iter()
            .filter_map(|weak| Some((weak.clone(), weak.upgrade()?.read(cx).query().clone())))
            .collect()
    }

    /// The open sessions, as a round reads them, and the sessions whose sub-agents it may read
    /// (each with whether its first read is due): the top level's own, a sub-agent's parent's.
    fn open_for_round(&self, cx: &App) -> (Vec<OpenSession>, Vec<(SessionKey, bool)>) {
        let mut parents: Vec<(SessionKey, bool)> = Vec::new();
        let open = self
            .open_sessions
            .iter()
            .filter_map(|(key, model)| {
                let model = model.upgrade()?;
                let model = model.read(cx);
                let due = self.unread_windows.contains(key);
                // A sub-agent's list is its parent's: it is read with it.
                let parent = model.summary().and_then(|summary| summary.parent).unwrap_or(*key);
                match parents.iter_mut().find(|(known, _)| *known == parent) {
                    Some((_, known_due)) => *known_due |= due,
                    None => parents.push((parent, due)),
                }
                Some((*key, due, model.loaded(), model.first_seq()))
            })
            .collect();
        (open, parents)
    }

    /// Applies the agents a round read (`agents.toml`, read beside the store).
    fn apply_agents(
        &mut self,
        agents: Option<gargouille_engine::Result<Vec<gargouille_model::agent::ConfiguredAgent>>>,
        cx: &mut Context<Self>,
    ) {
        let states = &self.states;
        match agents {
            Some(Ok(agents)) => self.sessions.update(cx, |list, cx| list.set_agents(agents, states, cx)),
            Some(Err(error)) => tracing::warn!("cannot read the agents: {error}"),
            None => {}
        }
    }

    /// Applies the sessions' list a round read: each open session of the top level its row.
    fn apply_session_list(&mut self, summaries: Vec<gargouille_model::agent::SessionSummary>, cx: &mut Context<Self>) {
        for (key, model) in &self.open_sessions {
            let Some(model) = model.upgrade() else { continue };
            // A sub-agent is not in the list: its parent's sub-agents say what it is.
            if model.read(cx).is_subagent() {
                continue;
            }
            let summary = summaries.iter().find(|summary| summary.key == *key);
            model.update(cx, |model, cx| model.set_summary(summary, cx));
        }
        let states = &self.states;
        self.sessions.update(cx, |list, cx| list.set(summaries, states, cx));
    }

    /// Applies the open sessions' windows a round read, each as it was asked (`SessionRead`).
    fn apply_windows(&mut self, windows: Vec<(SessionRead, SessionWindow)>, cx: &mut Context<Self>) {
        for (read, window) in windows {
            let SessionWindow {
                key,
                window,
                transcript,
                background,
                home,
            } = window;
            let Some(model) = self.open_sessions.get(&key).and_then(WeakEntity::upgrade) else {
                continue;
            };
            let loaded = model.update(cx, |model, cx| {
                model.read(window);
                match home {
                    Ok(home) => model.set_home(home, cx),
                    Err(error) => tracing::warn!("cannot read where {key}'s references are: {error}"),
                }
                match read {
                    SessionRead::Last => model.apply_last(transcript, cx),
                    SessionRead::From(seq) => model.apply_from(seq, transcript, cx),
                    SessionRead::Head => model.apply_head(transcript, cx),
                }
                match background {
                    Some(Ok(entries)) => model.set_background(entries, cx),
                    Some(Err(error)) => tracing::warn!("cannot read {key}'s background work: {error}"),
                    None => {}
                }
                model.loaded()
            });
            // Its git state is read with its first read.
            if loaded && self.unread_windows.remove(&key) {
                model.update(cx, |model, cx| model.refresh_git(true, cx));
            }
        }
    }

    /// Applies the sub-agents a round read: each parent open shows its own, each sub-agent open
    /// what its parent says of it (gone from its parent's: deleted).
    fn apply_subagents(
        &mut self,
        reads: Vec<(
            SessionKey,
            gargouille_engine::Result<Vec<gargouille_model::agent::SubagentProgress>>,
        )>,
        cx: &mut Context<Self>,
    ) {
        for (parent, read) in reads {
            let children = match read {
                Ok(children) => children,
                Err(error) => {
                    tracing::warn!("cannot read the sub-agents of {parent}: {error}");
                    continue;
                }
            };
            for (key, model) in &self.open_sessions {
                let Some(model) = model.upgrade() else { continue };
                let of_parent = model.read(cx).summary().and_then(|summary| summary.parent) == Some(parent);
                if of_parent {
                    let summary = children
                        .iter()
                        .map(|child| &child.summary)
                        .find(|child| child.key == *key);
                    model.update(cx, |model, cx| model.set_summary(summary, cx));
                }
            }
            if let Some(model) = self.open_sessions.get(&parent).and_then(WeakEntity::upgrade) {
                model.update(cx, |model, cx| model.set_subagents(children, cx));
            }
        }
    }

    /// The open sessions whose row changed (a link offered, linked or dismissed) read their links
    /// again; those with a new snapshot their snapshots too; every one all of it when changes were
    /// missed. Not before its first read, which reads all of it.
    fn refresh_git(&mut self, touched: &[Change], missed: bool, cx: &mut Context<Self>) {
        for (key, model) in &self.open_sessions {
            let name = key.0.to_string();
            let of = |entity: Changed| {
                touched
                    .iter()
                    .any(|change| change.entity == entity && change.key == name)
            };
            let snapshots = missed || of(Changed::Snapshot);
            if (snapshots || of(Changed::Session))
                && !self.unread_windows.contains(key)
                && let Some(model) = model.upgrade()
            {
                model.update(cx, |model, cx| model.refresh_git(snapshots, cx));
            }
        }
    }

    /// The connections changed, or one was tried: what could not be had through them is asked for
    /// again, the items named that nobody held, the open ones whose details could not be read and the
    /// reviews whose changes could not.
    fn connections_changed(&mut self, cx: &mut Context<Self>) {
        self.connections += 1;
        self.live.forget_all_asked();
        // An item is asked for as it is drawn.
        cx.refresh_windows();
        for model in self.items.values().filter_map(WeakEntity::upgrade) {
            if model.read(cx).error().is_some() {
                self.read_details(&model, cx);
            }
        }
        for model in self.reviews.values().filter_map(WeakEntity::upgrade) {
            model.update(cx, |model, cx| model.connections_changed(cx));
        }
        cx.emit(ConnectionsChanged);
    }

    /// The repositories a new session can work in, while shown, read again when the clones found or
    /// the connections changed (whatever changed, when changes were `missed`).
    fn refresh_repository_choices(&self, touched: &[Change], missed: bool, cx: &mut Context<Self>) {
        let lists = |change: &Change| matches!(change.entity, Changed::LocalClones | Changed::Connections);
        if (missed || touched.iter().any(lists))
            && let Some(choices) = self.repository_choices.upgrade()
        {
            choices.update(cx, |choices, cx| choices.refresh(cx));
        }
    }

    /// The open reviews whose drafts or viewed files `touched` changed (all of them when changes
    /// were `missed`) read them again; those whose item's pictures changed read theirs.
    fn refresh_reviews(&self, touched: &[Change], missed: bool, cx: &mut Context<Self>) {
        for (key, model) in &self.reviews {
            let name = key.to_string();
            let changed = |entity: Changed| {
                missed
                    || touched
                        .iter()
                        .any(|change| change.entity == entity && change.key == name)
            };
            let (own, avatars) = (changed(Changed::Review), changed(Changed::Avatars));
            if (own || avatars)
                && let Some(model) = model.upgrade()
            {
                model.update(cx, |model, cx| {
                    if own {
                        model.refresh_own(cx);
                    }
                    if avatars {
                        model.refresh_avatars(cx);
                    }
                });
            }
        }
    }
}
