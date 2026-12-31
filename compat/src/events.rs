//! eventfd, pipes, timers, epoll, poll and ALooper. Horizon has none of the
//! Linux ones, and an event loop that is never told anything is ready never
//! runs its queued work.
use crate::sync::Mutex;
use crate::{EAGAIN, EINVAL, Host, thread};
use alloc::{collections::BTreeMap, collections::VecDeque, vec::Vec};
use core::cell::UnsafeCell;
use core::sync::atomic::{AtomicU32, Ordering::*};

const EBADF: i32 = 9;
const EPIPE: i32 = 32;
const EEXIST: i32 = 17;
const ENOENT: i32 = 2;

pub const IN: u32 = 1;
pub const OUT: u32 = 4;
pub const ERR: u32 = 8;
pub const HUP: u32 = 0x10;
const ONESHOT: u32 = 1 << 30;
const EDGE: u32 = 1 << 31;
pub const NONBLOCK: u32 = 0x800;

const BASE: i32 = 0x5000;

struct Interest {
    events: u32,
    data: u64,
    /// For edge triggering: the change count last reported.
    seen: Option<u64>,
    disabled: bool,
}

enum Kind {
    Event { count: u64, semaphore: bool },
    PipeRead(u32),
    PipeWrite(u32),
    Timer { next: Option<u64>, interval: u64, expired: u64, realtime: bool },
    Epoll(BTreeMap<i32, Interest>),
}

struct Entry {
    kind: Kind,
    flags: u32,
    changes: u64,
}

#[derive(Default)]
struct Pipe {
    data: VecDeque<u8>,
    reader_closed: bool,
    writer_closed: bool,
}

#[derive(Clone, Copy)]
struct Watch {
    ident: i32,
    events: i32,
    callback: u64,
    data: u64,
}

#[derive(Default)]
struct Looper {
    watches: BTreeMap<i32, Watch>,
    woken: bool,
}

/// What a sleeping thread waits for.
enum Watching {
    One(i32),
    Epoll(i32),
    Poll(Vec<i32>),
    Looper(u32),
}

struct Waiter {
    /// On the sleeper's stack. It takes itself off the list, under the lock,
    /// before it returns.
    word: *const AtomicU32,
    on: Watching,
}

struct State {
    waiters: Vec<Waiter>,
    files: BTreeMap<i32, Entry>,
    pipes: BTreeMap<u32, Pipe>,
    next_pipe: u32,
    loopers: BTreeMap<u32, Looper>,
}

struct Shared {
    lock: Mutex,
    state: UnsafeCell<State>,
}
// SAFETY: `state` is only touched under `lock`.
unsafe impl Sync for Shared {}

static SHARED: Shared = Shared {
    lock: Mutex::new(),
    state: UnsafeCell::new(State {
        waiters: Vec::new(),
        files: BTreeMap::new(),
        pipes: BTreeMap::new(),
        next_pipe: 0,
        loopers: BTreeMap::new(),
    }),
};

fn with<R>(host: &dyn Host, f: impl FnOnce(&mut State) -> R) -> R {
    SHARED.lock.lock(host, 0);
    // SAFETY: the lock is held.
    let r = f(unsafe { &mut *SHARED.state.get() });
    SHARED.lock.unlock(host, 0);
    r
}

impl State {
    /// Wakes the sleepers that `concerned` picks. Waking everybody for every
    /// change made each idle thread scan its descriptors, sockets included.
    fn wake(&self, host: &dyn Host, concerned: impl Fn(&Watching) -> bool) {
        for waiter in self.waiters.iter().filter(|w| concerned(&w.on)) {
            // SAFETY: on the list, so its owner has not returned.
            let word = unsafe { &*waiter.word };
            word.fetch_add(1, Release);
            host.wake(word, u32::MAX);
        }
    }

    /// `fd` changed: wakes whoever watches it.
    fn changed(&self, host: &dyn Host, fd: i32) {
        self.wake(host, |on| match on {
            Watching::One(one) => *one == fd,
            Watching::Epoll(ep) => {
                *ep == fd
                    || matches!(self.files.get(ep),
                        Some(Entry { kind: Kind::Epoll(set), .. }) if set.contains_key(&fd))
            }
            Watching::Poll(fds) => fds.contains(&fd),
            Watching::Looper(id) => {
                self.loopers.get(id).is_some_and(|l| l.watches.contains_key(&fd))
            }
        });
    }

