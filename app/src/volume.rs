//! A game's own volume in the Windows mixer: its processes' audio sessions on the default output device.
use crossbeam_channel::{unbounded, Sender};
use std::sync::OnceLock;

enum Msg {
    Get(Vec<u32>, Box<dyn FnOnce(Option<f32>) + Send>),
    Set(Vec<u32>, f32),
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
        Msg::Get(pids, done) => done(sys::get(&pids)),
        Msg::Set(pids, v) => {
            if let Err(e) = sys::set(&pids, v) {
                log::warn!("volume: {e:#}");
            }
        }
    }
}

/// The game's volume (0–1), or None when none of `pids` is playing sound; `done` runs on the worker.
pub fn get(pids: Vec<u32>, done: impl FnOnce(Option<f32>) + Send + 'static) {
    let _ = worker().send(Msg::Get(pids, Box::new(done)));
}

pub fn set(pids: Vec<u32>, v: f32) {
    let _ = worker().send(Msg::Set(pids, v.clamp(0.0, 1.0)));
}

#[cfg(windows)]
mod sys {
    use windows::core::Interface;
    use windows::Win32::Media::Audio::*;
    use windows::Win32::System::Com::*;

    pub fn init() {
        // SAFETY: once per thread, before any COM call.
        unsafe {
            let _ = CoInitializeEx(None, COINIT_MULTITHREADED);
        }
    }

    /// The sessions of `pids` on the default output device.
    fn sessions(pids: &[u32]) -> windows::core::Result<Vec<ISimpleAudioVolume>> {
        // SAFETY: COM calls on an initialized thread; interfaces are released on drop.
        unsafe {
            let en: IMMDeviceEnumerator = CoCreateInstance(&MMDeviceEnumerator, None, CLSCTX_ALL)?;
            let dev = en.GetDefaultAudioEndpoint(eRender, eConsole)?;
            let mgr: IAudioSessionManager2 = dev.Activate(CLSCTX_ALL, None)?;
            let list = mgr.GetSessionEnumerator()?;
            let mut out = Vec::new();
            for i in 0..list.GetCount()? {
                let Ok(s) = list.GetSession(i) else { continue };
                let Ok(s2) = s.cast::<IAudioSessionControl2>() else { continue };
                if s2.GetProcessId().is_ok_and(|p| pids.contains(&p)) {
                    if let Ok(v) = s.cast::<ISimpleAudioVolume>() {
                        out.push(v);
                    }
                }
            }
            Ok(out)
        }
    }

    pub fn get(pids: &[u32]) -> Option<f32> {
        let s = sessions(pids).ok()?;
        // SAFETY: valid interface.
        s.iter().filter_map(|v| unsafe { v.GetMasterVolume() }.ok()).reduce(f32::max)
    }

    pub fn set(pids: &[u32], v: f32) -> anyhow::Result<()> {
        for s in sessions(pids)? {
            // SAFETY: valid interface; a null event context is allowed.
            unsafe { s.SetMasterVolume(v, std::ptr::null())? };
        }
        Ok(())
    }
}

#[cfg(not(windows))]
mod sys {
    pub fn init() {}
    pub fn get(_: &[u32]) -> Option<f32> {
        None
    }
    pub fn set(_: &[u32], _: f32) -> anyhow::Result<()> {
        Ok(())
    }
}
