//! The threads a directory walk runs on, and how many of them.
//!
//! Listing a directory is almost all kernel time, and what more threads buy
//! depends on where the directories are. Once their metadata is in memory the
//! walk is bound by the processor: on a Mac with four performance and four
//! efficiency cores, four threads finish as soon as eight and use about half
//! the processor time, because past the performance cores the threads mostly
//! wait for each other inside the file system. Read from a cold disk, the same
//! walk spends its time waiting for the disk, and there every extra thread is
//! another read in flight.
//!
//! So the pool starts lean, one thread for each performance core, and watches
//! what its threads do with their time. When they are mostly waiting it goes
//! wide, to one for each core, and when they are mostly computing it goes back.
//!
//! Work is a job that may hand in more jobs. A worker keeps the jobs it makes
//! and takes the newest first, so the walk goes depth first and holds little;
//! what it cannot get to it gives, oldest first, to workers with nothing to
//! do. Threads are started only when there is work for them, so a walk of a
//! few directories starts none.

use std::sync::atomic::{AtomicBool, AtomicU64, AtomicUsize, Ordering};
use std::sync::{Condvar, Mutex, MutexGuard, OnceLock};
use std::thread::Scope;
use std::time::{Duration, Instant};

/// How many threads a walk may use.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Width {
    /// While the threads are computing.
    pub lean: usize,
    /// While they are waiting for the disk.
    pub wide: usize,
}

impl Width {
    /// The same number whatever the walk is doing.
    pub fn fixed(threads: usize) -> Width {
        let threads = threads.max(1);
        Width { lean: threads, wide: threads }
    }

    pub fn new(lean: usize, wide: usize) -> Width {
        let lean = lean.max(1);
        Width { lean, wide: wide.max(lean) }
    }

    /// One thread for each performance core, widening to one for each core.
    ///
    /// `MACLEAN_SCAN_THREADS` overrides it: `4` for a fixed number, `2-6` for
    /// a range. `RAYON_NUM_THREADS`, which limits the other walkers, is a
    /// ceiling here as well.
    pub fn for_this_mac() -> Width {
        static WIDTH: OnceLock<Width> = OnceLock::new();
        *WIDTH.get_or_init(|| {
            let mut all = std::thread::available_parallelism()
                .map(|count| count.get())
                .unwrap_or(1);
            if let Some(ceiling) = std::env::var("RAYON_NUM_THREADS")
                .ok()
                .and_then(|text| text.trim().parse::<usize>().ok())
                .filter(|ceiling| *ceiling > 0)
            {
                all = all.min(ceiling);
            }
            if let Some(width) = std::env::var("MACLEAN_SCAN_THREADS")
                .ok()
                .and_then(|text| Width::parse(&text))
            {
                return width;
            }
            // Where every core is alike there is one level, and it is all of
            // them: half of what a hyper-threaded processor reports is the
            // number that does separate work.
            let lean = sysctl_count("hw.perflevel0.logicalcpu")
                .filter(|_| sysctl_count("hw.nperflevels").unwrap_or(1) > 1)
                .or_else(|| sysctl_count("hw.physicalcpu"))
                .unwrap_or(all);
            Width::new(lean.min(all), all)
        })
    }

    fn parse(text: &str) -> Option<Width> {
        let text = text.trim();
        let number = |part: &str| {
            part.trim()
                .parse::<usize>()
                .ok()
                .filter(|value| (1..=256).contains(value))
        };
        match text.split_once('-') {
            Some((lean, wide)) => {
                let (lean, wide) = (number(lean)?, number(wide)?);
                (lean <= wide).then(|| Width::new(lean, wide))
            }
            None => number(text).map(Width::fixed),
        }
    }
}

fn sysctl_count(name: &str) -> Option<usize> {
    let name = std::ffi::CString::new(name).ok()?;
    let mut value: i32 = 0;
    let mut size = std::mem::size_of::<i32>();
    let result = unsafe {
        libc::sysctlbyname(
            name.as_ptr(),
            &mut value as *mut i32 as *mut libc::c_void,
            &mut size,
            std::ptr::null_mut(),
            0,
        )
    };
    (result == 0 && value > 0).then_some(value as usize)
}

/// What a walk used, for a trace.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Report {
    pub lean: usize,
    pub wide: usize,
    /// Threads that ran, the caller's included.
    pub threads: usize,
    /// Times the pool went wide.
    pub widened: usize,
    /// Seconds it spent wide.
    pub wide_seconds: f64,
    /// Processor time the workers used while they had work.
    pub cpu_seconds: f64,
    /// Time they had work for, summed over the workers.
    pub busy_seconds: f64,
    pub jobs: u64,
}

