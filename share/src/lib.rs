//! cedar-share: the service behind the website's share page. See share/README.md.

pub mod api;
pub mod config;
pub mod doubleword;
pub mod fakes;
pub mod github;
pub mod program;
pub mod ratelimit;
pub mod x;

pub use api::{router, AppState};

/// Percent-encode a query value.
pub fn urlencode(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for b in s.bytes() {
        if b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_' | b'.' | b'~') {
            out.push(b as char);
        } else {
            out.push_str(&format!("%{b:02X}"));
        }
    }
    out
}
