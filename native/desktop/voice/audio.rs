use anyhow::{Context, Result, bail, ensure};
use cpal::{
    FromSample, Sample, SampleFormat, Stream,
    traits::{DeviceTrait, HostTrait, StreamTrait},
};
use std::{
    sync::{Arc, Mutex, mpsc},
    time::Duration,
};

const RATE: u32 = 16_000;
pub(super) const MAX_BYTES: usize = (RATE * 2 * 60 * 10) as usize + 44;

// Store mono PCM directly in its final WAV allocation. Average frames before decimating.
pub(super) struct Encoder {
    bytes: Vec<u8>,
    channels: usize,
    source_rate: u32,
    rate: u32,
    phase: u32,
    sum: f64,
    count: u32,
}
impl Encoder {
    pub(super) fn new(source_rate: u32, channels: usize) -> Result<Self> {
        ensure!(
            source_rate > 0 && channels > 0,
            "Invalid microphone configuration"
        );
        let mut bytes = Vec::with_capacity(32768);
        bytes.resize(44, 0);
        Ok(Self {
            bytes,
            channels,
            source_rate,
            rate: RATE.min(source_rate),
            phase: 0,
            sum: 0.0,
            count: 0,
        })
    }
    pub(super) fn push<T: Sample>(&mut self, samples: &[T])
    where
        f64: FromSample<T>,
    {
        for frame in samples.chunks_exact(self.channels) {
            if self.bytes.len() == MAX_BYTES {
                break;
            }
            self.sum +=
                frame.iter().map(|s| (*s).to_sample::<f64>()).sum::<f64>() / self.channels as f64;
            self.count += 1;
            self.phase += self.rate;
            if self.phase >= self.source_rate {
                self.phase -= self.source_rate;
                let pcm = (self.sum / self.count as f64).clamp(-1.0, 1.0);
                self.bytes
                    .extend_from_slice(&(pcm.to_sample::<i16>()).to_le_bytes());
                self.sum = 0.0;
                self.count = 0;
            }
        }
    }
    pub(super) fn finish(mut self) -> Result<Vec<u8>> {
        let len = self.bytes.len() as u32 - 44;
        ensure!(len > 0, "No audio recorded");
        self.bytes[..4].copy_from_slice(b"RIFF");
        self.bytes[4..8].copy_from_slice(&(len + 36).to_le_bytes());
        self.bytes[8..16].copy_from_slice(b"WAVEfmt ");
        self.bytes[16..20].copy_from_slice(&16u32.to_le_bytes());
        self.bytes[20..22].copy_from_slice(&1u16.to_le_bytes());
        self.bytes[22..24].copy_from_slice(&1u16.to_le_bytes());
        self.bytes[24..28].copy_from_slice(&self.rate.to_le_bytes());
        self.bytes[28..32].copy_from_slice(&(self.rate * 2).to_le_bytes());
        self.bytes[32..34].copy_from_slice(&2u16.to_le_bytes());
        self.bytes[34..36].copy_from_slice(&16u16.to_le_bytes());
        self.bytes[36..40].copy_from_slice(b"data");
        self.bytes[40..44].copy_from_slice(&len.to_le_bytes());
        Ok(self.bytes)
    }
}

