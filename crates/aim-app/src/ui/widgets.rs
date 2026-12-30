//! Building blocks of the pages.

use super::input::{Kind, Moment, TextField};
use super::settings::Change;
use super::theme::{icon_font, u, Theme};
use super::types::*;
use super::with_ui;
use crate::charts::Step;
use gpui::{
    anchored, canvas, deferred, div, fill, point, prelude::*, px, relative, size, AnyElement, App, Bounds, ClickEvent,
    CursorStyle, Div, ElementId, Entity, FocusHandle, FontWeight, HitboxBehavior, KeyDownEvent, MouseButton,
    MouseDownEvent, MouseMoveEvent, MouseUpEvent, PathBuilder, Pixels, Role, ScrollHandle, SharedString, Stateful,
    Toggled, Window,
};
use std::rc::Rc;

pub const MEDIUM: FontWeight = FontWeight::MEDIUM;
pub const STRONG: FontWeight = FontWeight::SEMIBOLD;

// ---------------------------------------------------------------------------
// Layout and text
// ---------------------------------------------------------------------------

pub fn column(gap: f32) -> Div {
    div().flex().flex_col().gap(u(gap))
}

pub fn line(gap: f32) -> Div {
    div().flex().items_center().gap(u(gap))
}

/// Side by side, and all as high as the highest.
pub fn beside(gap: f32) -> Div {
    div().flex().gap(u(gap))
}

/// Takes the room that is left, in relation to the others next to it. Without
/// a minimum of 0, long text would make it wider than its share.
pub fn share(weight: f32) -> Div {
    div().flex().flex_col().flex_grow(weight).flex_shrink(1.0).flex_basis(px(0.)).min_w_0()
}

pub fn small(t: &Theme, text: impl Into<SharedString>) -> Div {
    div().text_size(u(12.)).line_height(u(17.)).text_color(t.subtle).child(text.into())
}

pub fn icon(symbol: impl Into<SharedString>, size: f32) -> Div {
    div().flex_none().font_family(icon_font()).text_size(u(size)).line_height(u(size + 2.)).child(symbol.into())
}

pub fn card(t: &Theme) -> Div {
    column(12.).min_w_0().p(u(16.)).rounded(u(8.)).bg(t.raised)
}

/// Title of a card, with an explanation if there is one.
pub fn heading(t: &Theme, title: impl Into<SharedString>, note: impl Into<SharedString>) -> Div {
    let (title, note): (SharedString, SharedString) = (title.into(), note.into());
    column(2.)
        .min_w_0()
        .child(
            div()
                .id(SharedString::from(format!("h2 {title}")))
                .role(Role::Heading)
                .aria_level(2)
                .aria_label(title.clone())
                .text_size(u(14.))
                .line_height(u(20.))
                .font_weight(STRONG)
                .child(title),
        )
        .when(!note.is_empty(), |d| d.child(small(t, note)))
}

/// The same with something at the right end.
pub fn heading_with(t: &Theme, title: impl Into<SharedString>, note: impl Into<SharedString>, end: impl IntoElement) -> Div {
    div()
        .flex()
        .items_center()
        .justify_between()
        .gap(u(16.))
        .child(heading(t, title, note).flex_1())
        .child(div().flex_none().child(end))
}

/// Said in place of something that has no data yet: one muted line.
pub fn empty(t: &Theme, title: &str, note: &str) -> Div {
    let text = if note.is_empty() { title.to_string() } else { format!("{title}. {note}") };
    div().py(u(14.)).text_size(u(12.)).line_height(u(17.)).text_color(t.subtle).child(text)
}

pub fn badge(t: &Theme, tag: &Tag) -> Div {
    let color = t.tone(tag.tone);
    div()
        .flex_none()
        .max_w_full()
        .truncate()
        .px(u(7.))
        .rounded(u(4.))
        .bg(if tag.tone == Tone::Neutral { t.track } else { color.opacity(0.14) })
        .text_size(u(11.))
        .line_height(u(18.))
        .font_weight(MEDIUM)
        .text_color(color)
        .child(tag.text.clone())
}

pub fn banner(t: &Theme, tag: &Tag, button: Option<AnyElement>) -> Stateful<Div> {
    let tone = if tag.tone == Tone::Neutral { Tone::Info } else { tag.tone };
    let color = t.tone(tone);
    line(12.)
        .id(SharedString::from(format!("banner {}", tag.text)))
        .role(if tone == Tone::Danger { Role::Alert } else { Role::Status })
        .aria_label(tag.text.clone())
        .px(u(14.))
        .py(u(9.))
        .rounded(u(8.))
        .border_1()
        .border_color(color.opacity(0.4))
        .bg(color.opacity(0.1))
        .text_size(u(13.))
        .line_height(u(18.))
        .child(div().flex_1().min_w_0().child(tag.text.clone()))
        .children(button)
}

// ---------------------------------------------------------------------------
// Buttons and switches
// ---------------------------------------------------------------------------

#[derive(Clone, Copy, PartialEq, Eq, Default)]
enum Look {
    #[default]
    Plain,
    Primary,
    Ghost,
}

#[derive(Default)]
pub struct Button {
    id: SharedString,
    text: SharedString,
    icon: SharedString,
    hint: SharedString,
    look: Look,
    small: bool,
    off: bool,
}

pub fn button(id: impl Into<SharedString>, text: impl Into<SharedString>) -> Button {
    let text = text.into();
    Button { id: id.into(), hint: text.clone(), text, ..Default::default() }
}

impl Button {
    pub fn primary(mut self) -> Self {
        self.look = Look::Primary;
        self
    }

    pub fn ghost(mut self) -> Self {
        self.look = Look::Ghost;
        self
    }

    pub fn small(mut self) -> Self {
        self.small = true;
        self
    }

    pub fn icon(mut self, icon: &'static str) -> Self {
        self.icon = icon.into();
        self
    }

    /// Read by screen readers instead of the text.
    pub fn hint(mut self, hint: impl Into<SharedString>) -> Self {
        self.hint = hint.into();
        self
    }

    pub fn enabled(mut self, on: bool) -> Self {
        self.off = !on;
        self
    }

