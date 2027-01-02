//! The overlay on Linux: a small window with the limits of every provider.
//!
//! It is an ordinary GPUI window. Staying above other windows is asked from the
//! X11 window manager after the window is shown, which works on X11 and under
//! XWayland. Native Wayland has no such request for apps, so the window says so
//! instead of failing silently.

use super::theme::{text_font, Theme};
use super::post;
use crate::overlay::{Content, Event};
use super::types::{QuotaBlock, Tone};
use gpui::{
    div, point, prelude::*, px, relative, size, App, Bounds, Context, FontWeight, Global, MouseButton,
    Pixels, Render, Size, Window, WindowBackgroundAppearance, WindowBounds, WindowDecorations, WindowHandle,
    WindowKind, WindowOptions,
};
use raw_window_handle::{HasWindowHandle, RawWindowHandle};
use std::time::Duration;

// Sizes in logical pixels, before the chosen scale.
const WIDTH: f32 = 340.0;
const HEADER: f32 = 32.0;
const FOOTER: f32 = 36.0;
const BLOCK_HEAD: f32 = 34.0;
const ROW: f32 = 40.0;
const TALLEST: f32 = 360.0;

const WAYLAND_NOTE: &str = "Stays on top only on X11 or XWayland. Native Wayland apps cannot ask for it.";

/// The overlay window that is open, if any.
#[derive(Default)]
struct Shown(Option<WindowHandle<OverlayView>>);

impl Global for Shown {}

struct OverlayView {
    content: Content,
    /// Why the window does not stay on top, if it does not.
    note: Option<&'static str>,
}

/// Shows, updates or removes the overlay. Needs the app, so it runs as a task.
pub fn show(cx: &App, content: Option<Content>) {
    cx.spawn(async move |cx| {
        let _ = cx.update(|cx| apply(cx, content));
    })
    .detach();
}

fn apply(cx: &mut App, content: Option<Content>) {
    let Some(content) = content else {
        close(cx);
        return;
    };
    let window_size = size_for(&content);
    if let Some(handle) = shown(cx) {
        let updated = handle.update(cx, |view, window, cx| {
            view.content = content.clone();
            window.resize(window_size);
            cx.notify();
        });
        if updated.is_ok() {
            return;
        }
        // The user closed the window; make a new one below.
    }
    open(cx, content, window_size);
}

fn open(cx: &mut App, content: Content, window_size: Size<Pixels>) {
    let bounds = Bounds::new(point(px(80.0), px(80.0)), window_size);
    let options = WindowOptions {
        window_bounds: Some(WindowBounds::Windowed(bounds)),
        titlebar: None,
        window_decorations: Some(WindowDecorations::Client),
        window_background: WindowBackgroundAppearance::Opaque,
        kind: WindowKind::Normal,
        focus: false,
        is_resizable: false,
        ..Default::default()
    };
    cx.spawn(async move |cx| {
        let opening = cx.update(|cx| {
            cx.open_window(options, |window, cx| {
                cx.new(|cx| {
                    // Closing the window with its own button hides the overlay, as
                    // the header button does.
                    window.on_window_should_close(cx, |_, _| {
                        post(|ui, cx| ui.on_overlay(Event::Hide, cx));
                        true
                    });
                    OverlayView { content, note: None }
                })
            })
        });
        let handle = match opening.await {
            Ok(handle) => handle,
            Err(e) => return tracing::error!(error = %e, "overlay not shown"),
        };
        let _ = cx.update(|cx| cx.set_global(Shown(Some(handle))));
        // The window must be mapped before the window manager accepts the request.
        cx.background_executor().timer(Duration::from_millis(300)).await;
        let _ = cx.update(|cx| {
            let _ = handle.update(cx, |view, window, cx| {
                view.note = pin_above(window).err();
                cx.notify();
            });
        });
    })
    .detach();
}

fn close(cx: &mut App) {
    if let Some(handle) = shown(cx) {
        let _ = handle.update(cx, |_, window, _| window.remove_window());
        cx.set_global(Shown(None));
    }
}

