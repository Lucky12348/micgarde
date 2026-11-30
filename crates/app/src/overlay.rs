//! On-screen badge: a Win32 window that is always on top, click-through, never
//! takes focus and does not appear in the taskbar.
//!
//! Per-pixel transparency (UpdateLayeredWindow): MicGarde draws the shape itself
//! (antialiased signed distances), GDI draws the text with Archivo Condensed ExtraBold
//! loaded in memory. Mockup styles: label, icon only, bar, frame; red
//! "MUTED" or green "LIVE".
//!
//! The window also receives the system events the controller needs: session
//! lock, resume from sleep, display change.

use std::cell::Cell;

use windows::core::{w, PCWSTR};
use windows::Win32::Foundation::{COLORREF, HWND, LPARAM, LRESULT, POINT, RECT, SIZE, WPARAM};
use windows::Win32::Graphics::Gdi::*;
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::System::RemoteDesktop::{WTSRegisterSessionNotification, NOTIFY_FOR_THIS_SESSION};
use windows::Win32::UI::HiDpi::GetDpiForSystem;
use windows::Win32::UI::WindowsAndMessaging::*;

use crate::icon::{self, Rgb};
use crate::settings::{BadgeStyle, Position};

const CLASS: PCWSTR = w!("MicGardeBadge");
const FONT: &[u8] = include_bytes!("../ui/fonts/ArchivoCondensed-ExtraBold.ttf");
/// GDI (legacy) family name of the embedded font.
const FONT_FACE: PCWSTR = w!("Archivo Condensed ExtraBold");
const BORDER: Rgb = [0, 0, 0];
const OPACITY: u8 = 240; // 94 %

#[derive(Debug, Clone, Copy)]
pub enum SystemEvent {
    Lock,
    Unlock,
    Resume,
    DisplayChanged,
    /// Windows light / dark mode changed (app mode or taskbar).
    ThemeChanged,
}

#[derive(Clone, Copy, PartialEq, Debug)]
pub struct Badge {
    pub style: BadgeStyle,
    pub position: Position,
    pub live: bool,
    /// "MUTED" / "LIVE" in the app language.
    pub text: &'static str,
}

static SINK: std::sync::OnceLock<fn(SystemEvent)> = std::sync::OnceLock::new();

fn emit(event: SystemEvent) {
    if let Some(sink) = SINK.get() {
        sink(event);
    }
}

unsafe extern "system" fn wndproc(hwnd: HWND, msg: u32, wparam: WPARAM, lparam: LPARAM) -> LRESULT {
    match msg {
        WM_WTSSESSION_CHANGE if wparam.0 == 0x7 => emit(SystemEvent::Lock),   // WTS_SESSION_LOCK
        WM_WTSSESSION_CHANGE if wparam.0 == 0x8 => emit(SystemEvent::Unlock), // WTS_SESSION_UNLOCK
        WM_POWERBROADCAST if wparam.0 == 0x12 => emit(SystemEvent::Resume),   // PBT_APMRESUMEAUTOMATIC
        WM_DISPLAYCHANGE => emit(SystemEvent::DisplayChanged),
        WM_SETTINGCHANGE if lparam.0 != 0 && PCWSTR(lparam.0 as *const u16).to_string().is_ok_and(|s| s == "ImmersiveColorSet") => {
            emit(SystemEvent::ThemeChanged)
        }
        _ => {}
    }
    DefWindowProcW(hwnd, msg, wparam, lparam)
}

// ---------------------------------------------------------------- premultiplied BGRA canvas

struct Canvas {
    w: i32,
    h: i32,
    px: Vec<u8>,
}

fn rounded_rect_sd(x: f32, y: f32, x0: f32, y0: f32, w: f32, h: f32, r: f32) -> f32 {
    let (cx, cy) = (x0 + w / 2.0, y0 + h / 2.0);
    let qx = (x - cx).abs() - (w / 2.0 - r);
    let qy = (y - cy).abs() - (h / 2.0 - r);
    (qx.max(0.0).powi(2) + qy.max(0.0).powi(2)).sqrt() + qx.max(qy).min(0.0) - r
}

