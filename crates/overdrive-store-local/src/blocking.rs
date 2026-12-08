//! Join helper for the redb-backed stores, which run their transactions on
//! the blocking pool.

/// Unwrap the join result of a `spawn_blocking` redb closure.
///
/// A closure panic is re-raised with its original payload, exactly as a
/// direct call would have panicked the awaiting task; folding it into an
/// I/O error would let a caller retry a deterministic panic forever.
pub trait Rejoin<T> {
    fn rejoin(self) -> T;
}

impl<T> Rejoin<T> for Result<T, tokio::task::JoinError> {
    fn rejoin(self) -> T {
        match self {
            Ok(value) => value,
            Err(err) if err.is_panic() => std::panic::resume_unwind(err.into_panic()),
            Err(_) => unreachable!(
                "a blocking task is cancelled only when the blocking pool shuts down before the \
                 closure starts, and by then the awaiting caller task has already been dropped"
            ),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::Rejoin;
    use overdrive_testing_macros::placement;

    placement!(host_pure);

    #[tokio::test]
    #[should_panic(expected = "redb-closure-panic-marker")]
    async fn panicking_blocking_task_is_reraised_with_original_payload() {
        let joined = tokio::task::spawn_blocking(|| -> () {
            panic!("redb-closure-panic-marker");
        })
        .await;
        joined.rejoin();
    }
}