pub(super) fn silence() -> Vec<u8> {
    let mut e = Encoder::new(8000, 1).unwrap();
    e.push(&[0i16; 80]);
    e.finish().unwrap()
}
pub(super) enum Control {
    Stop,
    Cancel,
    Error(String),
}
fn build<T>(
    device: &cpal::Device,
    config: cpal::StreamConfig,
    pcm: Arc<Mutex<Encoder>>,
    errors: mpsc::Sender<Control>,
) -> Result<Stream>
where
    T: cpal::SizedSample,
    f64: FromSample<T>,
{
    Ok(device.build_input_stream(
        config,
        move |data: &[T], _| {
            if let Ok(mut pcm) = pcm.lock() {
                pcm.push(data);
            }
        },
        move |e| {
            let _ = errors.send(Control::Error(e.to_string()));
        },
        Some(Duration::from_secs(5)),
    )?)
}
pub(super) fn record(
    rx: mpsc::Receiver<Control>,
    tx: mpsc::Sender<Control>,
    ready: impl FnOnce(),
) -> Result<Option<Vec<u8>>> {
    #[cfg(feature = "qa-input")]
    if let Some(path) = std::env::var_os("PI_DESKTOP_QA_VOICE_REALTIME_WAV") {
        return super::fixture::record(std::path::Path::new(&path), rx, ready);
    }
    #[cfg(feature = "qa-input")]
    if let Some(path) = std::env::var_os("PI_DESKTOP_QA_VOICE_WAV") {
        use std::io::Read;
        let mut audio = Vec::new();
        std::fs::File::open(path)?
            .take((MAX_BYTES + 1) as u64)
            .read_to_end(&mut audio)?;
        ensure!(
            audio.len() <= MAX_BYTES
                && audio.get(..4) == Some(b"RIFF")
                && audio.get(8..12) == Some(b"WAVE"),
            "Invalid QA WAV fixture"
        );
        ready();
        return Ok(matches!(rx.recv(), Ok(Control::Stop)).then_some(audio));
    }
    let device = cpal::default_host()
        .default_input_device()
        .context("No default microphone")?;
    let cfg = device
        .default_input_config()
        .context("Cannot access the microphone")?;
    let pcm = Arc::new(Mutex::new(Encoder::new(
        cfg.sample_rate(),
        cfg.channels() as usize,
    )?));
    let stream = match cfg.sample_format() {
        SampleFormat::I8 => build::<i8>(&device, cfg.into(), pcm.clone(), tx),
        SampleFormat::I16 => build::<i16>(&device, cfg.into(), pcm.clone(), tx),
        SampleFormat::I24 => build::<cpal::I24>(&device, cfg.into(), pcm.clone(), tx),
        SampleFormat::I32 => build::<i32>(&device, cfg.into(), pcm.clone(), tx),
        SampleFormat::I64 => build::<i64>(&device, cfg.into(), pcm.clone(), tx),
        SampleFormat::U8 => build::<u8>(&device, cfg.into(), pcm.clone(), tx),
        SampleFormat::U16 => build::<u16>(&device, cfg.into(), pcm.clone(), tx),
        SampleFormat::U24 => build::<cpal::U24>(&device, cfg.into(), pcm.clone(), tx),
        SampleFormat::U32 => build::<u32>(&device, cfg.into(), pcm.clone(), tx),
        SampleFormat::U64 => build::<u64>(&device, cfg.into(), pcm.clone(), tx),
        SampleFormat::F32 => build::<f32>(&device, cfg.into(), pcm.clone(), tx),
        SampleFormat::F64 => build::<f64>(&device, cfg.into(), pcm.clone(), tx),
        _ => bail!("Unsupported microphone sample format"),
    }?;
    stream.play()?;
    ready();
    let control = rx.recv_timeout(Duration::from_secs(600));
    drop(stream);
    match control {
        Ok(Control::Stop) | Err(mpsc::RecvTimeoutError::Timeout) => {
            let pcm = Arc::try_unwrap(pcm)
                .ok()
                .context("Microphone did not close")?
                .into_inner()
                .map_err(|_| anyhow::anyhow!("Microphone buffer unavailable"))?;
            Ok(Some(pcm.finish()?))
        }
        Ok(Control::Error(e)) => bail!("Microphone: {e}"),
        _ => Ok(None),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn voice_encodes_stereo_across_callbacks_with_a_valid_mono_wav_header() {
        let mut e = Encoder::new(48_000, 2).unwrap();
        e.push(&[0.5f32, -0.5, 0.5, 0.5]);
        e.push(&[1.0f32, 1.0, 0., 0., 0., 0., 0., 0.]);
        let wav = e.finish().unwrap();
        assert_eq!(&wav[8..16], b"WAVEfmt ");
        assert_eq!(&wav[24..28], &16000u32.to_le_bytes());
        assert_eq!(&wav[40..44], &4u32.to_le_bytes());
        assert_eq!(i16::from_le_bytes(wav[44..46].try_into().unwrap()), 16384);
        assert_eq!(&wav[46..48], &[0, 0]);
    }
}
