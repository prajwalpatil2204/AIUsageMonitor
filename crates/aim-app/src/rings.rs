//! The rings on the taskbar, one for each provider, and the box with every
//! limit that opens while the pointer is on a ring. `taskbar` finds the room
//! for them.

use crate::native::{draw, fade, point_of, Align, Canvas, Font, Panel};
use crate::ui::types::{Fact, Ring, Tone};
use std::cell::RefCell;
use std::rc::Rc;
use windows::Win32::Foundation::{HWND, LPARAM, LRESULT, WPARAM};
use windows::Win32::UI::Controls::WM_MOUSELEAVE;
use windows::Win32::UI::Input::KeyboardAndMouse::{TrackMouseEvent, TME_LEAVE, TRACKMOUSEEVENT};
use windows::Win32::UI::WindowsAndMessaging::{
    MA_NOACTIVATE, WM_LBUTTONDOWN, WM_LBUTTONUP, WM_MOUSEACTIVATE, WM_MOUSEMOVE,
};

/// What the user does with the rings.
#[derive(Debug, Clone, PartialEq)]
pub enum Event {
    /// The pointer rests on the ring of this provider, whose middle is this far
    /// from the start of the window, in logical pixels.
    Entered(String, f64),
    Left,
    Clicked(String),
}

/// Space between two rings, in logical pixels.
const GAP: f32 = 2.0;
/// Space between a ring and its name.
const NAME_GAP: f32 = 7.0;
const TEXT: f32 = 11.0;

/// Everything the picture depends on, so it is only drawn when that changes.
#[derive(Clone, PartialEq, Default)]
struct Look {
    rings: Vec<Ring>,
    /// The taskbar has its own dark setting.
    dark: bool,
    /// The taskbar has the accent color, on which a blue ring is hard to see.
    accent: bool,
    names: bool,
    small: bool,
    vertical: bool,
    /// Physical pixels for one logical pixel, and the size of the window.
    factor: f32,
    size: (i32, i32),
    hovered: Option<usize>,
    pressed: bool,
}

impl Look {
    fn text(&self) -> u32 {
        if self.dark {
            0xffff_ffff
        } else {
            0xff1b_1b20
        }
    }

    fn ink(&self, tone: Tone) -> u32 {
        match (tone, self.dark) {
            (Tone::Warn, true) => 0xfffb_bf24,
            (Tone::Warn, false) => 0xffb4_5309,
            (Tone::Danger, true) => 0xfff8_7171,
            (Tone::Danger, false) => 0xffb4_2318,
            _ if self.accent => self.text(),
            (_, true) => 0xff7c_b4ff,
            (_, false) => 0xff2b_6cb0,
        }
    }

    /// Length of a ring without its name.
    fn short(&self) -> f32 {
        match (self.vertical, self.small) {
            (true, _) => 38.0,
            (_, true) => 34.0,
            _ => 42.0,
        }
    }

    /// Diameter and width of the line.
    fn ring(&self) -> (f32, f32) {
        if self.small {
            (22.0, 2.0)
        } else {
            (30.0, 3.0)
        }
    }

    /// Length of a ring with its name.
    fn full(&self, ring: &Ring, fonts: &Fonts) -> f32 {
        let text = if self.small {
            fonts.name.width(&ring.name) + 6.0 * fonts.factor + fonts.sub.width(&ring.sub)
        } else {
            fonts.name.width(&ring.name).max(fonts.sub.width(&ring.sub))
        };
        6.0 + self.ring().0 + NAME_GAP + (text / fonts.factor).ceil() + 9.0
    }

    /// Start and end of every ring along the taskbar, in logical pixels.
    fn cells(&self, names: bool) -> Vec<(f32, f32)> {
        let fonts = names.then(|| Fonts::new(self.factor)).flatten();
        let mut at = 0.0;
        self.rings
            .iter()
            .map(|ring| {
                let length = fonts.as_ref().map_or(self.short(), |fonts| self.full(ring, fonts));
                let cell = (at, at + length);
                at = cell.1 + GAP;
                cell
            })
            .collect()
    }
}

struct Fonts {
    name: Font,
    sub: Font,
    value: Font,
    /// 1 for sizes that do not follow the monitor.
    factor: f32,
}

