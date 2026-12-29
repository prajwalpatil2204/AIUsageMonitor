//! A text field of one line, with selection, clipboard and input methods for
//! languages like Japanese. GPUI has none of its own.

use super::theme::{icon_font, u, Theme};
use gpui::{
    actions, div, fill, point, prelude::*, px, relative, size, App, Bounds, ClipboardItem, Context, CursorStyle,
    ElementId, ElementInputHandler, Entity, EntityInputHandler, FocusHandle, GlobalElementId, InspectorElementId,
    KeyBinding, LayoutId, MouseButton, MouseDownEvent, MouseMoveEvent, PaintQuad, Pixels, Point, Role, ShapedLine,
    SharedString, Style, Subscription, TextAlign, TextRun, UTF16Selection, UnderlineStyle, Window,
};
use std::ops::Range;
use unicode_segmentation::UnicodeSegmentation;

actions!(
    text_field,
    [
        Backspace, Delete, DeleteWord, Left, Right, WordLeft, WordRight, SelectLeft, SelectRight, SelectWordLeft,
        SelectWordRight, SelectAll, Home, End, SelectHome, SelectEnd, Paste, Cut, Copy, Confirm, StepUp, StepDown,
    ]
);

const CONTEXT: &str = "TextField";
/// Shown for every letter of a secret.
const HIDDEN: char = '•';

