//! Connection admission helpers shared by the server, proxy and broker.
//!
//! The global connection cap bounds total threads; this module additionally
//! bounds how many of those slots one source address can hold. That keeps a
//! single host (or a misbehaving NAT client) from consuming the whole budget
//! while still allowing many users behind one address.

use std::collections::HashMap;
use std::net::IpAddr;
use std::sync::{Arc, Mutex};

/// Default per-source-address connection limit. The global default is 4096, so
/// 256 leaves room for at least sixteen distinct clients/NAT addresses.
pub const DEFAULT_MAX_PER_IP: usize = 256;

pub struct IpLimiter {
    max_per_ip: usize,
    counts: Mutex<HashMap<IpAddr, usize>>,
}

pub struct IpGuard {
    limiter: Arc<IpLimiter>,
    ip: IpAddr,
    tracked: bool,
}

impl IpLimiter {
    /// Read `FORCECRAFT_MAX_CONNECTIONS_PER_IP` (0 disables the per-IP cap).
    pub fn from_env() -> Arc<Self> {
        let max_per_ip = std::env::var("FORCECRAFT_MAX_CONNECTIONS_PER_IP")
            .ok()
            .and_then(|value| value.parse::<usize>().ok())
            .unwrap_or(DEFAULT_MAX_PER_IP);
        Arc::new(Self {
            max_per_ip,
            counts: Mutex::new(HashMap::new()),
        })
    }

    /// Reserve a slot for `ip`, or return `None` when that address is at its
    /// limit. Dropping the guard releases the slot, including on thread spawn
    /// failure or a panic in the connection handler.
    pub fn acquire(self: &Arc<Self>, ip: IpAddr) -> Option<IpGuard> {
        if self.max_per_ip == 0 {
            return Some(IpGuard {
                limiter: Arc::clone(self),
                ip,
                tracked: false,
            });
        }
        let mut counts = self
            .counts
            .lock()
            .unwrap_or_else(|error| error.into_inner());
        let count = counts.entry(ip).or_insert(0);
        if *count >= self.max_per_ip {
            return None;
        }
        *count += 1;
        Some(IpGuard {
            limiter: Arc::clone(self),
            ip,
            tracked: true,
        })
    }

    pub fn limit(&self) -> usize {
        self.max_per_ip
    }

    /// Number of currently tracked addresses (bounded by live connections).
    pub fn tracked_addresses(&self) -> usize {
        self.counts
            .lock()
            .unwrap_or_else(|error| error.into_inner())
            .len()
    }
}

impl Drop for IpGuard {
    fn drop(&mut self) {
        if !self.tracked {
            return;
        }
        let mut counts = self
            .limiter
            .counts
            .lock()
            .unwrap_or_else(|error| error.into_inner());
        if let Some(count) = counts.get_mut(&self.ip) {
            *count -= 1;
            if *count == 0 {
                counts.remove(&self.ip);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn per_ip_limit_is_independent_and_releases_slots() {
        let limiter = Arc::new(IpLimiter {
            max_per_ip: 2,
            counts: Mutex::new(HashMap::new()),
        });
        let a: IpAddr = "192.0.2.1".parse().unwrap();
        let b: IpAddr = "192.0.2.2".parse().unwrap();
        let first = limiter.acquire(a).expect("first");
        let _second = limiter.acquire(a).expect("second");
        assert!(limiter.acquire(a).is_none());
        let _other = limiter.acquire(b).expect("other address");
        drop(first);
        assert!(limiter.acquire(a).is_some());
        drop(_second);
        // Address `a` has no live slot left; only `b` is still tracked.
        assert_eq!(limiter.tracked_addresses(), 1);
    }

    #[test]
    fn zero_disables_the_per_ip_limit() {
        let limiter = Arc::new(IpLimiter {
            max_per_ip: 0,
            counts: Mutex::new(HashMap::new()),
        });
        let a: IpAddr = "192.0.2.1".parse().unwrap();
        let guards: Vec<_> = (0..1024).map(|_| limiter.acquire(a).unwrap()).collect();
        assert_eq!(limiter.tracked_addresses(), 0);
        drop(guards);
    }
}
