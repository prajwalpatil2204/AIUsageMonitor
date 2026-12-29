//! GPUI port of TokenPulse's main window (in progress).
//!
//! Pages so far: Dashboard, Providers (with detail), OpenCode, Models (with
//! search). Numbers are sample data until the spike is connected to aim-core.
//! Still missing: Analytics, Sessions, Alerts, Settings, the Dashboard chart,
//! overlay, taskbar rings and tray. See design/gpui-port-plan.md.
//!
//! `--exit-after <seconds>` closes the app by itself, so CI can measure it.

use gpui::{
    App, Bounds, Context, FocusHandle, FontWeight, KeyDownEvent, SharedString, Stateful,
    TitlebarOptions, Window, WindowBounds, WindowOptions, div, point, prelude::*, px, relative,
    rgb, size,
};
use gpui_platform::application;

#[derive(Clone, Copy, PartialEq)]
enum Page {
    Dashboard,
    Providers,
    OpenCode,
    Models,
    Analytics,
    Sessions,
    Alerts,
    Settings,
}

impl Page {
    fn title(self) -> &'static str {
        match self {
            Page::Dashboard => "Dashboard",
            Page::Providers => "Providers",
            Page::OpenCode => "OpenCode",
            Page::Models => "Models",
            Page::Analytics => "Analytics",
            Page::Sessions => "Sessions",
            Page::Alerts => "Alerts",
            Page::Settings => "Settings",
        }
    }
}

const PAGES: [Page; 8] = [
    Page::Dashboard,
    Page::Providers,
    Page::OpenCode,
    Page::Models,
    Page::Analytics,
    Page::Sessions,
    Page::Alerts,
    Page::Settings,
];

const INK: u32 = 0xeef1f8;
const MUTED: u32 = 0x9aa3b5;
const CARD: u32 = 0x1b2030;
const BORDER: u32 = 0x2a3142;
const TRACK: u32 = 0x2a3142;
const ACCENT: u32 = 0x5d87ff;
const OK: u32 = 0x34d3a6;
const WARN: u32 = 0xfbc15e;

#[derive(Clone, Copy)]
struct Provider {
    name: &'static str,
    reads: &'static str,
    last: &'static str,
    status: &'static str,
    tone: u32,
    cost: &'static str,
}

const PROVIDERS: [Provider; 5] = [
    Provider { name: "Claude Code", reads: "Limits and tokens", last: "2 min ago", status: "Working", tone: OK, cost: "$4.20" },
    Provider { name: "Codex CLI", reads: "Limits and tokens", last: "6 min ago", status: "Working", tone: OK, cost: "$1.10" },
    Provider { name: "OpenCode", reads: "Tokens only", last: "just now", status: "Tokens only", tone: MUTED, cost: "$0.55" },
    Provider { name: "Cursor", reads: "Needs setup", last: "never", status: "Not set up", tone: WARN, cost: "—" },
    Provider { name: "Gemini CLI", reads: "Tokens only", last: "1 h ago", status: "Tokens only", tone: MUTED, cost: "$0.20" },
];

/// Limits per provider: (title, value, detail, fraction). Sample data.
static CLAUDE_LIMITS: [(&str, &str, &str, f32); 2] = [
    ("Claude Code · 5-hour", "38%", "Resets in 1h 42m · reported", 0.38),
    ("Claude Code · weekly", "71%", "Resets Thu · reported", 0.71),
];
static CODEX_LIMITS: [(&str, &str, &str, f32); 1] = [("Codex · primary", "12%", "Resets in 4h 05m · reported", 0.12)];
static NO_LIMITS: [(&str, &str, &str, f32); 0] = [];

fn limits_for(name: &str) -> &'static [(&'static str, &'static str, &'static str, f32)] {
    match name {
        "Claude Code" => &CLAUDE_LIMITS,
        "Codex CLI" => &CODEX_LIMITS,
        _ => &NO_LIMITS,
    }
}

#[derive(Clone, Copy)]
struct ModelRow {
    name: &'static str,
    tool: &'static str,
    input: f32,
    output: f32,
    cache: f32,
    cost: f32,
}

