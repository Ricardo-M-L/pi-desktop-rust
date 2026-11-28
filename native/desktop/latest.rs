//! One lazy worker per view. A newer request supersedes any queued results.
use anyhow::{Context, Result};
use eframe::egui;
use std::sync::{
    Arc,
    atomic::{AtomicU64, Ordering},
    mpsc::{self, Receiver, Sender},
};

pub struct Latest<Q, A> {
    input: Sender<(u64, Q)>,
    output: Receiver<(u64, Result<A>)>,
    version: Arc<AtomicU64>,
}
impl<Q: Send + 'static, A: Send + 'static> Latest<Q, A> {
    pub fn start(
        ctx: &egui::Context,
        run: impl Fn(Q, &dyn Fn() -> bool) -> Result<A> + Send + 'static,
    ) -> Self {
        Self::start_with_state(ctx, move |_: &mut (), request, cancelled| {
            run(request, cancelled)
        })
    }

    /// Construct long-lived decoder state on its own thread, including thread-bound iterators.
    pub fn start_with_state<S: Default + 'static>(
        ctx: &egui::Context,
        run: impl Fn(&mut S, Q, &dyn Fn() -> bool) -> Result<A> + Send + 'static,
    ) -> Self {
        let (input, work) = mpsc::channel::<(u64, Q)>();
        let (done, output) = mpsc::channel();
        let version = Arc::new(AtomicU64::new(0));
        let current = version.clone();
        let wake = ctx.clone();
        std::thread::spawn(move || {
            let mut state = S::default();
            while let Ok(initial) = work.recv() {
                let (id, request) = work.try_iter().last().unwrap_or(initial);
                let cancelled = || current.load(Ordering::Acquire) != id;
                if cancelled() {
                    continue;
                }
                let result = run(&mut state, request, &cancelled);
                if !cancelled() {
                    if done.send((id, result)).is_err() {
                        break;
                    }
                    wake.request_repaint();
                }
            }
        });
        Self {
            input,
            output,
            version,
        }
    }
    pub fn submit(&self, request: Q) -> Result<()> {
        let id = self.version.fetch_add(1, Ordering::AcqRel) + 1;
        self.input
            .send((id, request))
            .ok()
            .context("File worker has stopped")
    }
    pub fn take(&self) -> Option<Result<A>> {
        let current = self.version.load(Ordering::Acquire);
        self.output
            .try_iter()
            .find_map(|(v, res)| (v == current).then_some(res))
    }
}
impl<Q, A> Drop for Latest<Q, A> {
    fn drop(&mut self) {
        self.version.fetch_add(1, Ordering::AcqRel);
    }
}
