//! A per-item job spread over a few scoped threads, with the results in input order: what the whole-store loads use,
//! where reading and parsing one record does not depend on another.

use std::sync::atomic::{AtomicBool, Ordering};
use std::thread;

/// The most threads a call uses, the calling one included. Past four the whole-store commands gained a few
/// milliseconds for about a fifth more CPU time, and a session start runs two loads at once.
const MAX_WORKERS: usize = 4;

/// Items that justify each thread: a folder smaller than twice this stays on the calling thread, so a hook over a
/// small store pays nothing. Two threads over memory files broke even between 16 and 64 files.
const ITEMS_PER_WORKER: usize = 32;

/// How many threads `items` items get. The machine is asked only when the items justify a second thread.
fn workers_for(items: usize) -> usize {
    let wanted = (items / ITEMS_PER_WORKER).min(MAX_WORKERS);
    if wanted < 2 {
        return 1;
    }
    wanted.min(thread::available_parallelism().map_or(1, usize::from))
}

/// `items.iter().map(job)`, on several threads when there are enough items.
pub(crate) fn map<T: Sync, R: Send>(items: &[T], job: impl Fn(&T) -> R + Sync) -> Vec<R> {
    map_on(workers_for(items.len()), items, &|| false, &job).unwrap_or_default()
}

/// [`map`] that gives up: `None` when `stop` answers true. It is asked before every item, on the thread that would
/// take it, and the first true answer ends the other threads before their next item.
pub(crate) fn map_unless<T: Sync, R: Send>(
    items: &[T],
    stop: impl Fn() -> bool + Sync,
    job: impl Fn(&T) -> R + Sync,
) -> Option<Vec<R>> {
    map_on(workers_for(items.len()), items, &stop, &job)
}

/// [`map_unless`] over at most `workers` contiguous chunks, the first one on the calling thread.
fn map_on<T: Sync, R: Send>(
    workers: usize,
    items: &[T],
    stop: &(impl Fn() -> bool + Sync),
    job: &(impl Fn(&T) -> R + Sync),
) -> Option<Vec<R>> {
    let stopped = AtomicBool::new(false);
    let run = |chunk: &[T]| {
        let mut done = Vec::with_capacity(chunk.len());
        for item in chunk {
            // the flag only saves work: what stops the call is the `None` of the thread that saw `stop`
            if stopped.load(Ordering::Relaxed) || stop() {
                stopped.store(true, Ordering::Relaxed);
                return None;
            }
            done.push(job(item));
        }
        Some(done)
    };
    let size = items.len().div_ceil(workers.max(1)).max(1);
    thread::scope(|scope| {
        let mut chunks = items.chunks(size);
        let first = chunks.next().unwrap_or_default();
        let run = &run;
        // a thread the system cannot start leaves its chunk to the calling thread, where `scope.spawn` would panic
        let others: Vec<_> = chunks
            .map(|chunk| {
                thread::Builder::new()
                    .spawn_scoped(scope, move || run(chunk))
                    .map_err(|_| chunk)
            })
            .collect();
        let mut all = run(first)?;
        all.reserve(items.len() - all.len());
        for other in others {
            let done = match other {
                Ok(thread) => thread
                    .join()
                    .unwrap_or_else(|panic| std::panic::resume_unwind(panic)),
                Err(chunk) => run(chunk),
            };
            all.extend(done?);
        }
        Some(all)
    })
}

#[cfg(test)]
mod tests {
    use super::{ITEMS_PER_WORKER, MAX_WORKERS, map, map_on, map_unless, workers_for};
    use std::sync::atomic::{AtomicUsize, Ordering};

    #[test]
    fn the_results_keep_the_input_order_whatever_the_number_of_threads() {
        let items: Vec<usize> = (0..103).collect();
        let doubled: Vec<usize> = items.iter().map(|n| n * 2).collect();
        for workers in [1, 2, 4, 8] {
            let found = map_on(workers, &items, &|| false, &|n| n * 2);
            assert_eq!(found.as_ref(), Some(&doubled), "{workers} workers");
        }
        assert_eq!(map(&items, |n| n * 2), doubled);
    }

    #[test]
    fn no_item_and_fewer_items_than_threads_are_whole_answers() {
        assert_eq!(map_on(4, &[0_u8; 0], &|| false, &|n| *n), Some(Vec::new()));
        assert_eq!(
            map_on(8, &[1, 2, 3], &|| false, &|n| *n),
            Some(vec![1, 2, 3])
        );
    }

    #[test]
    fn a_stop_gives_nothing_and_ends_the_work() {
        let items: Vec<usize> = (0..100).collect();
        for workers in [1, 4] {
            let asked = AtomicUsize::new(0);
            let done = AtomicUsize::new(0);
            let found = map_on(
                workers,
                &items,
                &|| asked.fetch_add(1, Ordering::Relaxed) >= 10,
                &|_| done.fetch_add(1, Ordering::Relaxed),
            );
            assert!(found.is_none(), "{workers} workers");
            // one item per question answered no
            assert_eq!(done.load(Ordering::Relaxed), 10, "{workers} workers");
        }
        assert!(map_unless(&items, || true, |n| *n).is_none());
    }

    #[test]
    fn one_thread_that_is_told_to_stop_stops_the_others() {
        let items = [0_u8; 400];
        let (asked, done) = (AtomicUsize::new(0), AtomicUsize::new(0));
        // true once: only the shared flag can end the other threads
        let found = map_on(
            4,
            &items,
            &|| asked.fetch_add(1, Ordering::Relaxed) == 0,
            &|_| {
                std::thread::sleep(std::time::Duration::from_millis(1));
                done.fetch_add(1, Ordering::Relaxed)
            },
        );
        assert!(found.is_none());
        assert!(done.load(Ordering::Relaxed) < 300, "the others went on");
    }

    #[test]
    fn the_first_error_in_input_order_comes_first() {
        let items: Vec<usize> = (0..100).collect();
        let found = map_on(4, &items, &|| false, &|n| {
            if n % 30 == 7 { Err(*n) } else { Ok(()) }
        });
        let all: Result<Vec<()>, usize> = found.expect("not stopped").into_iter().collect();
        assert_eq!(all, Err(7));
    }

    #[test]
    fn a_small_input_stays_on_the_calling_thread() {
        assert_eq!(workers_for(0), 1);
        assert_eq!(workers_for(2 * ITEMS_PER_WORKER - 1), 1);
        assert!(workers_for(1_000_000) <= MAX_WORKERS);
    }
}
