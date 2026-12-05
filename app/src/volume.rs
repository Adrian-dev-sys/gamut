//! The system volume: the default output device's master level, as the taskbar's volume slider sets it.
use crossbeam_channel::{unbounded, Sender};
use std::sync::OnceLock;

enum Msg {
    Get(Box<dyn FnOnce(Option<f32>) + Send>),
    Set(f32),
}

/// One COM thread for all calls; slider drags are coalesced to the last value.
fn worker() -> &'static Sender<Msg> {
    static TX: OnceLock<Sender<Msg>> = OnceLock::new();
    TX.get_or_init(|| {
        let (tx, rx) = unbounded::<Msg>();
        std::thread::Builder::new()
            .name("volume".into())
            .spawn(move || {
                sys::init();
                while let Ok(mut m) = rx.recv() {
                    // Only the newest Set matters.
                    while let Ok(next) = rx.try_recv() {
                        if let (Msg::Set(..), Msg::Set(..)) = (&m, &next) {
                            m = next;
                        } else {
                            run(m);
                            m = next;
                        }
                    }
                    run(m);
                }
            })
            .ok();
        tx
    })
}

fn run(m: Msg) {
    match m {
        Msg::Get(done) => done(sys::get().map_err(|e| log::warn!("volume: {e:#}")).ok()),
        Msg::Set(v) => {
            if let Err(e) = sys::set(v) {
                log::warn!("volume: {e:#}");
            }
        }
    }
}

/// The system volume (0–1), None without an output device; `done` runs on the worker.
pub fn get(done: impl FnOnce(Option<f32>) + Send + 'static) {
    let _ = worker().send(Msg::Get(Box::new(done)));
}

pub fn set(v: f32) {
    let _ = worker().send(Msg::Set(v.clamp(0.0, 1.0)));
}

#[cfg(windows)]
mod sys {
    use windows::Win32::Media::Audio::Endpoints::IAudioEndpointVolume;
    use windows::Win32::Media::Audio::*;
    use windows::Win32::System::Com::*;

    pub fn init() {
        // SAFETY: once per thread, before any COM call.
        unsafe {
            let _ = CoInitializeEx(None, COINIT_MULTITHREADED);
        }
    }

    fn endpoint() -> windows::core::Result<IAudioEndpointVolume> {
        // SAFETY: COM calls on an initialized thread; interfaces are released on drop.
        unsafe {
            let en: IMMDeviceEnumerator = CoCreateInstance(&MMDeviceEnumerator, None, CLSCTX_ALL)?;
            en.GetDefaultAudioEndpoint(eRender, eConsole)?.Activate(CLSCTX_ALL, None)
        }
    }

    pub fn get() -> anyhow::Result<f32> {
        // SAFETY: valid interface.
        Ok(unsafe { endpoint()?.GetMasterVolumeLevelScalar()? })
    }

    pub fn set(v: f32) -> anyhow::Result<()> {
        // SAFETY: valid interface; a null event context is allowed.
        unsafe { endpoint()?.SetMasterVolumeLevelScalar(v, std::ptr::null())? };
        Ok(())
    }
}

#[cfg(not(windows))]
mod sys {
    pub fn init() {}
    pub fn get() -> anyhow::Result<f32> {
        anyhow::bail!("no system volume here")
    }
    pub fn set(_: f32) -> anyhow::Result<()> {
        Ok(())
    }
}