    pub fn on(self, t: &Theme, click: impl Fn(&mut Window, &mut App) + 'static) -> AnyElement {
        let (back, over, border, ink) = match self.look {
            Look::Primary => (t.accent, t.accent.opacity(0.88), t.accent, t.on_accent),
            Look::Plain => (t.content, t.raised, t.line, t.ink),
            Look::Ghost => (t.content.opacity(0.0), t.hover(), t.content.opacity(0.0), t.ink),
        };
        let (high, side, text) = if self.small { (26., 9., 12.) } else { (32., 13., 13.) };
        let ring = if self.look == Look::Primary { t.ink } else { t.accent };
        line(7.)
            .id(ElementId::from(self.id))
            .role(Role::Button)
            .aria_label(self.hint)
            .flex_none()
            .justify_center()
            .h(u(high))
            .px(u(if self.text.is_empty() { 8. } else { side }))
            .rounded(u(6.))
            .border_1()
            .border_color(border)
            .bg(back)
            .text_size(u(text))
            .text_color(ink)
            .whitespace_nowrap()
            .when(!self.icon.is_empty(), |d| d.child(icon(self.icon.clone(), 12.)))
            .when(!self.text.is_empty(), |d| d.child(self.text.clone()))
            .map(|d| {
                if self.off {
                    return d.opacity(0.5).cursor(CursorStyle::Arrow);
                }
                d.focusable()
                    .tab_stop(true)
                    .cursor_pointer()
                    .hover(|s| s.bg(over))
                    .focus_visible(|s| s.border_color(ring))
                    .on_click(move |_, window, cx| click(window, cx))
            })
            .into_any_element()
    }
}

/// Buttons of which one is chosen.
pub fn segments(
    t: &Theme,
    id: &'static str,
    names: &[&'static str],
    chosen: usize,
    choose: impl Fn(usize, &mut App) + 'static,
) -> Stateful<Div> {
    let choose = Rc::new(choose);
    div().id(id).role(Role::TabList).flex().flex_wrap().p(u(2.)).gap(u(2.)).rounded(u(7.)).bg(t.track).children(
        names.iter().enumerate().map(|(i, name)| {
            let (on, choose) = (i == chosen, choose.clone());
            div()
                .id(("segment", i))
                .role(Role::Tab)
                .aria_label(*name)
                .aria_selected(on)
                .focusable()
                .tab_stop(true)
                .px(u(12.))
                .py(u(4.))
                .rounded(u(5.))
                .border_1()
                .border_color(t.track.opacity(0.0))
                .cursor_pointer()
                .text_size(u(13.))
                .line_height(u(18.))
                .text_color(if on { t.ink } else { t.muted })
                .when(on, |d| d.bg(t.content).font_weight(STRONG))
                .when(!on, |d| d.hover(|s| s.text_color(t.ink)))
                .focus_visible(|s| s.border_color(t.accent))
                .on_click(move |_, _, cx| choose(i, cx))
                .child(*name)
        }),
    )
}

pub fn switch(t: &Theme, id: &str, label: &str, on: bool, change: impl Fn(bool, &mut App) + 'static) -> Stateful<Div> {
    let off = t.ink.opacity(0.38);
    div()
        .id(SharedString::from(format!("switch {id}")))
        .role(Role::Switch)
        .aria_label(label.to_string())
        .aria_toggled(if on { Toggled::True } else { Toggled::False })
        .focusable()
        .tab_stop(true)
        .flex()
        .flex_none()
        .items_center()
        .when(on, |d| d.justify_end())
        .w(u(38.))
        .h(u(20.))
        .px(u(3.))
        .rounded_full()
        .border_1()
        .border_color(if on { t.accent } else { off })
        .bg(if on { t.accent } else { t.content })
        .cursor_pointer()
        .focus_visible(|s| s.border_color(t.ink))
        .on_click(move |_, _, cx| change(!on, cx))
        .child(div().size(u(12.)).rounded_full().bg(if on { t.on_accent } else { off }))
}

// ---------------------------------------------------------------------------
// Fields
// ---------------------------------------------------------------------------

/// A text field that keeps its state as long as it is on the screen.
#[derive(IntoElement)]
pub struct Field {
    pub id: SharedString,
    pub kind: Kind,
    /// 0 takes all the room there is.
    pub width: f32,
    /// The stored text. The field takes it over when it changes.
    pub stored: SharedString,
    pub on_event: Rc<dyn Fn(Moment, &str, &mut App)>,
}

/// The field with this id. Only for use while something is drawn.
fn field(
    window: &mut Window,
    cx: &mut App,
    id: SharedString,
    kind: Kind,
    stored: &str,
    on_event: Rc<dyn Fn(Moment, &str, &mut App)>,
) -> Entity<TextField> {
    let text = stored.to_string();
    window.use_keyed_state(id, cx, move |window, cx| {
        TextField::new(kind, &text, move |moment, text, _, cx| on_event(moment, text, cx), window, cx)
    })
}

impl RenderOnce for Field {
    fn render(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        let entity = field(window, cx, self.id.clone(), self.kind, &self.stored, self.on_event);
        entity.update(cx, |field, cx| field.follow(&self.stored, window, cx));
        let place = div().id(self.id).flex_none().h(u(32.)).child(entity);
        if self.width > 0. {
            place.w(u(self.width))
        } else {
            place.w_full()
        }
    }
}

/// Search box. Its text is kept by the field alone.
#[derive(IntoElement)]
pub struct Search {
    pub label: &'static str,
    pub width: f32,
    pub on_edit: fn(&str, &mut App),
}

impl RenderOnce for Search {
    fn render(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        let kind = Kind { label: self.label.into(), placeholder: self.label.into(), search: true, ..Default::default() };
        let on_edit = self.on_edit;
        let listener = move |moment, text: &str, cx: &mut App| {
            if moment == Moment::Edited {
                on_edit(text, cx);
            }
        };
        let entity = field(window, cx, self.label.into(), kind, "", Rc::new(listener));
        div().id(self.label).flex_none().w(u(self.width)).h(u(32.)).child(entity)
    }
}

/// The nearest allowed number, or none when the text is not a number.
fn number_in(text: &str, minimum: i32, maximum: i32) -> Option<i32> {
    text.trim().parse::<i64>().ok().map(|v| v.clamp(minimum as i64, maximum as i64) as i32)
}

/// Number with buttons to raise and lower it.
#[derive(IntoElement)]
pub struct Number {
    pub id: SharedString,
    pub label: SharedString,
    pub value: i32,
    pub range: (i32, i32),
    pub step: i32,
    pub change: Rc<dyn Fn(i32, &mut App)>,
}

impl RenderOnce for Number {
    fn render(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        let t = Theme::of(cx);
        let ((minimum, maximum), step) = (self.range, self.step.max(1));
        // The listener lives as long as the field, so it asks for the value of
        // the moment instead of keeping the one of now.
        let current = window.use_keyed_state(SharedString::from(format!("{} value", self.id)), cx, |_, _| self.value);
        current.update(cx, |value, _| *value = self.value);
        let set = {
            let (current, change) = (current.clone(), self.change.clone());
            Rc::new(move |value: i32, cx: &mut App| {
                let value = value.clamp(minimum, maximum);
                if current.update(cx, |now, _| std::mem::replace(now, value)) != value {
                    change(value, cx);
                }
            })
        };
        let listener = {
            let (set, current) = (set.clone(), current.clone());
            move |moment, text: &str, cx: &mut App| match moment {
                Moment::Edited => {}
                Moment::Done => {
                    if let Some(value) = number_in(text, minimum, maximum) {
                        set(value, cx);
                    }
                }
                Moment::Step(way) => {
                    let from = number_in(text, minimum, maximum).unwrap_or(*current.read(cx));
                    set(from + way * step, cx);
                }
            }
        };
        let kind = Kind { label: self.label.clone(), number: true, ..Default::default() };
        let text = self.value.to_string();
        let entity = field(window, cx, self.id.clone(), kind, &text, Rc::new(listener));
        // A value that was just stored is shown also while the field is in use.
        let shown = window.use_keyed_state(SharedString::from(format!("{} shown", self.id)), cx, |_, _| self.value);
        let stored = shown.update(cx, |shown, _| std::mem::replace(shown, self.value) != self.value);
        entity.update(cx, |field, cx| if stored { field.set_text(&text, cx) } else { field.follow(&text, window, cx) });

        let by = |way: i32, symbol: &'static str, what: &str| {
            let set = set.clone();
            let value = self.value;
            let possible = if way > 0 { value < maximum } else { value > minimum };
            button(symbol, "").icon(symbol).hint(format!("{what} {}", self.label)).enabled(possible).on(&t, move |_, cx| {
                set(value + way * step, cx)
            })
        };
        line(4.)
            .id(self.id.clone())
            .flex_none()
            .child(by(-1, "\u{e949}", "Lower"))
            .child(div().w(u(64.)).h(u(32.)).child(entity))
            .child(by(1, "\u{e948}", "Raise"))
    }
}

