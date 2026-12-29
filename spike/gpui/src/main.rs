//! GPUI spike for TokenPulse: sidebar navigation and a Dashboard with sample
//! numbers. Not a release. It exists to measure memory and to check that the
//! layout works on Windows before the other pages are ported.
//!
//! `--exit-after <seconds>` closes the app by itself, so CI can measure it.

use gpui::{
    App, Bounds, Context, FontWeight, TitlebarOptions, Window, WindowBounds, WindowOptions, div,
    point, prelude::*, px, relative, rgb, size,
};
use gpui_platform::application;

#[derive(Clone, Copy, PartialEq)]
enum Page {
    Dashboard,
    Providers,
    Models,
    Settings,
}

impl Page {
    fn title(self) -> &'static str {
        match self {
            Page::Dashboard => "Dashboard",
            Page::Providers => "Providers",
            Page::Models => "Models",
            Page::Settings => "Settings",
        }
    }
}

struct Spike {
    page: Page,
}

const PAGES: [Page; 4] = [Page::Dashboard, Page::Providers, Page::Models, Page::Settings];

/// One limit card. Numbers are sample data.
fn limit_card(title: &'static str, value: &'static str, detail: &'static str, fraction: f32) -> impl IntoElement {
    div()
        .flex()
        .flex_col()
        .flex_1()
        .gap_2()
        .p_4()
        .rounded_lg()
        .bg(rgb(0x1b2030))
        .border_1()
        .border_color(rgb(0x2a3142))
        .child(div().text_sm().text_color(rgb(0x9aa3b5)).child(title))
        .child(div().text_3xl().font_weight(FontWeight::SEMIBOLD).child(value))
        .child(
            div()
                .h(px(6.))
                .rounded_full()
                .bg(rgb(0x2a3142))
                .child(div().h_full().w(relative(fraction)).rounded_full().bg(rgb(0x5d87ff))),
        )
        .child(div().text_xs().text_color(rgb(0x9aa3b5)).child(detail))
}

fn dashboard() -> impl IntoElement {
    div()
        .flex()
        .flex_col()
        .gap_4()
        .child(
            div()
                .flex()
                .gap_3()
                .child(limit_card("Claude Code · 5-hour", "38%", "Resets in 1h 42m · reported", 0.38))
                .child(limit_card("Claude Code · weekly", "71%", "Resets Thu · reported", 0.71))
                .child(limit_card("Codex · primary", "12%", "Resets in 4h 05m · reported", 0.12))
                .child(limit_card("Today, all tools", "2.4M", "tokens · estimated $6.10", 0.5)),
        )
        .child(
            div()
                .p_4()
                .rounded_lg()
                .bg(rgb(0x1b2030))
                .border_1()
                .border_color(rgb(0x2a3142))
                .child(div().text_sm().text_color(rgb(0x9aa3b5)).child("Tokens, last 14 days (chart comes next)")),
        )
}

fn placeholder(title: &'static str) -> impl IntoElement {
    div()
        .p_4()
        .rounded_lg()
        .bg(rgb(0x1b2030))
        .border_1()
        .border_color(rgb(0x2a3142))
        .text_sm()
        .text_color(rgb(0x9aa3b5))
        .child(format!("{title}: not ported yet in this spike"))
}

impl Render for Spike {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let current_page = self.page;
        let nav: Vec<_> = PAGES
            .iter()
            .map(|&page| {
                let current = current_page == page;
                div()
                    .id(page.title())
                    .flex()
                    .items_center()
                    .h(px(36.))
                    .px_3()
                    .rounded_md()
                    .cursor_pointer()
                    .text_color(rgb(if current { 0xffffff } else { 0xc9cdd8 }))
                    .when(current, |d| d.bg(rgb(0x2b3140)))
                    .hover(|d| d.bg(rgb(0x232836)))
                    .child(page.title())
                    .on_click(cx.listener(move |this, _event, _window, cx| {
                        this.page = page;
                        cx.notify();
                    }))
            })
            .collect();

        let content = match current_page {
            Page::Dashboard => dashboard().into_any_element(),
            other => placeholder(other.title()).into_any_element(),
        };

        div()
            .size_full()
            .flex()
            .bg(rgb(0x0d1017))
            .text_color(rgb(0xeef1f8))
            .text_sm()
            .child(
                div()
                    .flex()
                    .flex_col()
                    .w(px(200.))
                    .h_full()
                    .p_2()
                    .gap_1()
                    .child(div().px_3().py_2().text_base().font_weight(FontWeight::SEMIBOLD).child("TokenPulse"))
                    .children(nav),
            )
            .child(
                div()
                    .flex()
                    .flex_col()
                    .flex_1()
                    .h_full()
                    .p_5()
                    .gap_4()
                    .child(
                        div()
                            .text_xl()
                            .font_weight(FontWeight::SEMIBOLD)
                            .child(current_page.title()),
                    )
                    .child(content),
            )
    }
}

fn main() {
    // Closes the window after N seconds when run with `--exit-after N` (used by CI).
    let args: Vec<String> = std::env::args().collect();
    if let Some(pos) = args.iter().position(|a| a == "--exit-after") {
        if let Some(seconds) = args.get(pos + 1).and_then(|s| s.parse::<u64>().ok()) {
            std::thread::spawn(move || {
                std::thread::sleep(std::time::Duration::from_secs(seconds));
                std::process::exit(0);
            });
        }
    }

    application().run(|cx: &mut App| {
        // Fits a 1024x768 screen, so the title bar with minimize, maximize and close is visible.
        let bounds = Bounds::new(point(px(40.), px(40.)), size(px(1000.), px(680.)));
        cx.open_window(
            WindowOptions {
                window_bounds: Some(WindowBounds::Windowed(bounds)),
                titlebar: Some(TitlebarOptions {
                    title: Some("TokenPulse".into()),
                    ..Default::default()
                }),
                is_minimizable: true,
                is_resizable: true,
                ..Default::default()
            },
            |_, cx| cx.new(|_| Spike { page: Page::Dashboard }),
        )
        .detach_and_log_err(cx);
        cx.activate(true);
    });
}
