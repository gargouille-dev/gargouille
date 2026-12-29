//! The end of an agent's standard error, told when it crashes.

use std::collections::VecDeque;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use gargouille_sandbox::Output;
use tokio::io::{AsyncBufReadExt, BufReader};
use tokio::sync::watch;

use crate::lock;

/// How much of the agent's standard error is kept: the last lines, within a size.
const TAIL_LINES: usize = 40;
const TAIL_BYTES: usize = 8 * 1024;

/// The end of the agent's standard error, told when it crashes. Every line is also logged.
#[derive(Debug, Clone)]
pub(crate) struct StderrTail {
    lines: Arc<Mutex<VecDeque<String>>>,
    /// Whether the stream ended.
    ended: watch::Receiver<bool>,
}

impl StderrTail {
    /// Reads `stderr` until it ends, logging each line as `program`'s.
    pub(crate) fn read(stderr: Output, program: String) -> Self {
        let lines = Arc::new(Mutex::new(VecDeque::new()));
        let (end, ended) = watch::channel(false);
        let tail = Arc::clone(&lines);
        tokio::spawn(async move {
            let mut reader = BufReader::new(stderr).lines();
            while let Ok(Some(line)) = reader.next_line().await {
                tracing::debug!(agent = program, "{line}");
                keep(&mut lock(&tail), line);
            }
            let _ = end.send(true);
        });
        Self { lines, ended }
    }

    /// The last lines, once the stream ended or after `wait`.
    pub(crate) async fn last_lines(&self, wait: Duration) -> String {
        let mut ended = self.ended.clone();
        let _ = tokio::time::timeout(wait, ended.wait_for(|ended| *ended)).await;
        lock(&self.lines)
            .iter()
            .map(String::as_str)
            .collect::<Vec<_>>()
            .join("\n")
    }
}

/// Appends `line`, dropping the oldest beyond [`TAIL_LINES`] or [`TAIL_BYTES`].
fn keep(lines: &mut VecDeque<String>, mut line: String) {
    if line.len() > TAIL_BYTES {
        let mut start = line.len() - TAIL_BYTES;
        while !line.is_char_boundary(start) {
            start += 1;
        }
        line.drain(..start);
    }
    lines.push_back(line);
    let mut bytes: usize = lines.iter().map(String::len).sum();
    while lines.len() > TAIL_LINES || bytes > TAIL_BYTES {
        bytes -= lines.pop_front().map_or(0, |line| line.len());
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_tail_keeps_the_last_lines_within_its_size() {
        let mut lines = VecDeque::new();
        for number in 0..100 {
            keep(&mut lines, format!("line {number}"));
        }
        assert_eq!(lines.len(), TAIL_LINES);
        assert_eq!(lines.front().map(String::as_str), Some("line 60"));

        keep(&mut lines, "é".repeat(TAIL_BYTES));
        assert_eq!(lines.len(), 1, "one line fills it");
        assert!(lines[0].len() <= TAIL_BYTES && lines[0].chars().all(|c| c == 'é'));
    }
}
