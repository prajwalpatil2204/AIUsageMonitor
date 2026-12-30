//! Small see-through windows drawn with GDI+, for what is always on the screen.
//!
//! The dashboard is a GPUI window, which needs the graphics card and is drawn at
//! every refresh of the screen. The rings on the taskbar and the overlay would
//! keep both busy all day, so they are pictures that Windows shows by itself
//! and that only change when their content does.

use std::ffi::c_void;
use std::ptr::null_mut;
use std::sync::Once;
use windows::core::{w, HSTRING, PCWSTR};
use windows::Win32::Foundation::{COLORREF, HWND, LPARAM, LRESULT, POINT, SIZE, WPARAM};
use windows::Win32::Graphics::Gdi::{
    CreateCompatibleDC, CreateDIBSection, DeleteDC, DeleteObject, SelectObject, AC_SRC_ALPHA, AC_SRC_OVER, BITMAPINFO,
    BITMAPINFOHEADER, BI_RGB, BLENDFUNCTION, DIB_RGB_COLORS,
};
use windows::Win32::Graphics::GdiPlus as gdip;
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::UI::WindowsAndMessaging::{
    CreateWindowExW, DefWindowProcW, DestroyWindow, GetWindowLongPtrW, IsWindow, LoadCursorW, RegisterClassW,
    SetWindowLongPtrW, SetWindowTextW, UpdateLayeredWindow, GWLP_USERDATA, IDC_ARROW, ULW_ALPHA, WINDOW_EX_STYLE,
    WM_CLOSE, WNDCLASSW, WS_EX_LAYERED, WS_EX_NOACTIVATE, WS_EX_TOOLWINDOW, WS_EX_TOPMOST, WS_POPUP,
};

/// Colors are 0xAARRGGBB.
pub fn fade(color: u32, opacity: f32) -> u32 {
    let alpha = ((color >> 24) as f32 * opacity.clamp(0.0, 1.0)).round() as u32;
    color & 0x00ff_ffff | alpha << 24
}

// ---------------------------------------------------------------------------
// Window
// ---------------------------------------------------------------------------

/// Answers a message of the window, or leaves it to Windows.
type Handler = Box<dyn Fn(HWND, u32, WPARAM, LPARAM) -> Option<LRESULT>>;

/// A window without a frame that never takes the keyboard focus. It is not
/// visible until it is placed and shown.
pub struct Panel {
    hwnd: HWND,
    /// The window keeps a pointer to it. The inner box has a fixed address.
    _handler: Box<Handler>,
}

const CLASS: PCWSTR = w!("TokenPulsePanel");

impl Panel {
    pub fn new(title: &str, handler: Handler) -> windows::core::Result<Panel> {
        static CLASS_READY: Once = Once::new();
        let handler = Box::new(handler);
        unsafe {
            let instance = GetModuleHandleW(None)?;
            CLASS_READY.call_once(|| {
                RegisterClassW(&WNDCLASSW {
                    lpfnWndProc: Some(on_message),
                    hInstance: instance.into(),
                    hCursor: LoadCursorW(None, IDC_ARROW).unwrap_or_default(),
                    lpszClassName: CLASS,
                    ..Default::default()
                });
            });
            let style: WINDOW_EX_STYLE = WS_EX_LAYERED | WS_EX_TOOLWINDOW | WS_EX_NOACTIVATE | WS_EX_TOPMOST;
            let title = HSTRING::from(title);
            let hwnd =
                CreateWindowExW(style, CLASS, &title, WS_POPUP, 0, 0, 1, 1, None, None, Some(instance.into()), None)?;
            SetWindowLongPtrW(hwnd, GWLP_USERDATA, (&raw const *handler) as isize);
            Ok(Panel { hwnd, _handler: handler })
        }
    }

    pub fn hwnd(&self) -> HWND {
        self.hwnd
    }

    /// Read by screen readers.
    pub fn set_title(&self, title: &str) {
        let _ = unsafe { SetWindowTextW(self.hwnd, &HSTRING::from(title)) };
    }
}

impl Drop for Panel {
    fn drop(&mut self) {
        unsafe {
            // The taskbar owns the rings and takes them along when it closes.
            if IsWindow(Some(self.hwnd)).as_bool() {
                SetWindowLongPtrW(self.hwnd, GWLP_USERDATA, 0);
                let _ = DestroyWindow(self.hwnd);
            }
        }
    }
}

