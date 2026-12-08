//! Optional state-lock instrumentation for the persistent-session benchmark.
//!
//! The server keeps one `RwLock<State>`. When `FORCECRAFT_LOCK_STATS_SECS` is
//! set, the lock helpers record how often an acquisition had to wait, how long
//! it waited and the deepest waiter queue. The default server path performs no
//! extra atomic work: `enabled()` is a cached environment check and the
//! uncontended fast path does not start a timer.
//!
//! This is measurement only. It does not change lock ordering, guard lifetimes
//! or the state shape.

use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::OnceLock;
use std::time::Duration;

/// Counters shared by every `RwLock<T>` that uses the server lock helpers.
/// In the server only the `Arc<RwLock<State>>` takes that path.
pub struct Counters {
    pub read_total: AtomicU64,
    pub read_blocked: AtomicU64,
    pub read_wait_ns: AtomicU64,
    pub read_wait_max_ns: AtomicU64,
    pub read_queue: AtomicU64,
    pub read_queue_max: AtomicU64,
    pub read_held_ns: AtomicU64,
    pub read_held_max_ns: AtomicU64,
    pub write_total: AtomicU64,
    pub write_blocked: AtomicU64,
    pub write_wait_ns: AtomicU64,
    pub write_wait_max_ns: AtomicU64,
    pub write_queue: AtomicU64,
    pub write_queue_max: AtomicU64,
    pub write_held_ns: AtomicU64,
    pub write_held_max_ns: AtomicU64,
}

pub static COUNTERS: Counters = Counters {
    read_total: AtomicU64::new(0),
    read_blocked: AtomicU64::new(0),
    read_wait_ns: AtomicU64::new(0),
    read_wait_max_ns: AtomicU64::new(0),
    read_queue: AtomicU64::new(0),
    read_queue_max: AtomicU64::new(0),
    read_held_ns: AtomicU64::new(0),
    read_held_max_ns: AtomicU64::new(0),
    write_total: AtomicU64::new(0),
    write_blocked: AtomicU64::new(0),
    write_wait_ns: AtomicU64::new(0),
    write_wait_max_ns: AtomicU64::new(0),
    write_queue: AtomicU64::new(0),
    write_queue_max: AtomicU64::new(0),
    write_held_ns: AtomicU64::new(0),
    write_held_max_ns: AtomicU64::new(0),
};

static ENABLED: OnceLock<bool> = OnceLock::new();

fn enabled_from_env() -> bool {
    std::env::var("FORCECRAFT_LOCK_STATS_SECS")
        .ok()
        .and_then(|value| value.parse::<u64>().ok())
        .is_some_and(|secs| secs > 0)
}

/// True when the benchmark asked for lock statistics.
pub fn enabled() -> bool {
    *ENABLED.get_or_init(enabled_from_env)
}

/// Snapshot interval in seconds, or zero when instrumentation is off.
pub fn interval_secs() -> u64 {
    if !enabled() {
        return 0;
    }
    std::env::var("FORCECRAFT_LOCK_STATS_SECS")
        .ok()
        .and_then(|value| value.parse::<u64>().ok())
        .unwrap_or(0)
}

fn f64_ms(ns: u64) -> f64 {
    (ns as f64) / 1_000_000.0
}