impl Report {
    /// The share of their time the workers were computing rather than waiting.
    pub fn duty(&self) -> f64 {
        if self.busy_seconds > 0.0 {
            (self.cpu_seconds / self.busy_seconds).min(1.0)
        } else {
            0.0
        }
    }
}

/// The jobs a worker holds. The work function hands new ones in here.
pub struct Hand<T> {
    jobs: Vec<T>,
    pushed: usize,
}

impl<T> Hand<T> {
    /// Adds a job. The last one added is the next one this worker takes.
    pub fn push(&mut self, job: T) {
        self.jobs.push(job);
        self.pushed += 1;
    }
}

/// How long the workers' time is watched before the width is reconsidered.
const WINDOW: Duration = Duration::from_millis(40);
/// How often a worker reports what it used.
const REPORT_EVERY: Duration = Duration::from_millis(8);
/// Less working time than this in a window says nothing.
const MIN_BUSY: Duration = Duration::from_millis(10);
/// Computing less than this share of the time, the threads are waiting for
/// the disk and more of them means more reads in flight.
const WIDEN_BELOW: f64 = 0.50;
/// Computing more than this share, more threads only wait for each other.
/// Measured on eight threads: about 0.45 reading a cold disk, about 0.8 with
/// everything in memory (lower than on four, because they also wait for each
/// other), so the line is drawn between the two.
const NARROW_ABOVE: f64 = 0.65;
/// Windows in a row that must say so before the pool gets narrower. Going
/// wide is worth doing at once; going back and forth is not.
const NARROW_AFTER: u32 = 2;

/// The width to use after a window in which the workers computed for `duty`
/// of their time, the `busy_windows`-th in a row in which they mostly did.
fn next_limit(duty: f64, busy_windows: u32, limit: usize, width: Width) -> usize {
    if duty < WIDEN_BELOW {
        width.wide
    } else if duty > NARROW_ABOVE && busy_windows >= NARROW_AFTER {
        width.lean
    } else {
        limit
    }
}

struct Shared<T> {
    jobs: Vec<T>,
    done: bool,
}

struct Window {
    since: Instant,
    cpu: u64,
    busy: u64,
    /// Windows in a row in which the workers were mostly computing.
    busy_windows: u32,
    wide_since: Option<Instant>,
    wide: Duration,
    widened: usize,
}

struct Core<T> {
    width: Width,
    shared: Mutex<Shared<T>>,
    /// Where workers with nothing to do wait for a job.
    wake: Condvar,
    /// Where workers beyond the current width wait for it to grow.
    bench: Condvar,
    /// Worker `i` works while `i < limit`.
    limit: AtomicUsize,
    /// Workers within the width that are waiting for a job.
    hungry: AtomicUsize,
    /// Workers started so far; the next one's index.
    started: AtomicUsize,
    cannot_start: AtomicBool,
    /// Jobs handed in and not finished.
    outstanding: AtomicUsize,
    finished: AtomicU64,
    cpu: AtomicU64,
    busy: AtomicU64,
    window: Mutex<Window>,
    trace: bool,
}

