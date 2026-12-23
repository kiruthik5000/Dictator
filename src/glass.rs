//! Compact translucent Win32 dock with spring-driven capsule geometry and
//! a continuous dot-to-waveform animation. The material is cached at each size.

use crate::Spring;
use anyhow::{anyhow, Result};
use std::f32::consts::PI;
use std::ptr::null_mut;
use tiny_skia::{FillRule, LineCap, Paint, PathBuilder, Pixmap, Stroke, Transform};
use windows_sys::Win32::Foundation::{HWND, POINT, SIZE};
use windows_sys::Win32::Graphics::Gdi::{
    CreateCompatibleDC, CreateDIBSection, DeleteDC, DeleteObject, SelectObject, BITMAPINFO,
    BITMAPINFOHEADER, BI_RGB, BLENDFUNCTION, DIB_RGB_COLORS, HBITMAP, HDC,
};
use windows_sys::Win32::UI::WindowsAndMessaging::{UpdateLayeredWindow, ULW_ALPHA};

const MAX_PILL_W: i32 = 144;
const MAX_PILL_H: i32 = 48;
pub const MARGIN: i32 = 16;
pub const DOCK_TOP_Y: i32 = 18;
pub const WIN_W: i32 = MAX_PILL_W + MARGIN * 2;
pub const WIN_H: i32 = MAX_PILL_H + MARGIN * 2;
const PIXEL_COUNT: usize = (WIN_W * WIN_H) as usize;
const CENTER_X: f32 = WIN_W as f32 * 0.5;
const CENTER_Y: f32 = WIN_H as f32 * 0.5;
const IDLE_SIZE: (f32, f32) = (86.0, 30.0);
const RECORDING_SIZE: (f32, f32) = (130.0, 42.0);
const PROCESSING_SIZE: (f32, f32) = (108.0, 34.0);
const DOT_COUNT: usize = 7;

fn capsule_distance(x: f32, y: f32, width: f32, height: f32) -> (f32, f32, f32) {
    let radius = height * 0.5;
    let half_straight = (width - height) * 0.5;
    let left = CENTER_X - half_straight;
    let right = CENTER_X + half_straight;
    let dx = x - x.clamp(left, right);
    let dy = y - CENTER_Y;
    let length = dx.hypot(dy);
    if length > f32::EPSILON {
        (length - radius, dx / length, dy / length)
    } else {
        (-radius, 0.0, 0.0)
    }
}

fn byte(value: f32) -> u8 {
    (value.clamp(0.0, 1.0) * 255.0).round() as u8
}

/// The capsule simulates a curved, tinted glass surface with a directional
/// bevel and translucent interior. Windows composites the actual desktop
/// through this material, so no screen capture or blur buffers are required.
fn glass_material(image: &mut Pixmap, width: f32, height: f32) {
    for (index, pixel) in image.data_mut().chunks_exact_mut(4).enumerate() {
        let x = (index % WIN_W as usize) as f32 + 0.5;
        let y = (index / WIN_W as usize) as f32 + 0.5;
        let (distance, nx, ny) = capsule_distance(x, y, width, height);
        let coverage = (0.5 - distance).clamp(0.0, 1.0);
        let depth = (-distance).max(0.0);

        let shadow_distance = capsule_distance(x, y - 4.0, width, height).0.max(0.0);
        let shadow =
            (1.0 - shadow_distance / 12.0).clamp(0.0, 1.0).powi(3) * 0.28 * (1.0 - coverage);

        let relative_y = ((y - CENTER_Y) / height + 0.5).clamp(0.0, 1.0);
        let light = (-0.30 * nx - 0.954 * ny).max(0.0);
        let rim = (1.0 - depth / 1.6).clamp(0.0, 1.0).powi(2);
        let bevel = (1.0 - depth / 8.0).clamp(0.0, 1.0).powi(3);
        let sheen = (1.0 - relative_y).powi(3);
        let highlight =
            rim * (0.18 + 0.50 * light + 0.08 * ny.max(0.0)) + bevel * light * 0.14 + sheen * 0.10;
        let tint = [0.075, 0.10, 0.145];
        let opacity = (0.76 + rim * 0.20 + sheen * 0.025) * coverage;

        // Source-over a black shadow, preserving premultiplied alpha.
        for channel in 0..3 {
            let color = tint[channel] + (1.0 - tint[channel]) * highlight;
            pixel[channel] = byte(color * opacity);
        }
        pixel[3] = byte(opacity + shadow * (1.0 - opacity));
    }
}