struct Menu {
    open: bool,
    /// The entry the arrow keys are on.
    at: usize,
    focus: FocusHandle,
}

/// A list of which one entry is chosen.
#[derive(IntoElement)]
pub struct Select {
    pub id: SharedString,
    pub label: SharedString,
    pub options: Vec<String>,
    pub index: usize,
    pub width: f32,
    pub choose: Rc<dyn Fn(usize, &mut App)>,
}

impl RenderOnce for Select {
    fn render(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        let t = Theme::of(cx);
        let state = window
            .use_keyed_state(self.id.clone(), cx, |_, cx| Menu { open: false, at: 0, focus: cx.focus_handle().tab_stop(true) });
        let focus = state.read(cx).focus.clone();
        // The list closes when the user goes somewhere else with the Tab key.
        if !focus.is_focused(window) {
            state.update(cx, |menu, _| menu.open = false);
        }
        let (open, at) = (state.read(cx).open, state.read(cx).at);
        let count = self.options.len();
        let index = self.index.min(count.saturating_sub(1));
        let set = {
            let state = state.clone();
            Rc::new(move |open: bool, at: usize, cx: &mut App| {
                state.update(cx, |menu, cx| {
                    (menu.open, menu.at) = (open, at);
                    cx.notify();
                })
            })
        };

        let on_click = {
            let (set, choose) = (set.clone(), self.choose.clone());
            move |event: &ClickEvent, _: &mut Window, cx: &mut App| {
                if open && matches!(event, ClickEvent::Keyboard(_)) {
                    choose(at, cx);
                }
                set(!open, index, cx);
            }
        };
        let on_key = {
            let (set, choose) = (set.clone(), self.choose.clone());
            move |event: &KeyDownEvent, _: &mut Window, cx: &mut App| {
                let from = if open { at } else { index };
                let to = match event.keystroke.key.as_str() {
                    "down" => (from + 1).min(count.saturating_sub(1)),
                    "up" => from.saturating_sub(1),
                    "home" => 0,
                    "end" => count.saturating_sub(1),
                    "escape" if open => {
                        cx.stop_propagation();
                        return set(false, index, cx);
                    }
                    _ => return,
                };
                cx.stop_propagation();
                if open {
                    set(true, to, cx);
                } else if to != index {
                    choose(to, cx);
                }
            }
        };
        let shown = self.options.get(index).cloned().unwrap_or_default();
        let closed = line(8.)
            .id("closed")
            .role(Role::ComboBox)
            .aria_label(self.label)
            .aria_value(if open { self.options.get(at).cloned().unwrap_or_default() } else { shown.clone() })
            .aria_expanded(open)
            .track_focus(&focus)
            .size_full()
            .px(u(10.))
            .rounded(u(6.))
            .border_1()
            .border_color(if open { t.accent } else { t.line })
            .bg(t.content)
            .text_size(u(13.))
            .cursor_pointer()
            .hover(|s| s.bg(t.hover()))
            .focus_visible(|s| s.border_color(t.accent))
            .on_click(on_click)
            .on_key_down(on_key)
            .child(div().flex_1().min_w_0().truncate().child(shown))
            .child(icon("\u{e70d}", 10.).text_color(t.subtle));

        let menu = open.then(|| {
            let close = {
                let set = set.clone();
                move |cx: &mut App| set(false, index, cx)
            };
            let everything = window.viewport_size();
            let behind = anchored()
                .position(point(px(0.), px(0.)))
                .child(div().id("behind").occlude().w(everything.width).h(everything.height).on_mouse_down(
                    MouseButton::Left,
                    move |_, _, cx| close(cx),
                ));
            let entries = self.options.iter().enumerate().map(|(i, option)| {
                let (set, choose) = (set.clone(), self.choose.clone());
                div()
                    .id(("option", i))
                    .role(Role::ListBoxOption)
                    .aria_label(option.clone())
                    .aria_selected(i == index)
                    .px(u(10.))
                    .py(u(5.))
                    .rounded(u(5.))
                    .cursor_pointer()
                    .truncate()
                    .when(i == at, |d| d.bg(t.hover()))
                    .when(i == index, |d| d.text_color(t.accent).font_weight(MEDIUM))
                    .hover(|s| s.bg(t.hover()))
                    .on_click(move |_, _, cx| {
                        set(false, i, cx);
                        choose(i, cx);
                    })
                    .child(option.clone())
            });
            let list = column(1.)
                .id("list")
                .role(Role::ListBox)
                .occlude()
                .min_w(u(self.width))
                .max_h(u(340.))
                .overflow_y_scroll()
                .p(u(4.))
                .rounded(u(8.))
                .border_1()
                .border_color(t.line)
                .bg(t.content)
                .shadow_lg()
                .text_size(u(13.))
                .line_height(u(18.))
                .text_color(t.ink)
                .children(entries);
            let below = div().absolute().top(u(35.)).left_0().child(
                deferred(anchored().snap_to_window_with_margin(px(8.)).child(list)).with_priority(2),
            );
            (deferred(behind).with_priority(1), below)
        });
        let (behind, below) = menu.unzip();
        div()
            .id(self.id)
            .relative()
            .flex_none()
            .w(u(self.width))
            .h(u(32.))
            .child(closed)
            .children(behind)
            .children(below)
    }
}