const MODELS: [ModelRow; 5] = [
    ModelRow { name: "Claude Sonnet", tool: "Claude Code", input: 5.2, output: 1.1, cache: 1.8, cost: 4.20 },
    ModelRow { name: "GPT-5 Codex", tool: "Codex CLI", input: 2.6, output: 0.5, cache: 0.3, cost: 1.10 },
    ModelRow { name: "Gemini 2.5 Pro", tool: "Gemini CLI", input: 0.9, output: 0.3, cache: 0.0, cost: 0.20 },
    ModelRow { name: "Qwen Coder", tool: "Qwen Code", input: 0.4, output: 0.2, cache: 0.0, cost: 0.00 },
    ModelRow { name: "Claude Haiku", tool: "OpenCode", input: 0.7, output: 0.2, cache: 0.1, cost: 0.55 },
];

const MODEL_TOOLS: [&str; 6] = ["All tools", "Claude Code", "Codex CLI", "Gemini CLI", "Qwen Code", "OpenCode"];
const MODEL_TOOL_IDS: [&str; 6] = ["tool-0", "tool-1", "tool-2", "tool-3", "tool-4", "tool-5"];
const MODEL_SORTS: [&str; 3] = ["Most tokens", "Highest cost", "Name"];
const MODEL_SORT_IDS: [&str; 3] = ["sort-0", "sort-1", "sort-2"];

const OC_RANGES: [&str; 4] = ["7 days", "30 days", "90 days", "All time"];
const OC_RANGE_IDS: [&str; 4] = ["range-0", "range-1", "range-2", "range-3"];
const OC_TABS: [&str; 3] = ["Overall usage", "By provider", "By model"];
const OC_TAB_IDS: [&str; 3] = ["tab-0", "tab-1", "tab-2"];
/// Totals for each range: (tokens, cost, requests). Sample data.
const OC_TOTALS: [(&str, &str, &str); 4] = [
    ("1.2M", "$0.55", "340"),
    ("4.8M", "$2.10", "1,410"),
    ("11.0M", "$5.40", "3,220"),
    ("14.3M", "$7.25", "4,180"),
];
const OC_BY_PROVIDER: [(&str, &str); 3] = [("Claude Code", "2.1M"), ("OpenCode", "0.9M"), ("Codex CLI", "0.6M")];
const OC_BY_MODEL: [(&str, &str); 3] = [("Claude Haiku", "0.9M"), ("Claude Sonnet", "0.7M"), ("GPT-5 Codex", "0.3M")];

struct Spike {
    page: Page,
    model_tool: usize,
    model_sort: usize,
    search: String,
    search_focus: FocusHandle,
    provider_detail: Option<usize>,
    opencode_range: usize,
    opencode_tab: usize,
}

impl ModelRow {
    fn tokens(&self) -> f32 {
        self.input + self.output + self.cache
    }
}

/// Card with a title, a big number, a bar and a line of detail. Sample data.
fn limit_card(title: &str, value: &str, detail: &str, fraction: f32) -> impl IntoElement {
    div()
        .flex()
        .flex_col()
        .flex_1()
        .gap_2()
        .p_4()
        .rounded_lg()
        .bg(rgb(CARD))
        .border_1()
        .border_color(rgb(BORDER))
        .child(div().text_sm().text_color(rgb(MUTED)).child(title.to_string()))
        .child(div().text_3xl().font_weight(FontWeight::SEMIBOLD).child(value.to_string()))
        .child(
            div()
                .h(px(6.))
                .rounded_full()
                .bg(rgb(TRACK))
                .child(div().h_full().w(relative(fraction)).rounded_full().bg(rgb(ACCENT))),
        )
        .child(div().text_xs().text_color(rgb(MUTED)).child(detail.to_string()))
}

/// Small number tile with a title and a detail line.
fn stat(title: &str, value: &str, detail: &str) -> impl IntoElement {
    div()
        .flex()
        .flex_col()
        .flex_1()
        .gap_1()
        .p_3()
        .rounded_md()
        .border_1()
        .border_color(rgb(BORDER))
        .child(div().text_xs().text_color(rgb(MUTED)).child(title.to_string()))
        .child(div().text_xl().font_weight(FontWeight::SEMIBOLD).child(value.to_string()))
        .child(div().text_xs().text_color(rgb(MUTED)).child(detail.to_string()))
}

fn panel() -> gpui::Div {
    div()
        .flex()
        .flex_col()
        .gap_3()
        .p_4()
        .rounded_lg()
        .bg(rgb(CARD))
        .border_1()
        .border_color(rgb(BORDER))
}

fn tag(text: &'static str, tone: u32) -> impl IntoElement {
    div()
        .px_2()
        .py(px(2.))
        .rounded_md()
        .bg(rgb(BORDER))
        .text_xs()
        .text_color(rgb(tone))
        .child(text)
}