pub fn bind_keys(cx: &mut App) {
    let here = Some(CONTEXT);
    cx.bind_keys([
        KeyBinding::new("backspace", Backspace, here),
        KeyBinding::new("shift-backspace", Backspace, here),
        KeyBinding::new("ctrl-backspace", DeleteWord, here),
        KeyBinding::new("delete", Delete, here),
        KeyBinding::new("left", Left, here),
        KeyBinding::new("right", Right, here),
        KeyBinding::new("ctrl-left", WordLeft, here),
        KeyBinding::new("ctrl-right", WordRight, here),
        KeyBinding::new("shift-left", SelectLeft, here),
        KeyBinding::new("shift-right", SelectRight, here),
        KeyBinding::new("ctrl-shift-left", SelectWordLeft, here),
        KeyBinding::new("ctrl-shift-right", SelectWordRight, here),
        KeyBinding::new("ctrl-a", SelectAll, here),
        KeyBinding::new("home", Home, here),
        KeyBinding::new("end", End, here),
        KeyBinding::new("shift-home", SelectHome, here),
        KeyBinding::new("shift-end", SelectEnd, here),
        KeyBinding::new("ctrl-v", Paste, here),
        KeyBinding::new("shift-insert", Paste, here),
        KeyBinding::new("ctrl-c", Copy, here),
        KeyBinding::new("ctrl-insert", Copy, here),
        KeyBinding::new("ctrl-x", Cut, here),
        KeyBinding::new("enter", Confirm, here),
        KeyBinding::new("up", StepUp, here),
        KeyBinding::new("down", StepDown, here),
    ]);
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Moment {
    /// After every letter.
    Edited,
    /// Enter was pressed, or the user went somewhere else.
    Done,
    /// An arrow key in a number field: 1 or -1.
    Step(i32),
}

type OnEvent = Box<dyn Fn(Moment, &str, &mut Window, &mut App)>;

/// How a field looks and what it is for.
#[derive(Clone, Default)]
pub struct Kind {
    pub label: SharedString,
    pub placeholder: SharedString,
    pub secret: bool,
    /// Accepts digits only, and is read as a number.
    pub number: bool,
    /// Shows a magnifier.
    pub search: bool,
}

pub struct TextField {
    focus: FocusHandle,
    kind: Kind,
    content: String,
    /// What the listener or the owner of the field already knows.
    known: String,
    stored: String,
    selected: Range<usize>,
    reversed: bool,
    /// Text an input method has not finished yet.
    marked: Option<Range<usize>>,
    selecting: bool,
    /// How far long text is moved to the left.
    scrolled: Pixels,
    line: Option<ShapedLine>,
    bounds: Option<Bounds<Pixels>>,
    on_event: OnEvent,
    _blur: Subscription,
}

impl TextField {
    pub fn new(
        kind: Kind,
        text: &str,
        on_event: impl Fn(Moment, &str, &mut Window, &mut App) + 'static,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let focus = cx.focus_handle().tab_stop(true);
        let blur = cx.on_blur(&focus, window, |this, window, cx| {
            this.selecting = false;
            this.tell(Moment::Done, window, cx);
            cx.notify();
        });
        TextField {
            focus,
            kind,
            content: text.into(),
            known: text.into(),
            stored: text.into(),
            selected: text.len()..text.len(),
            reversed: false,
            marked: None,
            selecting: false,
            scrolled: px(0.),
            line: None,
            bounds: None,
            on_event: Box::new(on_event),
            _blur: blur,
        }
    }

    /// Replaces the text, for example after it was stored. Not reported.
    pub fn set_text(&mut self, text: &str, cx: &mut Context<Self>) {
        if self.content != text {
            self.content = text.into();
            self.selected = text.len()..text.len();
            self.marked = None;
            self.scrolled = px(0.);
            cx.notify();
        }
    }

    /// Takes over a stored value, unless the user is typing another one.
    pub fn follow(&mut self, text: &str, window: &Window, cx: &mut Context<Self>) {
        if self.stored != text {
            self.stored = text.into();
            self.known = text.into();
        }
        if !self.focus.is_focused(window) {
            self.set_text(text, cx);
        }
    }

    /// Told later, because this field is in use now and the listener may read it.
    fn tell(&mut self, moment: Moment, window: &mut Window, cx: &mut Context<Self>) {
        if moment == Moment::Done && std::mem::replace(&mut self.known, self.content.clone()) == self.content {
            return;
        }
        let this = cx.entity();
        window.defer(cx, move |window, cx| {
            let text = this.read(cx).content.clone();
            // The listener stays in the field: it is lent out for the call.
            let listener = this.update(cx, |this, _| std::mem::replace(&mut this.on_event, Box::new(|_, _, _, _| {})));
            listener(moment, &text, window, cx);
            this.update(cx, |this, _| this.on_event = listener);
        });
    }

    fn cursor(&self) -> usize {
        if self.reversed {
            self.selected.start
        } else {
            self.selected.end
        }
    }

    fn move_to(&mut self, offset: usize, cx: &mut Context<Self>) {
        self.selected = offset..offset;
        self.reversed = false;
        cx.notify();
    }

    fn select_to(&mut self, offset: usize, cx: &mut Context<Self>) {
        if self.reversed {
            self.selected.start = offset;
        } else {
            self.selected.end = offset;
        }
        if self.selected.end < self.selected.start {
            self.reversed = !self.reversed;
            self.selected = self.selected.end..self.selected.start;
        }
        cx.notify();
    }

    fn before(&self, offset: usize) -> usize {
        self.content.grapheme_indices(true).rev().find_map(|(i, _)| (i < offset).then_some(i)).unwrap_or(0)
    }

    fn after(&self, offset: usize) -> usize {
        self.content.grapheme_indices(true).find_map(|(i, _)| (i > offset).then_some(i)).unwrap_or(self.content.len())
    }

    /// Words of a secret are not given away by the way the cursor jumps.
    fn word_before(&self, offset: usize) -> usize {
        if self.kind.secret {
            return 0;
        }
        self.content.unicode_word_indices().rev().find_map(|(i, _)| (i < offset).then_some(i)).unwrap_or(0)
    }

    fn word_after(&self, offset: usize) -> usize {
        if self.kind.secret {
            return self.content.len();
        }
        let ends = self.content.unicode_word_indices().map(|(i, word)| i + word.len());
        ends.into_iter().find(|end| *end > offset).unwrap_or(self.content.len())
    }

    /// Deletes the selection, or up to `offset` when nothing is selected.
    fn delete_to(&mut self, offset: usize, window: &mut Window, cx: &mut Context<Self>) {
        if self.selected.is_empty() {
            self.select_to(offset, cx);
        }
        self.replace_text_in_range(None, "", window, cx);
    }

    fn copy_selected(&self, cx: &mut Context<Self>) -> bool {
        if self.selected.is_empty() || self.kind.secret {
            return false;
        }
        cx.write_to_clipboard(ClipboardItem::new_string(self.content[self.selected.clone()].to_string()));
        true
    }

    fn paste(&mut self, _: &Paste, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(text) = cx.read_from_clipboard().and_then(|item| item.text()) {
            self.replace_text_in_range(None, text.trim_end_matches(['\r', '\n']), window, cx);
        }
    }

    // The shown text of a secret has other lengths than its content.

    fn shown(&self) -> SharedString {
        if self.content.is_empty() {
            self.kind.placeholder.clone()
        } else if self.kind.secret {
            self.content.chars().map(|_| HIDDEN).collect::<String>().into()
        } else {
            self.content.clone().into()
        }
    }

    fn to_shown(&self, offset: usize) -> usize {
        if self.content.is_empty() {
            0
        } else if self.kind.secret {
            self.content[..offset].chars().count() * HIDDEN.len_utf8()
        } else {
            offset
        }
    }

    fn from_shown(&self, offset: usize) -> usize {
        if self.content.is_empty() {
            0
        } else if self.kind.secret {
            let letter = offset / HIDDEN.len_utf8();
            self.content.char_indices().nth(letter).map_or(self.content.len(), |(i, _)| i)
        } else {
            offset
        }
    }

    fn index_at(&self, position: Point<Pixels>) -> usize {
        match (&self.bounds, &self.line) {
            (Some(bounds), Some(line)) if !self.content.is_empty() => {
                self.from_shown(line.closest_index_for_x(position.x - bounds.left() + self.scrolled))
            }
            _ => 0,
        }
    }

    fn from_utf16(&self, offset: usize) -> usize {
        let mut units = 0;
        for (i, c) in self.content.char_indices() {
            if units >= offset {
                return i;
            }
            units += c.len_utf16();
        }
        self.content.len()
    }

    fn to_utf16(&self, offset: usize) -> usize {
        self.content[..offset].encode_utf16().count()
    }

    fn range_from_utf16(&self, range: &Range<usize>) -> Range<usize> {
        let (start, end) = (self.from_utf16(range.start), self.from_utf16(range.end));
        start.min(end)..end
    }

    fn range_to_utf16(&self, range: &Range<usize>) -> Range<usize> {
        self.to_utf16(range.start)..self.to_utf16(range.end)
    }

    /// Puts text in place of a range and returns where it is now.
    fn put(&mut self, range: Option<Range<usize>>, text: &str) -> Range<usize> {
        let range = range
            .map(|range| self.range_from_utf16(&range))
            .or(self.marked.take())
            .unwrap_or_else(|| self.selected.clone());
        // One line only, and digits in a number.
        let text: String =
            text.chars().filter(|c| !c.is_control() && (!self.kind.number || c.is_ascii_digit())).collect();
        self.content.replace_range(range.clone(), &text);
        range.start..range.start + text.len()
    }
}

impl EntityInputHandler for TextField {
    fn text_for_range(
        &mut self,
        range: Range<usize>,
        actual: &mut Option<Range<usize>>,
        _: &mut Window,
        _: &mut Context<Self>,
    ) -> Option<String> {
        if self.kind.secret {
            return None;
        }
        let range = self.range_from_utf16(&range);
        actual.replace(self.range_to_utf16(&range));
        Some(self.content[range].to_string())
    }

    fn selected_text_range(&mut self, _: bool, _: &mut Window, _: &mut Context<Self>) -> Option<UTF16Selection> {
        Some(UTF16Selection { range: self.range_to_utf16(&self.selected), reversed: self.reversed })
    }

    fn marked_text_range(&self, _: &mut Window, _: &mut Context<Self>) -> Option<Range<usize>> {
        self.marked.as_ref().map(|range| self.range_to_utf16(range))
    }

    fn unmark_text(&mut self, _: &mut Window, cx: &mut Context<Self>) {
        self.marked = None;
        cx.notify();
    }

    fn replace_text_in_range(
        &mut self,
        range: Option<Range<usize>>,
        text: &str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let now = self.put(range, text);
        self.marked = None;
        self.move_to(now.end, cx);
        self.tell(Moment::Edited, window, cx);
    }

    fn replace_and_mark_text_in_range(
        &mut self,
        range: Option<Range<usize>>,
        text: &str,
        selected: Option<Range<usize>>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let now = self.put(range, text);
        let start = self.to_utf16(now.start);
        self.selected = match selected {
            Some(s) => {
                let range = self.range_from_utf16(&(start + s.start..start + s.end));
                range.start.min(now.end)..range.end.min(now.end)
            }
            None => now.end..now.end,
        };
        self.reversed = false;
        self.marked = (!now.is_empty()).then_some(now);
        self.tell(Moment::Edited, window, cx);
        cx.notify();
    }

    fn bounds_for_range(
        &mut self,
        range: Range<usize>,
        bounds: Bounds<Pixels>,
        _: &mut Window,
        _: &mut Context<Self>,
    ) -> Option<Bounds<Pixels>> {
        let line = self.line.as_ref()?;
        let range = self.range_from_utf16(&range);
        let x = |offset: usize| bounds.left() - self.scrolled + line.x_for_index(self.to_shown(offset));
        Some(Bounds::from_corners(point(x(range.start), bounds.top()), point(x(range.end), bounds.bottom())))
    }

    fn character_index_for_point(
        &mut self,
        point: Point<Pixels>,
        _: &mut Window,
        _: &mut Context<Self>,
    ) -> Option<usize> {
        Some(self.to_utf16(self.index_at(point)))
    }
}

/// The text of the field with its cursor and selection.
struct Line(Entity<TextField>);

struct Prepared {
    line: ShapedLine,
    scrolled: Pixels,
    cursor: PaintQuad,
    selection: Option<PaintQuad>,
}

impl IntoElement for Line {
    type Element = Self;

    fn into_element(self) -> Self {
        self
    }
}

impl Element for Line {
    type RequestLayoutState = ();
    type PrepaintState = Prepared;

    fn id(&self) -> Option<ElementId> {
        None
    }

    fn source_location(&self) -> Option<&'static core::panic::Location<'static>> {
        None
    }

    fn request_layout(
        &mut self,
        _: Option<&GlobalElementId>,
        _: Option<&InspectorElementId>,
        window: &mut Window,
        cx: &mut App,
    ) -> (LayoutId, ()) {
        let mut style = Style::default();
        style.size.width = relative(1.).into();
        style.size.height = window.line_height().into();
        (window.request_layout(style, [], cx), ())
    }

    fn prepaint(
        &mut self,
        _: Option<&GlobalElementId>,
        _: Option<&InspectorElementId>,
        bounds: Bounds<Pixels>,
        _: &mut (),
        window: &mut Window,
        cx: &mut App,
    ) -> Prepared {
        let theme = Theme::of(cx);
        let field = self.0.read(cx);
        let style = window.text_style();
        let shown = field.shown();
        let color = if field.content.is_empty() { theme.subtle } else { style.color };
        let run = |range: Range<usize>, marked: bool| TextRun {
            len: range.len(),
            font: style.font(),
            color,
            background_color: None,
            underline: marked.then_some(UnderlineStyle { color: Some(color), thickness: px(1.), wavy: false }),
            strikethrough: None,
        };
        let marked = field.marked.clone().filter(|_| !field.content.is_empty());
        let runs: Vec<TextRun> = match marked {
            Some(marked) => {
                let (start, end) = (field.to_shown(marked.start), field.to_shown(marked.end));
                [run(0..start, false), run(start..end, true), run(end..shown.len(), false)]
                    .into_iter()
                    .filter(|run| run.len > 0)
                    .collect()
            }
            None => vec![run(0..shown.len(), false)],
        };
        let font_size = style.font_size.to_pixels(window.rem_size());
        let line = window.text_system().shape_line(shown, font_size, &runs, None);

        // Long text moves so that the cursor can be seen.
        let cursor = line.x_for_index(field.to_shown(field.cursor()));
        let width = bounds.size.width - px(2.);
        let most = (line.x_for_index(line.len()) - width).max(px(0.));
        let scrolled = field.scrolled.min(cursor).max(cursor - width).min(most).max(px(0.));
        let at = |x: Pixels| bounds.left() + x - scrolled;
        let selection = (!field.selected.is_empty()).then(|| {
            let (start, end) = (field.to_shown(field.selected.start), field.to_shown(field.selected.end));
            let corners = (
                point(at(line.x_for_index(start)), bounds.top()),
                point(at(line.x_for_index(end)), bounds.bottom()),
            );
            fill(Bounds::from_corners(corners.0, corners.1), theme.accent.opacity(0.3))
        });
        let caret = Bounds::new(point(at(cursor), bounds.top()), size(px(1.5), bounds.size.height));
        Prepared { line, scrolled, cursor: fill(caret, theme.ink), selection }
    }

    fn paint(
        &mut self,
        _: Option<&GlobalElementId>,
        _: Option<&InspectorElementId>,
        bounds: Bounds<Pixels>,
        _: &mut (),
        prepared: &mut Prepared,
        window: &mut Window,
        cx: &mut App,
    ) {
        let field = self.0.read(cx);
        let (focus, selected) = (field.focus.clone(), !field.selected.is_empty());
        window.handle_input(&focus, ElementInputHandler::new(bounds, self.0.clone()), cx);
        let focused = focus.is_focused(window);
        if let Some(selection) = prepared.selection.take().filter(|_| focused) {
            window.paint_quad(selection);
        }
        let origin = point(bounds.left() - prepared.scrolled, bounds.top());
        let _ = prepared.line.paint(origin, window.line_height(), TextAlign::Left, None, window, cx);
        if focused && !selected {
            window.paint_quad(prepared.cursor.clone());
        }
        let (line, scrolled) = (prepared.line.clone(), prepared.scrolled);
        self.0.update(cx, |field, _| {
            field.line = Some(line);
            field.scrolled = scrolled;
            field.bounds = Some(bounds);
        });
    }
}

impl Render for TextField {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let t = Theme::of(cx);
        let focused = self.focus.is_focused(window);
        let role = match (self.kind.number, self.kind.secret) {
            (true, _) => Role::SpinButton,
            (_, true) => Role::PasswordInput,
            _ => Role::TextInput,
        };
        div()
            .id("field")
            .key_context(CONTEXT)
            .track_focus(&self.focus)
            .role(role)
            .aria_label(self.kind.label.clone())
            .aria_placeholder(self.kind.placeholder.clone())
            .when(!self.kind.secret, |d| d.aria_value(self.content.clone()))
            .cursor(CursorStyle::IBeam)
            .on_action(cx.listener(|this, _: &Backspace, window, cx| this.delete_to(this.before(this.cursor()), window, cx)))
            .on_action(cx.listener(|this, _: &Delete, window, cx| this.delete_to(this.after(this.cursor()), window, cx)))
            .on_action(cx.listener(|this, _: &DeleteWord, window, cx| {
                this.delete_to(this.word_before(this.cursor()), window, cx)
            }))
            .on_action(cx.listener(|this, _: &Left, _, cx| {
                let to = if this.selected.is_empty() { this.before(this.cursor()) } else { this.selected.start };
                this.move_to(to, cx)
            }))
            .on_action(cx.listener(|this, _: &Right, _, cx| {
                let to = if this.selected.is_empty() { this.after(this.cursor()) } else { this.selected.end };
                this.move_to(to, cx)
            }))
            .on_action(cx.listener(|this, _: &WordLeft, _, cx| this.move_to(this.word_before(this.cursor()), cx)))
            .on_action(cx.listener(|this, _: &WordRight, _, cx| this.move_to(this.word_after(this.cursor()), cx)))
            .on_action(cx.listener(|this, _: &SelectLeft, _, cx| this.select_to(this.before(this.cursor()), cx)))
            .on_action(cx.listener(|this, _: &SelectRight, _, cx| this.select_to(this.after(this.cursor()), cx)))
            .on_action(cx.listener(|this, _: &SelectWordLeft, _, cx| {
                this.select_to(this.word_before(this.cursor()), cx)
            }))
            .on_action(cx.listener(|this, _: &SelectWordRight, _, cx| {
                this.select_to(this.word_after(this.cursor()), cx)
            }))
            .on_action(cx.listener(|this, _: &SelectAll, _, cx| {
                this.move_to(0, cx);
                this.select_to(this.content.len(), cx)
            }))
            .on_action(cx.listener(|this, _: &Home, _, cx| this.move_to(0, cx)))
            .on_action(cx.listener(|this, _: &End, _, cx| this.move_to(this.content.len(), cx)))
            .on_action(cx.listener(|this, _: &SelectHome, _, cx| this.select_to(0, cx)))
            .on_action(cx.listener(|this, _: &SelectEnd, _, cx| this.select_to(this.content.len(), cx)))
            .on_action(cx.listener(Self::paste))
            .on_action(cx.listener(|this, _: &Copy, _, cx| {
                this.copy_selected(cx);
            }))
            .on_action(cx.listener(|this, _: &Cut, window, cx| {
                if this.copy_selected(cx) {
                    this.replace_text_in_range(None, "", window, cx);
                }
            }))
            .on_action(cx.listener(|this, _: &Confirm, window, cx| this.tell(Moment::Done, window, cx)))
            .on_action(cx.listener(|this, _: &StepUp, window, cx| {
                if this.kind.number {
                    this.tell(Moment::Step(1), window, cx);
                }
            }))
            .on_action(cx.listener(|this, _: &StepDown, window, cx| {
                if this.kind.number {
                    this.tell(Moment::Step(-1), window, cx);
                }
            }))
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(|this, event: &MouseDownEvent, window, cx| {
                    window.focus(&this.focus, cx);
                    let at = this.index_at(event.position);
                    this.selecting = true;
                    match event.click_count {
                        1 if event.modifiers.shift => this.select_to(at, cx),
                        1 => this.move_to(at, cx),
                        2 => {
                            let end = this.word_after(at);
                            this.move_to(this.word_before(end), cx);
                            this.select_to(end, cx);
                        }
                        _ => {
                            this.move_to(0, cx);
                            this.select_to(this.content.len(), cx);
                        }
                    }
                }),
            )
            .on_mouse_up(MouseButton::Left, cx.listener(|this, _, _, _| this.selecting = false))
            .on_mouse_up_out(MouseButton::Left, cx.listener(|this, _, _, _| this.selecting = false))
            .on_mouse_move(cx.listener(|this, event: &MouseMoveEvent, _, cx| {
                if this.selecting && event.pressed_button == Some(MouseButton::Left) {
                    this.select_to(this.index_at(event.position), cx);
                }
            }))
            .flex()
            .items_center()
            .gap(u(7.))
            .size_full()
            .px(u(9.))
            .rounded(u(6.))
            .border_1()
            .border_color(if focused { t.accent } else { t.line })
            .bg(t.content)
            .text_size(u(13.))
            .line_height(u(18.))
            .text_color(t.ink)
            .when(self.kind.search, |d| {
                d.child(div().flex_none().font_family(icon_font()).text_size(u(12.)).text_color(t.subtle).child("\u{e721}"))
            })
            .child(div().flex_1().min_w_0().overflow_hidden().child(Line(cx.entity())))
    }
}