    /// Puts the caller on the list and returns the value to `sleep` on. Called in
    /// the locked step that found nothing ready, so no change can slip between.
    fn enlist(&mut self, word: &AtomicU32, on: Watching) -> u32 {
        self.waiters.push(Waiter { word, on });
        word.load(Relaxed)
    }
}

/// Sleeps after `enlist` until a change, `deadline` (monotonic) or `slice`.
fn sleep(host: &dyn Host, word: &AtomicU32, seen: u32, deadline: Option<u64>, slice: u64) {
    let left = deadline.map_or(u64::MAX, |d| d.saturating_sub(host.monotonic_ns()));
    host.wait(word, seen, Some(left.min(slice)));
    with(host, |s| s.waiters.retain(|w| !core::ptr::eq(w.word, word)));
}

fn insert(s: &mut State, kind: Kind, flags: u32) -> i32 {
    let mut fd = BASE;
    for &used in s.files.keys() {
        if used != fd {
            break;
        }
        fd += 1;
    }
    s.files.insert(fd, Entry { kind, flags, changes: 1 });
    fd
}

pub fn owns(host: &dyn Host, fd: i32) -> bool {
    with(host, |s| s.files.contains_key(&fd))
}

pub fn eventfd(host: &dyn Host, initial: u32, flags: u32) -> i32 {
    let kind = Kind::Event { count: initial.into(), semaphore: flags & 1 != 0 };
    with(host, |s| insert(s, kind, flags))
}

/// Returns (read end, write end).
pub fn pipe(host: &dyn Host, flags: u32) -> (i32, i32) {
    with(host, |s| {
        s.next_pipe += 1;
        let id = s.next_pipe;
        s.pipes.insert(id, Pipe::default());
        (insert(s, Kind::PipeRead(id), flags), insert(s, Kind::PipeWrite(id), flags))
    })
}

pub fn timer_create(host: &dyn Host, clock: u32, flags: u32) -> i32 {
    let kind = Kind::Timer { next: None, interval: 0, expired: 0, realtime: clock == 0 };
    with(host, |s| insert(s, kind, flags))
}

/// `value == 0` disarms. With `absolute`, `value` is on the timer's clock.
pub fn timer_set(
    host: &dyn Host,
    fd: i32,
    absolute: bool,
    value: u64,
    interval: u64,
) -> Result<(), i32> {
    let (mono, real) = (host.monotonic_ns(), host.realtime_ns());
    with(host, |s| {
        let Some(Entry { kind: Kind::Timer { next, interval: i, expired, realtime }, .. }) =
            s.files.get_mut(&fd)
        else {
            return Err(EBADF);
        };
        let delay = if absolute {
            value.saturating_sub(if *realtime { real } else { mono })
        } else {
            value
        };
        *next = (value != 0).then(|| mono.saturating_add(delay));
        *i = interval;
        *expired = 0;
        s.changed(host, fd);
        Ok(())
    })
}

fn expire(entry: &mut Entry, now: u64) {
    let Kind::Timer { next, interval, expired, .. } = &mut entry.kind else { return };
    let Some(at) = *next else { return };
    if now < at {
        return;
    }
    let times = if *interval == 0 { 1 } else { (now - at) / *interval + 1 };
    *next = (*interval != 0).then(|| at + times * *interval);
    *expired += times;
    entry.changes += 1;
}

/// Ready events and a change count for one of our descriptors.
fn state_of(s: &mut State, fd: i32, now: u64) -> Option<(u32, u64)> {
    let entry = s.files.get_mut(&fd)?;
    expire(entry, now);
    let ready = match &entry.kind {
        Kind::Event { count, .. } => OUT | if *count > 0 { IN } else { 0 },
        Kind::Timer { expired, .. } => {
            if *expired > 0 { IN } else { 0 }
        }
        Kind::PipeRead(id) => s.pipes.get(id).map_or(HUP, |p| {
            (if p.data.is_empty() { 0 } else { IN }) | if p.writer_closed { HUP } else { 0 }
        }),
        Kind::PipeWrite(id) => {
            s.pipes.get(id).map_or(ERR, |p| if p.reader_closed { ERR } else { OUT })
        }
        Kind::Epoll(_) => 0,
    };
    Some((ready, entry.changes))
}

