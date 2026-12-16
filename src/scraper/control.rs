//! Controls for a running scrape: cancelling it, answering the "folder
//! already exists" question, and waiting for it to wind down on shutdown.
//!
//! The UI holds a [`ScrapeControl`]; the pipeline holds the matching [`RunControl`].

use std::sync::{Arc, Mutex};
use std::time::Duration;

use tokio::runtime::Handle;
use tokio::sync::{mpsc, watch};
use tokio::task::JoinHandle;

/// What to do when the game's folder already exists.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ExistingChoice {
    /// Scrape again and replace the old folder once the new one is complete.
    Replace,
    /// Scrape into a new folder next to the old one.
    KeepBoth,
}

/// A cancellation flag that async code can wait on.
#[derive(Clone, Debug)]
pub struct CancelToken(Arc<watch::Sender<bool>>);

impl CancelToken {
    fn new() -> Self {
        Self(Arc::new(watch::Sender::new(false)))
    }

    pub fn cancel(&self) {
        self.0.send_replace(true);
    }

    #[cfg(test)]
    pub fn is_cancelled(&self) -> bool {
        *self.0.borrow()
    }

    /// Completes once [`cancel`](Self::cancel) has been called (immediately if it already was).
    pub async fn cancelled(&self) {
        let mut rx = self.0.subscribe();
        // The sender lives inside this token, so the channel cannot close first.
        let _ = rx.wait_for(|cancelled| *cancelled).await;
    }
}

/// The caller's side: cancel, answer questions, wait for the run to end.
#[derive(Clone, Debug)]
pub struct ScrapeControl {
    cancel: CancelToken,
    choices: mpsc::UnboundedSender<ExistingChoice>,
    task: Arc<Mutex<Option<JoinHandle<()>>>>,
    runtime: Option<Handle>,
}

/// The pipeline's side.
#[derive(Debug)]
pub struct RunControl {
    pub cancel: CancelToken,
    choices: mpsc::UnboundedReceiver<ExistingChoice>,
    /// Total time spent waiting for the user's answers.
    waited: std::time::Duration,
}

pub fn control_pair() -> (ScrapeControl, RunControl) {
    let cancel = CancelToken::new();
    let (tx, rx) = mpsc::unbounded_channel();
    (
        ScrapeControl {
            cancel: cancel.clone(),
            choices: tx,
            task: Arc::default(),
            runtime: None,
        },
        RunControl {
            cancel,
            choices: rx,
            waited: std::time::Duration::ZERO,
        },
    )
}

impl ScrapeControl {
    /// Asks the run to stop. Outstanding requests are dropped and any
    /// incomplete folder is removed by the pipeline.
    pub fn cancel(&self) {
        self.cancel.cancel();
    }

    pub fn choose(&self, choice: ExistingChoice) {
        // A closed channel means the run already ended; the answer is moot.
        let _ = self.choices.send(choice);
    }

    /// Remembers the spawned task so [`finish`](Self::finish) can wait for it.
    pub fn attach(&mut self, runtime: Handle, task: JoinHandle<()>) {
        self.runtime = Some(runtime);
        *self.task.lock().unwrap_or_else(|e| e.into_inner()) = Some(task);
    }

    /// Cancels the run and waits up to `timeout` for it to clean up.
    /// Used at shutdown so no half-written folder is left behind.
    /// Must not be called from inside the async runtime.
    pub fn finish(&self, timeout: Duration) {
        self.cancel();
        let task = self.task.lock().unwrap_or_else(|e| e.into_inner()).take();
        if let (Some(task), Some(runtime)) = (task, &self.runtime) {
            let _ = runtime.block_on(tokio::time::timeout(timeout, task));
        }
    }
}

impl RunControl {
    /// Waits for the user's answer. `None` means the caller went away.
    pub async fn next_choice(&mut self) -> Option<ExistingChoice> {
        let started = std::time::Instant::now();
        let choice = self.choices.recv().await;
        self.waited += started.elapsed();
        choice
    }

    /// Time the run spent waiting for the user, which is not scraping time.
    pub fn waited(&self) -> std::time::Duration {
        self.waited
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn cancellation_wakes_waiters_and_is_sticky() {
        let (control, run) = control_pair();
        assert!(!run.cancel.is_cancelled());
        let waiter = tokio::spawn({
            let token = run.cancel.clone();
            async move { token.cancelled().await }
        });
        control.cancel();
        tokio::time::timeout(Duration::from_secs(2), waiter)
            .await
            .unwrap()
            .unwrap();
        // Waiting again after the fact returns immediately.
        tokio::time::timeout(Duration::from_secs(2), run.cancel.cancelled())
            .await
            .unwrap();
    }

    #[tokio::test]
    async fn choices_arrive_and_a_dropped_caller_is_noticed() {
        let (control, mut run) = control_pair();
        control.choose(ExistingChoice::Replace);
        assert_eq!(run.next_choice().await, Some(ExistingChoice::Replace));
        drop(control);
        assert_eq!(run.next_choice().await, None);
    }
}