unsafe extern "system" fn on_message(hwnd: HWND, message: u32, wparam: WPARAM, lparam: LPARAM) -> LRESULT {
    if message == WM_CLOSE {
        // The panels have no close button. This is Windows or another program that
        // asks the app to end, and it asks only one of its windows.
        crate::tray::quit();
        return LRESULT(0);
    }
    let handler = GetWindowLongPtrW(hwnd, GWLP_USERDATA) as *const Handler;
    let answer = handler.as_ref().and_then(|handler| handler(hwnd, message, wparam, lparam));
    answer.unwrap_or_else(|| DefWindowProcW(hwnd, message, wparam, lparam))
}

/// The place of a mouse message in physical pixels, from the corner the message
/// counts from.
pub fn point_of(lparam: LPARAM) -> (i32, i32) {
    ((lparam.0 & 0xffff) as i16 as i32, (lparam.0 >> 16 & 0xffff) as i16 as i32)
}

/// Replaces the picture of the window. The size is in physical pixels.
pub fn draw(hwnd: HWND, size: (i32, i32), paint: impl FnOnce(&Canvas)) {
    draw_at(hwnd, None, size, 1.0, paint);
}

/// The same with an opacity, and in one step with a move of the window.
pub fn draw_at(
    hwnd: HWND,
    place: Option<(i32, i32)>,
    (width, height): (i32, i32),
    opacity: f64,
    paint: impl FnOnce(&Canvas),
) {
    if width <= 0 || height <= 0 {
        return;
    }
    unsafe {
        let screen = CreateCompatibleDC(None);
        let info = BITMAPINFO {
            bmiHeader: BITMAPINFOHEADER {
                biSize: size_of::<BITMAPINFOHEADER>() as u32,
                biWidth: width,
                // Negative: the first row is at the top.
                biHeight: -height,
                biPlanes: 1,
                biBitCount: 32,
                biCompression: BI_RGB.0 as _,
                ..Default::default()
            },
            ..Default::default()
        };
        let mut bits: *mut c_void = null_mut();
        if let Ok(bitmap) = CreateDIBSection(Some(screen), &info, DIB_RGB_COLORS, &mut bits, None, 0) {
            let before = SelectObject(screen, bitmap.into());
            if let Some(canvas) = Canvas::on(bits.cast(), width, height) {
                paint(&canvas);
            }
            let size = SIZE { cx: width, cy: height };
            let origin = POINT::default();
            let place = place.map(|(x, y)| POINT { x, y });
            let blend = BLENDFUNCTION {
                BlendOp: AC_SRC_OVER as u8,
                BlendFlags: 0,
                SourceConstantAlpha: (opacity.clamp(0.0, 1.0) * 255.0).round() as u8,
                AlphaFormat: AC_SRC_ALPHA as u8,
            };
            let shown = UpdateLayeredWindow(
                hwnd,
                None,
                place.as_ref().map(|p| p as *const POINT),
                Some(&size),
                Some(screen),
                Some(&origin),
                COLORREF(0),
                Some(&blend),
                ULW_ALPHA,
            );
            if let Err(e) = shown {
                tracing::warn!(error = %e, "panel not drawn");
            }
            SelectObject(screen, before);
            let _ = DeleteObject(bitmap.into());
        }
        let _ = DeleteDC(screen);
    }
}

// ---------------------------------------------------------------------------
// Drawing
// ---------------------------------------------------------------------------

/// 32 bits for each pixel, with colors already multiplied by their opacity.
const PIXELS: i32 = 0x000e_200b;

fn start_gdiplus() {
    static STARTED: Once = Once::new();
    STARTED.call_once(|| {
        let mut token = 0;
        let input = gdip::GdiplusStartupInput { GdiplusVersion: 1, ..Default::default() };
        let status = unsafe { gdip::GdiplusStartup(&mut token, &input, null_mut()) };
        if status != gdip::Ok {
            tracing::error!(?status, "GDI+ did not start");
        }
    });
}

pub struct Canvas {
    image: *mut gdip::GpBitmap,
    graphics: *mut gdip::GpGraphics,
}

