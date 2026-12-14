use image::RgbaImage;
use resvg::{tiny_skia, usvg};

const APP: &str = include_str!("../assets/brand/app-icon.svg");
const APP_SMALL: &str = include_str!("../assets/brand/app-icon-small.svg");
const TEMPLATE: &str = include_str!("../assets/brand/tray-template.svg");

#[must_use]
pub fn raster(svg: &str, size: u32) -> Option<RgbaImage> {
    let tree = usvg::Tree::from_str(svg, &usvg::Options::default()).ok()?;
    let mut pixmap = tiny_skia::Pixmap::new(size, size)?;
    #[allow(clippy::cast_precision_loss)]
    let scale = size as f32 / tree.size().width();
    resvg::render(
        &tree,
        tiny_skia::Transform::from_scale(scale, scale),
        &mut pixmap.as_mut(),
    );
    RgbaImage::from_raw(size, size, pixmap.take_demultiplied())
}

#[must_use]
pub fn app_icon(size: u32) -> Option<RgbaImage> {
    raster(if size < 32 { APP_SMALL } else { APP }, size)
}

#[must_use]
pub fn tray_icon(size: u32, [red, green, blue]: [u8; 3]) -> Option<RgbaImage> {
    let mut icon = raster(TEMPLATE, size)?;
    for pixel in icon.pixels_mut() {
        if pixel.0[3] > 0 {
            pixel.0 = [red, green, blue, pixel.0[3]];
        }
    }
    Some(icon)
}
