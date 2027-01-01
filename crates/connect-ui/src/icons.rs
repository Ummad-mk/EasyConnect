//! Embedded official EasyConnect logo (`assests/easyconnect.png`) cached as one GPUI
//! `RenderImage` so zero external path lookups or repeated decodes occur at runtime.

use std::sync::{Arc, OnceLock};

use gpui_kit::RenderImage;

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