fn shown(cx: &App) -> Option<WindowHandle<OverlayView>> {
    cx.try_global::<Shown>().and_then(|shown| shown.0)
}

fn size_for(content: &Content) -> Size<Pixels> {
    let scale = content.scale.clamp(0.5, 4.0) as f32;
    let rows: f32 = content
        .blocks
        .iter()
        .map(|block| BLOCK_HEAD + if content.compact { 0.0 } else { block.rows.len() as f32 * ROW })
        .sum();
    let height = (HEADER + FOOTER + rows).min(TALLEST);
    size(px(WIDTH * scale), px(height * scale))
}

/// Asks the X11 window manager to keep the window above the others. Returns
/// the reason when that is not possible.
fn pin_above(window: &Window) -> Result<(), &'static str> {
    // The window's own method returns GPUI's handle; the platform one is the trait method.
    let handle = HasWindowHandle::window_handle(window).map_err(|_| WAYLAND_NOTE)?;
    let id = match handle.as_raw() {
        RawWindowHandle::Xlib(raw) => raw.window as u32,
        RawWindowHandle::Xcb(raw) => raw.window.get(),
        _ => return Err(WAYLAND_NOTE),
    };
    send_above(id).map_err(|e| {
        tracing::warn!(error = %e, "could not keep the overlay on top");
        "Could not ask the window manager to keep the overlay on top."
    })
}

fn send_above(window: u32) -> Result<(), String> {
    use x11rb::connection::Connection as _;
    use x11rb::protocol::xproto::{ClientMessageEvent, ConnectionExt as _, EventMask};

    let (conn, screen_num) = x11rb::connect(None).map_err(|e| e.to_string())?;
    let root = conn.setup().roots[screen_num].root;
    let state = intern(&conn, "_NET_WM_STATE")?;
    let above = intern(&conn, "_NET_WM_STATE_ABOVE")?;
    // Data: 1 = add the state, the property, no second property, from an application.
    let event = ClientMessageEvent::new(32, window, state, [1, above, 0, 1, 0]);
    let mask = EventMask::SUBSTRUCTURE_REDIRECT | EventMask::SUBSTRUCTURE_NOTIFY;
    conn.send_event(false, root, mask, event).map_err(|e| e.to_string())?;
    conn.flush().map_err(|e| e.to_string())?;
    Ok(())
}

fn intern<C: x11rb::connection::Connection>(conn: &C, name: &str) -> Result<u32, String> {
    use x11rb::protocol::xproto::ConnectionExt as _;
    let reply = conn.intern_atom(false, name.as_bytes()).map_err(|e| e.to_string())?;
    Ok(reply.reply().map_err(|e| e.to_string())?.atom)
}

fn tone_color(tone: Tone, theme: &Theme) -> gpui::Hsla {
    use gpui::rgb;
    match tone {
        Tone::Ok => rgb(0x3fb950).into(),
        Tone::Warn => rgb(0xd29922).into(),
        Tone::Danger => rgb(0xf85149).into(),
        Tone::Neutral | Tone::Info => theme.accent,
    }
}

impl OverlayView {
    fn button(&self, theme: &Theme, scale: f32, id: usize, label: &'static str, event: Event) -> impl IntoElement {
        div()
            .id(("overlay-button", id))
            .px(px(6.0 * scale))
            .py(px(3.0 * scale))
            .rounded(px(4.0 * scale))
            .text_size(px(11.0 * scale))
            .text_color(theme.muted)
            .hover(|style| style.bg(theme.raised))
            .on_mouse_down(MouseButton::Left, move |_, _, _| {
                let event = event.clone();
                post(move |ui, cx| ui.on_overlay(event, cx));
            })
            .child(label)
    }