impl Canvas {
    fn new(w: i32, h: i32) -> Canvas {
        Canvas { w, h, px: vec![0; (w * h * 4) as usize] }
    }

    /// "Over" blending of a color with a 0…1 coverage.
    fn blend(&mut self, x: i32, y: i32, color: Rgb, alpha: f32) {
        if x < 0 || y < 0 || x >= self.w || y >= self.h || alpha <= 0.0 {
            return;
        }
        let i = ((y * self.w + x) * 4) as usize;
        let a = alpha.min(1.0);
        let p = &mut self.px[i..i + 4];
        let keep = 1.0 - a;
        p[0] = (color[2] as f32 * a + p[0] as f32 * keep).round() as u8;
        p[1] = (color[1] as f32 * a + p[1] as f32 * keep).round() as u8;
        p[2] = (color[0] as f32 * a + p[2] as f32 * keep).round() as u8;
        p[3] = (255.0 * a + p[3] as f32 * keep).round() as u8;
    }

    fn rounded_rect(&mut self, x0: f32, y0: f32, w: f32, h: f32, r: f32, color: Rgb) {
        for y in (y0.floor() as i32).max(0)..((y0 + h).ceil() as i32).min(self.h) {
            for x in (x0.floor() as i32).max(0)..((x0 + w).ceil() as i32).min(self.w) {
                let d = rounded_rect_sd(x as f32 + 0.5, y as f32 + 0.5, x0, y0, w, h, r);
                self.blend(x, y, color, (0.5 - d).clamp(0.0, 1.0));
            }
        }
    }

    /// Rounded background with a 50 % black inner outline (badge spec).
    fn pill(&mut self, x0: f32, y0: f32, w: f32, h: f32, r: f32, fill: Rgb, s: f32) {
        let b = s.max(1.0);
        self.rounded_rect(x0, y0, w, h, r, fill);
        // 1 px inner outline (scaled): black blended at 50 % over the background
        for y in (y0 as i32).max(0)..((y0 + h).ceil() as i32).min(self.h) {
            for x in (x0 as i32).max(0)..((x0 + w).ceil() as i32).min(self.w) {
                let d = rounded_rect_sd(x as f32 + 0.5, y as f32 + 0.5, x0, y0, w, h, r);
                if d > -b && d <= 0.5 {
                    self.blend(x, y, BORDER, 0.5 * (0.5 - d).clamp(0.0, 1.0).min(1.0));
                }
            }
        }
    }

    fn image(&mut self, x0: i32, y0: i32, size: u32, rgba: &[u8]) {
        for y in 0..size as i32 {
            for x in 0..size as i32 {
                let i = ((y * size as i32 + x) * 4) as usize;
                let a = rgba[i + 3] as f32 / 255.0;
                self.blend(x0 + x, y0 + y, [rgba[i], rgba[i + 1], rgba[i + 2]], a);
            }
        }
    }
}

// ---------------------------------------------------------------- texte GDI → couverture

/// Renders `text` white on black with GDI (grayscale smoothing) and returns the
/// per-pixel coverage, with the text width and height.
unsafe fn text_coverage(text: &str, px_size: i32, spacing: i32) -> (Vec<f32>, i32, i32) {
    let screen = GetDC(None);
    let dc = CreateCompatibleDC(Some(screen));
    let font = CreateFontW(-px_size, 0, 0, 0, 800, 0, 0, 0, DEFAULT_CHARSET, OUT_DEFAULT_PRECIS, CLIP_DEFAULT_PRECIS, ANTIALIASED_QUALITY, 0, FONT_FACE);
    let old_font = SelectObject(dc, font.into());
    SetTextCharacterExtra(dc, spacing);
    let wide: Vec<u16> = text.encode_utf16().collect();
    let mut size = SIZE::default();
    let _ = GetTextExtentPoint32W(dc, &wide, &mut size);
    let (w, h) = (size.cx.max(1), size.cy.max(1));
    let info = BITMAPINFO {
        bmiHeader: BITMAPINFOHEADER {
            biSize: std::mem::size_of::<BITMAPINFOHEADER>() as u32,
            biWidth: w,
            biHeight: -h,
            biPlanes: 1,
            biBitCount: 32,
            ..Default::default()
        },
        ..Default::default()
    };
    let mut bits = std::ptr::null_mut();
    let mut coverage = vec![0.0; (w * h) as usize];
    if let Ok(bmp) = CreateDIBSection(Some(dc), &info, DIB_RGB_COLORS, &mut bits, None, 0) {
        let old_bmp = SelectObject(dc, bmp.into());
        SetBkMode(dc, OPAQUE);
        SetBkColor(dc, COLORREF(0));
        SetTextColor(dc, COLORREF(0x00FF_FFFF));
        let _ = TextOutW(dc, 0, 0, &wide);
        let _ = GdiFlush();
        let data = std::slice::from_raw_parts(bits as *const u8, (w * h * 4) as usize);
        for (c, px) in coverage.iter_mut().zip(data.chunks_exact(4)) {
            *c = px[1] as f32 / 255.0;
        }
        SelectObject(dc, old_bmp);
        let _ = DeleteObject(bmp.into());
    }
    SelectObject(dc, old_font);
    let _ = DeleteObject(font.into());
    let _ = DeleteDC(dc);
    ReleaseDC(None, screen);
    (coverage, w, h)
}

