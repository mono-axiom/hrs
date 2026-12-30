/// Maps `items` deterministically using an explicit worker count (`>= 1`).
///
/// Parallel execution uses pure `std::thread::scope` and an `AtomicUsize` work queue
/// (zero `unsafe`, zero external crate dependencies). Outputs are always returned in
/// exact input slice order regardless of thread completion order (`INV-04`).
#[cfg(not(target_arch = "wasm32"))]
pub fn map_deterministic<T, R, F>(items: &[T], worker_threads: usize, f: F) -> Vec<R>
where
    T: Sync,
    R: Send,
    F: Fn(&T) -> R + Sync,
{
    use std::sync::atomic::{AtomicUsize, Ordering};

    if items.is_empty() {
        return Vec::new();
    }
    if worker_threads <= 1 || items.len() <= 1 {
        return items.iter().map(f).collect();
    }

    let n_workers = worker_threads.min(items.len());
    let next_idx = AtomicUsize::new(0);
    let mut chunks: Vec<Vec<(usize, R)>> = std::thread::scope(|scope| {
        let handles: Vec<_> = (0..n_workers)
            .map(|_| {
                let next_idx_ref = &next_idx;
                let f_ref = &f;
                scope.spawn(move || {
                    let mut local = Vec::new();
                    loop {
                        let idx = next_idx_ref.fetch_add(1, Ordering::Relaxed);
                        if idx >= items.len() {
                            break;
                        }
                        local.push((idx, f_ref(&items[idx])));
                    }
                    local
                })
            })
            .collect();

        handles
            .into_iter()
            .map(|handle| handle.join().expect("hrs-search worker thread panicked"))
            .collect()
    });

    let mut indexed = Vec::with_capacity(items.len());
    for mut chunk in chunks.drain(..) {
        indexed.append(&mut chunk);
    }
    indexed.sort_unstable_by_key(|(idx, _)| *idx);
    indexed.into_iter().map(|(_, value)| value).collect()
}

/// Sequential fallback for `wasm32-unknown-unknown`.
#[cfg(target_arch = "wasm32")]
pub fn map_deterministic<T, R, F>(items: &[T], _worker_threads: usize, f: F) -> Vec<R>
where
    T: Sync,
    R: Send,
    F: Fn(&T) -> R + Sync,
{
    items.iter().map(f).collect()
}