/// One setting with its control at the right end.
pub fn setting(t: &Theme, row: &SettingRow, first: bool) -> Stateful<Div> {
    let id: SharedString = row.id.clone().into();
    let tell = {
        let id = row.id.clone();
        move |change: Change, cx: &mut App| {
            let id = id.clone();
            with_ui(cx, move |ui, cx| ui.on_change(&id, change, cx));
        }
    };
    let control = match row.kind {
        RowKind::Toggle => {
            switch(t, &row.id, &row.label, row.on, move |on, cx| tell(Change::On(on), cx)).into_any_element()
        }
        RowKind::Number => Number {
            id: format!("number {id}").into(),
            label: row.label.clone().into(),
            value: row.value,
            range: (row.minimum, row.maximum),
            step: row.step,
            change: Rc::new(move |value, cx| tell(Change::Value(value), cx)),
        }
        .into_any_element(),
        RowKind::Text => Field {
            id: format!("text {id}").into(),
            kind: Kind {
                label: row.label.clone().into(),
                placeholder: row.placeholder.clone().into(),
                ..Default::default()
            },
            width: 250.,
            stored: row.text.clone().into(),
            on_event: Rc::new(move |moment, text, cx| {
                if moment == Moment::Done {
                    tell(Change::Text(text.into()), cx);
                }
            }),
        }
        .into_any_element(),
        RowKind::Choice => Select {
            id: format!("choice {id}").into(),
            label: row.label.clone().into(),
            options: row.options.clone(),
            index: row.index,
            width: 250.,
            choose: Rc::new(move |index, cx| tell(Change::Choice(index), cx)),
        }
        .into_any_element(),
    };
    let remove = row.removable.then(|| {
        let id = row.id.clone();
        button("remove", "Remove").small().ghost().hint(format!("Remove {}", row.label)).on(t, move |_, cx| {
            let id = id.clone();
            with_ui(cx, move |ui, cx| ui.remove_alert(&id, cx));
        })
    });
    line(16.)
        .id(id)
        .py(u(9.))
        .when(!first, |d| d.border_t_1().border_color(t.line))
        .child(
            column(1.)
                .flex_1()
                .min_w_0()
                .child(div().text_size(u(13.)).line_height(u(18.)).font_weight(MEDIUM).child(row.label.clone()))
                .when(!row.description.is_empty(), |d| d.child(small(t, row.description.clone()))),
        )
        .children(remove)
        .child(control)
        .when(!row.suffix.is_empty(), |d| d.child(small(t, row.suffix.clone())))
}

pub fn settings(t: &Theme, rows: &[SettingRow]) -> Div {
    div().flex().flex_col().children(rows.iter().enumerate().map(|(i, row)| setting(t, row, i == 0)))
}

/// Shows how far a page is scrolled, and moves it. GPUI has none of its own.
#[derive(IntoElement)]
pub struct Scrollbar(pub ScrollHandle);

impl RenderOnce for Scrollbar {
    fn render(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        let t = Theme::of(cx);
        // Where on the thumb the pointer holds it.
        let held = window.use_keyed_state("scrollbar", cx, |_, _| None::<Pixels>);
        let handle = self.0;
        canvas(
            |bounds, window, _| window.insert_hitbox(bounds, HitboxBehavior::Normal),
            move |bounds, hitbox, window, cx| {
                let hidden = handle.max_offset().y;
                if hidden <= px(0.) {
                    return;
                }
                let seen = bounds.size.height;
                let high = (seen * (seen / (seen + hidden))).max(px(32.));
                let way = (seen - high).max(px(1.));
                let top = bounds.top() + way * (-handle.offset().y / hidden);
                let thumb = Bounds::new(point(bounds.left() + px(3.), top), size(px(6.), high));
                let strength = if held.read(cx).is_some() { 0.5 } else { 0.25 };
                window.paint_quad(fill(thumb, t.ink.opacity(strength)).corner_radii(px(3.)));

                let scroll = move |handle: &ScrollHandle, y: Pixels| {
                    let share = ((y - bounds.top()) / way).clamp(0., 1.);
                    handle.set_offset(point(handle.offset().x, -hidden * share));
                };
                let (state, scrolled) = (held.clone(), handle.clone());
                window.on_mouse_event(move |event: &MouseDownEvent, phase, window, cx| {
                    if phase.bubble() && event.button == MouseButton::Left && hitbox.is_hovered(window) {
                        let y = event.position.y;
                        // Next to the thumb, its middle goes to the pointer.
                        let grip = if y >= top && y < top + high { y - top } else { high / 2. };
                        scroll(&scrolled, y - grip);
                        state.update(cx, |held, cx| {
                            *held = Some(grip);
                            cx.notify();
                        });
                        cx.stop_propagation();
                    }
                });
                let state = held.clone();
                window.on_mouse_event(move |event: &MouseMoveEvent, phase, window, cx| {
                    let grip = *state.read(cx);
                    let Some(grip) = grip.filter(|_| phase.capture()) else { return };
                    if event.pressed_button == Some(MouseButton::Left) {
                        scroll(&handle, event.position.y - grip);
                        window.refresh();
                    }
                });
                window.on_mouse_event(move |_: &MouseUpEvent, phase, _, cx| {
                    if phase.capture() && held.read(cx).is_some() {
                        held.update(cx, |held, cx| {
                            *held = None;
                            cx.notify();
                        });
                    }
                });
            },
        )
        .flex_none()
        .w(px(12.))
        .h_full()
    }
}