// ---------------------------------------------------------------- window

pub struct Overlay {
    hwnd: HWND,
    current: Cell<Option<Badge>>,
    visible: Cell<bool>,
}

fn scale() -> f32 {
    // SAFETY: reads the system DPI, no side effect.
    unsafe { GetDpiForSystem() as f32 / 96.0 }
}

fn rect_of(work_area: bool) -> RECT {
    let mut r = RECT::default();
    // SAFETY: reads system parameters into a local structure.
    unsafe {
        if work_area {
            let _ = SystemParametersInfoW(SPI_GETWORKAREA, 0, Some(&mut r as *mut _ as *mut _), SYSTEM_PARAMETERS_INFO_UPDATE_FLAGS(0));
        } else {
            r.right = GetSystemMetrics(SM_CXSCREEN);
            r.bottom = GetSystemMetrics(SM_CYSCREEN);
        }
    }
    r
}

impl Overlay {
    pub fn new(sink: fn(SystemEvent)) -> Option<Overlay> {
        let _ = SINK.set(sink);
        // SAFETY: creates a Win32 window on the UI thread (which already pumps messages);
        // Windows copies the font, which stays available to this process.
        unsafe {
            let mut count = 0u32;
            let _ = AddFontMemResourceEx(FONT.as_ptr() as *const _, FONT.len() as u32, None, &mut count);
            let instance = GetModuleHandleW(None).ok()?;
            let class = WNDCLASSW { lpfnWndProc: Some(wndproc), hInstance: instance.into(), lpszClassName: CLASS, ..Default::default() };
            RegisterClassW(&class);
            let hwnd = CreateWindowExW(
                WS_EX_LAYERED | WS_EX_TRANSPARENT | WS_EX_TOPMOST | WS_EX_TOOLWINDOW | WS_EX_NOACTIVATE,
                CLASS,
                w!("MicGarde"),
                WS_POPUP,
                0,
                0,
                1,
                1,
                None,
                None,
                Some(instance.into()),
                None,
            )
            .ok()?;
            let _ = WTSRegisterSessionNotification(hwnd, NOTIFY_FOR_THIS_SESSION);
            Some(Overlay { hwnd, current: Cell::new(None), visible: Cell::new(false) })
        }
    }

    /// Shows (or updates) the badge; only redraws if the appearance changed.
    pub fn show(&self, badge: Badge) {
        if badge.style == BadgeStyle::None {
            return self.hide();
        }
        if self.current.get() != Some(badge) {
            let (canvas, x, y) = render(badge);
            self.push(&canvas, x, y);
            self.current.set(Some(badge));
        }
        // SAFETY: window created by new(), used on the same thread. Reasserts the
        // topmost position (a game or another "topmost" window may have come in front).
        unsafe {
            let _ = SetWindowPos(self.hwnd, Some(HWND_TOPMOST), 0, 0, 0, 0, SWP_NOMOVE | SWP_NOSIZE | SWP_NOACTIVATE | SWP_SHOWWINDOW);
        }
        self.visible.set(true);
    }