impl<T> Core<T> {
    fn lock(&self) -> MutexGuard<'_, Shared<T>> {
        self.shared.lock().unwrap_or_else(|poisoned| poisoned.into_inner())
    }

    /// Ends the walk: every worker returns from its wait.
    fn finish(&self) {
        let mut shared = self.lock();
        shared.done = true;
        self.wake.notify_all();
        self.bench.notify_all();
    }

    /// Accounts for a finished job that handed in `pushed` more.
    fn settle(&self, pushed: usize) {
        self.finished.fetch_add(1, Ordering::Relaxed);
        if pushed == 0 {
            if self.outstanding.fetch_sub(1, Ordering::AcqRel) == 1 {
                self.finish();
            }
        } else if pushed > 1 {
            self.outstanding.fetch_add(pushed - 1, Ordering::AcqRel);
        }
    }

    /// Gives the older half of `jobs` to the workers that have none.
    fn share(&self, jobs: &mut Vec<T>) {
        let give = jobs.len() / 2;
        if give == 0 {
            return;
        }
        let mut shared = self.lock();
        shared.jobs.extend(jobs.drain(..give));
        if give == 1 {
            self.wake.notify_one();
        } else {
            self.wake.notify_all();
        }
    }

    /// Waits for a job. `held` is what the worker still has, when it is
    /// standing down because the pool got narrower. `None` ends the worker.
    fn wait(&self, index: usize, held: &mut Vec<T>) -> Option<T> {
        let mut shared = self.lock();
        if !held.is_empty() {
            shared.jobs.append(held);
            self.wake.notify_all();
        }
        loop {
            if shared.done {
                return None;
            }
            if index < self.limit.load(Ordering::Relaxed) {
                if let Some(job) = shared.jobs.pop() {
                    return Some(job);
                }
                self.hungry.fetch_add(1, Ordering::Relaxed);
                shared = self
                    .wake
                    .wait(shared)
                    .unwrap_or_else(|poisoned| poisoned.into_inner());
                self.hungry.fetch_sub(1, Ordering::Relaxed);
            } else {
                shared = self
                    .bench
                    .wait(shared)
                    .unwrap_or_else(|poisoned| poisoned.into_inner());
            }
        }
    }

    /// Adds what a worker used since it last reported, and reconsiders the
    /// width when a window has passed.
    fn report(&self, cpu: u64, busy: Duration, now: Instant) {
        self.cpu.fetch_add(cpu, Ordering::Relaxed);
        self.busy.fetch_add(busy.as_nanos() as u64, Ordering::Relaxed);
        if self.width.lean == self.width.wide {
            return;
        }
        let Ok(mut window) = self.window.try_lock() else {
            return;
        };
        if now.saturating_duration_since(window.since) < WINDOW {
            return;
        }
        let cpu = self.cpu.load(Ordering::Relaxed);
        let busy = self.busy.load(Ordering::Relaxed);
        let (used, worked) = (cpu.saturating_sub(window.cpu), busy.saturating_sub(window.busy));
        if worked < MIN_BUSY.as_nanos() as u64 {
            return;
        }
        window.since = now;
        window.cpu = cpu;
        window.busy = busy;
        let duty = used as f64 / worked as f64;
        window.busy_windows = if duty > NARROW_ABOVE {
            window.busy_windows.saturating_add(1)
        } else {
            0
        };
        let limit = self.limit.load(Ordering::Relaxed);
        let next = next_limit(duty, window.busy_windows, limit, self.width);
        if self.trace {
            eprintln!("trace: walk window duty={:.2} threads={} -> {}", duty, limit, next);
        }
        if next == limit {
            return;
        }
        if next > limit {
            window.widened += 1;
            window.wide_since = Some(now);
        } else if let Some(since) = window.wide_since.take() {
            window.wide += now.saturating_duration_since(since);
        }
        self.limit.store(next, Ordering::Relaxed);
        // Taken so that no worker is between reading the width and waiting.
        let _shared = self.lock();
        self.wake.notify_all();
        self.bench.notify_all();
    }
}

/// Ends the walk if the worker it belongs to panics, so the others do not
/// wait for jobs that will never be finished.
struct Bail<'a, T>(&'a Core<T>);

impl<T> Drop for Bail<'_, T> {
    fn drop(&mut self) {
        if std::thread::panicking() {
            self.0.finish();
        }
    }
}

fn thread_cpu_nanos() -> u64 {
    let mut time = libc::timespec { tv_sec: 0, tv_nsec: 0 };
    if unsafe { libc::clock_gettime(libc::CLOCK_THREAD_CPUTIME_ID, &mut time) } != 0 {
        return 0;
    }
    (time.tv_sec as u64)
        .saturating_mul(1_000_000_000)
        .saturating_add(time.tv_nsec as u64)
}

fn start_workers<'scope, 'env, T, F>(
    core: &'env Core<T>,
    work: &'env F,
    scope: &'scope Scope<'scope, 'env>,
    wanted: usize,
) where
    T: Send + 'env,
    F: Fn(&mut Hand<T>, T) + Sync + 'env,
{
    for _ in 0..wanted {
        if core.cannot_start.load(Ordering::Relaxed) {
            return;
        }
        let limit = core.limit.load(Ordering::Relaxed);
        let Ok(index) = core
            .started
            .fetch_update(Ordering::AcqRel, Ordering::Relaxed, |started| {
                (started < limit).then_some(started + 1)
            })
        else {
            return;
        };
        let spawned = std::thread::Builder::new()
            .name(format!("maclean-walk-{}", index))
            .spawn_scoped(scope, move || worker(core, work, scope, index));
        if spawned.is_err() {
            core.started.fetch_sub(1, Ordering::AcqRel);
            core.cannot_start.store(true, Ordering::Relaxed);
            return;
        }
    }
}

