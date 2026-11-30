//! Icônes MicGarde dessinées à la volée (RGBA), nettes à toute taille, d'après la maquette
//! « Tally » : carré arrondi de la couleur de l'état portant un micro.
//! - en direct : carré vert signal, micro graphite ;
//! - coupé : carré rouge, micro blanc barré ;
//! - introuvable : contour ambre, point d'exclamation.
//! Sert à la zone de notification, à la fenêtre, au .ico de l'exe (build.rs) et au badge.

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
pub const INK: Rgb = [0x12, 0x13, 0x14];
pub const WHITE: Rgb = [0xFF, 0xFF, 0xFF];

// ---------------------------------------------------------------- géométrie (distances signées)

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

/// Moitié basse d'un cercle (support du micro), trait d'épaisseur 2 × half_width, bouts ronds.
fn lower_arc(x: f32, y: f32, cx: f32, cy: f32, radius: f32, half_width: f32) -> f32 {
    if y >= cy {
        (((x - cx).powi(2) + (y - cy).powi(2)).sqrt() - radius).abs() - half_width
    } else {
        let left = ((x - (cx - radius)).powi(2) + (y - cy).powi(2)).sqrt();
        let right = ((x - (cx + radius)).powi(2) + (y - cy).powi(2)).sqrt();
        left.min(right) - half_width
    }
}

/// Micro de la maquette sur une grille de 24 (symbole « i-mic »), barré si demandé.
fn mic24(x: f32, y: f32, slashed: bool) -> f32 {
    let mut d = rounded_rect(x, y, 9.0, 2.5, 6.0, 11.5, 3.0);
    d = d.min(lower_arc(x, y, 12.0, 11.0, 6.5, 1.0));
    d = d.min(segment(x, y, 12.0, 17.5, 12.0, 21.0, 1.0));
    d = d.min(segment(x, y, 8.5, 21.0, 15.5, 21.0, 1.0));
    if slashed {
        let gap = segment(x, y, 3.5, 3.5, 20.5, 20.5, 2.6);
        d = d.max(-gap); // détoure le micro autour de la barre
        d = d.min(segment(x, y, 3.5, 3.5, 20.5, 20.5, 1.0));
    }
    d
}

/// Rasterise une forme : `shape(x, y)` dans un repère de `units` unités → couverture 0…1.
fn coverage(size: u32, units: f32, shape: impl Fn(f32, f32) -> f32) -> Vec<f32> {
    let scale = units / size as f32;
    (0..size * size)
        .map(|i| {
            let (px, py) = ((i % size) as f32, (i / size) as f32);
            // distance au centre du pixel, convertie en pixels : anticrénelage analytique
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
        // couleurs « droites » (non prémultipliées) attendues par les API d'icône
        let k = if a > 0.0 { 1.0 / a } else { 0.0 };
        let px = &mut out[i * 4..i * 4 + 4];
        px[0] = (r * k).round().min(255.0) as u8;
        px[1] = (g * k).round().min(255.0) as u8;
        px[2] = (b * k).round().min(255.0) as u8;
        px[3] = (a * 255.0).round() as u8;
    }
    out
}

/// Icône d'état (RGBA non prémultiplié) `size`×`size`.
pub fn render(size: u32, state: MicState) -> Vec<u8> {
    // Repère 16 (zone de notification) : le micro (repère 24) est réduit d'un facteur 1,7 et
    // centré, comme dans la maquette (hauteur 2,5 → 13,5).
    const K: f32 = 1.7;
    let mic = |x: f32, y: f32, slashed| mic24((x - 8.0) * K + 12.0, (y - 8.0) * K + 12.0, slashed) / K;
    match state {
        MicState::Live => compose(size, &[
            (coverage(size, 16.0, |x, y| rounded_rect(x, y, 0.5, 0.5, 15.0, 15.0, 3.5)), LIVE),
            (coverage(size, 16.0, |x, y| mic(x, y, false)), INK),
        ]),
        MicState::Muted => compose(size, &[
            (coverage(size, 16.0, |x, y| rounded_rect(x, y, 0.5, 0.5, 15.0, 15.0, 3.5)), MUTE),
            (coverage(size, 16.0, |x, y| mic(x, y, true)), WHITE),
        ]),
        MicState::Missing => compose(size, &[
            (coverage(size, 16.0, |x, y| rounded_rect(x, y, 1.25, 1.25, 13.5, 13.5, 3.0).abs() - 0.75), WARN),
            (coverage(size, 16.0, |x, y| segment(x, y, 8.0, 4.4, 8.0, 9.0, 0.95).min(((x - 8.0).powi(2) + (y - 11.6).powi(2)).sqrt() - 1.05)), WARN),
        ]),
    }
}

/// Micro seul (fond transparent) de la couleur voulue, pour le badge à l'écran.
pub fn glyph(size: u32, color: Rgb, slashed: bool) -> Vec<u8> {
    compose(size, &[(coverage(size, 24.0, |x, y| mic24(x, y, slashed)), color)])
}