/// A row of selectable chips. `on_pick` runs with the chip index when clicked.
fn chips(
    cx: &mut Context<Spike>,
    ids: &'static [&'static str],
    labels: &[&'static str],
    selected: usize,
    on_pick: fn(&mut Spike, usize),
) -> impl IntoElement {
    div().flex().gap_2().children(labels.iter().enumerate().map(|(i, label)| {
        let is_on = i == selected;
        let id: &'static str = ids[i];
        let stateful: Stateful<gpui::Div> = div()
            .id(id)
            .px_3()
            .py_1()
            .rounded_md()
            .cursor_pointer()
            .text_xs()
            .border_1()
            .border_color(rgb(if is_on { ACCENT } else { BORDER }))
            .bg(rgb(if is_on { 0x23304f } else { CARD }))
            .text_color(rgb(if is_on { INK } else { MUTED }))
            .child(*label)
            .on_click(cx.listener(move |this, _event, _window, cx| {
                on_pick(this, i);
                cx.notify();
            }));
        stateful
    }))
}

fn back_button(cx: &mut Context<Spike>) -> impl IntoElement {
    div()
        .id("back-providers")
        .px_3()
        .py_1()
        .rounded_md()
        .cursor_pointer()
        .text_xs()
        .text_color(rgb(MUTED))
        .border_1()
        .border_color(rgb(BORDER))
        .child("← All providers")
        .on_click(cx.listener(|this, _event, _window, cx| {
            this.provider_detail = None;
            cx.notify();
        }))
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
        .child(panel().child(div().text_sm().text_color(rgb(MUTED)).child("Tokens, last 14 days (chart comes next)")))
}

fn providers(this: &Spike, cx: &mut Context<Spike>) -> gpui::AnyElement {
    if let Some(i) = this.provider_detail {
        return provider_detail(i, cx).into_any_element();
    }
    // Cards in a wrapping grid, two per row at the default window width.
    div()
        .flex()
        .flex_wrap()
        .gap_3()
        .children(PROVIDERS.iter().enumerate().map(|(i, p)| {
            div()
                .id(p.name)
                .flex()
                .flex_col()
                .gap_2()
                .w(relative(0.49))
                .p_4()
                .rounded_lg()
                .bg(rgb(CARD))
                .border_1()
                .border_color(rgb(BORDER))
                .cursor_pointer()
                .hover(|d| d.border_color(rgb(ACCENT)))
                .child(
                    div()
                        .flex()
                        .justify_between()
                        .items_center()
                        .child(div().text_base().font_weight(FontWeight::SEMIBOLD).child(p.name))
                        .child(tag(p.status, p.tone)),
                )
                .child(div().text_sm().text_color(rgb(MUTED)).child(format!("Reads: {}", p.reads)))
                .child(
                    div()
                        .flex()
                        .justify_between()
                        .text_xs()
                        .text_color(rgb(MUTED))
                        .child(format!("Last read: {}", p.last))
                        .child(format!("Cost, 7 days: {}", p.cost)),
                )
                .on_click(cx.listener(move |this, _event, _window, cx| {
                    this.provider_detail = Some(i);
                    cx.notify();
                }))
        }))
        .into_any_element()
}

fn provider_detail(i: usize, cx: &mut Context<Spike>) -> impl IntoElement {
    let p = PROVIDERS[i];
    let limits = limits_for(p.name);
    let limits_view = if limits.is_empty() {
        div()
            .text_sm()
            .text_color(rgb(MUTED))
            .child("No limits recorded for this provider")
            .into_any_element()
    } else {
        div()
            .flex()
            .gap_3()
            .children(limits.iter().map(|(t, v, d, f)| limit_card(t, v, d, *f)))
            .into_any_element()
    };

    div()
        .flex()
        .flex_col()
        .gap_4()
        .child(back_button(cx))
        .child(div().text_xl().font_weight(FontWeight::SEMIBOLD).child(p.name))
        .child(
            div()
                .text_sm()
                .text_color(rgb(MUTED))
                .child(format!("Reads: {} · Last read: {} · Status: {}", p.reads, p.last, p.status)),
        )
        .child(panel().child(div().text_sm().font_weight(FontWeight::SEMIBOLD).child("Limits")).child(limits_view))
        .child(
            panel()
                .child(div().text_sm().font_weight(FontWeight::SEMIBOLD).child("Measured on this computer (not a limit)"))
                .child(
                    div()
                        .flex()
                        .gap_3()
                        .child(stat("Tokens today", "1.9M", "from local logs"))
                        .child(stat("Sessions today", "7", "work sessions"))
                        .child(stat("Cost, 7 days", p.cost, "estimate at list price")),
                ),
        )
}

