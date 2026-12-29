//! The small panel above the taskbar with the limits of every provider. It is
//! as high as its content, up to a maximum, and never takes the keyboard focus.

use crate::native::{draw_at, fade, point_of, Align, Area, Canvas, Font, Panel};
use crate::rings::tell_when_left;
use crate::ui::types::{QuotaBlock, QuotaRow, Tone};
use crate::win;
use aim_core::settings::OverlaySettings;
use std::cell::RefCell;
use std::rc::Rc;
use windows::Win32::Foundation::{HWND, LPARAM, LRESULT, POINT, RECT, WPARAM};
use windows::Win32::Graphics::Gdi::ScreenToClient;
use windows::Win32::UI::Controls::WM_MOUSELEAVE;
use windows::Win32::UI::WindowsAndMessaging::{
    LoadCursorW, SetCursor, SetWindowPos, HTCAPTION, HTCLIENT, IDC_ARROW, IDC_HAND, MA_NOACTIVATE, SWP_NOACTIVATE,
    SWP_NOSIZE, SWP_NOZORDER, WM_DPICHANGED, WM_LBUTTONDOWN, WM_LBUTTONUP, WM_MOUSEACTIVATE, WM_MOUSEMOVE,
    WM_MOUSEWHEEL, WM_MOVING, WM_NCHITTEST, WM_NCLBUTTONDBLCLK, WM_SETCURSOR,
};

/// What the user does with the overlay.
#[derive(Debug, Clone, PartialEq)]
pub enum Event {
    Refresh,
    ToggleCompact,
    OpenDashboard,
    Hide,
    OpenProvider(String),
}

/// Everything the overlay shows.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct Content {
    pub blocks: Vec<QuotaBlock>,
    pub message: String,
    /// "updated 2 min ago"
    pub updated: String,
    pub collecting: bool,
    pub compact: bool,
    pub bars: bool,
    pub resets: bool,
    pub dark: bool,
    pub opacity: f64,
    /// 1 is the normal size.
    pub scale: f64,
}

// Sizes in logical pixels.
const WIDTH: f32 = 340.0;
const HEADER: f32 = 32.0;
const TALLEST: f32 = 360.0;
const BUTTON: f32 = 26.0;
const ANCHOR_MARGIN: f64 = 12.0;

#[derive(Debug, Clone, Copy, PartialEq)]
enum Spot {
    Button(usize),
    Block(usize),
}

#[derive(Default)]
struct State {
    content: Content,
    /// Scaling of the monitor.
    factor: f64,
    hovered: Option<Spot>,
    pressed: Option<Spot>,
    /// How far the content is moved up, in physical pixels.
    scrolled: f32,
    /// Where each block was drawn.
    places: Vec<(Spot, Area)>,
    /// The parts of the picture that can change, to draw it only then.
    drawn: Option<(Content, f64, Option<Spot>, f32)>,
}

impl State {
    /// Physical pixels for one logical pixel. The chosen size enlarges
    /// everything, like a higher scaling of the monitor.
    fn unit(&self) -> f32 {
        (self.factor.max(0.5) * self.content.scale.clamp(0.5, 4.0)) as f32
    }

    fn button(&self, i: usize) -> Area {
        let k = self.unit();
        let left = WIDTH - 6.0 - BUTTON * (4 - i) as f32;
        (left * k, (HEADER - BUTTON) / 2.0 * k, BUTTON * k, BUTTON * k)
    }

    fn event(&self, spot: Spot) -> Option<Event> {
        Some(match spot {
            Spot::Button(0) => Event::Refresh,
            Spot::Button(1) => Event::ToggleCompact,
            Spot::Button(2) => Event::OpenDashboard,
            Spot::Button(_) => Event::Hide,
            Spot::Block(i) => Event::OpenProvider(self.content.blocks.get(i)?.id.clone()),
        })
    }

    fn spot_at(&self, x: f32, y: f32) -> Option<Spot> {
        let inside = |a: Area| x >= a.0 && x < a.0 + a.2 && y >= a.1 && y < a.1 + a.3;
        if let Some(i) = (0..4).find(|i| inside(self.button(*i))) {
            // A second collection cannot start while one is running.
            return (i != 0 || !self.content.collecting).then_some(Spot::Button(i));
        }
        if y < HEADER * self.unit() {
            return None;
        }
        self.places.iter().find(|p| inside(p.1)).map(|p| p.0)
    }
}

