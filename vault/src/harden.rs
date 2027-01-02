//! Keeping keys out of places memory ends up in: a core dump written when the process crashes,
//! and the view another process of the same user has of this one.
//!
//! Keys and values are wiped when they are dropped ([`zeroize`]); this is for the time they are
//! in use. It is not a defence against root, or against somebody who can already run code as the
//! server: see docs/credentials.md for what is and isn't covered.

/// Stop this process from leaving core dumps and, on Linux, from being read through `ptrace` or
/// `/proc/<pid>/mem` by other processes of its user. `CEDAR_ALLOW_CORE_DUMPS=1` leaves it as it
/// is, for debugging a crash. Returns what was done, for the log.
pub fn process() -> &'static str {
    if std::env::var("CEDAR_ALLOW_CORE_DUMPS").is_ok_and(|v| v == "1") {
        return "left as it is (CEDAR_ALLOW_CORE_DUMPS=1)";
    }
    imp()
}

#[cfg(unix)]
fn imp() -> &'static str {
    // SAFETY: both calls take plain values and change only this process's own limits and flags.
    let limited = unsafe {
        let none = libc::rlimit { rlim_cur: 0, rlim_max: 0 };
        libc::setrlimit(libc::RLIMIT_CORE, &none) == 0
    };
    #[cfg(target_os = "linux")]
    let closed = unsafe { libc::prctl(libc::PR_SET_DUMPABLE, 0, 0, 0, 0) == 0 };
    #[cfg(not(target_os = "linux"))]
    let closed = false;
    match (limited, closed) {
        (true, true) => "no core dumps, not readable by other processes",
        (true, false) => "no core dumps",
        (false, true) => "not dumpable",
        (false, false) => "could not be changed",
    }
}

#[cfg(not(unix))]
fn imp() -> &'static str {
    "not available on this system"
}

#[cfg(all(test, target_os = "linux"))]
mod tests {
    #[test]
    fn a_hardened_process_is_not_dumpable() {
        assert_eq!(super::imp(), "no core dumps, not readable by other processes");
        // SAFETY: reads this process's own flag and limit.
        unsafe {
            assert_eq!(libc::prctl(libc::PR_GET_DUMPABLE, 0, 0, 0, 0), 0);
            let mut limit = libc::rlimit { rlim_cur: 1, rlim_max: 1 };
            assert_eq!(libc::getrlimit(libc::RLIMIT_CORE, &mut limit), 0);
            assert_eq!(limit.rlim_cur, 0);
        }
    }
}
