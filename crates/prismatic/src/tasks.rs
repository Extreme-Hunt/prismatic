//! Background work (parsing, listing and scanning folders, native dialogs)
//! on plain threads, so the UI thread never waits on the disk.
//!
//! [`spawn`] runs a closure on a new thread and returns a [`Task`]. The
//! closure may report progress through [`TaskCx::progress`]; every message
//! wakes the UI with `ctx.request_repaint()`. The owner calls
//! [`Task::poll`] once per frame. Dropping a task asks the closure to stop
//! (it can check [`TaskCx::is_cancelled`]); its result is then discarded.

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{self, Receiver, Sender, TryRecvError};
use std::sync::Arc;

/// Handed to the closure running in the background.
pub struct TaskCx<P> {
    progress: Sender<P>,
    cancelled: Arc<AtomicBool>,
    ctx: egui::Context,
}

impl<P> TaskCx<P> {
    /// Report progress to the UI. Ignored once the task has been dropped.
    pub fn progress(&self, value: P) {
        if self.progress.send(value).is_ok() {
            self.ctx.request_repaint();
        }
    }

    /// True once the owner has dropped or cancelled the task.
    pub fn is_cancelled(&self) -> bool {
        self.cancelled.load(Ordering::Relaxed)
    }
}

/// A running or finished background job producing `T`, with progress `P`.
pub struct Task<T, P = ()> {
    result: Receiver<T>,
    progress: Receiver<P>,
    cancelled: Arc<AtomicBool>,
    finished: bool,
}

/// What [`Task::poll`] found since the last call.
pub struct Polled<T, P> {
    pub progress: Vec<P>,
    /// The result, exactly once, when the task completes.
    pub result: Option<T>,
}

/// Run `job` on a new thread named `name`.
pub fn spawn<T, P, F>(ctx: &egui::Context, name: &str, job: F) -> Task<T, P>
where
    T: Send + 'static,
    P: Send + 'static,
    F: FnOnce(&TaskCx<P>) -> T + Send + 'static,
{
    let (result_tx, result_rx) = mpsc::channel();
    let (progress_tx, progress_rx) = mpsc::channel();
    let cancelled = Arc::new(AtomicBool::new(false));
    let cx = TaskCx {
        progress: progress_tx,
        cancelled: Arc::clone(&cancelled),
        ctx: ctx.clone(),
    };
    let spawned = std::thread::Builder::new()
        .name(name.to_string())
        .spawn(move || {
            let value = job(&cx);
            if !cx.is_cancelled() && result_tx.send(value).is_ok() {
                cx.ctx.request_repaint();
            }
        });
    if let Err(e) = spawned {
        // Out of threads: the task never completes; the owner keeps showing
        // its pending state. This only happens when the system is exhausted.
        eprintln!("prismatic: couldn't start {name}: {e}");
    }
    Task {
        result: result_rx,
        progress: progress_rx,
        cancelled,
        finished: false,
    }
}

impl<T, P> Task<T, P> {
    /// Collect progress and, once, the result.
    pub fn poll(&mut self) -> Polled<T, P> {
        let progress: Vec<P> = self.progress.try_iter().collect();
        let result = if self.finished {
            None
        } else {
            match self.result.try_recv() {
                Ok(value) => {
                    self.finished = true;
                    Some(value)
                }
                Err(TryRecvError::Empty) => None,
                Err(TryRecvError::Disconnected) => {
                    // The thread ended without a result (it panicked).
                    self.finished = true;
                    None
                }
            }
        };
        Polled { progress, result }
    }

    pub fn is_finished(&self) -> bool {
        self.finished
    }

    pub fn cancel(&self) {
        self.cancelled.store(true, Ordering::Relaxed);
    }
}

impl<T, P> Drop for Task<T, P> {
    fn drop(&mut self) {
        self.cancel();
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::{Duration, Instant};

    fn wait<T, P>(task: &mut Task<T, P>) -> (Vec<P>, Option<T>) {
        let deadline = Instant::now() + Duration::from_secs(5);
        let mut progress = Vec::new();
        loop {
            let polled = task.poll();
            progress.extend(polled.progress);
            if polled.result.is_some() || task.is_finished() || Instant::now() > deadline {
                // Pick up progress sent just before the result.
                progress.extend(task.poll().progress);
                return (progress, polled.result);
            }
            std::thread::sleep(Duration::from_millis(5));
        }
    }

    #[test]
    fn result_and_progress_arrive() {
        let ctx = egui::Context::default();
        let mut task = spawn(&ctx, "test", |cx: &TaskCx<u32>| {
            for i in 1..=3 {
                cx.progress(i);
            }
            "done"
        });
        let (progress, result) = wait(&mut task);
        assert_eq!(result, Some("done"));
        assert_eq!(progress, [1, 2, 3]);
        assert!(task.poll().result.is_none(), "the result is delivered once");
    }

    #[test]
    fn a_panicking_job_finishes_without_a_result() {
        let ctx = egui::Context::default();
        let mut task: Task<(), ()> = spawn(&ctx, "panics", |_| panic!("expected in this test"));
        let (_, result) = wait(&mut task);
        assert!(result.is_none());
        assert!(task.is_finished());
    }

    #[test]
    fn dropping_cancels() {
        let ctx = egui::Context::default();
        let (seen_tx, seen_rx) = mpsc::channel();
        let task: Task<(), ()> = spawn(&ctx, "cancel", move |cx| {
            let deadline = Instant::now() + Duration::from_secs(5);
            while !cx.is_cancelled() && Instant::now() < deadline {
                std::thread::sleep(Duration::from_millis(2));
            }
            seen_tx.send(cx.is_cancelled()).unwrap();
        });
        drop(task);
        assert_eq!(seen_rx.recv_timeout(Duration::from_secs(6)), Ok(true));
    }
}
