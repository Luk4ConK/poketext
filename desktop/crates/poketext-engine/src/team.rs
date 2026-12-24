//! A short-lived helper team for many tiny parallel steps.
//!
//! One solver iteration is a parallel step of only some tens of microseconds, and there are
//! hundreds of them per solve: putting pool threads to sleep and waking them up again for every
//! step costs more than the work itself. A [`Team`] borrows its Rayon threads for the whole solve
//! instead and announces the steps through one atomic word.
//!
//! The caller takes part in every step and only ever waits for items a helper has already started,
//! so helpers that arrive late, or never because the pool is busy, do not delay it.

use std::cell::UnsafeCell;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::OnceLock;

/// [`Team::state`] is `step << STEP | OPEN | number of registered helpers`.
const STEP: u32 = 16;
const OPEN: u64 = 1 << 15;
const HELPERS: u64 = OPEN - 1;

type Job<'a> = dyn Fn(usize, usize) + Sync + 'a;

pub(crate) struct Team {
    members: usize,
    state: AtomicU64,
    /// `(items, job)` of the open step.
    job: UnsafeCell<Option<(usize, *const Job<'static>)>>,
    /// The last step in which each item was claimed.
    claimed: Vec<AtomicU64>,
    running: AtomicBool,
    finished: AtomicBool,
}
// SAFETY: `job` is the only non-`Sync` field. It is written by `run` (exclusive through `running`)
// while the step is closed, and read by helpers only after they registered in an open step, which
// `run` closes and drains before returning. The pointee is `Sync`.
unsafe impl Sync for Team {}

/// Runs a closure when dropped, also while unwinding.
struct Defer<F: FnMut()>(F);
impl<F: FnMut()> Drop for Defer<F> {
    fn drop(&mut self) {
        (self.0)();
    }
}

/// Busy-wait politely: a few pauses first, then give the core away.
fn pause(spins: &mut u32) {
    if *spins < 200 {
        *spins += 1;
        std::hint::spin_loop();
    } else {
        std::thread::yield_now();
    }
}

impl Team {
    /// Run `f` with a team of `members` (the caller included) for steps of up to `max_items` items.
    /// A single member never touches the Rayon pool.
    pub(crate) fn with<R: Send>(
        members: usize,
        max_items: usize,
        f: impl FnOnce(&Team) -> R + Send,
    ) -> R {
        let team = Team {
            members: members.clamp(1, HELPERS as usize),
            state: AtomicU64::new(0),
            job: UnsafeCell::new(None),
            claimed: (0..max_items).map(|_| AtomicU64::new(0)).collect(),
            running: AtomicBool::new(false),
            finished: AtomicBool::new(false),
        };
        if team.members == 1 {
            return f(&team);
        }
        let team = &team;
        rayon::scope(|scope| {
            let _finish = Defer(|| team.finished.store(true, Ordering::Release));
            for id in 1..team.members {
                scope.spawn(move |_| team.help(id));
            }
            f(team)
        })
    }

    pub(crate) fn members(&self) -> usize {
        self.members
    }

    /// Call `job(member, item)` exactly once for every item in `0..items` and wait for all of them.
    /// A member never runs two items at the same time, and tends to get the same items every step,
    /// which keeps their data in its cache.
    pub(crate) fn run(&self, items: usize, job: &Job<'_>) {
        assert!(items <= self.claimed.len(), "more items than announced");
        if self.members == 1 {
            (0..items).for_each(|i| job(0, i));
            return;
        }
        assert!(
            !self.running.swap(true, Ordering::Acquire),
            "steps of one team cannot overlap"
        );
        // Declared first, hence dropped last: after the step has been closed and drained.
        let _running = Defer(|| self.running.store(false, Ordering::Release));
        // SAFETY: the step is closed, so no helper reads the cell. Erasing the lifetime is sound
        // because `_drain` keeps this frame alive until the last helper has left the step.
        unsafe {
            *self.job.get() = Some((
                items,
                std::mem::transmute::<*const Job<'_>, *const Job<'static>>(job),
            ));
        }
        let step = (self.state.fetch_add((1 << STEP) + OPEN, Ordering::Release) >> STEP) + 1;
        let _drain = Defer(|| {
            self.state.fetch_and(!OPEN, Ordering::AcqRel);
            let mut spins = 0;
            while self.state.load(Ordering::Acquire) & HELPERS != 0 {
                pause(&mut spins);
            }
        });
        self.work(0, step, items, job);
    }

