//! Time-based one-time codes (RFC 6238), for logins that ask for one: the secret stays in the
//! store and only the current code is typed.

use anyhow::{anyhow, bail, Result};
use hmac::{Hmac, Mac};
use std::time::{SystemTime, UNIX_EPOCH};

/// The field of a credential that holds a one-time code's secret.
pub const FIELD: &str = "totp";

struct Params {
    secret: Vec<u8>,
    digits: u32,
    period: u64,
    algorithm: Algorithm,
}

#[derive(Clone, Copy)]
enum Algorithm {
    Sha1,
    Sha256,
    Sha512,
}

/// The code for now, from a base32 secret or an `otpauth://totp/...` link.
pub fn now(stored: &str) -> Result<String> {
    let secs = SystemTime::now().duration_since(UNIX_EPOCH).map(|d| d.as_secs()).unwrap_or_default();
    at(stored, secs)
}

/// The code at `unix_secs`.
pub fn at(stored: &str, unix_secs: u64) -> Result<String> {
    let p = parse(stored)?;
    let counter = (unix_secs / p.period).to_be_bytes();
    let digest: Vec<u8> = match p.algorithm {
        Algorithm::Sha1 => mac::<Hmac<sha1::Sha1>>(&p.secret, &counter),
        Algorithm::Sha256 => mac::<Hmac<sha2::Sha256>>(&p.secret, &counter),
        Algorithm::Sha512 => mac::<Hmac<sha2::Sha512>>(&p.secret, &counter),
    };
    let offset = (digest[digest.len() - 1] & 0x0f) as usize;
    let binary = u32::from_be_bytes([digest[offset] & 0x7f, digest[offset + 1], digest[offset + 2], digest[offset + 3]]);
    Ok(format!("{:0width$}", binary % 10u32.pow(p.digits), width = p.digits as usize))
}

fn mac<M: Mac + hmac::digest::KeyInit>(key: &[u8], message: &[u8]) -> Vec<u8> {
    let mut mac = <M as Mac>::new_from_slice(key).expect("HMAC takes a key of any length");
    mac.update(message);
    mac.finalize().into_bytes().to_vec()
}

fn parse(stored: &str) -> Result<Params> {
    let stored = stored.trim();
    let mut params = Params { secret: Vec::new(), digits: 6, period: 30, algorithm: Algorithm::Sha1 };
    let secret = if stored.to_ascii_lowercase().starts_with("otpauth://") {
        let url = reqwest::Url::parse(stored).map_err(|_| anyhow!("not a valid otpauth link"))?;
        if url.host_str() != Some("totp") {
            bail!("only time-based codes (otpauth://totp/) are supported");
        }
        let mut secret = None;
        for (key, value) in url.query_pairs() {
            match key.as_ref() {
                "secret" => secret = Some(value.into_owned()),
                "digits" => params.digits = value.parse().map_err(|_| anyhow!("digits is not a number"))?,
                "period" => params.period = value.parse().map_err(|_| anyhow!("period is not a number"))?,
                "algorithm" => {
                    params.algorithm = match value.to_ascii_uppercase().as_str() {
                        "SHA1" => Algorithm::Sha1,
                        "SHA256" => Algorithm::Sha256,
                        "SHA512" => Algorithm::Sha512,
                        other => bail!("unknown algorithm {other}"),
                    }
                }
                _ => {}
            }
        }
        secret.ok_or_else(|| anyhow!("the link has no secret"))?
    } else {
        stored.to_string()
    };
    if !(6..=8).contains(&params.digits) || !(5..=300).contains(&params.period) {
        bail!("codes have 6 to 8 digits and last 5 to 300 seconds");
    }
    params.secret = base32(&secret)?;
    if params.secret.len() < 10 {
        bail!("the secret is too short");
    }
    Ok(params)
}

/// RFC 4648 base32, as authenticator apps show it: spaces, dashes, lowercase and missing padding
/// are fine.
fn base32(text: &str) -> Result<Vec<u8>> {
    let mut out = Vec::new();
    let (mut buffer, mut bits) = (0u32, 0u32);
    for c in text.chars().filter(|c| !matches!(c, ' ' | '-' | '=')) {
        let value = match c.to_ascii_uppercase() {
            c @ 'A'..='Z' => c as u32 - 'A' as u32,
            c @ '2'..='7' => c as u32 - '2' as u32 + 26,
            _ => bail!("not base32"),
        };
        buffer = (buffer << 5) | value;
        bits += 5;
        if bits >= 8 {
            bits -= 8;
            out.push((buffer >> bits) as u8);
            buffer &= (1 << bits) - 1;
        }
    }
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    // RFC 6238, appendix B: the ASCII secrets "12345678901234567890" (and longer for SHA-256 and
    // SHA-512), in base32, with 8 digits.
    const SHA1: &str = "GEZDGNBVGY3TQOJQGEZDGNBVGY3TQOJQ";
    const SHA256: &str = "GEZDGNBVGY3TQOJQGEZDGNBVGY3TQOJQGEZDGNBVGY3TQOJQGEZA";
    const SHA512: &str = "GEZDGNBVGY3TQOJQGEZDGNBVGY3TQOJQGEZDGNBVGY3TQOJQGEZDGNBVGY3TQOJQGEZDGNBVGY3TQOJQGEZDGNBVGY3TQOJQGEZDGNA";

    #[test]
    fn the_rfc_6238_vectors() {
        let link = |secret: &str, alg: &str| format!("otpauth://totp/Example:alice?secret={secret}&digits=8&algorithm={alg}");
        for (secs, sha1, sha256, sha512) in [
            (59, "94287082", "46119246", "90693936"),
            (1111111109, "07081804", "68084774", "25091201"),
            (1234567890, "89005924", "91819424", "93441116"),
            (20000000000, "65353130", "77737706", "47863826"),
        ] {
            assert_eq!(at(&link(SHA1, "SHA1"), secs).unwrap(), sha1);
            assert_eq!(at(&link(SHA256, "SHA256"), secs).unwrap(), sha256);
            assert_eq!(at(&link(SHA512, "SHA512"), secs).unwrap(), sha512);
        }
    }

    #[test]
    fn a_bare_secret_as_apps_show_it() {
        // Six digits, SHA-1, 30 seconds: the last six digits of the RFC's 8-digit code.
        assert_eq!(at("gezd gnbv gy3t qojq gezd gnbv gy3t qojq", 59).unwrap(), "287082");
        assert!(now(SHA1).unwrap().len() == 6);
    }

    #[test]
    fn what_is_not_a_secret_is_refused() {
        for bad in ["", "hello world!", "ABCD", "otpauth://hotp/x?secret=GEZDGNBVGY3TQOJQ", "otpauth://totp/x", "otpauth://totp/x?secret=GEZDGNBVGY3TQOJQ&digits=12"] {
            assert!(at(bad, 0).is_err(), "{bad}");
        }
    }
}
