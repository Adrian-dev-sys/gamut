//! Greyscale images: a web image's address with `PREFIX` before it (egui can only tint).
use egui::load::{ImagePoll, LoadError, SizeHint, SizedTexture, TextureLoadResult, TextureLoader, TexturePoll};
use egui::{Color32, ColorImage, Context, TextureHandle, TextureOptions};
use std::collections::HashMap;
use std::sync::{Arc, Mutex};

pub const PREFIX: &str = "gray+";

/// Call after `egui_extras::install_image_loaders`.
pub fn install(ctx: &Context) {
    ctx.add_texture_loader(Arc::new(Gray::default()));
}

// A texture loader: an image loader can't ask the others for the original (the list is locked).
#[derive(Default)]
struct Gray(Mutex<HashMap<(String, TextureOptions), TextureHandle>>);

impl TextureLoader for Gray {
    fn id(&self) -> &str {
        concat!(module_path!(), "::Gray")
    }

    fn load(&self, ctx: &Context, uri: &str, options: TextureOptions, hint: SizeHint) -> TextureLoadResult {
        let Some(source) = uri.strip_prefix(PREFIX) else { return Err(LoadError::NotSupported) };
        let mut cache = self.0.lock().unwrap();
        let key = (uri.to_string(), options);
        if let Some(t) = cache.get(&key) {
            return Ok(TexturePoll::Ready { texture: SizedTexture::from_handle(t) });
        }
        match ctx.try_load_image(source, hint)? {
            ImagePoll::Pending { size } => Ok(TexturePoll::Pending { size }),
            ImagePoll::Ready { image } => {
                let t = ctx.load_texture(uri, gray(&image), options);
                let texture = SizedTexture::from_handle(&t);
                cache.insert(key, t);
                Ok(TexturePoll::Ready { texture })
            }
        }
    }

    fn forget(&self, uri: &str) {
        self.0.lock().unwrap().retain(|k, _| k.0 != uri);
    }

    fn forget_all(&self) {
        self.0.lock().unwrap().clear();
    }

    fn byte_size(&self) -> usize {
        self.0.lock().unwrap().values().map(TextureHandle::byte_size).sum()
    }
}

fn gray(image: &ColorImage) -> ColorImage {
    let mut out = image.clone();
    for p in &mut out.pixels {
        // Premultiplied, so the alpha stays as it is.
        let y = (p.r() as u32 * 299 + p.g() as u32 * 587 + p.b() as u32 * 114) / 1000;
        *p = Color32::from_rgba_premultiplied(y as u8, y as u8, y as u8, p.a());
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn removes_color_only() {
        let px = vec![Color32::from_rgb(255, 0, 0), Color32::WHITE, Color32::from_rgba_premultiplied(0, 100, 0, 128), Color32::TRANSPARENT];
        let g = gray(&ColorImage::new([2, 2], px));
        let got: Vec<_> = g.pixels.iter().map(|p| p.to_array()).collect();
        assert_eq!(got, [[76, 76, 76, 255], [255; 4], [58, 58, 58, 128], [0; 4]]);
    }

    #[test]
    fn loads_through_egui() {
        let ctx = Context::default();
        egui_extras::install_image_loaders(&ctx);
        install(&ctx);
        let mut png = std::io::Cursor::new(Vec::new());
        image::RgbaImage::from_pixel(2, 2, image::Rgba([200, 30, 30, 255])).write_to(&mut png, image::ImageFormat::Png).unwrap();
        ctx.include_bytes("bytes://red.png", png.into_inner());
        // Other images aren't its business, and it mustn't lock up.
        for uri in ["gray+bytes://red.png", "bytes://red.png"] {
            let ready = (0..200).any(|_| {
                std::thread::sleep(std::time::Duration::from_millis(5));
                matches!(ctx.try_load_texture(uri, TextureOptions::LINEAR, SizeHint::default()), Ok(TexturePoll::Ready { .. }))
            });
            assert!(ready, "{uri}");
        }
        assert!(ctx.try_load_texture("gray+bytes://none.png", TextureOptions::LINEAR, SizeHint::default()).is_err());
    }
}
