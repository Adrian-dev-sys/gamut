//! Web images for egui (descriptions, achievement icons): HTTPS only, through Gamut's own client, with a size cap.
use egui::load::{Bytes, BytesLoadResult, BytesLoader, BytesPoll, LoadError};
use egui::Context;
use std::collections::HashMap;
use std::sync::{Arc, Mutex};

/// Larger files aren't images worth showing in a description.
const MAX: u64 = 25 * 1024 * 1024;

#[derive(Clone)]
enum Entry {
    Pending,
    Ready(Arc<[u8]>, Option<String>),
    Failed(String),
}

#[derive(Default)]
pub struct Web {
    cache: Arc<Mutex<HashMap<String, Entry>>>,
}

/// Call before `egui_extras::install_image_loaders`.
pub fn install(ctx: &Context) {
    ctx.add_bytes_loader(Arc::new(Web::default()));
}

fn web(uri: &str) -> bool {
    ["http://", "https://"].iter().any(|p| uri.get(..p.len()).is_some_and(|u| u.eq_ignore_ascii_case(p)))
}

fn fetch(uri: &str) -> Result<(Vec<u8>, Option<String>), String> {
    let url = gamut_core::http::secure(uri);
    let host = url.split('/').nth(2).unwrap_or_default().to_string();
    // Newer Steam achievement icons are only on its shared CDN.
    let mut r = gamut_core::http::call_image(&url).map_err(|e| format!("couldn't load an image from {host}: {e}"))?;
    let mime = r.headers().get("content-type").and_then(|v| v.to_str().ok()).map(str::to_string);
    let bytes = r.body_mut().with_config().limit(MAX).read_to_vec().map_err(|e| format!("couldn't load an image from {host}: {e}"))?;
    Ok((bytes, mime))
}

impl BytesLoader for Web {
    fn id(&self) -> &str {
        concat!(module_path!(), "::Web")
    }

    fn load(&self, ctx: &Context, uri: &str) -> BytesLoadResult {
        if !web(uri) {
            return Err(LoadError::NotSupported);
        }
        let mut cache = self.cache.lock().unwrap();
        match cache.get(uri).cloned() {
            Some(Entry::Ready(bytes, mime)) => Ok(BytesPoll::Ready { size: None, bytes: Bytes::Shared(bytes), mime }),
            Some(Entry::Failed(e)) => Err(LoadError::Loading(e)),
            Some(Entry::Pending) => Ok(BytesPoll::Pending { size: None }),
            None => {
                cache.insert(uri.to_string(), Entry::Pending);
                drop(cache);
                let (uri, cache, ctx) = (uri.to_string(), self.cache.clone(), ctx.clone());
                std::thread::spawn(move || {
                    let entry = match fetch(&uri) {
                        Ok((b, mime)) => Entry::Ready(b.into(), mime),
                        Err(e) => {
                            log::warn!("{e}");
                            Entry::Failed(e)
                        }
                    };
                    // Forgotten meanwhile: don't keep it.
                    let kept = match cache.lock().unwrap().get_mut(&uri) {
                        Some(slot) => {
                            *slot = entry;
                            true
                        }
                        None => false,
                    };
                    if kept {
                        ctx.request_repaint();
                    }
                });
                Ok(BytesPoll::Pending { size: None })
            }
        }
    }

    fn forget(&self, uri: &str) {
        self.cache.lock().unwrap().remove(uri);
    }

    fn forget_all(&self) {
        self.cache.lock().unwrap().clear();
    }

    fn byte_size(&self) -> usize {
        self.cache.lock().unwrap().values().map(|e| if let Entry::Ready(b, _) = e { b.len() } else { 0 }).sum()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_web_addresses_and_plain_http_fails_safely() {
        let ctx = Context::default();
        let w = Web::default();
        assert!(matches!(w.load(&ctx, "file://c/x.png"), Err(LoadError::NotSupported)));
        assert!(matches!(w.load(&ctx, "bytes://x.png"), Err(LoadError::NotSupported)));
        // Upgraded to https; nothing listens on port 9, so it fails instead of loading over http.
        assert!(matches!(w.load(&ctx, "http://127.0.0.1:9/x.png"), Ok(BytesPoll::Pending { .. })));
        let failed = (0..200).any(|_| {
            std::thread::sleep(std::time::Duration::from_millis(25));
            matches!(w.load(&ctx, "http://127.0.0.1:9/x.png"), Err(LoadError::Loading(_)))
        });
        assert!(failed);
        w.forget("http://127.0.0.1:9/x.png");
        assert_eq!(w.cache.lock().unwrap().len(), 0);
    }
}