// ---------------------------------------------------------------------------
// Numbers and lists
// ---------------------------------------------------------------------------

pub fn tile(t: &Theme, tile: &Tile) -> Stateful<Div> {
    div()
        .id(SharedString::from(format!("tile {}", tile.label)))
        .role(Role::Group)
        .aria_label(format!("{}: {}. {}", tile.label, tile.value, tile.hint))
        .flex()
        .flex_col()
        .gap(u(2.))
        .min_w_0()
        .child(
            div().truncate().text_size(u(12.)).line_height(u(18.)).text_color(t.subtle).child(tile.label.clone()),
        )
        .child(
            div()
                .truncate()
                .text_size(u(16.))
                .line_height(u(22.))
                .font_weight(STRONG)
                .text_color(t.ink_of(tile.tone))
                .child(tile.value.clone()),
        )
        .when(!tile.hint.is_empty(), |d| d.child(div().text_size(u(11.)).line_height(u(15.)).text_color(t.subtle).truncate().child(tile.hint.clone())))
}

/// Cards of the same width, `columns` next to each other.
pub fn grid(columns: usize, children: impl IntoIterator<Item = impl IntoElement>) -> Div {
    div().grid().grid_cols(columns.max(1) as u16).gap(u(12.)).children(children)
}

/// The figures of a page, in one strip with hairline dividers.
pub fn tiles(t: &Theme, columns: usize, list: &[Tile]) -> Div {
    // A last row with few tiles would leave a hole.
    let columns = columns.max(1).min(list.len().max(1));
    let rows = list.chunks(columns).enumerate().map(|(r, row)| {
        beside(0.)
            .when(r > 0, |d| d.border_t_1().border_color(t.line))
            .children(row.iter().enumerate().map(|(i, one)| {
                share(1.)
                    .px(u(14.))
                    .py(u(10.))
                    .when(i > 0, |d| d.border_l_1().border_color(t.line))
                    .child(tile(t, one))
            }))
    });
    column(0.).rounded(u(8.)).border_1().border_color(t.line).bg(t.content).overflow_hidden().children(rows)
}

pub fn facts(t: &Theme, facts: &[Fact]) -> Div {
    column(7.).children(facts.iter().enumerate().map(|(i, fact)| {
        div()
            .id(("fact", i))
            .role(Role::ListItem)
            .aria_label(format!("{}: {}", fact.label, fact.value))
            .flex()
            .gap(u(20.))
            .text_size(u(13.))
            .line_height(u(18.))
            .child(div().flex_none().text_color(t.subtle).child(fact.label.clone()))
            .child(div().flex_1().min_w_0().text_right().text_color(t.ink_of(fact.tone)).child(fact.value.clone()))
    }))
}

/// Names with a value. `click` gets the key of the row.
pub fn items(t: &Theme, list: &[Item], click: Option<fn(&str, &mut App)>) -> Div {
    div().flex().flex_col().children(list.iter().enumerate().map(|(i, item)| {
        let key = item.key.clone();
        line(12.)
            .id(("item", i))
            .role(if click.is_some() { Role::Button } else { Role::ListItem })
            .aria_label(format!("{}, {}, {}, {}", item.title, item.sub, item.value, item.value_sub))
            .min_h(u(40.))
            .py(u(4.))
            .px(u(6.))
            .when(i > 0, |d| d.border_t_1().border_color(t.line))
            .when_some(click, |d, click| {
                d.focusable()
                    .tab_stop(true)
                    .cursor_pointer()
                    .hover(|s| s.bg(t.hover()))
                    .focus_visible(|s| s.bg(t.soft))
                    .on_click(move |_, _, cx| click(&key, cx))
            })
            .child(
                column(0.)
                    .flex_1()
                    .min_w_0()
                    .text_size(u(13.))
                    .line_height(u(18.))
                    .child(div().truncate().child(item.title.clone()))
                    .when(!item.sub.is_empty(), |d| d.child(small(t, item.sub.clone()).truncate())),
            )
            .child(
                column(0.)
                    .flex_none()
                    .text_right()
                    .text_size(u(13.))
                    .line_height(u(18.))
                    .child(div().font_weight(MEDIUM).child(item.value.clone()))
                    .when(!item.value_sub.is_empty(), |d| d.child(small(t, item.value_sub.clone()))),
            )
    }))
}

/// The colored part of a bar.
fn filled(t: &Theme, bar: &Bar) -> Div {
    div().h_full().min_w(u(3.)).w(relative(bar.share.clamp(0., 1.))).rounded(u(3.)).bg(t.hue(bar.hue))
}

/// Bars below their names, for a panel at the side.
pub fn narrow_bars(t: &Theme, list: &[Bar]) -> Div {
    column(10.).children(list.iter().enumerate().map(|(i, bar)| {
        let names = line(8.)
            .child(div().flex_1().min_w_0().truncate().text_color(t.muted).child(bar.name.clone()))
            .child(div().flex_none().font_weight(MEDIUM).child(bar.value.clone()));
        column(3.)
            .id(("bar", i))
            .role(Role::ListItem)
            .aria_label(format!("{}: {}", bar.name, bar.value))
            .text_size(u(12.))
            .child(names)
            .child(div().h(u(6.)).child(filled(t, bar)))
    }))
}

pub fn bars(t: &Theme, list: &[Bar]) -> Div {
    column(8.).children(list.iter().enumerate().map(|(i, bar)| {
        line(12.)
            .id(("bar", i))
            .role(Role::ListItem)
            .aria_label(format!("{}: {}", bar.name, bar.value))
            .text_size(u(12.))
            .child(div().flex_none().w(u(150.)).truncate().text_color(t.muted).child(bar.name.clone()))
            .child(div().flex_1().h(u(12.)).child(filled(t, bar)))
            .child(div().flex_none().w(u(64.)).text_right().font_weight(MEDIUM).child(bar.value.clone()))
    }))
}

// ---------------------------------------------------------------------------
// Limits
// ---------------------------------------------------------------------------

/// Used part of a limit.
fn meter(t: &Theme, used: f32, tone: Tone) -> Div {
    let color = if matches!(tone, Tone::Warn | Tone::Danger) { t.tone(tone) } else { t.accent };
    div()
        .h(u(6.))
        .w_full()
        .rounded_full()
        .bg(t.track)
        .when(used > 0., |d| d.child(div().h_full().min_w(u(6.)).w(relative((used / 100.).min(1.))).rounded_full().bg(color)))
}