fn worker<'scope, 'env, T, F>(
    core: &'env Core<T>,
    work: &'env F,
    scope: &'scope Scope<'scope, 'env>,
    index: usize,
) where
    T: Send + 'env,
    F: Fn(&mut Hand<T>, T) + Sync + 'env,
{
    let _bail = Bail(core);
    let mut hand = Hand { jobs: Vec::new(), pushed: 0 };
    let mut cpu = thread_cpu_nanos();
    let mut at = Instant::now();
    loop {
        let mine = if index < core.limit.load(Ordering::Relaxed) {
            hand.jobs.pop()
        } else {
            None
        };
        let job = match mine {
            Some(job) => job,
            None => {
                // Waiting is not work: what was used up to here is reported,
                // and the clock starts again with the next job.
                let (now, used) = (Instant::now(), thread_cpu_nanos());
                core.report(used.saturating_sub(cpu), now.saturating_duration_since(at), now);
                let Some(job) = core.wait(index, &mut hand.jobs) else {
                    return;
                };
                cpu = thread_cpu_nanos();
                at = Instant::now();
                job
            }
        };
        hand.pushed = 0;
        work(&mut hand, job);
        core.settle(hand.pushed);
        if hand.jobs.len() > 1 {
            if core.hungry.load(Ordering::Relaxed) > 0 {
                core.share(&mut hand.jobs);
            } else if core.started.load(Ordering::Relaxed) < core.limit.load(Ordering::Relaxed) {
                start_workers(core, work, scope, hand.jobs.len() - 1);
            }
        }
        let now = Instant::now();
        if now.saturating_duration_since(at) >= REPORT_EVERY {
            let used = thread_cpu_nanos();
            core.report(used.saturating_sub(cpu), now.saturating_duration_since(at), now);
            cpu = used;
            at = now;
        }
    }
}

