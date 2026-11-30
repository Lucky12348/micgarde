//! MicGarde icons drawn on the fly (RGBA), sharp at any size, after the "Tally"
//! mockup: a rounded square in the state color carrying a microphone.
//! - live: signal green square, graphite mic;
//! - muted: red square, white struck-through mic;
//! - not found: amber outline, question mark.
//! The notification area has a variant for a light taskbar.
//! Used for the notification area, the window, the exe's .ico (build.rs) and the badge.

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum MicState {
    Live,
    Muted,
    Missing,
}

pub type Rgb = [u8; 3];
pub const LIVE: Rgb = [0xB5, 0xF2, 0x3D];
pub const MUTE: Rgb = [0xE5, 0x48, 0x3F];
pub const WARN: Rgb = [0xF0, 0xB4, 0x4C];
pub const INK: Rgb = [0x14, 0x15, 0x16];
/// Light taskbar variants (mockup): outline of the green square, darker red and amber.
pub const LIVE_EDGE: Rgb = [0x5A, 0x94, 0x08];
pub const MUTE_LIGHT: Rgb = [0xD9, 0x3B, 0x33];
pub const WARN_LIGHT: Rgb = [0xA8, 0x6F, 0x0C];
pub const WHITE: Rgb = [0xFF, 0xFF, 0xFF];

// ---------------------------------------------------------------- geometry (signed distances)

fn rounded_rect(x: f32, y: f32, x0: f32, y0: f32, w: f32, h: f32, r: f32) -> f32 {
    let (cx, cy, hw, hh) = (x0 + w / 2.0, y0 + h / 2.0, w / 2.0, h / 2.0);
    let qx = (x - cx).abs() - (hw - r);
    let qy = (y - cy).abs() - (hh - r);
    (qx.max(0.0).powi(2) + qy.max(0.0).powi(2)).sqrt() + qx.max(qy).min(0.0) - r
}

fn segment(x: f32, y: f32, ax: f32, ay: f32, bx: f32, by: f32, half_width: f32) -> f32 {
    let (px, py, dx, dy) = (x - ax, y - ay, bx - ax, by - ay);
    let t = ((px * dx + py * dy) / (dx * dx + dy * dy)).clamp(0.0, 1.0);
    ((px - dx * t).powi(2) + (py - dy * t).powi(2)).sqrt() - half_width
}

/// Lower half of a circle (mic stand), stroke 2 × half_width thick, round caps.
fn lower_arc(x: f32, y: f32, cx: f32, cy: f32, radius: f32, half_width: f32) -> f32 {
    if y >= cy {
        (((x - cx).powi(2) + (y - cy).powi(2)).sqrt() - radius).abs() - half_width
    } else {
        let left = ((x - (cx - radius)).powi(2) + (y - cy).powi(2)).sqrt();
        let right = ((x - (cx + radius)).powi(2) + (y - cy).powi(2)).sqrt();
        left.min(right) - half_width
    }
}

/// The mockup's mic on a 24 grid ("i-mic" symbol), struck through if requested.
fn mic24(x: f32, y: f32, slashed: bool) -> f32 {
    let mut d = rounded_rect(x, y, 9.0, 2.5, 6.0, 11.5, 3.0);
    d = d.min(lower_arc(x, y, 12.0, 11.0, 6.5, 1.0));
    d = d.min(segment(x, y, 12.0, 17.5, 12.0, 21.0, 1.0));
    d = d.min(segment(x, y, 8.5, 21.0, 15.5, 21.0, 1.0));
    if slashed {
        let gap = segment(x, y, 3.5, 3.5, 20.5, 20.5, 2.6);
        d = d.max(-gap); // cut the mic out around the strike
        d = d.min(segment(x, y, 3.5, 3.5, 20.5, 20.5, 1.0));
    }
    d
}

/// Rasterizes a shape: `shape(x, y)` in a frame of `units` units → coverage 0…1.
fn coverage(size: u32, units: f32, shape: impl Fn(f32, f32) -> f32) -> Vec<f32> {
    let scale = units / size as f32;
    (0..size * size)
        .map(|i| {
            let (px, py) = ((i % size) as f32, (i / size) as f32);
            // distance to the pixel center, converted to pixels: analytic antialiasing
            let d = shape((px + 0.5) * scale, (py + 0.5) * scale) / scale;
            (0.5 - d).clamp(0.0, 1.0)
        })
        .collect()
}