fn readiness(s: &mut State, sockets: &[PollFd], fd: i32, wanted: u32, now: u64) -> (u32, u64) {
    match state_of(s, fd, now) {
        Some((ready, changes)) => (ready & (wanted | ERR | HUP), changes),
        None => {
            let found = sockets.iter().find(|p| p.fd == fd && p.events as u32 == wanted);
            (found.map_or(0, |p| p.revents as u32 & 0xffff), 0)
        }
    }
}

/// Asks the host about all the descriptors in `wanted` that are not ours. Each
/// query is a system service round trip, so there is one per scan, and it
/// happens without our lock: otherwise every waiter and writer queues behind it.
fn scan_sockets(host: &dyn Host, wanted: impl FnOnce(&mut State) -> Vec<(i32, u32)>) -> Vec<PollFd> {
    let mut sockets: Vec<PollFd> = with(host, |s| {
        wanted(s)
            .into_iter()
            .filter(|(fd, _)| *fd >= 0 && !s.files.contains_key(fd))
            .map(|(fd, events)| PollFd { fd, events: events as i16, revents: 0 })
            .collect()
    });
    if !sockets.is_empty() {
        host.poll_sockets(&mut sockets);
    }
    sockets
}

/// How long a waiter may sleep without a notification. Sockets never notify, so
/// they are polled often. Otherwise only a timer can become ready on its own,
/// and waking every idle thread 250 times a second takes time from the others.
fn idle_slice(
    s: &State,
    sockets: &[PollFd],
    watched: impl Iterator<Item = i32>,
    now: u64,
) -> u64 {
    if !sockets.is_empty() {
        return 4_000_000;
    }
    watched
        .filter_map(|fd| match s.files.get(&fd) {
            Some(Entry { kind: Kind::Timer { next: Some(at), .. }, .. }) => {
                Some(at.saturating_sub(now))
            }
            _ => None,
        })
        .fold(50_000_000, u64::min)
}

/// `None` if `fd` is not one of ours.
///
/// # Safety
/// `out` must be writable for `len` bytes.
pub unsafe fn read(host: &dyn Host, fd: i32, out: *mut u8, len: usize) -> Option<Result<u64, i32>> {
    let word = AtomicU32::new(0);
    loop {
        let now = host.monotonic_ns();
        let (result, seen) = with(host, |s| {
            let entry = s.files.get_mut(&fd)?;
            expire(entry, now);
            let nonblock = entry.flags & NONBLOCK != 0;
            let number = |v: u64| {
                if len < 8 {
                    return Err(EINVAL);
                }
                // SAFETY: eight bytes fit, per the check.
                unsafe { out.cast::<u64>().write_unaligned(v) };
                Ok(8)
            };
            let result = match &mut entry.kind {
                Kind::Event { count, semaphore } => {
                    if *count == 0 {
                        Err(EAGAIN)
                    } else {
                        let taken = if *semaphore { 1 } else { *count };
                        number(taken).inspect(|_| *count -= taken)
                    }
                }
                Kind::Timer { expired, .. } => {
                    if *expired == 0 {
                        Err(EAGAIN)
                    } else {
                        number(*expired).inspect(|_| *expired = 0)
                    }
                }
                Kind::PipeRead(id) => match s.pipes.get_mut(id) {
                    Some(p) if !p.data.is_empty() => {
                        let n = len.min(p.data.len());
                        for (i, byte) in p.data.drain(..n).enumerate() {
                            // SAFETY: `i < len`.
                            unsafe { out.add(i).write(byte) };
                        }
                        Ok(n as u64)
                    }
                    Some(p) if !p.writer_closed => Err(EAGAIN),
                    _ => Ok(0),
                },
                _ => Err(EBADF),
            };
            let blocks = result == Err(EAGAIN) && !nonblock;
            Some((result, blocks.then(|| s.enlist(&word, Watching::One(fd)))))
        })?;
        match seen {
            Some(seen) => sleep(host, &word, seen, None, 10_000_000),
            None => return Some(result),
        }
    }
}

