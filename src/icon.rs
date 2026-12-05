//! The program's icon, `assets/fcop.ico` (16 ... 256 pixels, each a PNG). On Windows it is
//! also resource 1 of fcop.exe and fcop-launcher.exe (`assets/fcop.rc`, built by build.rs);
//! the macOS app's .icns is made from its largest picture (`examples/icon.rs`).

const ICO: &[u8] = include_bytes!("../assets/fcop.ico");

/// The largest picture in the .ico, as PNG bytes.
pub fn png() -> Option<&'static [u8]> {
    let n = u16::from_le_bytes(ICO.get(4..6)?.try_into().ok()?) as usize;
    (0..n)
        .filter_map(|i| {
            // directory entry: width (0 = 256), height, ..., bytes at 8, offset at 12
            let e = ICO.get(6 + 16 * i..22 + 16 * i)?;
            let side = if e[0] == 0 { 256 } else { e[0] as u32 };
            let len = u32::from_le_bytes(e[8..12].try_into().ok()?) as usize;
            let at = u32::from_le_bytes(e[12..16].try_into().ok()?) as usize;
            let data = ICO.get(at..at.checked_add(len)?)?;
            data.starts_with(b"\x89PNG").then_some((side, data))
        })
        .max_by_key(|e| e.0)
        .map(|e| e.1)
}

/// The largest picture as RGBA pixels: (pixels, width, height).
pub fn rgba() -> Option<(Vec<u8>, u32, u32)> {
    let mut d = png::Decoder::new(std::io::Cursor::new(png()?));
    d.set_transformations(png::Transformations::normalize_to_color8() | png::Transformations::ALPHA);
    let mut r = d.read_info().ok()?;
    let mut buf = vec![0; r.output_buffer_size()?];
    let info = r.next_frame(&mut buf).ok()?;
    if info.color_type != png::ColorType::Rgba {
        return None;
    }
    buf.truncate(info.buffer_size());
    Some((buf, info.width, info.height))
}

/// A winit window with the icon (title bar, taskbar; X11. Wayland takes no window icons,
/// macOS shows the app's).
pub fn with_icon(attrs: winit::window::WindowAttributes) -> winit::window::WindowAttributes {
    #[cfg(windows)]
    {
        use winit::platform::windows::{IconExtWindows, WindowAttributesExtWindows};
        let load = || winit::window::Icon::from_resource(1, None).ok();
        attrs.with_window_icon(load()).with_taskbar_icon(load())
    }
    #[cfg(not(windows))]
    {
        let icon = rgba().and_then(|(px, w, h)| winit::window::Icon::from_rgba(px, w, h).ok());
        attrs.with_window_icon(icon)
    }
}
