//! A stream encrypted in authenticated chunks: what a sealed workspace is (an archive of its
//! files), written while it is read so that it never needs to be in memory whole.
//!
//! ```text
//! "CEDARST1" | prefix (16 random bytes) | frame* where frame = last (1 byte) | length (u32 BE) | ciphertext
//! ```
//!
//! Each frame holds up to [`CHUNK`] bytes, encrypted with XChaCha20-Poly1305 under the nonce
//! `prefix || counter (u64 BE)`. The additional data binds the header, the caller's `context`
//! (which stream this is, so one can't be swapped for another) and whether the frame is the
//! last. Changed, reordered, dropped or appended frames, and a stream cut short, all fail to open.

use anyhow::{bail, ensure, Context, Result};
use chacha20poly1305::aead::rand_core::RngCore;
use chacha20poly1305::aead::{Aead, KeyInit, OsRng, Payload};
use chacha20poly1305::{XChaCha20Poly1305, XNonce};
use tokio::io::{AsyncRead, AsyncReadExt, AsyncWrite, AsyncWriteExt};
use zeroize::Zeroizing;

const MAGIC: &[u8; 8] = b"CEDARST1";
/// Plain bytes per frame.
pub const CHUNK: usize = 64 * 1024;
const TAG: usize = 16;

/// Read until `buf` is full or the input ends; how many bytes were read.
async fn fill<R: AsyncRead + Unpin>(input: &mut R, buf: &mut [u8]) -> std::io::Result<usize> {
    let mut n = 0;
    while n < buf.len() {
        let got = input.read(&mut buf[n..]).await?;
        if got == 0 {
            break;
        }
        n += got;
    }
    Ok(n)
}

fn nonce(prefix: &[u8; 16], counter: u64) -> XNonce {
    let mut n = [0u8; 24];
    n[..16].copy_from_slice(prefix);
    n[16..].copy_from_slice(&counter.to_be_bytes());
    XNonce::from(n)
}

fn aad(prefix: &[u8; 16], context: &[u8], last: bool) -> Vec<u8> {
    let mut a = Vec::with_capacity(8 + 16 + context.len() + 1);
    a.extend_from_slice(MAGIC);
    a.extend_from_slice(prefix);
    a.extend_from_slice(context);
    a.push(last as u8);
    a
}

/// Encrypt all of `input` into `output` under `key`. Returns the plain length.
pub async fn seal<R, W>(key: &[u8; 32], context: &[u8], mut input: R, mut output: W) -> Result<u64>
where
    R: AsyncRead + Unpin,
    W: AsyncWrite + Unpin,
{
    let cipher = XChaCha20Poly1305::new(key.into());
    let mut prefix = [0u8; 16];
    OsRng.fill_bytes(&mut prefix);
    output.write_all(MAGIC).await?;
    output.write_all(&prefix).await?;
    // One chunk is read ahead, to know which one is the last.
    let mut cur = Zeroizing::new(vec![0u8; CHUNK]);
    let mut next = Zeroizing::new(vec![0u8; CHUNK]);
    let mut cur_len = fill(&mut input, &mut cur).await.context("reading what is sealed")?;
    let mut counter = 0u64;
    let mut total = 0u64;
    loop {
        let next_len = if cur_len == CHUNK { fill(&mut input, &mut next).await.context("reading what is sealed")? } else { 0 };
        let last = next_len == 0;
        let sealed = cipher
            .encrypt(&nonce(&prefix, counter), Payload { msg: &cur[..cur_len], aad: &aad(&prefix, context, last) })
            .map_err(|_| anyhow::anyhow!("encryption failed"))?;
        output.write_all(&[last as u8]).await?;
        output.write_all(&(sealed.len() as u32).to_be_bytes()).await?;
        output.write_all(&sealed).await?;
        total += cur_len as u64;
        if last {
            break;
        }
        counter = counter.checked_add(1).context("stream too long")?;
        std::mem::swap(&mut cur, &mut next);
        cur_len = next_len;
    }
    output.flush().await?;
    Ok(total)
}