/// `None` if `fd` is not one of ours.
///
/// # Safety
/// `data` must be readable for `len` bytes.
pub unsafe fn write(host: &dyn Host, fd: i32, data: *const u8, len: usize) -> Option<Result<u64, i32>> {
    with(host, |s| {
        let entry = s.files.get_mut(&fd)?;
        // The descriptor that has something to read now.
        let mut ready = None;
        let result = match &mut entry.kind {
            Kind::Event { count, .. } => {
                if len < 8 {
                    Err(EINVAL)
                } else {
                    // SAFETY: eight readable bytes.
                    let add = unsafe { data.cast::<u64>().read_unaligned() };
                    *count = count.saturating_add(add);
                    entry.changes += 1;
                    ready = Some(fd);
                    Ok(8)
                }
            }
            Kind::PipeWrite(id) => {
                let id = *id;
                match s.pipes.get_mut(&id) {
                    Some(p) if !p.reader_closed => {
                        // SAFETY: per the contract.
                        p.data.extend(unsafe { core::slice::from_raw_parts(data, len) });
                        for (&reader, e) in s.files.iter_mut() {
                            if matches!(e.kind, Kind::PipeRead(other) if other == id) {
                                e.changes += 1;
                                ready = Some(reader);
                            }
                        }
                        Ok(len as u64)
                    }
                    _ => Err(EPIPE),
                }
            }
            _ => Err(EBADF),
        };
        if let Some(ready) = ready {
            s.changed(host, ready);
        }
        Some(result)
    })
}

/// False if `fd` is not one of ours.
pub fn close(host: &dyn Host, fd: i32) -> bool {
    with(host, |s| {
        let Some(entry) = s.files.remove(&fd) else { return false };
        match entry.kind {
            Kind::PipeRead(id) => s.pipes.entry(id).or_default().reader_closed = true,
            Kind::PipeWrite(id) => s.pipes.entry(id).or_default().writer_closed = true,
            _ => {}
        }
        s.pipes.retain(|_, p| !(p.reader_closed && p.writer_closed));
        for e in s.files.values_mut() {
            e.changes += 1;
            if let Kind::Epoll(set) = &mut e.kind {
                set.remove(&fd);
            }
        }
        s.wake(host, |_| true);
        true
    })
}

/// Linux drops a closed descriptor from every epoll set and looper. This does
/// the same for descriptors the host owns, such as sockets, whose numbers are
/// reused at once: a stale entry makes the next `EPOLL_CTL_ADD` fail.
pub fn forget(host: &dyn Host, fd: i32) {
    with(host, |s| {
        let mut watched = false;
        for e in s.files.values_mut() {
            if let Kind::Epoll(set) = &mut e.kind {
                watched |= set.remove(&fd).is_some();
            }
        }
        for looper in s.loopers.values_mut() {
            watched |= looper.watches.remove(&fd).is_some();
        }
        // Ordinary files come through here too, and nobody waits for those.
        if watched {
            s.wake(host, |_| true);
        }
    });
}

pub fn status_flags(host: &dyn Host, fd: i32, set: Option<u32>) -> Option<u32> {
    with(host, |s| {
        let e = s.files.get_mut(&fd)?;
        if let Some(flags) = set {
            e.flags = flags;
        }
        // O_RDWR.
        Some(2 | e.flags & NONBLOCK)
    })
}

pub fn epoll_create(host: &dyn Host) -> i32 {
    with(host, |s| insert(s, Kind::Epoll(BTreeMap::new()), 0))
}

/// `op`: 1 add, 2 delete, 3 modify.
pub fn epoll_ctl(host: &dyn Host, ep: i32, op: i32, fd: i32, events: u32, data: u64) -> Result<(), i32> {
    with(host, |s| {
        let Some(Entry { kind: Kind::Epoll(set), .. }) = s.files.get_mut(&ep) else {
            return Err(EBADF);
        };
        let interest = Interest { events, data, seen: None, disabled: false };
        let result = match (op, set.contains_key(&fd)) {
            (1, true) => Err(EEXIST),
            (1, false) | (3, true) => {
                set.insert(fd, interest);
                Ok(())
            }
            (2, true) => {
                set.remove(&fd);
                Ok(())
            }
            (2 | 3, false) => Err(ENOENT),
            _ => Err(EINVAL),
        };
        s.changed(host, ep);
        result
    })
}

/// AArch64's `struct epoll_event` (not packed, unlike x86).
#[repr(C)]
#[derive(Clone, Copy)]
pub struct EpollEvent {
    pub events: u32,
    pub data: u64,
}

fn deadline(host: &dyn Host, timeout_ns: Option<u64>) -> Option<u64> {
    timeout_ns.map(|t| host.monotonic_ns().saturating_add(t))
}

fn past(host: &dyn Host, deadline: Option<u64>) -> bool {
    deadline.is_some_and(|d| host.monotonic_ns() >= d)
}

