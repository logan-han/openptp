//! Turning a panic in async work into an ordinary failure.
//!
//! Tauri never answers a command whose future panicked, and the webview never finishes a media
//! request that gets no response, so without this a bug leaves the UI waiting forever. The
//! panic hook installed by `logging` has already logged the panic with its backtrace by the
//! time these functions see it.

use std::any::Any;
use std::future::Future;
use std::panic::AssertUnwindSafe;

use futures::FutureExt;

/// Run `work` to completion, or return the panic message if it panicked.
///
/// Unwind safety: state touched by the work is behind tokio locks (released on unwind) or std
/// locks that every user reads through `PoisonError::into_inner`, so carrying on is sound.
pub async fn catch_panic<F: Future>(work: F) -> Result<F::Output, String> {
    AssertUnwindSafe(work)
        .catch_unwind()
        .await
        .map_err(|payload| panic_message(payload.as_ref()))
}

/// The text a panic was raised with (`panic!("...")` gives a `&str` or a `String`).
pub fn panic_message(payload: &(dyn Any + Send)) -> String {
    if let Some(text) = payload.downcast_ref::<&str>() {
        (*text).to_string()
    } else if let Some(text) = payload.downcast_ref::<String>() {
        text.clone()
    } else {
        "a panic without a message".to_string()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn passes_results_through() {
        assert_eq!(catch_panic(async { 7 }).await, Ok(7));
    }

    #[tokio::test]
    async fn turns_panics_into_their_message() {
        let fixed = catch_panic(async { panic!("fixed message") }).await;
        assert_eq!(fixed, Err::<(), _>("fixed message".to_string()));

        let n = 3;
        let formatted = catch_panic(async move {
            if n > 2 {
                panic!("formatted {n}");
            }
        })
        .await;
        assert_eq!(formatted, Err("formatted 3".to_string()));
    }

    #[test]
    fn messages_of_other_payloads() {
        let payload: Box<dyn Any + Send> = Box::new(42_u32);
        assert_eq!(panic_message(payload.as_ref()), "a panic without a message");
    }
}
