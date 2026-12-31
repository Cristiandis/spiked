//! Finds out why frames come late. Now and then it writes one line to progress.txt
//! with how many did, and what else went on during them.
use compat::Host;
use core::sync::atomic::{AtomicU64, Ordering::Relaxed};
use nxrs::alloc::format;

const MS: u64 = 1_000_000;
/// A frame is late if it took this long, and half as long again as is usual.
const LATE_NS: u64 = 25 * MS;
/// Longer gaps are not stutter: the game was paused or is loading.
const PAUSE_NS: u64 = 3000 * MS;
const REPORT_NS: u64 = 10_000 * MS;

static PIPELINES: AtomicU64 = AtomicU64::new(0);
static PIPELINE_NS: AtomicU64 = AtomicU64::new(0);

/// Runs a pipeline creation and adds up how long it took, on whichever thread.
pub fn pipeline<R>(create: impl FnOnce() -> R) -> R {
    let start = crate::HOST.monotonic_ns();
    let result = create();
    PIPELINE_NS.fetch_add(crate::HOST.monotonic_ns() - start, Relaxed);
    PIPELINES.fetch_add(1, Relaxed);
    result
}

/// A running total, and what it was at the last frame.
struct Total(AtomicU64);

impl Total {
    fn step(&self, now: u64) -> u64 {
        now.saturating_sub(self.0.swap(now, Relaxed))
    }
}

macro_rules! counters {
    ($($name:ident)*) => { $(static $name: AtomicU64 = AtomicU64::new(0);)* };
}
// Since the last report. Only the thread that presents touches these.
counters! { LAST USUAL REPORTED FRAMES LATE WORST DISK_US SHADERS SHADER_NS SAVES }

static SEEN_DISK: Total = Total(AtomicU64::new(0));
static SEEN_PIPELINES: Total = Total(AtomicU64::new(0));
static SEEN_PIPELINE_NS: Total = Total(AtomicU64::new(0));

/// The thread pointer of the thread that presents.
static RENDERER: AtomicU64 = AtomicU64::new(0);

pub fn on_render_thread() -> bool {
    let renderer = RENDERER.load(Relaxed);
    renderer != 0 && crate::HOST.thread_pointer() == renderer
}

/// Called for each frame the engine presents.
pub fn frame() {
    RENDERER.store(crate::HOST.thread_pointer(), Relaxed);
    let now = crate::HOST.monotonic_ns();
    let last = LAST.swap(now, Relaxed);
    let disk = SEEN_DISK.step(crate::slow::DISK_US.load(Relaxed));
    let pipelines = SEEN_PIPELINES.step(PIPELINES.load(Relaxed));
    let pipeline_ns = SEEN_PIPELINE_NS.step(PIPELINE_NS.load(Relaxed));
    let gap = now.saturating_sub(last);
    if last == 0 || gap > PAUSE_NS {
        return;
    }
    FRAMES.fetch_add(1, Relaxed);
    let usual = match USUAL.load(Relaxed) {
        0 => gap,
        usual => usual,
    };
    USUAL.store((usual * 31 + gap) / 32, Relaxed);
    if gap > LATE_NS && gap > usual + usual / 2 {
        LATE.fetch_add(1, Relaxed);
        WORST.fetch_max(gap, Relaxed);
        DISK_US.fetch_add(disk, Relaxed);
        SHADERS.fetch_add(pipelines, Relaxed);
        SHADER_NS.fetch_add(pipeline_ns, Relaxed);
        SAVES.fetch_add(u64::from(crate::ramfs::ACTIVE.load(Relaxed)), Relaxed);
    }
    if now - REPORTED.load(Relaxed) < REPORT_NS {
        return;
    }
    REPORTED.store(now, Relaxed);
    let take = |counter: &AtomicU64| counter.swap(0, Relaxed);
    let (frames, late, worst) = (take(&FRAMES), take(&LATE), take(&WORST));
    let (disk, shaders, shader_ns, saves) = (take(&DISK_US), take(&SHADERS), take(&SHADER_NS), take(&SAVES));
    if late != 0 {
        crate::log::line(&format!(
            "late frames: {late} of {frames}, worst {} ms, usual {} ms; during them: files {} ms, {shaders} pipelines {} ms, database save in {saves}",
            worst / MS, usual / MS, disk / 1000, shader_ns / MS,
        ));
    }
}