/// The limits of all providers, one line each. Those without a number come last.
pub fn limit_rows(t: &Theme, blocks: &[QuotaBlock], room: f32) -> Div {
    let roomy = room >= 760.;
    let frame = |i: usize, block: &QuotaBlock, label: String| {
        let id = block.id.clone();
        line(18.)
            .id(("limit", i))
            .role(Role::Button)
            .aria_label(label)
            .focusable()
            .tab_stop(true)
            .cursor_pointer()
            .px(u(6.))
            .when(i > 0, |d| d.border_t_1().border_color(t.line))
            .hover(|s| s.bg(t.hover()))
            .focus_visible(|s| s.bg(t.soft))
            .on_click(move |_, _, cx| {
                let id = id.clone();
                with_ui(cx, move |ui, cx| ui.open_provider(&id, cx))
            })
    };
    let upper = |text: &str| {
        let mut letters = text.chars();
        letters.next().map(|first| first.to_uppercase().chain(letters).collect::<String>()).unwrap_or_default()
    };
    let name_of = |row: &QuotaRow| match row.model.as_str() {
        "" => row.label.clone(),
        model => format!("{}, {model}", row.label),
    };
    let known: Vec<_> =
        blocks.iter().flat_map(|b| b.rows.iter().filter(|r| r.used >= 0.).map(move |r| (b, r))).collect();
    let several = known.len() > 1;
    let mut lines: Vec<AnyElement> = Vec::new();
    for (block, row) in known {
        let name = name_of(row);
        let label = format!("{}, {name}: {}, {}, {}. {}", block.title, row.main, row.left, row.resets, row.run_out);
        let mark = if row.stale {
            Some(Tag { text: "Old".into(), tone: Tone::Warn })
        } else if row.tightest && several && roomy {
            Some(Tag { text: "Tightest".into(), tone: if row.tone == Tone::Ok { Tone::Info } else { row.tone } })
        } else {
            None
        };
        let ink = if matches!(row.tone, Tone::Warn | Tone::Danger) { t.tone(row.tone) } else { t.ink };
        let resets = if roomy || row.resets_in.is_empty() { row.resets.clone() } else { upper(&row.resets_in) };
        let who = column(0.)
            .flex_none()
            .w(u(if roomy { 230. } else { 150. }))
            .child(
                line(8.)
                    .child(div().min_w_0().truncate().line_height(u(18.)).font_weight(STRONG).child(name))
                    .children(mark.map(|mark| badge(t, &mark))),
            )
            .child(small(t, block.title.clone()).truncate());
        let used = column(0.)
            .flex_none()
            .w(u(70.))
            .text_right()
            .child(
                div()
                    .text_size(u(18.))
                    .line_height(u(22.))
                    .font_weight(STRONG)
                    .text_color(ink)
                    .child(row.main.trim_end_matches(" used").to_string()),
            )
            .child(small(t, row.left.clone()));
        let when = column(0.)
            .flex_none()
            .w(u(if roomy { 240. } else { 150. }))
            .text_right()
            .child(small(t, resets).truncate().text_color(t.muted))
            .when(!row.run_out.is_empty(), |d| {
                d.child(small(t, upper(&row.run_out)).truncate().text_color(t.tone(Tone::Warn)))
            });
        lines.push(
            frame(lines.len(), block, label)
                .min_h(u(54.))
                .child(who)
                .child(div().flex_1().min_w(u(50.)).child(meter(t, row.used, row.tone)))
                .child(used)
                .child(when)
                .into_any_element(),
        );
    }
    let mut silent: Vec<(&QuotaBlock, String, String)> = Vec::new();
    for block in blocks {
        if block.rows.is_empty() {
            let note = if block.note.is_empty() { "Not available" } else { &block.note };
            silent.push((block, block.title.clone(), note.to_string()));
        }
        for row in block.rows.iter().filter(|r| r.used < 0.) {
            let why = if row.detail.is_empty() { row.main.clone() } else { format!("{}. {}", row.main, row.detail) };
            silent.push((block, format!("{}, {}", block.title, name_of(row)), why));
        }
    }
    for (block, name, why) in silent {
        lines.push(
            frame(lines.len(), block, format!("{name}: {why}"))
                .min_h(u(32.))
                .child(
                    small(t, name).flex_none().w(u(if roomy { 300. } else { 220. })).truncate().text_color(t.muted),
                )
                .child(small(t, why).flex_1().min_w_0().truncate().text_right())
                .into_any_element(),
        );
    }
    div().flex().flex_col().children(lines)
}

/// One card for each limit of a provider, or one that says why there is none.
pub fn limits(t: &Theme, block: &QuotaBlock) -> Vec<AnyElement> {
    let frame = |i: usize, label: String| {
        card(t)
            .id(SharedString::from(format!("limit {} {i}", block.id)))
            .role(Role::Group)
            .aria_label(label)
            .gap(u(0.))
    };
    let owner = |text: String| {
        div().flex_1().min_w_0().truncate().text_size(u(12.)).line_height(u(18.)).text_color(t.muted).child(text)
    };
    if block.rows.is_empty() {
        let note = if block.note.is_empty() { "Not available" } else { &block.note };
        let one = frame(0, format!("{}: {note}", block.title))
            .gap(u(8.))
            .child(owner(block.title.clone()).font_weight(MEDIUM).text_color(t.ink))
            .child(small(t, note.to_string()));
        return vec![one.into_any_element()];
    }
    let one = |(i, row): (usize, &QuotaRow)| {
        let known = row.used >= 0.;
        let label = format!("{}, {} {}: {}, {}, {}", block.title, row.label, row.model, row.main, row.left, row.resets);
        let tag = row.stale.then(|| Tag { text: "Old".into(), tone: Tone::Warn });
        let ink = if matches!(row.tone, Tone::Warn | Tone::Danger) { t.tone(row.tone) } else { t.ink };
        let name = if row.model.is_empty() { row.label.clone() } else { format!("{} · {}", row.label, row.model) };
        let value = if known {
            line(8.)
                .items_baseline()
                .child(
                    div()
                        .text_size(u(28.))
                        .line_height(u(36.))
                        .font_weight(STRONG)
                        .text_color(ink)
                        .child(row.main.trim_end_matches(" used").to_string()),
                )
                .child(div().text_size(u(12.)).text_color(t.subtle).child(format!("used, {}", row.left)))
        } else {
            line(0.).h(u(36.)).text_size(u(14.)).text_color(t.subtle).child(row.main.clone())
        };
        let forecast = if row.run_out.is_empty() { t.subtle } else { t.tone(Tone::Warn) };
        let old = if row.stale {
            "This reading is older than your freshness limit. The provider has not reported since."
        } else {
            ""
        };
        let account = if i == 0 { block.account.as_str() } else { "" };
        let extra = [
            (row.resets.as_str(), t.muted),
            (row.forecast.as_str(), forecast),
            (row.detail.as_str(), t.subtle),
            (old, t.tone(Tone::Warn)),
            (if i == 0 { block.note.as_str() } else { "" }, t.subtle),
            (account, t.subtle),
        ];
        frame(i, label)
            .child(line(8.).child(owner(block.title.clone())).children(tag.map(|tag| badge(t, &tag))))
            .child(div().truncate().text_size(u(13.)).line_height(u(18.)).font_weight(STRONG).child(name))
            .child(value.mt(u(4.)))
            .child(meter(t, row.used, row.tone).mt(u(4.)).mb(u(8.)))
            .child(
                column(2.).children(
                    extra.into_iter().filter(|e| !e.0.is_empty()).map(|(text, color)| small(t, text.to_string()).text_color(color)),
                ),
            )
            .child(
                line(6.)
                    .mt(u(4.))
                    .child(div().flex_none().size(u(6.)).rounded_full().bg(t.tone(row.source_tone)))
                    .child(small(t, row.source.clone()).flex_1().min_w_0().truncate().text_size(u(11.))),
            )
            .into_any_element()
    };
    block.rows.iter().enumerate().map(one).collect()
}