pub struct Overlay {
    panel: Panel,
    state: Rc<RefCell<State>>,
}

impl Overlay {
    /// `on_event` is called on the thread of the window.
    pub fn new(on_event: fn(Event)) -> windows::core::Result<Overlay> {
        let state = Rc::new(RefCell::new(State { factor: 1.0, ..Default::default() }));
        let shared = state.clone();
        let handler =
            move |hwnd: HWND, message, wparam, lparam| on_message(hwnd, message, wparam, lparam, &shared, on_event);
        Ok(Overlay { panel: Panel::new("TokenPulse overlay", Box::new(handler))?, state })
    }

    /// Shows the content. `anchor` moves the overlay to its configured place;
    /// otherwise it stays where the user dragged it.
    pub fn show(&self, content: Content, settings: &OverlaySettings, anchor: bool) {
        let hwnd = self.panel.hwnd();
        self.panel.set_title(&spoken(&content));
        let mut state = self.state.borrow_mut();
        state.content = content;
        let mut place = None;
        if anchor {
            if let Some((work, factor)) = win::overlay_monitor(settings) {
                state.factor = factor;
                let (w, h) = size(&state);
                place = Some(win::anchored_position(work, settings.anchor, w, h, (ANCHOR_MARGIN * factor) as i32));
            }
        }
        redraw(hwnd, &mut state, place);
        drop(state);
        win::show_overlay(hwnd, settings.always_on_top);
    }
}

/// The content in one text, for screen readers.
fn spoken(content: &Content) -> String {
    let mut parts = vec!["TokenPulse overlay".to_string()];
    if !content.message.is_empty() {
        parts.push(content.message.clone());
    }
    for block in &content.blocks {
        for row in &block.rows {
            let value = if row.used >= 0.0 { &row.left } else { &row.main };
            parts.push(format!("{}, {}: {value}", block.title, row.label));
        }
    }
    parts.join(". ")
}

fn on_message(
    hwnd: HWND,
    message: u32,
    wparam: WPARAM,
    lparam: LPARAM,
    state: &RefCell<State>,
    on_event: fn(Event),
) -> Option<LRESULT> {
    // Windows can send a message while the state is in use, for example when
    // the overlay is moved. Those need no answer of their own.
    let mut state = state.try_borrow_mut().ok()?;
    match message {
        WM_MOUSEACTIVATE => return Some(LRESULT(MA_NOACTIVATE as isize)),
        WM_NCHITTEST => {
            let (x, y) = point_of(lparam);
            let mut at = POINT { x, y };
            let _ = unsafe { ScreenToClient(hwnd, &mut at) };
            let (x, y) = (at.x as f32, at.y as f32);
            let on_title = y < HEADER * state.unit() && (0..4).all(|i| x < state.button(i).0);
            // Windows moves the overlay when its title is dragged.
            return Some(LRESULT(if on_title { HTCAPTION } else { HTCLIENT } as isize));
        }
        // Without this, a double click on the title would fill the screen.
        WM_NCLBUTTONDBLCLK => {}
        WM_MOVING => {
            // Windows with this style are otherwise only moved at the end.
            let target = unsafe { &*(lparam.0 as *const RECT) };
            let flags = SWP_NOSIZE | SWP_NOZORDER | SWP_NOACTIVATE;
            let _ = unsafe { SetWindowPos(hwnd, None, target.left, target.top, 0, 0, flags) };
        }
        WM_SETCURSOR => {
            if lparam.0 as u32 & 0xffff != HTCLIENT {
                return None;
            }
            let shape = if state.hovered.is_some() { IDC_HAND } else { IDC_ARROW };
            unsafe { SetCursor(LoadCursorW(None, shape).ok()) };
            return Some(LRESULT(1));
        }
        WM_MOUSEMOVE | WM_MOUSELEAVE => {
            let hovered = if message == WM_MOUSEMOVE {
                tell_when_left(hwnd);
                let (x, y) = point_of(lparam);
                state.spot_at(x as f32, y as f32)
            } else {
                None
            };
            if hovered != state.hovered {
                state.hovered = hovered;
                redraw(hwnd, &mut state, None);
            }
        }
        WM_LBUTTONDOWN => state.pressed = state.hovered,
        WM_LBUTTONUP => {
            let clicked = state.pressed.take().filter(|spot| Some(*spot) == state.hovered);
            let event = clicked.and_then(|spot| state.event(spot));
            drop(state);
            if let Some(event) = event {
                on_event(event);
            }
        }
        WM_MOUSEWHEEL => {
            let turned = (wparam.0 >> 16 & 0xffff) as i16 as f32 / 120.0;
            state.scrolled -= turned * 48.0 * state.unit();
            redraw(hwnd, &mut state, None);
        }
        WM_DPICHANGED => {
            state.factor = (wparam.0 & 0xffff) as f64 / 96.0;
            let target = unsafe { &*(lparam.0 as *const RECT) };
            redraw(hwnd, &mut state, Some((target.left, target.top)));
        }
        _ => return None,
    }
    Some(LRESULT(0))
}