/// Runs `work` on `first` and on every job it hands in, until none is left.
/// The calling thread is one of the workers.
pub fn run<T, F>(width: Width, first: T, work: F) -> Report
where
    T: Send,
    F: Fn(&mut Hand<T>, T) + Sync,
{
    let width = Width::new(width.lean, width.wide);
    let began = Instant::now();
    let core = Core {
        width,
        shared: Mutex::new(Shared { jobs: vec![first], done: false }),
        wake: Condvar::new(),
        bench: Condvar::new(),
        limit: AtomicUsize::new(width.lean),
        hungry: AtomicUsize::new(0),
        started: AtomicUsize::new(1),
        cannot_start: AtomicBool::new(false),
        outstanding: AtomicUsize::new(1),
        finished: AtomicU64::new(0),
        cpu: AtomicU64::new(0),
        busy: AtomicU64::new(0),
        window: Mutex::new(Window {
            since: began,
            cpu: 0,
            busy: 0,
            busy_windows: 0,
            wide_since: None,
            wide: Duration::ZERO,
            widened: 0,
        }),
        trace: std::env::var_os("MACLEAN_SCAN_TRACE").is_some(),
    };
    std::thread::scope(|scope| worker(&core, &work, scope, 0));
    let window = core.window.lock().unwrap_or_else(|poisoned| poisoned.into_inner());
    let wide = window.wide
        + window
            .wide_since
            .map(|since| since.elapsed())
            .unwrap_or_default();
    Report {
        lean: width.lean,
        wide: width.wide,
        threads: core.started.load(Ordering::Relaxed),
        widened: window.widened,
        wide_seconds: wide.as_secs_f64(),
        cpu_seconds: core.cpu.load(Ordering::Relaxed) as f64 / 1e9,
        busy_seconds: core.busy.load(Ordering::Relaxed) as f64 / 1e9,
        jobs: core.finished.load(Ordering::Relaxed),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A tree `depth` levels deep in which every node has `fan` children.
    fn nodes(depth: u32, fan: u64) -> u64 {
        (0..=depth).map(|level| fan.pow(level)).sum()
    }

    /// Walks such a tree, each job taking `pause`. Returns the jobs run, the
    /// most that ran at once, and the pool's report.
    fn walk_tree(width: Width, depth: u32, fan: u64, pause: Duration) -> (u64, usize, Report) {
        let seen = AtomicU64::new(0);
        let running = AtomicUsize::new(0);
        let most = AtomicUsize::new(0);
        let report = run(width, depth, |hand, left: u32| {
            let now = running.fetch_add(1, Ordering::SeqCst) + 1;
            most.fetch_max(now, Ordering::SeqCst);
            seen.fetch_add(1, Ordering::Relaxed);
            if !pause.is_zero() {
                // Waiting, as a read from a cold disk is.
                std::thread::sleep(pause);
            }
            if left > 0 {
                for _ in 0..fan {
                    hand.push(left - 1);
                }
            }
            running.fetch_sub(1, Ordering::SeqCst);
        });
        (seen.load(Ordering::Relaxed), most.load(Ordering::SeqCst), report)
    }

    #[test]
    fn every_job_runs_once_at_any_width() {
        for width in [Width::fixed(1), Width::fixed(3), Width::new(2, 6), Width::fixed(8)] {
            for _ in 0..20 {
                let (seen, most, report) = walk_tree(width, 6, 4, Duration::ZERO);
                assert_eq!(seen, nodes(6, 4), "{:?}", width);
                assert_eq!(report.jobs, nodes(6, 4));
                assert!(most <= width.wide, "{} ran at once with {:?}", most, width);
                assert!(report.threads <= width.wide);
            }
        }
    }

    #[test]
    fn a_single_job_starts_no_thread() {
        let report = run(Width::new(4, 8), (), |_, _| {});
        assert_eq!(report.threads, 1);
        assert_eq!(report.jobs, 1);
    }

    #[test]
    fn a_chain_of_jobs_stays_on_the_calling_thread() {
        // One directory inside another: nothing to share.
        let (seen, most, report) = walk_tree(Width::new(4, 8), 500, 1, Duration::ZERO);
        assert_eq!(seen, 501);
        assert_eq!(most, 1);
        assert_eq!(report.threads, 1);
    }

    #[test]
    fn work_that_can_be_shared_is() {
        let (seen, most, report) = walk_tree(Width::fixed(4), 3, 4, Duration::from_millis(2));
        assert_eq!(seen, nodes(3, 4));
        assert_eq!(report.threads, 4);
        assert!(most > 1, "the jobs ran one after another");
        assert!(most <= 4);
    }

    #[test]
    fn threads_that_wait_make_the_pool_wider() {
        let (seen, most, report) = walk_tree(Width::new(2, 6), 3, 6, Duration::from_millis(4));
        assert_eq!(seen, nodes(3, 6));
        assert!(report.widened >= 1, "{:?}", report);
        assert!(report.threads > 2, "{:?}", report);
        assert!(most > 2 && most <= 6, "{} ran at once", most);
        assert!(report.wide_seconds > 0.0);
        assert!(report.duty() < WIDEN_BELOW, "{:?}", report);
    }

    #[test]
    fn the_width_follows_what_the_threads_are_doing() {
        let width = Width::new(4, 8);
        assert_eq!(next_limit(0.30, 0, 4, width), 8, "waiting for the disk: wider at once");
        assert_eq!(next_limit(0.30, 0, 8, width), 8);
        assert_eq!(next_limit(0.95, 1, 8, width), 8, "one window of computing is not enough");
        assert_eq!(next_limit(0.95, NARROW_AFTER, 8, width), 4, "computing");
        assert_eq!(next_limit(0.95, 9, 4, width), 4);
        assert_eq!(next_limit(0.58, 0, 4, width), 4, "in between, it stays as it is");
        assert_eq!(next_limit(0.58, 0, 8, width), 8);
        assert!(WIDEN_BELOW < NARROW_ABOVE);
        assert!(NARROW_AFTER >= 1);
    }

    #[test]
    fn a_fixed_width_never_changes() {
        let (seen, most, report) = walk_tree(Width::fixed(2), 2, 5, Duration::from_millis(3));
        assert_eq!(seen, nodes(2, 5));
        assert_eq!(report.widened, 0);
        assert!(report.threads <= 2 && most <= 2);
    }

    #[test]
    fn a_panic_in_a_job_ends_the_walk_instead_of_hanging_it() {
        let outcome = std::panic::catch_unwind(|| {
            run(Width::fixed(4), 4u32, |hand, left: u32| {
                if left == 1 {
                    panic!("a job failed");
                }
                for _ in 0..3 {
                    hand.push(left - 1);
                }
            })
        });
        assert!(outcome.is_err());
    }

    #[test]
    fn the_thread_setting_is_a_number_or_a_range() {
        assert_eq!(Width::parse("4"), Some(Width { lean: 4, wide: 4 }));
        assert_eq!(Width::parse(" 2-6 "), Some(Width { lean: 2, wide: 6 }));
        assert_eq!(Width::parse("1"), Some(Width::fixed(1)));
        assert_eq!(Width::parse("6-2"), None);
        assert_eq!(Width::parse("0"), None);
        assert_eq!(Width::parse("many"), None);
        assert_eq!(Width::parse(""), None);
        assert_eq!(Width::new(0, 0), Width { lean: 1, wide: 1 });
        assert_eq!(Width::new(6, 2), Width { lean: 6, wide: 6 });
    }

    #[test]
    fn this_mac_has_a_width() {
        let width = Width::for_this_mac();
        assert!(width.lean >= 1);
        assert!(width.wide >= width.lean);
    }
}