impl Fonts {
    fn new(factor: f32) -> Option<Fonts> {
        let factor = if factor > 0.0 { factor } else { 1.0 };
        Some(Fonts {
            name: Font::new(TEXT * factor, true)?,
            sub: Font::new(TEXT * factor, false)?,
            value: Font::new(10.0 * factor, true)?,
            factor,
        })
    }
}

#[derive(Default)]
struct State {
    look: Look,
    drawn: Option<Look>,
    cells: Vec<(f32, f32)>,
}

pub struct Rings {
    panel: Panel,
    state: Rc<RefCell<State>>,
}

impl Rings {
    /// `on_event` is called on the thread of the window.
    pub fn new(on_event: fn(Event)) -> windows::core::Result<Rings> {
        let state = Rc::new(RefCell::new(State::default()));
        let shared = state.clone();
        let handler = move |hwnd: HWND, message: u32, _: WPARAM, lparam: LPARAM| match message {
            WM_MOUSEMOVE => {
                tell_when_left(hwnd);
                let (x, y) = point_of(lparam);
                point_at(hwnd, &shared, Some((x as f32, y as f32)), on_event);
                Some(LRESULT(0))
            }
            WM_MOUSELEAVE => {
                point_at(hwnd, &shared, None, on_event);
                Some(LRESULT(0))
            }
            WM_LBUTTONDOWN | WM_LBUTTONUP => {
                let down = message == WM_LBUTTONDOWN;
                let clicked = {
                    let mut state = shared.borrow_mut();
                    let was_down = std::mem::replace(&mut state.look.pressed, down);
                    let ring = state.look.hovered.and_then(|i| state.look.rings.get(i));
                    ring.filter(|_| was_down && !down).map(|r| r.id.clone())
                };
                redraw(hwnd, &shared);
                if let Some(id) = clicked {
                    on_event(Event::Clicked(id));
                }
                Some(LRESULT(0))
            }
            WM_MOUSEACTIVATE => Some(LRESULT(MA_NOACTIVATE as isize)),
            _ => None,
        };
        Ok(Rings { panel: Panel::new("TokenPulse rings", Box::new(handler))?, state })
    }

    pub fn hwnd(&self) -> HWND {
        self.panel.hwnd()
    }

    pub fn set_rings(&self, rings: Vec<Ring>) {
        let all: Vec<&str> = rings.iter().map(|r| r.label.as_str()).collect();
        self.panel.set_title(&format!("TokenPulse rings. {}", all.join(". ")));
        let mut state = self.state.borrow_mut();
        if state.look.rings.len() != rings.len() {
            state.look.hovered = None;
        }
        state.look.rings = rings;
    }

    pub fn set_colors(&self, dark: bool, accent: bool) {
        let mut state = self.state.borrow_mut();
        (state.look.dark, state.look.accent) = (dark, accent);
    }

    /// Takes over the kind of taskbar, and returns the length the rings need
    /// with and without names, in logical pixels.
    pub fn lengths(&self, vertical: bool, small: bool, factor: f64) -> (f64, f64) {
        let mut state = self.state.borrow_mut();
        let look = &mut state.look;
        (look.vertical, look.small, look.factor) = (vertical, small, factor as f32);
        let end = |cells: Vec<(f32, f32)>| cells.last().map_or(0.0, |c| c.1 as f64);
        (end(look.cells(true)), end(look.cells(false)))
    }

    /// Draws the rings if they changed. `size` is in physical pixels.
    pub fn show(&self, names: bool, size: (i32, i32)) {
        {
            let mut state = self.state.borrow_mut();
            (state.look.names, state.look.size) = (names, size);
        }
        redraw(self.hwnd(), &self.state);
    }
}

/// Asks for WM_MOUSELEAVE when the pointer leaves the window.
pub fn tell_when_left(hwnd: HWND) {
    let mut leave = TRACKMOUSEEVENT {
        cbSize: size_of::<TRACKMOUSEEVENT>() as u32,
        dwFlags: TME_LEAVE,
        hwndTrack: hwnd,
        dwHoverTime: 0,
    };
    let _ = unsafe { TrackMouseEvent(&mut leave) };
}