fn paint(rgb: [u8; 3], alpha: u8) -> Paint<'static> {
    let mut paint = Paint {
        anti_alias: true,
        ..Paint::default()
    };
    paint.set_color_rgba8(rgb[0], rgb[1], rgb[2], alpha);
    paint
}

fn draw_dot(
    image: &mut Pixmap,
    x: f32,
    y: f32,
    radius: f32,
    half_extent: f32,
    rgb: [u8; 3],
    alpha: u8,
) {
    let paint = paint(rgb, alpha);
    if half_extent < 0.05 {
        if let Some(path) = PathBuilder::from_circle(x, y, radius) {
            image.fill_path(
                &path,
                &paint,
                FillRule::Winding,
                Transform::identity(),
                None,
            );
        }
    } else {
        let mut line = PathBuilder::new();
        line.move_to(x, y - half_extent);
        line.line_to(x, y + half_extent);
        if let Some(path) = line.finish() {
            image.stroke_path(
                &path,
                &paint,
                &Stroke {
                    width: radius * 2.0,
                    line_cap: LineCap::Round,
                    ..Stroke::default()
                },
                Transform::identity(),
                None,
            );
        }
    }
}

fn lerp(from: f32, to: f32, fraction: f32) -> f32 {
    from + (to - from) * fraction
}

struct DotMotion {
    recording: f32,
    processing: f32,
    extents: [f32; DOT_COUNT],
}

impl DotMotion {
    fn new() -> Self {
        Self {
            recording: 0.0,
            processing: 0.0,
            extents: [0.0; DOT_COUNT],
        }
    }

    fn draw(
        &mut self,
        image: &mut Pixmap,
        time: f32,
        dt: f32,
        speaking: bool,
        processing: bool,
        amplitude: f32,
    ) {
        // Shared dot identities stay visible across state changes, so the idle
        // circles grow into round-ended bars instead of swapping graphics.
        let blend = 1.0 - (-dt * 14.0).exp();
        self.recording = lerp(self.recording, if speaking { 1.0 } else { 0.0 }, blend);
        self.processing = lerp(
            self.processing,
            if processing && !speaking { 1.0 } else { 0.0 },
            blend,
        );
        let idle = (1.0 - self.recording - self.processing).max(0.0);
        let spacing = 8.0 * idle + 13.0 * self.recording + 10.5 * self.processing;
        let follow = 1.0 - (-dt * 22.0).exp();
        let amp = amplitude.clamp(0.0, 1.0).sqrt();
        for index in 0..DOT_COUNT {
            let phase = index as f32 / (DOT_COUNT - 1) as f32;
            let center_weight = 0.42 + 0.58 * (phase * PI).sin();
            let breath = (0.5 + 0.5 * (time * 3.2 - phase * 5.5).sin()).powi(2);
            let ripple = (0.5 + 0.5 * (time * 12.0 - phase * 8.0).sin()).powi(2);
            let progress = (0.5 + 0.5 * (time * 6.4 - phase * 5.8).sin()).powi(3);
            let bar_target =
                (1.4 + 13.0 * amp * center_weight * (0.38 + 0.62 * ripple)) * self.recording;
            self.extents[index] = lerp(self.extents[index], bar_target, follow);
            let radius = (2.0 + 0.8 * breath) * idle
                + 2.8 * self.recording
                + (2.1 + 1.2 * progress) * self.processing;
            let alpha = (125.0 + 115.0 * breath) * idle
                + 248.0 * self.recording
                + (105.0 + 145.0 * progress) * self.processing;
            let rgb = [
                (230.0 * idle + 121.0 * self.recording + 162.0 * self.processing) as u8,
                (239.0 * idle + 251.0 * self.recording + 199.0 * self.processing) as u8,
                (250.0 * idle + 218.0 * self.recording + 255.0 * self.processing) as u8,
            ];
            let x = CENTER_X + (index as f32 - (DOT_COUNT - 1) as f32 * 0.5) * spacing;
            let y = CENTER_Y - 3.2 * progress * self.processing;
            draw_dot(image, x, y, radius, self.extents[index], rgb, alpha as u8);
        }
    }
}