    pub fn hide(&self) {
        if self.visible.replace(false) {
            // SAFETY: window created by new().
            unsafe {
                let _ = ShowWindow(self.hwnd, SW_HIDE);
            }
        }
    }

    /// The display changed: force a new render on the next show.
    pub fn invalidate(&self) {
        self.current.set(None);
    }

    fn push(&self, canvas: &Canvas, x: i32, y: i32) {
        // SAFETY: local DIB filled from the canvas, freed after UpdateLayeredWindow.
        unsafe {
            let screen = GetDC(None);
            let dc = CreateCompatibleDC(Some(screen));
            let info = BITMAPINFO {
                bmiHeader: BITMAPINFOHEADER {
                    biSize: std::mem::size_of::<BITMAPINFOHEADER>() as u32,
                    biWidth: canvas.w,
                    biHeight: -canvas.h,
                    biPlanes: 1,
                    biBitCount: 32,
                    ..Default::default()
                },
                ..Default::default()
            };
            let mut bits = std::ptr::null_mut();
            let dib = CreateDIBSection(Some(dc), &info, DIB_RGB_COLORS, &mut bits, None, 0);
            if dib.is_err() || bits.is_null() {
                crate::settings::log(&format!("Badge: could not create a {}×{} DIB", canvas.w, canvas.h));
            }
            if let (Ok(bmp), false) = (dib, bits.is_null()) {
                std::ptr::copy_nonoverlapping(canvas.px.as_ptr(), bits as *mut u8, canvas.px.len());
                let old = SelectObject(dc, bmp.into());
                let blend = BLENDFUNCTION { BlendOp: AC_SRC_OVER as u8, BlendFlags: 0, SourceConstantAlpha: OPACITY, AlphaFormat: AC_SRC_ALPHA as u8 };
                let result = UpdateLayeredWindow(
                    self.hwnd,
                    Some(screen),
                    Some(&POINT { x, y }),
                    Some(&SIZE { cx: canvas.w, cy: canvas.h }),
                    Some(dc),
                    Some(&POINT { x: 0, y: 0 }),
                    COLORREF(0),
                    Some(&blend),
                    ULW_ALPHA,
                );
                if let Err(e) = result {
                    crate::settings::log(&format!("Badge: could not show it ({}×{} at {x},{y}): {}", canvas.w, canvas.h, e.message()));
                }
                SelectObject(dc, old);
                let _ = DeleteObject(bmp.into());
            }
            let _ = DeleteDC(dc);
            ReleaseDC(None, screen);
        }
    }
}

/// Label: icon + text in a tag (also used for the bar's tab).
fn label_parts(badge: Badge, s: f32, text_px: f32, icon_px: f32) -> (Vec<f32>, i32, i32, Vec<u8>, u32) {
    let text = badge.text;
    // SAFETY: offscreen GDI rendering, resources freed within the function.
    let (cov, tw, th) = unsafe { text_coverage(text, (text_px * s).round() as i32, (text_px * 0.06 * s).round() as i32) };
    let icon_size = (icon_px * s).round() as u32;
    let ink = if badge.live { icon::INK } else { icon::WHITE };
    (cov, tw, th, icon::glyph(icon_size, ink, !badge.live), icon_size)
}

fn draw_text(c: &mut Canvas, cov: &[f32], tw: i32, th: i32, x0: i32, y0: i32, color: Rgb) {
    for y in 0..th {
        for x in 0..tw {
            c.blend(x0 + x, y0 + y, color, cov[(y * tw + x) as usize]);
        }
    }
}

