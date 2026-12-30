//! A command in a sandbox, over one call to the gateway: what it reads goes up, what it writes and
//! its end come down. The gateway kills it, and the processes of its group, when the call is cut.

use std::time::Duration;

use futures::future::{self, BoxFuture};
use futures::stream::{self, Stream, StreamExt as _};
use gargouille_sandbox::{Error, Exit, GRACE, Result, Running};
use tokio::io::{self, AsyncRead, AsyncWriteExt as _, DuplexStream, duplex};
use tokio::runtime::Handle;
use tokio::sync::oneshot;
use tokio::task::JoinHandle;
use tokio_util::io::ReaderStream;
use tonic::{Status, Streaming};

use crate::gateway::Calls;
use crate::protocol::openshell::v1::{
    ExecSandboxEvent, ExecSandboxInput, ExecSandboxRequest, exec_sandbox_event as event, exec_sandbox_input as input,
};
use crate::sandbox::OpenShellSandbox;

/// What a pipe holds before its writer waits, as a system's; and the most sent at once.
pub(crate) const PIPE: usize = 64 * 1024;

/// Asks the processes of group `$1` to end, and kills those left `$2` tenths of a second later. Done
/// once none is left. Each is signalled on its own: OpenShell lets no process of a sandbox signal a
/// group. What Linux says of a process is its number, its name between parentheses, its state (`Z`:
/// ended), its parent's number and its group's.
const END: &str = r#"left() {
    for stat in /proc/[0-9]*/stat; do
        read -r line < "$stat" || continue
        set -- "${line%% *}" ${line##*) }
        [ "$4" = "$group" ] && [ "$2" != Z ] && echo "$1"
    done 2>/dev/null
}
group=$1 patience=$2
kill -TERM $(left) 2>/dev/null
while [ "$patience" -gt 0 ] && [ -n "$(left)" ]; do sleep 0.1; patience=$((patience - 1)); done
while processes=$(left); [ -n "$processes" ]; do kill -KILL $processes 2>/dev/null; sleep 0.02; done"#;

/// What a call sends: `start`, then all that is written to `stdin`, until it is closed or `cut` is
/// done: a call goes on as long as either side has something to say.
fn sent(
    start: ExecSandboxRequest,
    stdin: impl AsyncRead + Send + 'static,
    cut: oneshot::Receiver<()>,
) -> impl Stream<Item = ExecSandboxInput> + Send + 'static {
    let message = |payload| ExecSandboxInput { payload: Some(payload) };
    let start = stream::once(future::ready(message(input::Payload::Start(start))));
    // Reading a pipe of this process never fails.
    let stdin = ReaderStream::with_capacity(stdin, PIPE).filter_map(|read| future::ready(read.ok()));
    start.chain(
        stdin
            .map(move |read| message(input::Payload::Stdin(read)))
            .take_until(cut),
    )
}

/// Calls `gateway` to run what `start` says, given `stdin`.
pub(crate) async fn call(
    mut gateway: Calls,
    start: ExecSandboxRequest,
    stdin: impl AsyncRead + Send + 'static,
) -> std::result::Result<Received, Status> {
    let (open, cut) = oneshot::channel();
    let events = gateway.exec_sandbox_interactive(sent(start, stdin, cut)).await?;
    Ok(Received::new(events.into_inner(), open))
}

/// The streams of a command, and its end: the events of its call told apart.
pub(crate) struct Received {
    pub(crate) stdout: DuplexStream,
    pub(crate) stderr: DuplexStream,
    pub(crate) end: End,
}

impl Received {
    /// Both outputs come by the one call: one that is not read holds the other back once its pipe is
    /// full. One that is dropped holds nothing back.
    fn new(mut events: Streaming<ExecSandboxEvent>, open: oneshot::Sender<()>) -> Self {
        let (stdout, mut to_stdout) = duplex(PIPE);
        let (stderr, mut to_stderr) = duplex(PIPE);
        let read = async move {
            loop {
                let payload = match events.message().await {
                    Ok(Some(event)) => event.payload,
                    Ok(None) => return Err("the gateway did not say how it ended".to_owned()),
                    Err(status) => return Err(lost(&status)),
                };
                // Written to an output its reader dropped: nobody wants it.
                let _: io::Result<()> = match payload {
                    Some(event::Payload::Stdout(out)) => to_stdout.write_all(&out.data).await,
                    Some(event::Payload::Stderr(err)) => to_stderr.write_all(&err.data).await,
                    Some(event::Payload::Exit(exit)) => return Ok(Exit::code(exit.exit_code)),
                    None => Ok(()),
                };
            }
        };
        Self {
            stdout,
            stderr,
            end: End {
                reading: tokio::spawn(read),
                known: None,
                _open: open,
            },
        }
    }
}