/// Finds the ring under the pointer and tells when it is another one.
fn point_at(hwnd: HWND, state: &RefCell<State>, pointer: Option<(f32, f32)>, on_event: fn(Event)) {
    let event = {
        let mut state = state.borrow_mut();
        let State { look, cells, .. } = &mut *state;
        let hovered = pointer.and_then(|(x, y)| {
            let along = if look.vertical { y } else { x } / look.factor.max(0.1);
            cells.iter().position(|c| along >= c.0 && along < c.1)
        });
        if hovered == look.hovered {
            return;
        }
        look.hovered = hovered;
        look.pressed &= hovered.is_some();
        let entered = hovered.and_then(|i| Some((look.rings.get(i)?.id.clone(), cells[i])));
        entered.map_or(Event::Left, |(id, c)| Event::Entered(id, ((c.0 + c.1) / 2.0) as f64))
    };
    redraw(hwnd, state);
    on_event(event);
}

fn redraw(hwnd: HWND, state: &RefCell<State>) {
    let mut state = state.borrow_mut();
    if state.look.factor <= 0.0 || state.drawn.as_ref() == Some(&state.look) {
        return;
    }
    state.cells = state.look.cells(state.look.names);
    let (look, cells) = (&state.look, &state.cells);
    draw(hwnd, look.size, |canvas| {
        if let Some(fonts) = Fonts::new(look.factor) {
            for (i, (ring, cell)) in look.rings.iter().zip(cells).enumerate() {
                paint_ring(canvas, look, &fonts, ring, *cell, look.hovered == Some(i));
            }
        }
    });
    state.drawn = Some(state.look.clone());
}

fn paint_ring(canvas: &Canvas, look: &Look, fonts: &Fonts, ring: &Ring, (from, to): (f32, f32), hovered: bool) {
    let k = look.factor;
    let (from, length) = (from * k, (to - from) * k);
    let (width, height) = (look.size.0 as f32, look.size.1 as f32);
    // The area of this ring, with a little room to the edges of the taskbar.
    let (left, top, width, height) = if look.vertical {
        (3.0 * k, from, width - 6.0 * k, length)
    } else {
        let edge = if look.small { 1.0 } else { 4.0 } * k;
        (from, edge, length, height - 2.0 * edge)
    };
    let highlight = match (hovered, look.pressed) {
        (true, true) => 0.05,
        (true, false) => 0.09,
        // Completely empty pixels let the pointer through to the taskbar.
        _ => 0.005,
    };
    canvas.round_rect((left, top, width, height), 5.0 * k, fade(look.text(), highlight), None);

    let (size, line) = (look.ring().0 * k, look.ring().1 * k);
    let with_name = look.names && !look.vertical;
    let x = (left + if with_name { 6.0 * k } else { (width - size) / 2.0 }).round();
    let y = (top + (height - size) / 2.0).round();
    let opacity = if ring.stale { 0.55 } else { 1.0 };
    canvas.arc((x, y), size, line, 1.0, fade(look.text(), 0.18 * opacity));
    if ring.used > 0.0 {
        canvas.arc((x, y), size, line, ring.used, fade(look.ink(ring.tone), opacity));
    }
    let text = fade(look.text(), opacity);
    if look.small {
        if let Some(font) = Font::new(8.0 * k, true) {
            canvas.text(&ring.value, &font, text, (x, y, size, size), Align::Center);
        }
    } else {
        canvas.text(&ring.value, &fonts.value, text, (x, y, size, size), Align::Center);
    }
    if !with_name {
        return;
    }

    let names = x + size + NAME_GAP * k;
    let room = left + width - names;
    let (name, sub) = (look.text(), fade(look.text(), 0.72));
    if look.small {
        canvas.text(&ring.name, &fonts.name, name, (names, top, room, height), Align::Left);
        let after = names + fonts.name.width(&ring.name) + 6.0 * k;
        canvas.text(&ring.sub, &fonts.sub, sub, (after, top, room, height), Align::Left);
    } else {
        let (row, middle) = (15.0 * k, top + height / 2.0);
        canvas.text(&ring.name, &fonts.name, name, (names, middle - row, room, row), Align::Left);
        canvas.text(&ring.sub, &fonts.sub, sub, (names, middle, room, row), Align::Left);
    }
}

