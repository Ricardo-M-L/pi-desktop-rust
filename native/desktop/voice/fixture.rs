//! Timed substitute for CPAL callbacks in the opt-in macOS resource comparison.
use super::audio::{Control, Encoder, MAX_BYTES};
use anyhow::{Context, Result, ensure};
use std::{
    io::Read,
    path::Path,
    sync::mpsc::{Receiver, RecvTimeoutError},
    time::{Duration, Instant},
};

pub(super) fn record(
    path: &Path,
    stop: Receiver<Control>,
    ready: impl FnOnce(),
) -> Result<Option<Vec<u8>>> {
    let mut wav = Vec::new();
    std::fs::File::open(path)?
        .take((MAX_BYTES + 1) as u64)
        .read_to_end(&mut wav)?;
    ensure!(
        wav.len() > 44
            && wav.len() <= MAX_BYTES
            && wav.get(..4) == Some(b"RIFF")
            && wav.get(8..16) == Some(b"WAVEfmt ")
            && wav.get(36..40) == Some(b"data")
            && wav[20..22] == [1, 0]
            && wav[34..36] == [16, 0],
        "Expected a canonical PCM16 QA WAV"
    );
    let channels = u16::from_le_bytes(wav[22..24].try_into()?) as usize;
    let rate = u32::from_le_bytes(wav[24..28].try_into()?);
    ensure!(
        (1..=8).contains(&channels)
            && (8000..=192000).contains(&rate)
            && (wav.len() - 44) % (2 * channels) == 0,
        "Invalid QA PCM format"
    );
    let chunk = rate as usize / 100 * channels;
    let data = wav[44..]
        .chunks_exact(2)
        .map(|b| i16::from_le_bytes([b[0], b[1]]))
        .collect::<Vec<_>>();
    drop(wav);
    ensure!(data.len() >= chunk, "QA WAV needs at least 10 ms");
    let mut pcm = Encoder::new(rate, channels)?;
    let mut at = 0;
    let start = Instant::now();
    let mut next = start;
    ready();
    loop {
        let timeout = next.saturating_duration_since(Instant::now());
        match stop.recv_timeout(timeout) {
            Ok(Control::Stop) => return Ok(Some(pcm.finish()?)),
            Ok(Control::Cancel) | Err(RecvTimeoutError::Disconnected) => return Ok(None),
            Ok(Control::Error(e)) => anyhow::bail!("{e}"),
            Err(RecvTimeoutError::Timeout) => {
                let count = chunk.min(data.len() - at);
                pcm.push(&data[at..at + count]);
                if count < chunk {
                    pcm.push(&data[..chunk - count]);
                }
                at = (at + chunk) % data.len();
                next = next
                    .checked_add(Duration::from_millis(10))
                    .context("QA clock overflow")?;
                if next.duration_since(start) >= Duration::from_secs(600) {
                    return Ok(Some(pcm.finish()?));
                }
            }
        }
    }
}