fn compose(size: u32, layers: &[(Vec<f32>, Rgb)]) -> Vec<u8> {
    let mut out = vec![0u8; (size * size * 4) as usize];
    for i in 0..(size * size) as usize {
        let (mut r, mut g, mut b, mut a) = (0f32, 0f32, 0f32, 0f32);
        for (cov, col) in layers {
            let c = cov[i];
            r = r * (1.0 - c) + col[0] as f32 * c;
            g = g * (1.0 - c) + col[1] as f32 * c;
            b = b * (1.0 - c) + col[2] as f32 * c;
            a = a * (1.0 - c) + c;
        }
        // "straight" (non premultiplied) colors expected by the icon APIs
        let k = if a > 0.0 { 1.0 / a } else { 0.0 };
        let px = &mut out[i * 4..i * 4 + 4];
        px[0] = (r * k).round().min(255.0) as u8;
        px[1] = (g * k).round().min(255.0) as u8;
        px[2] = (b * k).round().min(255.0) as u8;
        px[3] = (a * 255.0).round() as u8;
    }
    out
}

/// Notification-area mic on the mockup's 16 grid: body 4 × 7, stand radius 4, stroke 1.4.
fn mic16(x: f32, y: f32, slashed: bool) -> f32 {
    let mut d = rounded_rect(x, y, 6.0, 2.5, 4.0, 7.0, 2.0);
    d = d.min(lower_arc(x, y, 8.0, 7.5, 4.0, 0.7));
    d = d.min(segment(x, y, 8.0, 11.5, 8.0, 13.5, 0.7));
    if slashed {
        d = d.max(-segment(x, y, 3.0, 3.0, 13.0, 13.0, 1.7)); // cut out around the strike
        d = d.min(segment(x, y, 3.0, 3.0, 13.0, 13.0, 0.75));
    }
    d
}

/// "?" of the not-found icon on the 16 grid: hook, stem and dot.
fn question16(x: f32, y: f32) -> f32 {
    let (cx, cy, r, hw) = (8.0f32, 6.2f32, 2.3f32, 0.8f32);
    let angle = (y - cy).atan2(x - cx);
    // arc from the left point, over the top, down to 45° on the right (y points down)
    let end = (cx + r * std::f32::consts::FRAC_1_SQRT_2, cy + r * std::f32::consts::FRAC_1_SQRT_2);
    let arc = if angle <= std::f32::consts::FRAC_PI_4 {
        (((x - cx).powi(2) + (y - cy).powi(2)).sqrt() - r).abs() - hw
    } else {
        let left = ((x - (cx - r)).powi(2) + (y - cy).powi(2)).sqrt();
        let right = ((x - end.0).powi(2) + (y - end.1).powi(2)).sqrt();
        left.min(right) - hw
    };
    let hook = segment(x, y, end.0, end.1, 8.0, 9.4, hw).min(segment(x, y, 8.0, 9.4, 8.0, 10.2, hw));
    let dot = ((x - 8.0).powi(2) + (y - 12.4).powi(2)).sqrt() - 0.95;
    arc.min(hook).min(dot)
}

/// State icon (non premultiplied RGBA) `size`×`size`, for a dark background.
pub fn render(size: u32, state: MicState) -> Vec<u8> {
    render_for(size, state, false)
}

/// State icon for the notification area; `light_taskbar` picks the variant drawn for a light
/// Windows taskbar (darker red and amber, outlined green square).
pub fn render_for(size: u32, state: MicState, light_taskbar: bool) -> Vec<u8> {
    let square = |x: f32, y: f32| rounded_rect(x, y, 0.5, 0.5, 15.0, 15.0, 2.0);
    match state {
        MicState::Live if light_taskbar => compose(size, &[
            (coverage(size, 16.0, square), LIVE_EDGE),
            (coverage(size, 16.0, |x, y| rounded_rect(x, y, 1.5, 1.5, 13.0, 13.0, 1.2)), LIVE),
            (coverage(size, 16.0, |x, y| mic16(x, y, false)), INK),
        ]),
        MicState::Live => compose(size, &[
            (coverage(size, 16.0, square), LIVE),
            (coverage(size, 16.0, |x, y| mic16(x, y, false)), INK),
        ]),
        MicState::Muted => compose(size, &[
            (coverage(size, 16.0, square), if light_taskbar { MUTE_LIGHT } else { MUTE }),
            (coverage(size, 16.0, |x, y| mic16(x, y, true)), WHITE),
        ]),
        MicState::Missing => {
            let amber = if light_taskbar { WARN_LIGHT } else { WARN };
            compose(size, &[
                (coverage(size, 16.0, |x, y| rounded_rect(x, y, 1.25, 1.25, 13.5, 13.5, 2.0).abs() - 0.75), amber),
                (coverage(size, 16.0, question16), amber),
            ])
        }
    }
}

/// Mic alone (transparent background) in the requested color, for the on-screen badge.
pub fn glyph(size: u32, color: Rgb, slashed: bool) -> Vec<u8> {
    compose(size, &[(coverage(size, 24.0, |x, y| mic24(x, y, slashed)), color)])
}