// ---------------------------------------------------------------------------
// Charts
// ---------------------------------------------------------------------------

/// Lines or areas over time, with the values under the pointer.
#[derive(IntoElement)]
pub struct Plot {
    pub id: &'static str,
    pub chart: Chart,
}

fn path(steps: &[Step], bounds: Bounds<Pixels>, stroke: Option<f32>) -> Option<gpui::Path> {
    if steps.is_empty() {
        return None;
    }
    let mut path = stroke.map_or_else(PathBuilder::fill, |width| PathBuilder::stroke(px(width)));
    let at = |(x, y): (f64, f64)| {
        point(bounds.left() + bounds.size.width * x as f32, bounds.top() + bounds.size.height * y as f32)
    };
    for step in steps {
        match *step {
            Step::Move(to) => path.move_to(at(to)),
            Step::Line(to) => path.line_to(at(to)),
            Step::Curve(a, b, to) => path.cubic_bezier_to(at(to), at(a), at(b)),
            Step::Close => path.close(),
        }
    }
    path.build().ok()
}

impl RenderOnce for Plot {
    fn render(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        let t = Theme::of(cx);
        let chart = self.chart;
        let hovered = window.use_keyed_state(self.id, cx, |_, _| None::<usize>);
        let count = chart.points.len();
        let at = hovered.read(cx).filter(|i| *i < count);
        let bars = chart.bars;
        let share = |i: usize| match count {
            _ if bars => (i as f32 + 0.5) / count as f32,
            0 | 1 => 0.5,
            _ => i as f32 / (count - 1) as f32,
        };

        let drawn: Vec<_> = chart.series.iter().map(|s| (s.line.clone(), s.area.clone(), t.hue(s.hue))).collect();
        let lines = canvas(
            |bounds, window, _| window.insert_hitbox(bounds, HitboxBehavior::Normal),
            move |bounds, hitbox, window, _| {
                for (_, area, color) in &drawn {
                    if let Some(path) = path(area, bounds, None) {
                        window.paint_path(path, color.opacity(if bars { 0.9 } else { 0.22 }));
                    }
                }
                for (line, _, color) in &drawn {
                    if let Some(path) = path(line, bounds, Some(1.8)) {
                        window.paint_path(path, *color);
                    }
                }
                window.on_mouse_event(move |event: &MouseMoveEvent, phase, window, cx| {
                    if !phase.bubble() {
                        return;
                    }
                    let now = (hitbox.is_hovered(window) && count > 0).then(|| {
                        let share = (event.position.x - bounds.left()) / bounds.size.width.max(px(1.));
                        let place = if bars { (share * count as f32).floor() } else { (share * (count - 1) as f32).round() };
                        place.clamp(0., (count - 1) as f32) as usize
                    });
                    if *hovered.read(cx) != now {
                        hovered.update(cx, |hovered, cx| {
                            *hovered = now;
                            cx.notify();
                        });
                    }
                });
            },
        )
        .absolute()
        .size_full();

        let text = || div().text_size(u(11.)).line_height(u(14.)).text_color(t.subtle).whitespace_nowrap();
        let left = div().relative().flex_none().w(u(48.)).h_full().children(
            chart.y.iter().map(|tick| {
                text().absolute().right(u(8.)).top(relative(1. - tick.at)).mt(u(-7.)).child(tick.text.clone())
            }),
        );
        let raster = chart
            .y
            .iter()
            .map(|tick| div().absolute().left_0().right_0().top(relative(1. - tick.at)).h(px(1.)).bg(t.ink.opacity(0.08)));
        let moment = at.map(|i| {
            let mark = div().absolute().top_0().bottom_0();
            if bars {
                let slot = 1. / count as f32;
                mark.left(relative(i as f32 * slot)).w(relative(slot)).bg(t.hover())
            } else {
                mark.left(relative(share(i))).w(px(1.)).bg(t.ink.opacity(0.35))
            }
        });
        let values = at.map(|i| {
            let point = &chart.points[i];
            let place = div().absolute().top(u(4.));
            // On the side of the pointer with more room.
            let place = if share(i) < 0.5 {
                place.left(relative(share(i))).ml(u(12.))
            } else {
                place.right(relative(1. - share(i))).mr(u(12.))
            };
            place.child(
                column(3.)
                    .p(u(9.))
                    .rounded(u(8.))
                    .border_1()
                    .border_color(t.line)
                    .bg(t.content)
                    .shadow_md()
                    .text_size(u(12.))
                    .line_height(u(17.))
                    .whitespace_nowrap()
                    .child(div().font_weight(STRONG).child(point.title.clone()))
                    .children(point.lines.iter().map(|one| {
                        line(7.)
                            .child(div().flex_none().size(u(8.)).rounded(u(2.)).bg(t.hue(one.hue)))
                            .child(div().flex_1().text_color(t.muted).child(one.name.clone()))
                            .child(div().ml(u(10.)).font_weight(MEDIUM).child(one.value.clone()))
                    })),
            )
        });
        let below = div().relative().h(u(16.)).ml(u(48.)).mr(u(10.)).children(chart.x.iter().map(|tick| {
            let label = text().absolute().top(u(4.));
            match tick.at {
                at if at < 0.05 => label.left_0().child(tick.text.clone()),
                at if at > 0.95 => label.right_0().child(tick.text.clone()),
                at => label.left(relative(at)).w(u(90.)).ml(u(-45.)).text_center().child(tick.text.clone()),
            }
        }));
        let names = div().flex().flex_wrap().gap_x(u(14.)).gap_y(u(4.)).children(chart.series.iter().map(|s| {
            line(6.)
                .text_size(u(12.))
                .text_color(t.muted)
                .child(div().size(u(8.)).rounded_full().bg(t.hue(s.hue)))
                .child(s.name.clone())
        }));
        let spoken: Vec<String> = chart.points.last().map_or(Vec::new(), |point| {
            let values = point.lines.iter().map(|l| format!("{} {}", l.name, l.value));
            std::iter::once(format!("Chart. {}", point.title)).chain(values).collect()
        });
        column(8.)
            .id(self.id)
            .role(Role::Image)
            .aria_label(spoken.join(", "))
            .child(
                div()
                    .flex()
                    .h(u(170.))
                    .mt(u(6.))
                    .mr(u(10.))
                    .child(left)
                    .child(
                        div()
                            .relative()
                            .flex_1()
                            .min_w_0()
                            .h_full()
                            .children(raster)
                            .child(lines)
                            .children(moment)
                            .children(values.map(deferred)),
                    ),
            )
            .child(below)
            .child(names)
    }
}