fn opencode(this: &Spike, cx: &mut Context<Spike>) -> impl IntoElement {
    let (tokens, cost, requests) = OC_TOTALS[this.opencode_range];
    let tab_body = match this.opencode_tab {
        0 => div()
            .flex()
            .gap_3()
            .child(stat("Tokens", tokens, "all OpenCode requests"))
            .child(stat("Cost", cost, "estimate at list price"))
            .child(stat("Requests", requests, "calls made through OpenCode"))
            .into_any_element(),
        list => {
            let rows: &[(&str, &str)] = if list == 1 { &OC_BY_PROVIDER } else { &OC_BY_MODEL };
            div()
                .flex()
                .flex_col()
                .gap_2()
                .children(rows.iter().map(|(name, value)| {
                    div()
                        .flex()
                        .justify_between()
                        .py_1()
                        .border_b_1()
                        .border_color(rgb(BORDER))
                        .child(div().child(name.to_string()))
                        .child(div().text_color(rgb(MUTED)).child(value.to_string()))
                }))
                .into_any_element()
        }
    };

    div()
        .flex()
        .flex_col()
        .gap_4()
        .child(
            div()
                .text_sm()
                .text_color(rgb(MUTED))
                .child("Claude requests made through OpenCode also appear under Claude Code, and count once in the totals."),
        )
        .child(
            div()
                .flex()
                .gap_2()
                .child(div().text_xs().text_color(rgb(MUTED)).child("Period:"))
                .child(chips(cx, &OC_RANGE_IDS, &OC_RANGES, this.opencode_range, |s, i| s.opencode_range = i)),
        )
        .child(chips(cx, &OC_TAB_IDS, &OC_TABS, this.opencode_tab, |s, i| s.opencode_tab = i))
        .child(panel().child(tab_body))
}

fn search_box(this: &Spike, focused: bool, cx: &mut Context<Spike>) -> impl IntoElement {
    let shown = if this.search.is_empty() && !focused {
        "Search models".to_string()
    } else if focused {
        format!("{}|", this.search)
    } else {
        this.search.clone()
    };
    div()
        .id("model-search")
        .track_focus(&this.search_focus)
        .w(px(220.))
        .h(px(32.))
        .px_3()
        .flex()
        .items_center()
        .rounded_md()
        .border_1()
        .border_color(rgb(if focused { ACCENT } else { BORDER }))
        .bg(rgb(0x141a26))
        .text_sm()
        .text_color(rgb(if this.search.is_empty() && !focused { MUTED } else { INK }))
        .child(shown)
        .on_key_down(cx.listener(|this, event: &KeyDownEvent, _window, cx| {
            let key = &event.keystroke;
            if key.key == "backspace" {
                this.search.pop();
            } else if key.key == "escape" {
                this.search.clear();
            } else if !key.modifiers.control && !key.modifiers.alt && !key.modifiers.platform {
                if let Some(text) = &key.key_char {
                    this.search.push_str(text);
                }
            }
            cx.notify();
        }))
        .on_click(cx.listener(|this, _event, window, cx| {
            window.focus(&this.search_focus, cx);
            cx.notify();
        }))
}

