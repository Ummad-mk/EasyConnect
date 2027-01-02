//! Embedded official EasyConnect logo (`assests/easyconnect.png`) cached as one GPUI
//! `RenderImage` so zero external path lookups or repeated decodes occur at runtime.

use std::sync::{Arc, OnceLock};

use gpui_kit::RenderImage;

/// Cache themed artwork and blend its outer edges into the native material.
pub fn artwork(kind: Art, dark: bool) -> Arc<RenderImage> {
    static IMAGES: [OnceLock<Arc<RenderImage>>; 6] = [const { OnceLock::new() }; 6];
    let bytes: &[u8] = match (kind, dark) {
        (Art::Folder, true) => include_bytes!("../../../assests/folder_dark.png"),
        (Art::Folder, false) => include_bytes!("../../../assests/folder_light.png"),
        (Art::Phone, true) => include_bytes!("../../../assests/phone_dark.png"),
        (Art::Phone, false) => include_bytes!("../../../assests/phone_light.png"),
        (Art::Wave, true) => include_bytes!("../../../assests/wave_dark.png"),
        (Art::Wave, false) => include_bytes!("../../../assests/wave_light.png"),
    };
    IMAGES[kind as usize * 2 + usize::from(dark)]
        .get_or_init(|| {
            let mut bitmap = image::load_from_memory(bytes)
                .expect("embedded UI art")
                .into_rgba8();
            let (w, h) = bitmap.dimensions();
            for (x, y, pixel) in bitmap.enumerate_pixels_mut() {
                let dx = x.min(w - 1 - x) as f32;
                let dy = y.min(h - 1 - y) as f32;
                let fade = match kind {
                    Art::Phone => (dx / 12.).min(dy / 5.),
                    Art::Folder => (dx / 100.).min(dy / 18.),
                    Art::Wave => (dx / 85.).min(dy / 25.),
                };
                pixel[3] = (255. * fade.min(1.)) as u8;
                pixel.0.swap(0, 2);
            }
            Arc::new(RenderImage::new(vec![image::Frame::new(bitmap)]))
        })
        .clone()
}

#[derive(Clone, Copy)]
pub enum Art {
    Folder,
    Phone,
    Wave,
}

/// Official high-resolution EasyConnect brand mark (`1423x1474` PNG, aspect ratio preserved).
pub fn app_logo_image() -> Option<Arc<RenderImage>> {
    static LOGO: OnceLock<Option<Arc<RenderImage>>> = OnceLock::new();
    LOGO.get_or_init(|| {
        let bytes = include_bytes!("../../../assests/easyconnect.png");
        let dyn_img = image::load_from_memory(bytes).ok()?;
        let resized = dyn_img.resize(96, 96, image::imageops::FilterType::Lanczos3);
        let mut rgba = resized.into_rgba8();
        // GPUI's DirectX image atlas expects BGRA byte order.
        for px in rgba.as_chunks_mut::<4>().0 {
            px.swap(0, 2);
        }
        Some(Arc::new(RenderImage::new(vec![image::Frame::new(rgba)])))
    })
    .clone()
}
