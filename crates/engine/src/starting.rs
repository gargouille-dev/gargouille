//! A session's start as it goes: its answer ([`Starting`]), its steps ([`StartProgress`]), and what
//! tells them ([`Steps`]).

use std::future::Future;
use std::pin::Pin;
use std::task::{Context, Poll};

use gargouille_model::Timestamp;
use gargouille_model::agent::{FirstMessage, SessionDraft, StartAction, StartSteps, Workplace, WorktreeAt};
use tokio::sync::watch;

use crate::{Handle, Result, Shared, Started};

/// A session starting with its first message ([`Engine::start_with_message`]): awaited, it
/// answers once the message was taken; [`steps`](Self::steps) says how far it is. Dropped before,
/// it is stopped.
///
/// [`Engine::start_with_message`]: crate::Engine::start_with_message
#[derive(Debug)]
#[must_use = "dropped, the start stops"]
pub struct Starting {
    handle: Handle<Started>,
    steps: watch::Receiver<StartSteps>,
}

impl Starting {
    pub(crate) fn new(handle: Handle<Started>, steps: watch::Receiver<StartSteps>) -> Self {
        Self { handle, steps }
    }

    /// Its steps, to follow apart from its answer.
    #[must_use]
    pub fn steps(&self) -> StartProgress {
        StartProgress(self.steps.clone())
    }
}

impl Future for Starting {
    type Output = Result<Started>;

    fn poll(mut self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<Self::Output> {
        Pin::new(&mut self.handle).poll(cx)
    }
}

/// The steps of a session's start as they go, on any executor.
#[derive(Debug, Clone)]
pub struct StartProgress(watch::Receiver<StartSteps>);

impl StartProgress {
    /// The steps as they are now. Those of a start that ended stay as it left them.
    #[must_use]
    pub fn now(&self) -> StartSteps {
        self.0.borrow().clone()
    }

    /// Resolves once they changed since last looked at; false once the start ended.
    pub async fn changed(&mut self) -> bool {
        self.0.changed().await.is_ok()
    }
}

/// What a start tells of its steps, as it does them.
pub(crate) struct Steps(watch::Sender<StartSteps>);

impl Steps {
    /// Those of a start doing `steps`, and where they are followed.
    pub(crate) fn new(steps: StartSteps) -> (Self, watch::Receiver<StartSteps>) {
        let (sender, receiver) = watch::channel(steps);
        (Self(sender), receiver)
    }

    /// The first step to come runs.
    pub(crate) fn begin(&self) {
        self.0.send_modify(|steps| steps.begin(Timestamp::now()));
    }

    /// The running step is done.
    pub(crate) fn done(&self) {
        self.0.send_modify(|steps| steps.done(Timestamp::now()));
    }

    /// The running step turned out not to be needed.
    pub(crate) fn not_needed(&self) {
        self.0.send_modify(StartSteps::not_needed);
    }

    /// The start failed, at the running step or the next.
    pub(crate) fn fail(&self) {
        self.0.send_modify(|steps| steps.fail(Timestamp::now()));
    }

    /// The start failed at `action`, before it began.
    pub(crate) fn fail_at(&self, action: &StartAction) {
        self.0.send_modify(|steps| steps.fail_at(action, Timestamp::now()));
    }

    /// The steps as they are now.
    pub(crate) fn now(&self) -> StartSteps {
        self.0.borrow().clone()
    }
}

/// What starting `draft` with `message` does, in the order it does it (`agents::start_with_message`
/// begins them one after the other): what its starter did, then the engine's.
pub(crate) fn planned(shared: &Shared, draft: &SessionDraft, message: &FirstMessage) -> StartSteps {
    let clone = match &draft.workplace {
        Workplace::ToClone { request } => Some(StartAction::Clone {
            repository: request.repository.clone(),
        }),
        _ => None,
    };
    let read = (!message.items.is_empty()).then(|| StartAction::Read {
        items: message
            .items
            .iter()
            .map(|item| gargouille_source::reference(&shared.kinds, item))
            .collect(),
    });
    let worktree = in_worktree(&draft.workplace);
    let actions = clone
        .into_iter()
        .chain(read)
        .chain(worktree)
        .chain([StartAction::Agent]);
    StartSteps::new(actions).after(draft.before.clone())
}

/// The step that makes the worktree of a session working in `workplace`; `None` when it works in
/// none of its own.
pub(crate) fn in_worktree(workplace: &Workplace) -> Option<StartAction> {
    let (Workplace::Worktree { request, .. } | Workplace::ToClone { request }) = workplace else {
        return None;
    };
    match request.at {
        WorktreeAt::Change(number) => Some(StartAction::Worktree { change: Some(number) }),
        WorktreeAt::DefaultBranch => Some(StartAction::Worktree { change: None }),
        WorktreeAt::Clone => None,
    }
}
