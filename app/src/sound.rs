//! Short sounds made in code: no audio files to ship.
use std::sync::OnceLock;

pub const RATE: u32 = 44_100;

/// 16-bit mono PCM as a WAV file.
pub fn wav(pcm: &[i16]) -> Vec<u8> {
    let data = (pcm.len() * 2) as u32;
    let mut w = Vec::with_capacity(44 + data as usize);
    w.extend(b"RIFF");
    w.extend((36 + data).to_le_bytes());
    w.extend(b"WAVEfmt ");
    w.extend(16u32.to_le_bytes());
    w.extend(1u16.to_le_bytes());
    w.extend(1u16.to_le_bytes());
    w.extend(RATE.to_le_bytes());
    w.extend((RATE * 2).to_le_bytes());
    w.extend(2u16.to_le_bytes());
    w.extend(16u16.to_le_bytes());
    w.extend(b"data");
    w.extend(data.to_le_bytes());
    pcm.iter().for_each(|s| w.extend(s.to_le_bytes()));
    w
}

/// Plays a WAV without waiting; it must live as long as the program.
#[cfg(windows)]
pub fn play(wav: &'static [u8]) {
    use windows_sys::Win32::Media::Audio::*;
    // SAFETY: the WAV is 'static, as SND_ASYNC needs.
    unsafe { PlaySoundW(wav.as_ptr().cast(), std::ptr::null_mut(), SND_MEMORY | SND_ASYNC | SND_NODEFAULT) };
}

#[cfg(not(windows))]
pub fn play(_: &'static [u8]) {}

/// Achievement chime: three rising bell notes.
pub fn chime() {
    static WAV: OnceLock<Vec<u8>> = OnceLock::new();
    play(WAV.get_or_init(|| {
        let pcm: Vec<i16> = (0..RATE * 13 / 10)
            .map(|i| {
                let t = i as f32 / RATE as f32;
                let note = |at: f32, hz: f32| {
                    let t = t - at;
                    if t < 0.0 {
                        return 0.0;
                    }
                    let wave = |k: f32| (std::f32::consts::TAU * hz * k * t).sin();
                    // A 4 ms attack avoids a click.
                    (t / 0.004).min(1.0) * (-t / 0.28).exp() * (wave(1.0) + 0.35 * wave(2.0) + 0.12 * wave(3.01))
                };
                let v = note(0.0, 659.3) + note(0.09, 987.8) + note(0.18, 1318.5);
                // Fades to silence at the end.
                let end = ((1.3 - t) / 0.1).clamp(0.0, 1.0);
                (v * 0.14 * end * i16::MAX as f32) as i16
            })
            .collect();
        wav(&pcm)
    }));
}