/// A place in physical pixels: left, top, width and height.
pub type Area = (f32, f32, f32, f32);

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Align {
    Left,
    Center,
    Right,
}

impl Canvas {
    /// `bits` must stay valid while the canvas exists.
    unsafe fn on(bits: *const u8, width: i32, height: i32) -> Option<Canvas> {
        start_gdiplus();
        let bits = (!bits.is_null()).then_some(bits);
        let (mut image, mut graphics) = (null_mut(), null_mut());
        if gdip::GdipCreateBitmapFromScan0(width, height, width * 4, PIXELS, bits, &mut image) != gdip::Ok {
            return None;
        }
        if gdip::GdipGetImageGraphicsContext(image.cast(), &mut graphics) != gdip::Ok {
            gdip::GdipDisposeImage(image.cast());
            return None;
        }
        gdip::GdipSetSmoothingMode(graphics, gdip::SmoothingModeAntiAlias);
        // Colored edges would be wrong on an unknown background.
        gdip::GdipSetTextRenderingHint(graphics, gdip::TextRenderingHintAntiAliasGridFit);
        Some(Canvas { image, graphics })
    }

    /// Part of a circle that starts at the top. `share` is 0 to 1.
    pub fn arc(&self, (left, top): (f32, f32), size: f32, line: f32, share: f32, color: u32) {
        let mut pen = null_mut();
        unsafe {
            if gdip::GdipCreatePen1(color, line, gdip::UnitPixel, &mut pen) != gdip::Ok {
                return;
            }
            // The line is centered on the path, so the path moves inwards.
            let (inset, inner) = (line / 2.0, size - line);
            let sweep = 360.0 * share.clamp(0.0, 1.0);
            gdip::GdipDrawArc(self.graphics, pen, left + inset, top + inset, inner, inner, -90.0, sweep);
            gdip::GdipDeletePen(pen);
        }
    }

    pub fn rect(&self, (left, top, width, height): Area, color: u32) {
        let mut brush = null_mut();
        unsafe {
            if gdip::GdipCreateSolidFill(color, &mut brush) == gdip::Ok {
                gdip::GdipFillRectangle(self.graphics, brush.cast(), left, top, width, height);
                gdip::GdipDeleteBrush(brush.cast());
            }
        }
    }

    pub fn round_rect(&self, (left, top, width, height): Area, radius: f32, fill: u32, border: Option<u32>) {
        let (mut path, mut brush) = (null_mut(), null_mut());
        // Lines are drawn between pixels, so the border moves by half of one.
        let edge = if border.is_some() { 0.5 } else { 0.0 };
        let (left, top) = (left + edge, top + edge);
        let (right, bottom) = (left + width - 2.0 * edge, top + height - 2.0 * edge);
        let d = (radius * 2.0).min(width).min(height);
        unsafe {
            if gdip::GdipCreatePath(gdip::FillModeWinding, &mut path) != gdip::Ok {
                return;
            }
            gdip::GdipAddPathArc(path, left, top, d, d, 180.0, 90.0);
            gdip::GdipAddPathArc(path, right - d, top, d, d, 270.0, 90.0);
            gdip::GdipAddPathArc(path, right - d, bottom - d, d, d, 0.0, 90.0);
            gdip::GdipAddPathArc(path, left, bottom - d, d, d, 90.0, 90.0);
            gdip::GdipClosePathFigure(path);
            if gdip::GdipCreateSolidFill(fill, &mut brush) == gdip::Ok {
                gdip::GdipFillPath(self.graphics, brush.cast(), path);
                gdip::GdipDeleteBrush(brush.cast());
            }
            let mut pen = null_mut();
            if let Some(color) = border {
                if gdip::GdipCreatePen1(color, 1.0, gdip::UnitPixel, &mut pen) == gdip::Ok {
                    gdip::GdipDrawPath(self.graphics, pen, path);
                    gdip::GdipDeletePen(pen);
                }
            }
            gdip::GdipDeletePath(path);
        }
    }

    pub fn circle(&self, (left, top): (f32, f32), size: f32, color: u32) {
        let mut brush = null_mut();
        unsafe {
            if gdip::GdipCreateSolidFill(color, &mut brush) == gdip::Ok {
                gdip::GdipFillEllipse(self.graphics, brush.cast(), left, top, size, size);
                gdip::GdipDeleteBrush(brush.cast());
            }
        }
    }