fn models(this: &Spike, focused: bool, cx: &mut Context<Spike>) -> impl IntoElement {
    // Filter by tool and search text, then sort.
    let query = this.search.to_lowercase();
    let mut rows: Vec<ModelRow> = MODELS
        .iter()
        .copied()
        .filter(|m| this.model_tool == 0 || m.tool == MODEL_TOOLS[this.model_tool])
        .filter(|m| query.is_empty() || m.name.to_lowercase().contains(&query) || m.tool.to_lowercase().contains(&query))
        .collect();
    match this.model_sort {
        0 => rows.sort_by(|a, b| b.tokens().total_cmp(&a.tokens())),
        1 => rows.sort_by(|a, b| b.cost.total_cmp(&a.cost)),
        _ => rows.sort_by(|a, b| a.name.cmp(b.name)),
    }
    let max_tokens = rows.iter().map(|m| m.tokens()).fold(0.0_f32, f32::max).max(0.001);

    let header = |text: &'static str| div().flex_1().text_xs().text_color(rgb(MUTED)).child(text);

    let table = div()
        .flex()
        .flex_col()
        .gap_1()
        .child(
            div()
                .flex()
                .py_2()
                .border_b_1()
                .border_color(rgb(BORDER))
                .child(header("Model"))
                .child(header("Tool"))
                .child(header("Input"))
                .child(header("Output"))
                .child(header("Cache"))
                .child(header("Cost")),
        )
        .children(rows.iter().map(|m| {
            div()
                .flex()
                .py_2()
                .child(div().flex_1().font_weight(FontWeight::SEMIBOLD).child(m.name))
                .child(div().flex_1().text_color(rgb(MUTED)).child(m.tool))
                .child(div().flex_1().child(format!("{:.1}M", m.input)))
                .child(div().flex_1().child(format!("{:.1}M", m.output)))
                .child(div().flex_1().child(format!("{:.1}M", m.cache)))
                .child(div().flex_1().child(format!("${:.2}", m.cost)))
        }));

    let bars = div().flex().flex_col().gap_2().children(rows.iter().map(|m| {
        div()
            .flex()
            .items_center()
            .gap_3()
            .child(div().w(px(140.)).text_xs().text_color(rgb(MUTED)).child(m.name))
            .child(
                div()
                    .h(px(8.))
                    .flex_1()
                    .rounded_full()
                    .bg(rgb(TRACK))
                    .child(div().h_full().w(relative(m.tokens() / max_tokens)).rounded_full().bg(rgb(ACCENT))),
            )
    }));

    div()
        .flex()
        .flex_col()
        .gap_4()
        .child(
            panel()
                .child(
                    div()
                        .flex()
                        .justify_between()
                        .items_center()
                        .child(search_box(this, focused, cx))
                        .child(chips(cx, &MODEL_TOOL_IDS, &MODEL_TOOLS, this.model_tool, |s, i| s.model_tool = i)),
                )
                .child(
                    div()
                        .flex()
                        .gap_2()
                        .child(div().text_xs().text_color(rgb(MUTED)).child("Sort:"))
                        .child(chips(cx, &MODEL_SORT_IDS, &MODEL_SORTS, this.model_sort, |s, i| s.model_sort = i)),
                )
                .child(table),
        )
        .child(panel().child(div().text_sm().font_weight(FontWeight::SEMIBOLD).child("Tokens by model")).child(bars))
}

fn placeholder(title: &'static str) -> impl IntoElement {
    panel()
        .text_sm()
        .text_color(rgb(MUTED))
        .child(format!("{title}: not ported yet"))
}

impl Render for Spike {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let current_page = self.page;
        let focused = self.search_focus.is_focused(window);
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
                        this.provider_detail = None;
                        cx.notify();
                    }))
            })
            .collect();

        let content: gpui::AnyElement = match current_page {
            Page::Dashboard => dashboard().into_any_element(),
            Page::Providers => providers(self, cx),
            Page::OpenCode => opencode(self, cx).into_any_element(),
            Page::Models => models(self, focused, cx).into_any_element(),
            other => placeholder(other.title()).into_any_element(),
        };

        div()
            .size_full()
            .flex()
            .bg(rgb(0x0d1017))
            .text_color(rgb(INK))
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
                    .child(div().text_xl().font_weight(FontWeight::SEMIBOLD).child(current_page.title()))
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

    // `--page providers|opencode|models|settings` opens that page first (used by CI screenshots).
    let start_page = match args.iter().position(|a| a == "--page").and_then(|p| args.get(p + 1)).map(String::as_str) {
        Some("providers") => Page::Providers,
        Some("opencode") => Page::OpenCode,
        Some("models") => Page::Models,
        Some("settings") => Page::Settings,
        _ => Page::Dashboard,
    };

    application().run(move |cx: &mut App| {
        // Fits a 1024x768 screen, so the title bar with minimize, maximize and close is visible.
        let bounds = Bounds::new(point(px(40.), px(40.)), size(px(1000.), px(680.)));
        cx.open_window(
            WindowOptions {
                window_bounds: Some(WindowBounds::Windowed(bounds)),
                titlebar: Some(TitlebarOptions {
                    title: Some(SharedString::from("TokenPulse")),
                    ..Default::default()
                }),
                is_minimizable: true,
                is_resizable: true,
                ..Default::default()
            },
            move |_, cx| {
                cx.new(|cx| Spike {
                    page: start_page,
                    model_tool: 0,
                    model_sort: 0,
                    search: String::new(),
                    search_focus: cx.focus_handle(),
                    provider_detail: None,
                    opencode_range: 1,
                    opencode_tab: 0,
                })
            },
        )
        .detach_and_log_err(cx);
        cx.activate(true);
    });
}
