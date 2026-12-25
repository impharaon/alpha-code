//! Draws a runtime that has no window, with the renderer and on the GPU a real window uses.
//!
//! It is no picture of a screen: no window server takes part, so it says nothing about the frame of the
//! window, its place, what covers it or the colours of the display. `on_screen_t05` is about those, and shows
//! that the page itself is drawn alike.

use codepuppy_ui::host::{Gpu, OFFSCREEN_FORMAT, Offscreen, Renderer, Runtime};

/// What `rt` shows now, `scale` pixels to a point: the width, the height and four bytes a pixel.
pub fn pixels<S: 'static>(rt: &mut Runtime<S>, points: (f32, f32), scale: f32) -> (u32, u32, Vec<u8>) {
    let [width, height] = [points.0, points.1].map(|length| (length * scale).round() as u32);
    let gpu = Gpu::headless();
    let target = Offscreen::new(&gpu.device, width, height);
    Renderer::new(&gpu.device, OFFSCREEN_FORMAT).render_runtime_to_offscreen(&gpu.device, &gpu.queue, &target, rt);
    (width, height, target.read(&gpu.device))
}