// ---------------------------------------------------------------------------
// Drawing
// ---------------------------------------------------------------------------

/// Size of the window in physical pixels.
fn size(state: &State) -> (i32, i32) {
    let k = state.unit();
    let high = Pen::new(state, None).map_or(0.0, |mut pen| pen.content(&state.content).0);
    ((WIDTH * k).round() as i32, ((HEADER + 1.0) * k + high).min(TALLEST * k).round() as i32)
}

/// Draws the overlay if it changed. Without a new place its lower edge stays
/// where it is, because it stands above the taskbar.
fn redraw(hwnd: HWND, state: &mut State, place: Option<(i32, i32)>) {
    let k = state.unit();
    let Some(mut pen) = Pen::new(state, None) else { return };
    let content_height = pen.content(&state.content).0;
    let (width, height) = size(state);
    let room = height as f32 - (HEADER + 1.0) * k;
    state.scrolled = state.scrolled.clamp(0.0, (content_height - room).max(0.0).round());

    let look = (state.content.clone(), state.factor, state.hovered, state.scrolled);
    if place.is_none() && state.drawn.as_ref() == Some(&look) {
        return;
    }
    let place = place.or_else(|| win::rect_of(hwnd).map(|r| (r.left, r.bottom - height)));
    let mut places = Vec::new();
    draw_at(hwnd, place, (width, height), state.content.opacity.clamp(0.2, 1.0), |canvas| {
        if let Some(mut pen) = Pen::new(state, Some(canvas)) {
            let whole = (0.0, 0.0, width as f32, height as f32);
            canvas.round_rect(whole, 8.0 * k, pen.colors.back, Some(pen.colors.border));
            let below = (HEADER + 1.0) * k;
            // Leaves the rounded border at the bottom free.
            canvas.clip(Some((1.0, below, width as f32 - 2.0, height as f32 - below - 1.0)));
            pen.y = below - state.scrolled;
            places = pen.content(&state.content).1;
            canvas.clip(None);
            pen.header(state, width as f32);
        }
    });
    state.places = places;
    state.drawn = Some(look);
}

struct Colors {
    back: u32,
    border: u32,
    text: u32,
    muted: u32,
    subtle: u32,
    accent: u32,
    ok: u32,
    warn: u32,
    danger: u32,
}

const LIGHT: Colors = Colors {
    back: 0xffff_ffff,
    border: 0xffd6_d6de,
    text: 0xff1b_1b20,
    muted: 0xff55_555f,
    subtle: 0xff70_707a,
    accent: 0xff2b_6cb0,
    ok: 0xff15_803d,
    warn: 0xffb4_5309,
    danger: 0xffb4_2318,
};
const DARK: Colors = Colors {
    back: 0xff26_262c,
    border: 0xff45_454f,
    text: 0xfff2_f2f5,
    muted: 0xffb8_b8c2,
    subtle: 0xff9a_9aa5,
    accent: 0xff7c_b4ff,
    ok: 0xff4a_de80,
    warn: 0xfffb_bf24,
    danger: 0xfff8_7171,
};