    /// `(0..items).map(f).collect()`, computed by the team.
    pub(crate) fn collect<T: Send + Sync>(
        &self,
        items: usize,
        f: impl Fn(usize) -> T + Sync,
    ) -> Vec<T> {
        let slots: Vec<OnceLock<T>> = (0..items).map(|_| OnceLock::new()).collect();
        self.run(items, &|_, i| {
            let first = slots[i].set(f(i)).is_ok();
            debug_assert!(first, "items run once");
        });
        let done = slots.into_iter().map(OnceLock::into_inner);
        done.map(|x| x.expect("every item ran")).collect()
    }

    /// Process unclaimed items: first the member's own share, then whatever others left over.
    fn work(&self, id: usize, step: u64, items: usize, job: &Job<'_>) {
        let own = (id..items).step_by(self.members);
        for i in own.chain(0..items) {
            let c = &self.claimed[i];
            if c.load(Ordering::Relaxed) != step && c.swap(step, Ordering::Relaxed) != step {
                job(id, i);
            }
        }
    }

    fn help(&self, id: usize) {
        let (mut last, mut spins) = (0, 0);
        while !self.finished.load(Ordering::Acquire) {
            let s = self.state.load(Ordering::Relaxed);
            if s & OPEN == 0 || s >> STEP == last {
                pause(&mut spins);
                continue;
            }
            spins = 0;
            let s = self.state.fetch_add(1, Ordering::Acquire);
            let _leave = Defer(|| {
                self.state.fetch_sub(1, Ordering::Release);
            });
            if s & OPEN != 0 {
                last = s >> STEP;
                // SAFETY: registered while the step was open: `run` cannot return, and nobody
                // writes the cell, until `_leave` is dropped.
                if let Some((items, job)) = unsafe { *self.job.get() } {
                    self.work(id, last, items, unsafe { &*job });
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::AtomicUsize;

    #[test]
    fn every_item_runs_exactly_once_per_step() {
        for members in [1, 2, 5, 16] {
            let counts: Vec<AtomicUsize> = (0..13).map(|_| AtomicUsize::new(0)).collect();
            let busy: Vec<AtomicBool> = (0..members).map(|_| AtomicBool::new(false)).collect();
            Team::with(members, counts.len(), |team| {
                for step in 0..3000 {
                    let items = step % (counts.len() + 1);
                    let before: Vec<usize> =
                        counts.iter().map(|c| c.load(Ordering::Relaxed)).collect();
                    team.run(items, &|m, i| {
                        assert!(!busy[m].swap(true, Ordering::Relaxed));
                        counts[i].fetch_add(1, Ordering::Relaxed);
                        busy[m].store(false, Ordering::Relaxed);
                    });
                    for (i, (c, b)) in counts.iter().zip(before).enumerate() {
                        assert_eq!(c.load(Ordering::Relaxed), b + usize::from(i < items));
                    }
                }
            });
        }
    }

    #[test]
    fn collect_keeps_the_order() {
        for members in [1, 3, 8] {
            let v = Team::with(members, 40, |team| team.collect(40, |i| i * i));
            assert!(v.iter().enumerate().all(|(i, &x)| x == i * i));
        }
    }

    #[test]
    fn a_panicking_item_neither_hangs_nor_goes_unnoticed() {
        for bad in 0..8 {
            let r = std::panic::catch_unwind(|| {
                Team::with(4, 8, |team| {
                    team.run(8, &|_, i| {
                        std::thread::yield_now();
                        assert_ne!(i, bad);
                    });
                });
            });
            assert!(r.is_err());
        }
    }

    #[test]
    fn works_inside_an_occupied_pool() {
        use rayon::prelude::*;
        let sums: Vec<usize> = (0..64usize)
            .into_par_iter()
            .map(|k| {
                let sum = AtomicUsize::new(0);
                Team::with(4, 10, |team| {
                    for _ in 0..50 {
                        team.run(10, &|_, i| {
                            sum.fetch_add(i * k, Ordering::Relaxed);
                        });
                    }
                });
                sum.into_inner()
            })
            .collect();
        assert!(sums.iter().enumerate().all(|(k, &s)| s == 50 * 45 * k));
    }
}