/// The top-down DIB sends premultiplied BGRA frames to the layered window.
struct GlassSurface {
    dc: HDC,
    bitmap: HBITMAP,
    old_object: *mut core::ffi::c_void,
    bits: *mut u8,
}

impl GlassSurface {
    fn new() -> Result<Self> {
        unsafe {
            let dc = CreateCompatibleDC(null_mut());
            if dc.is_null() {
                return Err(anyhow!("CreateCompatibleDC failed"));
            }
            let mut info: BITMAPINFO = std::mem::zeroed();
            info.bmiHeader.biSize = std::mem::size_of::<BITMAPINFOHEADER>() as u32;
            info.bmiHeader.biWidth = WIN_W;
            info.bmiHeader.biHeight = -WIN_H;
            info.bmiHeader.biPlanes = 1;
            info.bmiHeader.biBitCount = 32;
            info.bmiHeader.biCompression = BI_RGB;

            let mut bits = null_mut();
            let bitmap = CreateDIBSection(dc, &info, DIB_RGB_COLORS, &mut bits, null_mut(), 0);
            if bitmap.is_null() || bits.is_null() {
                if !bitmap.is_null() {
                    DeleteObject(bitmap);
                }
                DeleteDC(dc);
                return Err(anyhow!("CreateDIBSection failed"));
            }

            let old_object = SelectObject(dc, bitmap);
            if old_object.is_null() || old_object as isize == -1 {
                DeleteObject(bitmap);
                DeleteDC(dc);
                return Err(anyhow!("Selecting the glass bitmap failed"));
            }

            Ok(Self {
                dc,
                bitmap,
                old_object,
                bits: bits.cast(),
            })
        }
    }

    fn upload(&mut self, image: &Pixmap) {
        // tiny-skia produces premultiplied RGBA; Win32 consumes premultiplied BGRA.
        let output = unsafe { std::slice::from_raw_parts_mut(self.bits, PIXEL_COUNT * 4) };
        for (source, target) in image.data().chunks_exact(4).zip(output.chunks_exact_mut(4)) {
            target.copy_from_slice(&[source[2], source[1], source[0], source[3]]);
        }
    }
}

impl Drop for GlassSurface {
    fn drop(&mut self) {
        unsafe {
            SelectObject(self.dc, self.old_object);
            DeleteObject(self.bitmap);
            DeleteDC(self.dc);
        }
    }
}

pub struct Renderer {
    surface: GlassSurface,
    material: Pixmap,
    frame: Pixmap,
    width: Spring,
    height: Spring,
    material_size: (u32, u32),
    dots: DotMotion,
}

impl Renderer {
    pub fn new() -> Result<Self> {
        let surface = GlassSurface::new()?;
        let mut material = Pixmap::new(WIN_W as u32, WIN_H as u32)
            .ok_or_else(|| anyhow!("Failed to allocate glass pixmap"))?;
        glass_material(&mut material, IDLE_SIZE.0, IDLE_SIZE.1);
        let frame = material.clone();
        Ok(Self {
            surface,
            material,
            frame,
            width: Spring::new(IDLE_SIZE.0, 250.0, 22.0),
            height: Spring::new(IDLE_SIZE.1, 270.0, 23.0),
            material_size: (IDLE_SIZE.0 as u32, IDLE_SIZE.1 as u32),
            dots: DotMotion::new(),
        })
    }