fn lost(status: &Status) -> String {
    format!("the gateway lost the command: {}", status.message())
}

/// A command's end, once its call said it; the call is cut when this is dropped.
pub(crate) struct End {
    reading: JoinHandle<std::result::Result<Exit, String>>,
    known: Option<std::result::Result<Exit, String>>,
    /// The call's input is cut with this, though its writer be held.
    _open: oneshot::Sender<()>,
}

impl End {
    pub(crate) async fn wait(&mut self) -> Result<Exit> {
        let known = match self.known.take() {
            Some(known) => known,
            None => (&mut self.reading).await.unwrap_or_else(|error| Err(error.to_string())),
        };
        self.known.insert(known).clone().map_err(Error::Failed)
    }
}

impl Drop for End {
    fn drop(&mut self) {
        self.reading.abort();
    }
}

/// A command that runs, and all of its group.
pub(crate) struct Remote {
    sandbox: OpenShellSandbox,
    /// The group's number in the sandbox, until it is ended.
    group: Option<String>,
    end: End,
}

impl Remote {
    pub(crate) fn new(sandbox: OpenShellSandbox, group: String, end: End) -> Self {
        Self {
            sandbox,
            group: Some(group),
            end,
        }
    }
}

/// Asks `group` to end, and kills what is left of it once `patience` is over.
async fn end_group(sandbox: OpenShellSandbox, group: String, patience: Duration) -> Result<()> {
    let tenths = (patience.as_millis() / 100).to_string();
    match sandbox.run(END, &[&group, &tenths], io::empty()).await {
        Ok(mut ending) => ending.end.wait().await.map(drop),
        // Nothing runs there any more.
        Err(Error::Gone(_) | Error::Stopped(_)) => Ok(()),
        Err(error) => Err(error),
    }
}

impl Running for Remote {
    fn ended(&mut self) -> BoxFuture<'_, Result<Exit>> {
        Box::pin(self.end.wait())
    }

    fn stop(mut self: Box<Self>) -> BoxFuture<'static, Result<()>> {
        Box::pin(async move {
            // Whether it ended by itself or not, those it started may be there.
            let _ = tokio::time::timeout(GRACE, self.end.wait()).await;
            match self.group.take() {
                Some(group) => end_group(self.sandbox.clone(), group, GRACE).await,
                None => Ok(()),
            }
        })
    }
}

impl Drop for Remote {
    /// Its call cut, the gateway kills the group. Once it ended there is no call to cut, and those it
    /// started may be there.
    fn drop(&mut self) {
        if self.end.reading.is_finished()
            && let Some(group) = self.group.take()
            && let Ok(runtime) = Handle::try_current()
        {
            runtime.spawn(end_group(self.sandbox.clone(), group, Duration::ZERO));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn what_a_command_reads_follows_its_start_until_it_is_closed() {
        let (mut stdin, given) = duplex(PIPE);
        let (_open, cut) = oneshot::channel::<()>();
        let start = ExecSandboxRequest {
            sandbox: "one".to_owned(),
            ..ExecSandboxRequest::default()
        };
        let mut sent = Box::pin(sent(start.clone(), given, cut));
        let mut next = async || sent.next().await.map(|sent| sent.payload.expect("something is sent"));
        assert_eq!(next().await, Some(input::Payload::Start(start)));
        for written in ["one\n", "two\n"] {
            stdin.write_all(written.as_bytes()).await.expect("it is read");
            assert_eq!(next().await, Some(input::Payload::Stdin(written.into())));
        }
        drop(stdin);
        assert_eq!(next().await, None);
    }
}