/// One-line JSON snapshot with cumulative counters.
pub fn snapshot() -> String {
    let c = &COUNTERS;
    format!(
        concat!(
            "{{\"read\":{},\"read_blocked\":{},\"read_wait_ms\":{:.3},",
            "\"read_wait_max_ms\":{:.3},\"read_queue\":{},\"read_queue_max\":{},",
            "\"read_held_ms\":{:.3},\"read_held_max_ms\":{:.3},",
            "\"write\":{},\"write_blocked\":{},\"write_wait_ms\":{:.3},",
            "\"write_wait_max_ms\":{:.3},\"write_queue\":{},\"write_queue_max\":{},",
            "\"write_held_ms\":{:.3},\"write_held_max_ms\":{:.3}}}"
        ),
        c.read_total.load(Ordering::Relaxed),
        c.read_blocked.load(Ordering::Relaxed),
        f64_ms(c.read_wait_ns.load(Ordering::Relaxed)),
        f64_ms(c.read_wait_max_ns.load(Ordering::Relaxed)),
        c.read_queue.load(Ordering::Relaxed),
        c.read_queue_max.load(Ordering::Relaxed),
        f64_ms(c.read_held_ns.load(Ordering::Relaxed)),
        f64_ms(c.read_held_max_ns.load(Ordering::Relaxed)),
        c.write_total.load(Ordering::Relaxed),
        c.write_blocked.load(Ordering::Relaxed),
        f64_ms(c.write_wait_ns.load(Ordering::Relaxed)),
        f64_ms(c.write_wait_max_ns.load(Ordering::Relaxed)),
        c.write_queue.load(Ordering::Relaxed),
        c.write_queue_max.load(Ordering::Relaxed),
        f64_ms(c.write_held_ns.load(Ordering::Relaxed)),
        f64_ms(c.write_held_max_ns.load(Ordering::Relaxed)),
    )
}

/// Record an acquisition that did not wait.
pub fn read_fast() {
    COUNTERS.read_total.fetch_add(1, Ordering::Relaxed);
}

/// Record an acquisition that had to wait for the shared lock to clear.
pub fn read_slow(waited: Duration) {
    let waited = waited.as_nanos().min(u64::MAX as u128) as u64;
    let c = &COUNTERS;
    c.read_total.fetch_add(1, Ordering::Relaxed);
    c.read_blocked.fetch_add(1, Ordering::Relaxed);
    c.read_wait_ns.fetch_add(waited, Ordering::Relaxed);
    c.read_wait_max_ns.fetch_max(waited, Ordering::Relaxed);
}

/// Mark a reader as queued; the value is also the current queue depth.
pub fn read_enqueue() {
    let c = &COUNTERS;
    let depth = c.read_queue.fetch_add(1, Ordering::Relaxed) + 1;
    c.read_queue_max.fetch_max(depth, Ordering::Relaxed);
}

pub fn read_dequeue() {
    COUNTERS.read_queue.fetch_sub(1, Ordering::Relaxed);
}

/// Record how long a shared guard was held. Concurrent guards overlap, so the
/// sum is thread-held time, not wall time.
pub fn read_held(held: Duration) {
    let held = held.as_nanos().min(u64::MAX as u128) as u64;
    let c = &COUNTERS;
    c.read_held_ns.fetch_add(held, Ordering::Relaxed);
    c.read_held_max_ns.fetch_max(held, Ordering::Relaxed);
}

pub fn write_held(held: Duration) {
    let held = held.as_nanos().min(u64::MAX as u128) as u64;
    let c = &COUNTERS;
    c.write_held_ns.fetch_add(held, Ordering::Relaxed);
    c.write_held_max_ns.fetch_max(held, Ordering::Relaxed);
}

pub fn write_fast() {
    COUNTERS.write_total.fetch_add(1, Ordering::Relaxed);
}

pub fn write_slow(waited: Duration) {
    let waited = waited.as_nanos().min(u64::MAX as u128) as u64;
    let c = &COUNTERS;
    c.write_total.fetch_add(1, Ordering::Relaxed);
    c.write_blocked.fetch_add(1, Ordering::Relaxed);
    c.write_wait_ns.fetch_add(waited, Ordering::Relaxed);
    c.write_wait_max_ns.fetch_max(waited, Ordering::Relaxed);
}

pub fn write_enqueue() {
    let c = &COUNTERS;
    let depth = c.write_queue.fetch_add(1, Ordering::Relaxed) + 1;
    c.write_queue_max.fetch_max(depth, Ordering::Relaxed);
}

pub fn write_dequeue() {
    COUNTERS.write_queue.fetch_sub(1, Ordering::Relaxed);
}