    /// Draws only inside the area, until the next call. None is everywhere.
    pub fn clip(&self, area: Option<Area>) {
        unsafe {
            match area {
                Some((left, top, width, height)) => {
                    gdip::GdipSetClipRect(self.graphics, left, top, width, height, gdip::CombineModeReplace)
                }
                None => gdip::GdipResetClip(self.graphics),
            };
        }
    }

    /// One line of text, in the middle of the height of the area.
    pub fn text(&self, text: &str, font: &Font, color: u32, area: Area, align: Align) {
        self.write(text, font, color, area, Format::new(align, Fit::Open));
    }

    /// One line of text that ends with dots when it is too long.
    pub fn text_cut(&self, text: &str, font: &Font, color: u32, area: Area) {
        self.write(text, font, color, area, Format::new(Align::Left, Fit::Cut));
    }

    /// Text on as many lines as `Font::height` says.
    pub fn paragraph(&self, text: &str, font: &Font, color: u32, area: Area) {
        self.write(text, font, color, area, Format::new(Align::Left, Fit::Wrap));
    }

    fn write(&self, text: &str, font: &Font, color: u32, area: Area, format: Option<Format>) {
        let (left, top, width, height) = area;
        let Some(format) = format else { return };
        let area = gdip::RectF { X: left, Y: top, Width: width, Height: height };
        let mut brush = null_mut();
        unsafe {
            if gdip::GdipCreateSolidFill(color, &mut brush) == gdip::Ok {
                let text = HSTRING::from(text);
                gdip::GdipDrawString(self.graphics, &text, text.len() as i32, font.font, &area, format.0, brush.cast());
                gdip::GdipDeleteBrush(brush.cast());
            }
        }
    }
}

impl Drop for Canvas {
    fn drop(&mut self) {
        unsafe {
            gdip::GdipDeleteGraphics(self.graphics);
            gdip::GdipDisposeImage(self.image.cast());
        }
    }
}

/// What happens to text that is longer than its area.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Fit {
    Open,
    Cut,
    Wrap,
}

/// How text is placed.
struct Format(*mut gdip::GpStringFormat);

impl Format {
    fn new(align: Align, fit: Fit) -> Option<Format> {
        /// Letters may stick out of the area a little.
        const OVERHANG: i32 = 0x4;
        const NOT_CLIPPED: i32 = 0x4000;
        const ONE_LINE: i32 = 0x1000;
        let flags = match fit {
            Fit::Open => OVERHANG | NOT_CLIPPED | ONE_LINE,
            Fit::Cut => OVERHANG | ONE_LINE,
            Fit::Wrap => OVERHANG | NOT_CLIPPED,
        };
        let (mut shared, mut own) = (null_mut(), null_mut());
        unsafe {
            if gdip::GdipStringFormatGetGenericTypographic(&mut shared) != gdip::Ok
                || gdip::GdipCloneStringFormat(shared, &mut own) != gdip::Ok
            {
                return None;
            }
            gdip::GdipSetStringFormatFlags(own, flags);
            if fit == Fit::Cut {
                gdip::GdipSetStringFormatTrimming(own, gdip::StringTrimmingEllipsisCharacter);
            }
            let vertical = if fit == Fit::Wrap { gdip::StringAlignmentNear } else { gdip::StringAlignmentCenter };
            gdip::GdipSetStringFormatLineAlign(own, vertical);
            let align = match align {
                Align::Left => gdip::StringAlignmentNear,
                Align::Center => gdip::StringAlignmentCenter,
                Align::Right => gdip::StringAlignmentFar,
            };
            gdip::GdipSetStringFormatAlign(own, align);
        }
        Some(Format(own))
    }
}

impl Drop for Format {
    fn drop(&mut self) {
        unsafe { gdip::GdipDeleteStringFormat(self.0) };
    }
}

