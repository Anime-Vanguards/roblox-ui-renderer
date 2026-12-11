//! Names for the temporary folders the unit tests make.
//!
//! A name built from the process id and the clock is not unique: the clock ticks every 100 ns on Windows, so two
//! tests that ask for the same prefix in the same tick got the same folder, and one deleted the other's. These
//! names carry a process-wide counter, so no two calls in a process agree, and the process id and the clock keep
//! a leftover of an earlier run (a pid is reused) from being picked up.

use std::path::PathBuf;
use std::sync::atomic::{AtomicU64, Ordering};

/// A new path in the temp folder, `<prefix>-<pid>-<clock>-<counter>`, unique to this call. The folder is not created.
pub(crate) fn unique(prefix: &str) -> PathBuf {
    static NEXT: AtomicU64 = AtomicU64::new(0);
    let clock = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0, |since| since.as_nanos());
    std::env::temp_dir().join(format!("{prefix}-{}-{clock}-{}", std::process::id(), NEXT.fetch_add(1, Ordering::Relaxed)))
}

#[cfg(test)]
mod tests {
    use super::unique;

    #[test]
    fn names_asked_for_in_the_same_clock_tick_differ() {
        let names: std::collections::HashSet<_> = (0..10_000).map(|_| unique("r-interface-same")).collect();
        assert_eq!(names.len(), 10_000);
    }
}