    pub fn reset(&mut self) {
        self.width = Spring::new(IDLE_SIZE.0, 250.0, 22.0);
        self.height = Spring::new(IDLE_SIZE.1, 270.0, 23.0);
        self.dots = DotMotion::new();
    }

    pub fn draw(&mut self, time: f32, dt: f32, speaking: bool, processing: bool, amplitude: f32) {
        let (width, height) = if speaking {
            RECORDING_SIZE
        } else if processing {
            PROCESSING_SIZE
        } else {
            IDLE_SIZE
        };
        self.width.target = width;
        self.height.target = height;
        self.width.update(dt);
        self.height.update(dt);
        let size = (
            self.width.value.clamp(68.0, MAX_PILL_W as f32).round() as u32,
            self.height.value.clamp(24.0, MAX_PILL_H as f32).round() as u32,
        );
        // The fixed window remains centered on the display. Only rebuild the
        // tiny material when its spring geometry changes by a pixel.
        if size != self.material_size {
            glass_material(&mut self.material, size.0 as f32, size.1 as f32);
            self.material_size = size;
        }
        self.frame.data_mut().copy_from_slice(self.material.data());
        self.dots
            .draw(&mut self.frame, time, dt, speaking, processing, amplitude);
        self.surface.upload(&self.frame);
    }

    /// Move and present atomically; the caller owns the nonactivating dock HWND.
    pub unsafe fn present(&self, hwnd: HWND, x: i32, y: i32) -> Result<()> {
        let destination = POINT { x, y };
        let size = SIZE {
            cx: WIN_W,
            cy: WIN_H,
        };
        let source = POINT { x: 0, y: 0 };
        let blend = BLENDFUNCTION {
            BlendOp: 0,
            BlendFlags: 0,
            SourceConstantAlpha: 255,
            AlphaFormat: 1,
        };
        if UpdateLayeredWindow(
            hwnd,
            null_mut(),
            &destination,
            &size,
            self.surface.dc,
            &source,
            0,
            &blend,
            ULW_ALPHA,
        ) == 0
        {
            return Err(anyhow!(
                "UpdateLayeredWindow failed: {}",
                std::io::Error::last_os_error()
            ));
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn dots_morph_through_dictation_states() -> Result<()> {
        let mut renderer = Renderer::new()?;
        let mut time = 0.0;
        let dt = 1.0 / 60.0;
        let mut animate = |renderer: &mut Renderer, speaking, processing, amplitude| {
            for _ in 0..60 {
                time += dt;
                renderer.draw(time, dt, speaking, processing, amplitude);
                assert!(renderer
                    .frame
                    .data()
                    .chunks_exact(4)
                    .all(|p| { p[0] <= p[3] && p[1] <= p[3] && p[2] <= p[3] }));
                assert!(renderer
                    .dots
                    .extents
                    .iter()
                    .all(|extent| { *extent + 3.0 < renderer.material_size.1 as f32 * 0.5 }));
            }
        };
        animate(&mut renderer, false, false, 0.0);
        assert_eq!(renderer.material_size, (86, 30));
        assert!(renderer.dots.extents.iter().all(|extent| *extent < 0.05));
        animate(&mut renderer, true, false, 0.85);
        assert_eq!(renderer.material_size, (130, 42));
        assert!(renderer.dots.extents[DOT_COUNT / 2] > 4.0);
        animate(&mut renderer, false, true, 0.0);
        assert_eq!(renderer.material_size, (108, 34));
        assert!(renderer.dots.processing > 0.99);
        assert!(renderer.dots.extents.iter().all(|extent| *extent < 0.05));
        animate(&mut renderer, false, false, 0.0);
        assert_eq!(renderer.material_size, (86, 30));
        Ok(())
    }
}