// ---------------------------------------------------------------------------
// Tables
// ---------------------------------------------------------------------------

fn cell(t: &Theme, table: &str, key: &str, cell: &Cell, right: bool) -> Div {
    let action = (!cell.action.is_empty()).then(|| {
        let key = key.to_string();
        button(format!("{table} {key} action"), cell.action.clone())
            .small()
            .hint(format!("{} {}", cell.action, cell.text))
            .on(t, move |_, cx| {
                let key = key.clone();
                with_ui(cx, move |ui, cx| ui.remove_price(&key, cx));
            })
    });
    column(0.)
        .min_w_0()
        .w_full()
        .when(right, |d| d.items_end().text_right())
        .when(!cell.tags.is_empty(), |d| d.child(line(4.).max_w_full().children(cell.tags.iter().map(|tag| badge(t, tag)))))
        .when(!cell.text.is_empty(), |d| {
            d.child(
                div()
                    .max_w_full()
                    .truncate()
                    .text_size(u(if cell.muted { 12. } else { 13. }))
                    .line_height(u(17.))
                    .when(cell.muted, |d| d.text_color(t.muted))
                    .when(!cell.sub.is_empty(), |d| d.font_weight(MEDIUM))
                    .child(cell.text.clone()),
            )
        })
        .when(!cell.sub.is_empty(), |d| {
            d.child(small(t, cell.sub.clone()).max_w_full().truncate().text_size(u(11.)).line_height(u(15.)))
        })
        .children(action)
}

pub fn table(t: &Theme, table: &Table) -> Stateful<Div> {
    let head = div().flex().border_b_1().border_color(t.line).children(table.columns.iter().map(|column| {
        share(column.share)
            .px(u(6.))
            .py(u(5.))
            .text_size(u(12.))
            .text_color(t.subtle)
            .when(column.right, |d| d.text_right())
            .child(div().truncate().child(column.title.clone()))
    }));
    let rows = table.rows.iter().enumerate().map(|(i, row)| {
        let (id, key) = (table.id.clone(), row.key.clone());
        let texts = row.cells.iter().zip(&table.columns).filter_map(|(cell, column)| {
            let tags: Vec<&str> = cell.tags.iter().map(|tag| tag.text.as_str()).collect();
            let text = [cell.text.as_str(), &cell.sub, &tags.join(" ")].join(" ");
            let text = text.trim();
            (!text.is_empty()).then(|| format!("{}: {text}", column.title))
        });
        div()
            .id(("row", i))
            .role(Role::Row)
            .aria_label(texts.collect::<Vec<_>>().join(", "))
            .aria_selected(row.selected)
            .flex()
            .items_center()
            .min_h(u(table.row_height))
            .py(u(3.))
            .when(i > 0, |d| d.border_t_1().border_color(t.line))
            .when(row.selected, |d| d.bg(t.soft))
            .when(table.clickable, |d| {
                d.focusable()
                    .tab_stop(true)
                    .cursor_pointer()
                    .when(!row.selected, |d| d.hover(|s| s.bg(t.hover())))
                    .focus_visible(|s| s.bg(t.soft))
                    .on_click(move |_, _, cx| {
                        let (id, key) = (id.clone(), key.clone());
                        with_ui(cx, move |ui, cx| ui.on_row_clicked(&id, &key, cx));
                    })
            })
            .children(row.cells.iter().zip(&table.columns).map(|(one, column)| {
                share(column.share).px(u(6.)).overflow_hidden().child(cell(t, &table.id, &row.key, one, column.right))
            }))
    });
    let turn = |id: &'static str, text: &'static str, way: i32, on: bool| {
        let table = table.id.clone();
        button(id, text).small().enabled(on).on(t, move |_, cx| {
            let table = table.clone();
            with_ui(cx, move |ui, cx| ui.turn_page(&table, way, cx));
        })
    };
    let pages = (!table.range.is_empty()).then(|| {
        line(8.)
            .pt(u(10.))
            .child(small(t, table.range.clone()).flex_1())
            .child(turn("previous", "Previous", -1, table.has_previous))
            .child(turn("next", "Next", 1, table.has_next))
    });
    div()
        .id(SharedString::from(format!("table {}", table.id)))
        .role(Role::Table)
        .flex()
        .flex_col()
        .child(head)
        .children(rows)
        .children(pages)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn typed_numbers_stay_in_their_range() {
        assert_eq!(number_in("45", 30, 3600), Some(45));
        assert_eq!(number_in("5", 30, 3600), Some(30));
        assert_eq!(number_in("99999999999", 30, 3600), Some(3600));
        assert_eq!(number_in("", 30, 3600), None);
    }
}