/// # Safety
/// `out` must be writable for `max` events.
pub unsafe fn epoll_wait(
    host: &dyn Host,
    ep: i32,
    out: *mut EpollEvent,
    max: i32,
    timeout_ns: Option<u64>,
) -> Result<u64, i32> {
    if max <= 0 || out.is_null() {
        return Err(EINVAL);
    }
    let end = deadline(host, timeout_ns);
    let word = AtomicU32::new(0);
    loop {
        let now = host.monotonic_ns();
        let sockets = scan_sockets(host, |s| match s.files.get(&ep) {
            Some(Entry { kind: Kind::Epoll(set), .. }) => set
                .iter()
                .filter(|(_, i)| !i.disabled)
                .map(|(&fd, i)| (fd, i.events & 0x7fff))
                .collect(),
            _ => Vec::new(),
        });
        let found = with(host, |s| {
            // Taken out so the other descriptors can be inspected meanwhile.
            let Some(Entry { kind: Kind::Epoll(set), .. }) = s.files.get_mut(&ep) else {
                return Err(EBADF);
            };
            let mut set = core::mem::take(set);
            let mut n = 0;
            for (&fd, i) in set.iter_mut() {
                if i.disabled || n == max as usize {
                    continue;
                }
                let (ready, changes) = readiness(s, &sockets, fd, i.events & 0x7fff, now);
                let stale = i.events & EDGE != 0 && changes != 0 && i.seen == Some(changes);
                if ready == 0 || stale {
                    continue;
                }
                i.seen = Some(changes);
                i.disabled = i.events & ONESHOT != 0;
                // SAFETY: `n < max`.
                unsafe { out.add(n).write(EpollEvent { events: ready, data: i.data }) };
                n += 1;
            }
            let watched = set.iter().filter(|(_, i)| !i.disabled).map(|(&fd, _)| fd);
            let slice = idle_slice(s, &sockets, watched, now);
            if let Some(Entry { kind: Kind::Epoll(slot), .. }) = s.files.get_mut(&ep) {
                *slot = set;
            }
            let done = n != 0 || past(host, end);
            Ok((n as u64, slice, (!done).then(|| s.enlist(&word, Watching::Epoll(ep)))))
        })?;
        let (found, slice, seen) = found;
        match seen {
            Some(seen) => sleep(host, &word, seen, end, slice),
            None => return Ok(found),
        }
    }
}

#[repr(C)]
pub struct PollFd {
    pub fd: i32,
    pub events: i16,
    pub revents: i16,
}

/// # Safety
/// `fds` must point to `count` entries.
pub unsafe fn poll(host: &dyn Host, fds: *mut PollFd, count: usize, timeout_ns: Option<u64>) -> u64 {
    let entries: &mut [PollFd] = if count == 0 {
        &mut []
    } else {
        // SAFETY: per the contract.
        unsafe { core::slice::from_raw_parts_mut(fds, count) }
    };
    let end = deadline(host, timeout_ns);
    let word = AtomicU32::new(0);
    loop {
        let now = host.monotonic_ns();
        let sockets = scan_sockets(host, |_| {
            entries.iter().map(|p| (p.fd, p.events as u32)).collect()
        });
        let (ready, slice, seen) = with(host, |s| {
            let mut n = 0;
            for p in entries.iter_mut() {
                p.revents = 0;
                if p.fd >= 0 {
                    p.revents = readiness(s, &sockets, p.fd, p.events as u32, now).0 as i16;
                }
                n += u64::from(p.revents != 0);
            }
            let slice = idle_slice(s, &sockets, entries.iter().map(|p| p.fd), now);
            let done = n != 0 || past(host, end);
            let on = || Watching::Poll(entries.iter().map(|p| p.fd).collect());
            (n, slice, (!done).then(|| s.enlist(&word, on())))
        });
        match seen {
            Some(seen) => sleep(host, &word, seen, end, slice),
            None => return ready,
        }
    }
}

// --- ALooper ----------------------------------------------------------------

const POLL_WAKE: i32 = -1;
const POLL_CALLBACK: i32 = -2;
const POLL_TIMEOUT: i32 = -3;
const POLL_ERROR: i32 = -4;

/// The handle is the owning thread's id.
pub fn looper_prepare(host: &dyn Host) -> u64 {
    let id = thread::id(host);
    with(host, |s| {
        s.loopers.entry(id).or_default();
    });
    id.into()
}

pub fn looper_for_thread(host: &dyn Host) -> u64 {
    let id = thread::id(host);
    with(host, |s| if s.loopers.contains_key(&id) { id.into() } else { 0 })
}

