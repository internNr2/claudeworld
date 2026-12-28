//! The threads the simulation computes on: a pool of its own, scheduled ahead of background work.
//!
//! The parallel loops of the subsystems are many and short. In the global rayon pool each of them
//! waits behind the jobs of the renderer (meshing, scatter), often longer than the
//! loop itself takes. A tick has a deadline of 50 ms, those jobs have none. Results never depend on
//! the number of threads or on their order.

use cw_core::priority::raise_thread_priority;
use rayon::{ThreadPool, ThreadPoolBuilder};

/// Makes the calling thread a worker of a new pool, in which its parallel loops then run. The
/// pool lives as long as the returned value; `None` if it could not be made (the loops then use
/// the global pool).
pub fn enter() -> Option<ThreadPool> {
    raise_thread_priority();
    ThreadPoolBuilder::new()
        .use_current_thread()
        .thread_name(|i| format!("sim-{i}"))
        .start_handler(|_| {
            raise_thread_priority();
        })
        .build()
        .inspect_err(|e| tracing::warn!("the simulation shares the global thread pool: {e}"))
        .ok()
}

#[cfg(test)]
mod tests {
    use rayon::prelude::*;

    #[test]
    fn the_calling_thread_works_in_its_own_pool() {
        std::thread::spawn(|| {
            assert_eq!(rayon::current_thread_index(), None);
            let pool = super::enter().expect("pool");
            assert_eq!(pool.current_thread_index(), Some(0));
            let sum: u64 = (0..10_000u64).into_par_iter().sum();
            assert_eq!(sum, 49_995_000);
        })
        .join()
        .expect("no panic");
    }
}