/// Decrypt a stream [`seal`] wrote into `output`. Every frame is checked before it is written;
/// a stream that was changed or cut short fails, after the frames that were sound.
pub async fn open<R, W>(key: &[u8; 32], context: &[u8], mut input: R, mut output: W) -> Result<u64>
where
    R: AsyncRead + Unpin,
    W: AsyncWrite + Unpin,
{
    let cipher = XChaCha20Poly1305::new(key.into());
    let mut header = [0u8; 24];
    ensure!(fill(&mut input, &mut header).await? == 24 && &header[..8] == MAGIC, "not a sealed stream");
    let mut prefix = [0u8; 16];
    prefix.copy_from_slice(&header[8..]);
    let mut counter = 0u64;
    let mut total = 0u64;
    let mut frame = vec![0u8; CHUNK + TAG];
    loop {
        let mut head = [0u8; 5];
        match fill(&mut input, &mut head).await? {
            5 => {}
            _ => bail!("the sealed stream is cut short"),
        }
        let last = match head[0] {
            0 => false,
            1 => true,
            _ => bail!("the sealed stream is damaged"),
        };
        let len = u32::from_be_bytes([head[1], head[2], head[3], head[4]]) as usize;
        ensure!((TAG..=CHUNK + TAG).contains(&len), "the sealed stream is damaged");
        ensure!(fill(&mut input, &mut frame[..len]).await? == len, "the sealed stream is cut short");
        let plain = Zeroizing::new(
            cipher
                .decrypt(&nonce(&prefix, counter), Payload { msg: &frame[..len], aad: &aad(&prefix, context, last) })
                .map_err(|_| anyhow::anyhow!("the sealed stream does not open with this key, or was changed"))?,
        );
        output.write_all(&plain).await?;
        total += plain.len() as u64;
        if last {
            let mut extra = [0u8; 1];
            ensure!(fill(&mut input, &mut extra).await? == 0, "the sealed stream has data after its end");
            break;
        }
        counter = counter.checked_add(1).context("stream too long")?;
    }
    output.flush().await?;
    Ok(total)
}

#[cfg(test)]
mod tests {
    use super::*;

    const KEY: [u8; 32] = [7; 32];

    async fn sealed(data: &[u8], context: &[u8]) -> Vec<u8> {
        let mut out = Vec::new();
        seal(&KEY, context, data, &mut out).await.unwrap();
        out
    }

    async fn opened(key: &[u8; 32], blob: &[u8], context: &[u8]) -> Result<Vec<u8>> {
        let mut out = Vec::new();
        open(key, context, blob, &mut out).await?;
        Ok(out)
    }

    #[tokio::test]
    async fn round_trips_every_size_around_the_chunk() {
        for len in [0, 1, CHUNK - 1, CHUNK, CHUNK + 1, 3 * CHUNK, 3 * CHUNK + 7] {
            let data: Vec<u8> = (0..len).map(|i| (i % 251) as u8).collect();
            let blob = sealed(&data, b"ws-1").await;
            assert_eq!(opened(&KEY, &blob, b"ws-1").await.unwrap(), data, "length {len}");
            // Nothing of the plain text shows through.
            if len >= 64 {
                assert!(!blob.windows(32).any(|w| w == &data[..32]));
            }
        }
    }

    #[tokio::test]
    async fn the_wrong_key_or_another_stream_s_context_does_not_open_it() {
        let blob = sealed(b"secret files", b"ws-1").await;
        assert!(opened(&[8; 32], &blob, b"ws-1").await.is_err());
        assert!(opened(&KEY, &blob, b"ws-2").await.is_err());
    }

    #[tokio::test]
    async fn changes_cuts_and_additions_are_caught() {
        let data = vec![42u8; 2 * CHUNK + 10];
        let blob = sealed(&data, b"ws").await;
        // A flipped bit anywhere after the header.
        for at in [30, blob.len() / 2, blob.len() - 1] {
            let mut bad = blob.clone();
            bad[at] ^= 1;
            assert!(opened(&KEY, &bad, b"ws").await.is_err(), "flip at {at}");
        }
        // Cut short: at the end, or exactly at a frame boundary (the last frame dropped).
        assert!(opened(&KEY, &blob[..blob.len() - 1], b"ws").await.is_err());
        let first_two = 24 + 2 * (5 + CHUNK + TAG);
        assert!(opened(&KEY, &blob[..first_two], b"ws").await.is_err());
        // Data after the end.
        let mut longer = blob.clone();
        longer.push(0);
        assert!(opened(&KEY, &longer, b"ws").await.is_err());
        // Two frames swapped.
        let frame = 5 + CHUNK + TAG;
        let mut swapped = blob.clone();
        let (a, b) = (24, 24 + frame);
        let first: Vec<u8> = swapped[a..a + frame].to_vec();
        let second: Vec<u8> = swapped[b..b + frame].to_vec();
        swapped[a..a + frame].copy_from_slice(&second);
        swapped[b..b + frame].copy_from_slice(&first);
        assert!(opened(&KEY, &swapped, b"ws").await.is_err());
    }

    #[tokio::test]
    async fn two_seals_of_the_same_data_differ() {
        assert_ne!(sealed(b"same", b"ws").await, sealed(b"same", b"ws").await);
    }
}