impl Colors {
    fn tone(&self, tone: Tone) -> u32 {
        match tone {
            Tone::Ok => self.ok,
            Tone::Warn => self.warn,
            Tone::Danger => self.danger,
            Tone::Info => self.accent,
            Tone::Neutral => self.muted,
        }
    }
}

struct Fonts {
    small: Font,
    text: Font,
    strong: Font,
    big: Font,
    title: Font,
    icon: Font,
    warning: Font,
}

/// Goes through the content from top to bottom. Without a canvas it only
/// measures.
struct Pen<'a> {
    canvas: Option<&'a Canvas>,
    fonts: Fonts,
    colors: &'static Colors,
    hovered: Option<Spot>,
    k: f32,
    y: f32,
    compact: bool,
    bars: bool,
    resets: bool,
}

impl<'a> Pen<'a> {
    fn new(state: &State, canvas: Option<&'a Canvas>) -> Option<Pen<'a>> {
        let k = state.unit();
        let c = &state.content;
        let row = if c.compact { 12.0 } else { 13.0 };
        Some(Pen {
            canvas,
            fonts: Fonts {
                small: Font::new(11.0 * k, false)?,
                text: Font::new(row * k, false)?,
                strong: Font::new(row * k, true)?,
                big: Font::new(12.0 * k, true)?,
                title: Font::new(11.0 * k, true)?,
                icon: Font::icons(12.0 * k)?,
                warning: Font::icons(11.0 * k)?,
            },
            colors: if c.dark { &DARK } else { &LIGHT },
            hovered: state.hovered,
            k,
            y: 0.0,
            compact: c.compact,
            bars: c.bars,
            resets: c.resets,
        })
    }

    fn header(&mut self, state: &State, width: f32) {
        let Some(canvas) = self.canvas else { return };
        let (k, high) = (self.k, HEADER * self.k);
        let c = &state.content;
        canvas.rect((1.0, high, width - 2.0, k.max(1.0)), self.colors.border);
        let dot = if c.collecting { self.colors.accent } else { self.colors.ok };
        canvas.circle((12.0 * k, (high - 7.0 * k) / 2.0), 7.0 * k, dot);
        let left = 26.0 * k;
        canvas.text("TokenPulse", &self.fonts.big, self.colors.text, (left, 0.0, 100.0 * k, high), Align::Left);
        let after = left + self.fonts.big.width("TokenPulse") + 8.0 * k;
        let until = state.button(0).0 - 4.0 * k;
        let updated = if c.collecting { "collecting…" } else { &c.updated };
        canvas.text_cut(updated, &self.fonts.small, self.colors.subtle, (after, 0.0, until - after, high));

        let more = if c.compact { "\u{e70e}" } else { "\u{e70d}" };
        for (i, icon) in ["\u{e72c}", more, "\u{e8a7}", "\u{e711}"].into_iter().enumerate() {
            let area = state.button(i);
            if self.hovered == Some(Spot::Button(i)) {
                canvas.round_rect(area, 5.0 * k, fade(self.colors.text, 0.09), None);
            }
            let off = i == 0 && c.collecting;
            canvas.text(icon, &self.fonts.icon, fade(self.colors.text, if off { 0.35 } else { 0.85 }), area, Align::Center);
        }
    }

    /// Returns the height and the place of every block.
    fn content(&mut self, content: &Content) -> (f32, Vec<(Spot, Area)>) {
        let k = self.k;
        let start = self.y;
        let (edge, gap) = if self.compact { (6.0 * k, 5.0 * k) } else { (10.0 * k, 9.0 * k) };
        let mut places = Vec::new();
        self.y += edge;
        if !content.message.is_empty() {
            let inner = if self.compact { 4.0 * k } else { 2.0 * k };
            self.paragraph(&content.message, edge + inner, WIDTH * k - edge - inner, self.colors.muted);
            self.y += gap;
        }
        for (i, block) in content.blocks.iter().enumerate() {
            let top = self.y;
            // First the height, then the background, then the content on it.
            let canvas = self.canvas.take();
            self.block(block, edge);
            let area = (edge, top, WIDTH * k - 2.0 * edge, self.y - top);
            self.canvas = canvas;
            if let Some(canvas) = canvas {
                let fill = if self.hovered == Some(Spot::Block(i)) { fade(self.colors.text, 0.05) } else { 0 };
                let border = if block.highlighted { fade(self.colors.accent, 0.6) } else { self.colors.border };
                canvas.round_rect(area, 6.0 * k, fill, (!self.compact).then_some(border));
                self.y = top;
                self.block(block, edge);
            }
            places.push((Spot::Block(i), area));
            self.y += gap;
        }
        self.y += edge - gap;
        (self.y - start, places)
    }

    fn block(&mut self, block: &QuotaBlock, edge: f32) {
        let k = self.k;
        let (inner, gap) = if self.compact { (4.0 * k, 5.0 * k) } else { (12.0 * k, 11.0 * k) };
        let (left, right) = (edge + inner, WIDTH * k - edge - inner);
        self.y += inner;
        if let Some(canvas) = self.canvas {
            let high = 14.0 * k;
            let mut until = right;
            if !self.compact && !block.free.is_empty() {
                canvas.text(&block.free, &self.fonts.small, self.colors.subtle, (left, self.y, right - left, high), Align::Right);
                until -= self.fonts.small.width(&block.free) + 8.0 * k;
            }
            canvas.text_cut(&block.title, &self.fonts.title, self.colors.subtle, (left, self.y, until - left, high));
            let after = left + self.fonts.title.width(&block.title) + 8.0 * k;
            if !self.compact && after < until {
                canvas.text_cut(&block.account, &self.fonts.small, self.colors.subtle, (after, self.y, until - after, high));
            }
        }
        self.y += 14.0 * k;
        for row in &block.rows {
            self.y += gap;
            self.row(row, left, right);
        }
        if !block.note.is_empty() {
            self.y += gap;
            self.paragraph(&block.note, left, right, self.colors.subtle);
        }
        self.y += inner;
    }

    fn row(&mut self, row: &QuotaRow, left: f32, right: f32) {
        let k = self.k;
        let high = if self.compact { 16.0 } else { 18.0 } * k;
        let known = row.used >= 0.0;
        if let Some(canvas) = self.canvas {
            let (fonts, colors) = (&self.fonts, self.colors);
            let ink = if matches!(row.tone, Tone::Warn | Tone::Danger) { colors.tone(row.tone) } else { colors.text };
            // The values stand at the right, the last one first.
            let mut values: Vec<(String, &Font, u32)> = Vec::new();
            if self.compact {
                if !row.run_out.is_empty() {
                    values.push((format!("· {}", row.run_out), &fonts.small, colors.warn));
                } else if known && self.resets && !row.resets_in.is_empty() {
                    values.push((format!("· {}", row.resets_in), &fonts.small, colors.subtle));
                }
            } else if known {
                values.push((format!("· {}", row.left), &fonts.small, colors.subtle));
            }
            values.push(match (known, self.compact) {
                (false, _) => (row.main.clone(), &fonts.small, colors.subtle),
                (true, true) => (row.left.clone(), &fonts.strong, ink),
                (true, false) => (row.main.clone(), &fonts.strong, ink),
            });
            if row.stale && self.compact {
                values.push(("\u{e7ba}".into(), &fonts.warning, colors.warn));
            }
            let mut until = right;
            for (text, font, color) in values {
                let width = font.width(&text);
                until -= width;
                canvas.text(&text, font, color, (until, self.y, width, high), Align::Left);
                until -= 5.0 * k;
            }
            let room = until - 3.0 * k - left;
            canvas.text_cut(&row.label, &fonts.text, colors.text, (left, self.y, room, high));
            let used = fonts.text.width(&row.label) + 5.0 * k;
            if !row.model.is_empty() && used < room {
                let area = (left + used, self.y, room - used, high);
                canvas.text_cut(&format!("· {}", row.model), &fonts.small, colors.subtle, area);
            }
        }
        self.y += high;

        if self.bars {
            let bar = if self.compact { 5.0 } else { 6.0 } * k;
            self.y += 4.0 * k;
            if let Some(canvas) = self.canvas {
                let width = right - left;
                canvas.round_rect((left, self.y, width, bar), bar / 2.0, fade(self.colors.text, 0.12), None);
                if row.used > 0.0 {
                    let color = match row.tone {
                        Tone::Warn | Tone::Danger => self.colors.tone(row.tone),
                        _ => self.colors.accent,
                    };
                    let share = (width * (row.used / 100.0).clamp(0.0, 1.0)).max(bar);
                    canvas.round_rect((left, self.y, share, bar), bar / 2.0, color, None);
                }
            }
            self.y += bar;
        }
        if self.compact {
            return;
        }

        self.y += 5.0 * k;
        let line = 15.0 * k;
        if let Some(canvas) = self.canvas {
            let (font, color) = (&self.fonts.small, self.colors.muted);
            canvas.circle((left, self.y + (line - 6.0 * k) / 2.0), 6.0 * k, self.colors.tone(row.source_tone));
            let mut until = right;
            if self.resets && !row.resets.is_empty() {
                canvas.text(&row.resets, font, color, (left, self.y, right - left, line), Align::Right);
                until -= font.width(&row.resets) + 8.0 * k;
            }
            let from = left + 12.0 * k;
            canvas.text_cut(&row.source, font, color, (from, self.y, until - from, line));
        }
        self.y += line;
        let forecast = if row.run_out.is_empty() { self.colors.subtle } else { self.colors.warn };
        let old = if row.stale { "This reading is older than your freshness limit." } else { "" };
        for (text, color) in
            [(row.forecast.as_str(), forecast), (row.detail.as_str(), self.colors.subtle), (old, self.colors.warn)]
        {
            if !text.is_empty() {
                self.y += 4.0 * k;
                self.paragraph(text, left, right, color);
            }
        }
    }

    fn paragraph(&mut self, text: &str, left: f32, right: f32, color: u32) {
        let high = self.fonts.small.height(text, right - left);
        if let Some(canvas) = self.canvas {
            canvas.paragraph(text, &self.fonts.small, color, (left, self.y, right - left, high));
        }
        self.y += high;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn state(compact: bool, blocks: usize) -> State {
        let row = QuotaRow { label: "Weekly".into(), used: 39.0, left: "61% left".into(), ..Default::default() };
        let block = QuotaBlock { id: "claude".into(), title: "Claude".into(), rows: vec![row], ..Default::default() };
        let content =
            Content { blocks: vec![block; blocks], compact, bars: true, scale: 1.0, opacity: 1.0, ..Default::default() };
        State { content, factor: 1.0, ..Default::default() }
    }

    #[test]
    fn it_is_as_high_as_its_content_up_to_a_maximum() {
        let high = |compact, blocks| size(&state(compact, blocks)).1;
        assert!(high(true, 2) > high(true, 1));
        assert!(high(false, 1) > high(true, 1));
        assert_eq!(high(false, 30), 360);
        // A bigger size makes everything bigger.
        let mut big = state(true, 1);
        big.content.scale = 2.0;
        assert_eq!(size(&big).0, 680);
    }

    #[test]
    fn a_click_finds_the_button_or_provider() {
        let mut state = state(true, 1);
        state.places = Pen::new(&state, None).unwrap().content(&state.content).1;
        let event = |state: &State, x, y| state.spot_at(x, y).and_then(|spot| state.event(spot));
        assert_eq!(event(&state, 325.0, 16.0), Some(Event::Hide));
        assert_eq!(event(&state, 240.0, 16.0), Some(Event::Refresh));
        assert_eq!(event(&state, 40.0, 16.0), None);
        state.places[0].1 .1 += 33.0;
        assert_eq!(event(&state, 100.0, 50.0), Some(Event::OpenProvider("claude".into())));
        state.content.collecting = true;
        assert_eq!(event(&state, 240.0, 16.0), None);
    }

    #[test]
    fn the_title_tells_every_limit() {
        assert_eq!(spoken(&state(true, 1).content), "TokenPulse overlay. Claude, Weekly: 61% left");
    }
}