/// The first of these fonts that is installed, or the last one.
pub fn first_font(names: &[&'static str]) -> &'static str {
    start_gdiplus();
    let installed = |name: &str| unsafe {
        let mut family = null_mut();
        let found = gdip::GdipCreateFontFamilyFromName(&HSTRING::from(name), null_mut(), &mut family) == gdip::Ok;
        if found {
            gdip::GdipDeleteFontFamily(family);
        }
        found
    };
    names.iter().find(|name| installed(name)).or(names.last()).copied().unwrap_or("Segoe UI")
}

pub struct Font {
    family: *mut gdip::GpFontFamily,
    font: *mut gdip::GpFont,
}

impl Font {
    /// Segoe UI is a part of Windows 10 and 11. `size` is in physical pixels.
    pub fn new(size: f32, bold: bool) -> Option<Font> {
        Font::named(if bold { w!("Segoe UI Semibold") } else { w!("Segoe UI") }, size)
    }

    /// The symbols of Windows 11, or the same ones of Windows 10.
    pub fn icons(size: f32) -> Option<Font> {
        Font::named(w!("Segoe Fluent Icons"), size).or_else(|| Font::named(w!("Segoe MDL2 Assets"), size))
    }

    fn named(name: PCWSTR, size: f32) -> Option<Font> {
        start_gdiplus();
        let (mut family, mut font) = (null_mut(), null_mut());
        unsafe {
            if gdip::GdipCreateFontFamilyFromName(name, null_mut(), &mut family) != gdip::Ok {
                return None;
            }
            if gdip::GdipCreateFont(family, size, gdip::FontStyleRegular.0, gdip::UnitPixel, &mut font) != gdip::Ok {
                gdip::GdipDeleteFontFamily(family);
                return None;
            }
        }
        Some(Font { family, font })
    }

    /// Width of a line of text in physical pixels.
    pub fn width(&self, text: &str) -> f32 {
        self.measure(text, 10_000.0, Fit::Open).0
    }

    /// Height of text that is broken into lines of this width.
    pub fn height(&self, text: &str, width: f32) -> f32 {
        self.measure(text, width, Fit::Wrap).1.ceil()
    }

    fn measure(&self, text: &str, width: f32, fit: Fit) -> (f32, f32) {
        let Some(canvas) = (unsafe { Canvas::on(null_mut::<u8>(), 1, 1) }) else { return (0.0, 0.0) };
        let Some(format) = Format::new(Align::Left, fit) else { return (0.0, 0.0) };
        let text = HSTRING::from(text);
        let room = gdip::RectF { X: 0.0, Y: 0.0, Width: width, Height: 10_000.0 };
        let (mut needed, mut letters, mut lines) = (gdip::RectF::default(), 0, 0);
        unsafe {
            gdip::GdipMeasureString(
                canvas.graphics,
                &text,
                text.len() as i32,
                self.font,
                &room,
                format.0,
                &mut needed,
                &mut letters,
                &mut lines,
            );
        }
        (needed.Width, needed.Height)
    }
}

impl Drop for Font {
    fn drop(&mut self) {
        unsafe {
            gdip::GdipDeleteFont(self.font);
            gdip::GdipDeleteFontFamily(self.family);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn colors_fade() {
        assert_eq!(fade(0xff11_2233, 0.5), 0x8011_2233);
        assert_eq!(fade(0x8011_2233, 0.0), 0x0011_2233);
        assert_eq!(fade(0xff11_2233, 7.0), 0xff11_2233);
    }

    #[test]
    fn shapes_and_text_are_drawn() {
        let (width, height) = (60, 30);
        let mut pixels = vec![0u32; (width * height) as usize];
        {
            let canvas = unsafe { Canvas::on(pixels.as_mut_ptr().cast(), width, height) }.unwrap();
            canvas.arc((0.0, 0.0), 30.0, 3.0, 0.5, 0xffff_0000);
        }
        let at = |x: i32, y: i32| pixels[(y * width + x) as usize];
        // Half a ring goes clockwise from the top: red at the right, empty at the left.
        assert_eq!((at(28, 15), at(1, 15), at(15, 15)), (0xffff_0000, 0, 0));

        let font = Font::new(11.0, false).unwrap();
        let (short, long) = (font.width("61% left"), font.width("61% left and more"));
        assert!(short > 20.0 && long > short, "{short} {long}");
        // Broken into lines it gets higher.
        assert!(font.height("61% left and more", 30.0) > 1.8 * font.height("61%", 100.0));
        assert!(Font::icons(12.0).is_some());
        assert_eq!(first_font(&["No such font", "Segoe UI", "Arial"]), "Segoe UI");
    }
}
