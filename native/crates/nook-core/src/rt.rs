//! The threads the core does its waiting on: sockets, HTTP, timers.

use std::future::Future;
use std::time::Duration;

use once_cell::sync::Lazy;
use tokio::runtime::{Builder, Handle, Runtime};
use tokio::task::JoinHandle;

static RUNTIME: Lazy<Runtime> = Lazy::new(|| Builder::new_multi_thread().worker_threads(4).enable_all().thread_name("nook-core").build().expect("the core's runtime starts"));

pub fn handle() -> Handle {
    RUNTIME.handle().clone()
}

pub fn spawn<F>(future: F) -> JoinHandle<F::Output>
where
    F: Future + Send + 'static,
    F::Output: Send + 'static,
{
    RUNTIME.spawn(future)
}

/// Runs something after a wait. Abort the handle to call it off.
pub fn after(ms: u64, work: impl FnOnce() + Send + 'static) -> JoinHandle<()> {
    RUNTIME.spawn(async move {
        tokio::time::sleep(Duration::from_millis(ms)).await;
        work();
    })
}

pub fn block_on<F: Future>(future: F) -> F::Output {
    RUNTIME.block_on(future)
}

pub async fn sleep(ms: u64) {
    tokio::time::sleep(Duration::from_millis(ms)).await;
}

/// Waits for a future from any thread: on one of the runtime's own, without stalling it.
pub fn wait<F: Future>(future: F) -> F::Output {
    match Handle::try_current() {
        Ok(handle) => tokio::task::block_in_place(|| handle.block_on(future)),
        Err(_) => RUNTIME.block_on(future),
    }
}