// ---------------------------------------------------------------------------
// The box with every limit
// ---------------------------------------------------------------------------

pub struct Hint(Panel);

/// Text size, line height, and the space to the edges, in logical pixels.
const HINT_TEXT: f32 = 12.0;
const HINT_LINE: f32 = 20.0;
const HINT_EDGE: (f32, f32) = (12.0, 9.0);
const HINT_COLUMNS: f32 = 18.0;

impl Hint {
    pub fn new() -> windows::core::Result<Hint> {
        let ignore_clicks = |_: HWND, message: u32, _: WPARAM, _: LPARAM| {
            (message == WM_MOUSEACTIVATE).then_some(LRESULT(MA_NOACTIVATE as isize))
        };
        Ok(Hint(Panel::new("TokenPulse details", Box::new(ignore_clicks))?))
    }

    pub fn hwnd(&self) -> HWND {
        self.0.hwnd()
    }

    /// Draws the limits and returns the size of the box in logical pixels.
    pub fn draw(&self, name: &str, lines: &[Fact], dark: bool, factor: f64) -> Option<(f64, f64)> {
        let k = factor as f32;
        let (bold, plain) = (Font::new(HINT_TEXT * k, true)?, Font::new(HINT_TEXT * k, false)?);
        let widest = lines
            .iter()
            .map(|l| plain.width(&l.label) + HINT_COLUMNS * k + plain.width(&l.value))
            .fold(bold.width(name), f32::max);
        let (width, height) =
            ((widest / k).ceil() + 2.0 * HINT_EDGE.0 + 2.0, HINT_LINE * (lines.len() + 1) as f32 + 2.0 * HINT_EDGE.1);
        let size = ((width * k).ceil(), (height * k).ceil());

        let spoken: Vec<String> = lines.iter().map(|l| format!("{}: {}", l.label, l.value)).collect();
        self.0.set_title(&format!("{name}. {}", spoken.join(". ")));
        let (back, border, text, muted) = if dark {
            (0xff2d_2d34, 0xff45_454f, 0xfff2_f2f5, 0xffb8_b8c2)
        } else {
            (0xffff_ffff, 0xffd6_d6de, 0xff1b_1b20, 0xff55_555f)
        };
        let colors = Look { dark, ..Default::default() };
        draw(self.hwnd(), (size.0 as i32, size.1 as i32), |canvas| {
            canvas.round_rect((0.0, 0.0, size.0, size.1), 8.0 * k, back, Some(border));
            let (left, room, line) = (HINT_EDGE.0 * k, size.0 - 2.0 * HINT_EDGE.0 * k, HINT_LINE * k);
            canvas.text(name, &bold, text, (left, HINT_EDGE.1 * k, room, line), Align::Left);
            for (i, fact) in lines.iter().enumerate() {
                let area = (left, HINT_EDGE.1 * k + line * (i + 1) as f32, room, line);
                let value = match fact.tone {
                    Tone::Warn | Tone::Danger => colors.ink(fact.tone),
                    _ => text,
                };
                canvas.text(&fact.label, &plain, muted, area, Align::Left);
                canvas.text(&fact.value, &plain, value, area, Align::Right);
            }
        });
        Some((width as f64, height as f64))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn look(names: &[&str]) -> Look {
        let ring = |name: &&str| Ring { name: name.to_string(), sub: "61% left".into(), ..Default::default() };
        Look { rings: names.iter().map(ring).collect(), factor: 1.0, ..Default::default() }
    }

    #[test]
    fn rings_stand_next_to_each_other() {
        let mut look = look(&["Claude", "Codex"]);
        assert_eq!(look.cells(false), [(0.0, 42.0), (44.0, 86.0)]);
        look.small = true;
        assert_eq!(look.cells(false), [(0.0, 34.0), (36.0, 70.0)]);
    }

    #[test]
    fn names_make_the_rings_longer() {
        let cells = look(&["Codex", "A provider with a long name"]).cells(true);
        let length = |c: (f32, f32)| c.1 - c.0;
        assert!(length(cells[0]) > 80.0, "{cells:?}");
        assert!(length(cells[1]) > length(cells[0]) + 40.0, "{cells:?}");
        assert_eq!(cells[1].0, cells[0].1 + GAP);
    }
}