/// Draws the badge; returns the canvas and its on-screen position.
fn render(badge: Badge) -> (Canvas, i32, i32) {
    let s = scale();
    let fill = if badge.live { icon::LIVE } else { icon::MUTE };
    let ink = if badge.live { icon::INK } else { icon::WHITE };
    let px = |v: f32| (v * s).round();
    match badge.style {
        BadgeStyle::Label | BadgeStyle::None => {
            let (cov, tw, th, glyph, gs) = label_parts(badge, s, 12.0, 14.0);
            let (h, w) = (px(28.0), px(8.0) + gs as f32 + px(6.0) + tw as f32 + px(10.0));
            let mut c = Canvas::new(w as i32, h as i32);
            c.pill(0.0, 0.0, w, h, px(6.0), fill, s);
            c.image(px(8.0) as i32, ((h - gs as f32) / 2.0) as i32, gs, &glyph);
            draw_text(&mut c, &cov, tw, th, (px(8.0) + gs as f32 + px(6.0)) as i32, ((h - th as f32) / 2.0).round() as i32, ink);
            let (x, y) = place(badge.position, w as i32, h as i32, px(16.0) as i32);
            (c, x, y)
        }
        BadgeStyle::Icon => {
            let size = px(28.0);
            let gs = px(16.0) as u32;
            let mut c = Canvas::new(size as i32, size as i32);
            c.pill(0.0, 0.0, size, size, px(6.0), fill, s);
            let off = ((size - gs as f32) / 2.0) as i32;
            c.image(off, off, gs, &icon::glyph(gs, ink, !badge.live));
            let (x, y) = place(badge.position, size as i32, size as i32, px(16.0) as i32);
            (c, x, y)
        }
        BadgeStyle::Bar => {
            let screen = rect_of(false);
            let top = badge.position.is_top();
            let (cov, tw, th, glyph, gs) = label_parts(badge, s, 11.0, 12.0);
            let (tab_h, bar_h) = (px(22.0), px(4.0));
            let tab_w = px(8.0) + gs as f32 + px(6.0) + tw as f32 + px(10.0);
            let w = (screen.right - screen.left) as f32;
            let mut c = Canvas::new(w as i32, tab_h as i32);
            let r = px(6.0);
            // full-width bar + centered tab rounded only on the inner side
            let (bar_y, tab_y) = if top { (0.0, -r) } else { (tab_h - bar_h, 0.0) };
            c.rounded_rect(0.0, bar_y, w, bar_h, 0.0, fill);
            let tab_x = ((w - tab_w) / 2.0).round();
            c.rounded_rect(tab_x, tab_y, tab_w, tab_h + r, r, fill);
            c.image((tab_x + px(8.0)) as i32, ((tab_h - gs as f32) / 2.0) as i32, gs, &glyph);
            draw_text(&mut c, &cov, tw, th, (tab_x + px(8.0) + gs as f32 + px(6.0)) as i32, ((tab_h - th as f32) / 2.0).round() as i32, ink);
            let y = if top { screen.top } else { screen.bottom - tab_h as i32 };
            (c, screen.left, y)
        }
        BadgeStyle::Frame => {
            let screen = rect_of(false);
            let (w, h) = ((screen.right - screen.left) as f32, (screen.bottom - screen.top) as f32);
            let mut c = Canvas::new(w as i32, h as i32);
            let t = px(3.0);
            c.rounded_rect(0.0, 0.0, w, t, 0.0, fill);
            c.rounded_rect(0.0, h - t, w, t, 0.0, fill);
            c.rounded_rect(0.0, 0.0, t, h, 0.0, fill);
            c.rounded_rect(w - t, 0.0, t, h, 0.0, fill);
            let size = px(28.0);
            let gs = px(16.0) as u32;
            let margin = px(12.0);
            let p = BadgeStyle::Frame.fit(badge.position);
            let ix = if matches!(p, Position::TopLeft | Position::BottomLeft) { margin } else { w - margin - size };
            let iy = if p.is_top() { margin } else { h - margin - size };
            c.pill(ix, iy, size, size, px(6.0), fill, s);
            let off = ((size - gs as f32) / 2.0) as i32;
            c.image(ix as i32 + off, iy as i32 + off, gs, &icon::glyph(gs, ink, !badge.live));
            (c, screen.left, screen.top)
        }
    }
}

/// Position of a w×h badge in the work area (excluding the taskbar).
fn place(p: Position, w: i32, h: i32, margin: i32) -> (i32, i32) {
    let area = rect_of(true);
    let x = match p {
        Position::TopLeft | Position::BottomLeft => area.left + margin,
        Position::TopCenter | Position::BottomCenter => (area.left + area.right - w) / 2,
        _ => area.right - w - margin,
    };
    let y = if p.is_top() { area.top + margin } else { area.bottom - h - margin };
    (x, y)
}
