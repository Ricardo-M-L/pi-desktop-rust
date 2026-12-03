use std::sync::{
    LazyLock,
    atomic::{AtomicBool, Ordering},
};

static PLAYING: AtomicBool = AtomicBool::new(false);
static TONE: LazyLock<Vec<u8>> = LazyLock::new(|| {
    // Original notification card: a 160 ms, 880 Hz sine with an exponential attack and decay.
    const RATE: u32 = 22050;
    let samples = RATE * 16 / 100;
    let bytes = samples * 2;
    let mut wav = Vec::with_capacity(44 + bytes as usize);
    wav.extend_from_slice(b"RIFF");
    wav.extend_from_slice(&(36 + bytes).to_le_bytes());
    wav.extend_from_slice(b"WAVEfmt ");
    wav.extend_from_slice(&16_u32.to_le_bytes());
    wav.extend_from_slice(&1_u16.to_le_bytes());
    wav.extend_from_slice(&1_u16.to_le_bytes());
    wav.extend_from_slice(&RATE.to_le_bytes());
    wav.extend_from_slice(&(RATE * 2).to_le_bytes());
    wav.extend_from_slice(&2_u16.to_le_bytes());
    wav.extend_from_slice(&16_u16.to_le_bytes());
    wav.extend_from_slice(b"data");
    wav.extend_from_slice(&bytes.to_le_bytes());
    for i in 0..samples {
        let t = i as f32 / RATE as f32;
        let gain = if t < 0.01 {
            0.0001 * 600.0_f32.powf(t / 0.01)
        } else {
            0.06 * (1. / 600.0_f32).powf(((t - 0.01) / 0.13).min(1.))
        };
        let wave = (std::f32::consts::TAU * 880. * t).sin() * gain * i16::MAX as f32;
        wav.extend_from_slice(&(wave as i16).to_le_bytes());
    }
    wav
});
pub fn play() {
    if PLAYING.swap(true, Ordering::AcqRel) {
        return;
    }
    std::thread::spawn(|| {
        sound(&TONE);
        PLAYING.store(false, Ordering::Release);
    });
}
#[cfg(target_os = "macos")]
fn sound(data: &[u8]) {
    use std::{
        io::Write,
        process::{Command, Stdio},
    };
    if let Ok(mut file) = tempfile::Builder::new().suffix(".wav").tempfile()
        && file.write_all(data).is_ok()
        && file.flush().is_ok()
    {
        let _ = Command::new("/usr/bin/afplay")
            .arg(file.path())
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .status();
    }
}
#[cfg(windows)]
fn sound(data: &[u8]) {
    #[link(name = "winmm")]
    unsafe extern "system" {
        fn PlaySoundW(sound: *const u16, module: *mut std::ffi::c_void, flags: u32) -> i32;
    }
    // SND_MEMORY | SND_NODEFAULT uses the in-memory RIFF data synchronously on this worker.
    unsafe {
        PlaySoundW(data.as_ptr().cast(), std::ptr::null_mut(), 0x0004 | 0x0002);
    }
}
#[cfg(all(unix, not(target_os = "macos")))]
fn sound(data: &[u8]) {
    use std::{
        io::Write,
        process::Stdio,
    };
    for (cmd, args) in [
        ("pw-play", &["-"][..]),
        ("aplay", &["-q", "-"][..]),
        ("paplay", &["-"][..]),
    ] {
        if let Ok(mut child) = crate::child_process::command(cmd)
            .args(args)
            .stdin(Stdio::piped())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn()
        {
            let written = child
                .stdin
                .take()
                .is_some_and(|mut w| w.write_all(data).is_ok());
            if child.wait().is_ok_and(|s| s.success()) && written {
                break;
            }
        }
    }
}