#[allow(clippy::too_many_arguments)]
pub fn looper_add(
    host: &dyn Host,
    looper: u64,
    fd: i32,
    ident: i32,
    events: i32,
    callback: u64,
    data: u64,
) -> i32 {
    let watch = Watch { ident, events, callback, data };
    let ok = with(host, |s| {
        let id = looper as u32;
        let added = s.loopers.get_mut(&id).map(|l| l.watches.insert(fd, watch)).is_some();
        s.wake(host, |on| matches!(on, Watching::Looper(l) if *l == id));
        added
    });
    if ok { 1 } else { -1 }
}

pub fn looper_remove(host: &dyn Host, looper: u64, fd: i32) -> i32 {
    with(host, |s| {
        s.loopers
            .get_mut(&(looper as u32))
            .and_then(|l| l.watches.remove(&fd))
            .is_some()
    })
    .into()
}

pub fn looper_wake(host: &dyn Host, looper: u64) {
    with(host, |s| {
        if let Some(l) = s.loopers.get_mut(&(looper as u32)) {
            l.woken = true;
        }
        s.wake(host, |on| matches!(on, Watching::Looper(l) if *l == looper as u32));
    });
}

fn looper_wanted(events: i32) -> u32 {
    (if events & 1 != 0 { IN } else { 0 }) | (if events & 2 != 0 { OUT } else { 0 })
}

/// ALooper's event bits differ from poll's.
fn to_looper(ready: u32) -> i32 {
    [(IN, 1), (OUT, 2), (ERR, 4), (HUP, 8)]
        .iter()
        .filter(|b| ready & b.0 != 0)
        .fold(0, |v, b| v | b.1)
}

/// # Safety
/// The out pointers must be null or writable, and callbacks valid.
pub unsafe fn looper_poll(
    host: &dyn Host,
    timeout_ms: i32,
    out_fd: *mut i32,
    out_events: *mut i32,
    out_data: *mut u64,
) -> i32 {
    let id = thread::id(host);
    let end = deadline(host, u64::try_from(timeout_ms).ok().map(|ms| ms * 1_000_000));
    let word = AtomicU32::new(0);
    loop {
        let now = host.monotonic_ns();
        let sockets = scan_sockets(host, |s| {
            s.loopers.get(&id).map_or_else(Vec::new, |l| {
                l.watches.iter().map(|(&fd, w)| (fd, looper_wanted(w.events))).collect()
            })
        });
        let step = with(host, |s| {
            let Some(looper) = s.loopers.get_mut(&id) else { return Err(POLL_ERROR) };
            if core::mem::take(&mut looper.woken) {
                return Err(POLL_WAKE);
            }
            let watches: Vec<(i32, Watch)> = looper.watches.iter().map(|(&f, &w)| (f, w)).collect();
            let slice = idle_slice(s, &sockets, watches.iter().map(|w| w.0), now);
            let ready = watches
                .into_iter()
                .filter_map(|(fd, w)| {
                    let ready = readiness(s, &sockets, fd, looper_wanted(w.events), now).0;
                    (ready != 0).then(|| (fd, w, to_looper(ready)))
                })
                .collect::<Vec<_>>();
            let done = !ready.is_empty() || past(host, end);
            Ok((ready, slice, (!done).then(|| s.enlist(&word, Watching::Looper(id)))))
        });
        let (ready, slice, seen) = match step {
            Ok(r) => r,
            Err(code) => return code,
        };
        let mut called = false;
        for &(fd, w, events) in &ready {
            if w.callback != 0 {
                // SAFETY: an `ALooper_callbackFunc` registered by the caller.
                let f: extern "C" fn(i32, i32, u64) -> i32 =
                    unsafe { core::mem::transmute(w.callback as *const u8) };
                called = true;
                if f(fd, events, w.data) == 0 {
                    looper_remove(host, id.into(), fd);
                }
            }
        }
        if called {
            return POLL_CALLBACK;
        }
        if let Some(&(fd, w, events)) = ready.first() {
            // SAFETY: per the contract.
            unsafe {
                if !out_fd.is_null() {
                    out_fd.write(fd);
                }
                if !out_events.is_null() {
                    out_events.write(events);
                }
                if !out_data.is_null() {
                    out_data.write(w.data);
                }
            }
            return w.ident;
        }
        match seen {
            Some(seen) => sleep(host, &word, seen, end, slice),
            None => return POLL_TIMEOUT,
        }
    }
}