    fn block(&self, theme: &Theme, scale: f32, index: usize, block: &QuotaBlock) -> impl IntoElement {
        let content = &self.content;
        let id = block.id.clone();
        let mut card = div()
            .flex()
            .flex_col()
            .p(px(8.0 * scale))
            .mb(px(6.0 * scale))
            .rounded(px(6.0 * scale))
            .bg(theme.raised)
            .child(
                div()
                    .flex()
                    .justify_between()
                    .text_size(px(12.0 * scale))
                    .child(div().font_weight(FontWeight::SEMIBOLD).text_color(theme.ink).child(block.title.clone()))
                    .child(div().text_color(theme.subtle).child(block.free.clone())),
            );
        if !content.compact {
            for row in &block.rows {
                let mut line = div()
                    .flex()
                    .flex_col()
                    .pt(px(4.0 * scale))
                    .text_size(px(11.0 * scale))
                    .child(
                        div()
                            .flex()
                            .justify_between()
                            .child(div().text_color(theme.ink).child(format!("{} {}", row.label, row.model).trim().to_string()))
                            .child(div().text_color(theme.muted).child(row.left.clone())),
                    );
                if content.bars && row.used >= 0.0 {
                    let fraction = (row.used / 100.0).clamp(0.0, 1.0);
                    line = line.child(
                        div()
                            .mt(px(3.0 * scale))
                            .h(px(4.0 * scale))
                            .w_full()
                            .rounded(px(2.0 * scale))
                            .bg(theme.track)
                            .child(
                                div()
                                    .h_full()
                                    .w(relative(fraction))
                                    .rounded(px(2.0 * scale))
                                    .bg(tone_color(row.tone, theme)),
                            ),
                    );
                }
                if content.resets && !row.resets_in.is_empty() {
                    line = line.child(div().text_color(theme.subtle).child(row.resets_in.clone()));
                }
                card = card.child(line);
            }
        }
        div()
            .id(("overlay-block", index))
            .on_mouse_down(MouseButton::Left, move |_, _, _| {
                let id = id.clone();
                post(move |ui, cx| ui.on_overlay(Event::OpenProvider(id), cx));
            })
            .child(card)
    }
}

impl Render for OverlayView {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        let theme = Theme::new(self.content.dark);
        let scale = self.content.scale.clamp(0.5, 4.0) as f32;
        let content = self.content.clone();

        let header = div()
            .flex()
            .justify_between()
            .items_center()
            .h(px(HEADER * scale))
            .px(px(8.0 * scale))
            .text_size(px(12.0 * scale))
            .child(div().font_weight(FontWeight::SEMIBOLD).text_color(theme.ink).child(aim_core::APP_NAME))
            .child(
                div()
                    .flex()
                    .child(self.button(&theme, scale, 0, "Refresh", Event::Refresh))
                    .child(self.button(&theme, scale, 1, "Compact", Event::ToggleCompact))
                    .child(self.button(&theme, scale, 2, "Open", Event::OpenDashboard))
                    .child(self.button(&theme, scale, 3, "Hide", Event::Hide)),
            );

        let mut body = div().flex().flex_col().flex_1().px(px(8.0 * scale)).overflow_hidden();
        if content.blocks.is_empty() {
            body = body.child(
                div()
                    .py(px(12.0 * scale))
                    .text_size(px(12.0 * scale))
                    .text_color(theme.muted)
                    .child(if content.message.is_empty() { "No providers to show.".into() } else { content.message.clone() }),
            );
        }
        for (index, block) in content.blocks.iter().enumerate() {
            body = body.child(self.block(&theme, scale, index, block));
        }

        let mut footer = div()
            .flex()
            .flex_col()
            .px(px(8.0 * scale))
            .py(px(4.0 * scale))
            .text_size(px(10.0 * scale))
            .text_color(theme.subtle);
        if content.collecting {
            footer = footer.child("Checking the providers...");
        } else {
            footer = footer.child(content.updated.clone());
        }
        if let Some(note) = self.note {
            footer = footer.child(div().text_color(tone_color(Tone::Warn, &theme)).child(note));
        }

        div()
            .size_full()
            .flex()
            .flex_col()
            .bg(theme.page)
            .text_color(theme.ink)
            .font_family(text_font())
            .child(header)
            .child(body)
            .child(footer)
    }
}
