//! GPUI port of TokenPulse's main window (in progress).
//!
//! Dashboard, Providers, OpenCode, Models, Analytics and Sessions read the real
//! TokenPulse database through aim-core (see data.rs). Alerts is still sample
//! data, and Settings shows saved values read-only. Still missing: Alerts and
//! Settings data, the Dashboard connections details, overlay, taskbar rings,
//! tray. See design/gpui-port-plan.md.
//!
//! `--exit-after <seconds>` closes the app by itself, so CI can measure it.

mod data;

use data::Snapshot;
use gpui::{
    AnyElement, App, Bounds, Context, FocusHandle, FontWeight, KeyDownEvent, SharedString, Stateful, TitlebarOptions,
    Window, WindowBounds, WindowOptions, div, point, prelude::*, px, relative, rgb, size,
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

const MODEL_SORTS: [&str; 3] = ["Most tokens", "Highest cost", "Name"];
const MODEL_SORT_IDS: [&str; 3] = ["sort-0", "sort-1", "sort-2"];
const MODEL_TOOL_IDS: [&str; 8] = ["tool-0", "tool-1", "tool-2", "tool-3", "tool-4", "tool-5", "tool-6", "tool-7"];
const ARANGES: [&str; 3] = ["7 days", "14 days", "30 days"];
const ARANGE_IDS: [&str; 3] = ["arange-0", "arange-1", "arange-2"];
const OC_TABS: [&str; 3] = ["Overall usage", "By provider", "By model"];
const OC_TAB_IDS: [&str; 3] = ["tab-0", "tab-1", "tab-2"];
const SESSION_IDS: [&str; 8] = ["session-0", "session-1", "session-2", "session-3", "session-4", "session-5", "session-6", "session-7"];
const PROVIDER_IDS: [&str; 16] = [
    "provider-0", "provider-1", "provider-2", "provider-3", "provider-4", "provider-5", "provider-6", "provider-7",
    "provider-8", "provider-9", "provider-10", "provider-11", "provider-12", "provider-13", "provider-14", "provider-15",
];

// Alerts is still sample data until its settings are read from the database.
static SAMPLE_RULES: [(&str, &str); 3] = [
    ("Claude weekly at 70%", "Warn when a limit reaches 70%"),
    ("Any limit at 90%", "Warn when a limit reaches 90%"),
    ("Provider stopped reporting", "Warn when a provider has no new data for 1 hour"),
];
const ALERT_IDS: [&str; 3] = ["alert-sw-0", "alert-sw-1", "alert-sw-2"];
static SAMPLE_HISTORY: [(&str, &str); 2] = [
    ("Today, 08:50", "Claude Code weekly limit reached 70%"),
    ("Yesterday, 16:12", "Codex primary limit reset"),
];

struct Spike {
    page: Page,
    data: Snapshot,
    model_tool: usize,
    model_sort: usize,
    search: String,
    search_focus: FocusHandle,
    provider_detail: Option<usize>,
    opencode_tab: usize,
    analytics_range: usize,
    session: usize,
    alerts_on: [bool; 3],
}

fn strings(items: &[&str]) -> Vec<String> {
    items.iter().map(|s| s.to_string()).collect()
}

/// Card with a title, a big number, a bar and a line of detail.
fn limit_card(title: &str, value: &str, detail: &str, fraction: f32) -> impl IntoElement {
    div()
        .flex()
        .flex_col()
        .flex_1()
        .min_w(px(0.))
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

/// A cell of a table. All cells have the same width, and long text is cut.
fn cell() -> gpui::Div {
    div().flex_1().min_w(px(0.)).pr_2().truncate()
}

fn section_title(text: &str) -> impl IntoElement {
    div().text_sm().font_weight(FontWeight::SEMIBOLD).child(text.to_string())
}

fn muted(text: &str) -> impl IntoElement {
    div().text_sm().text_color(rgb(MUTED)).child(text.to_string())
}

fn tag(text: &str, tone: u32) -> impl IntoElement {
    div()
        .px_2()
        .py(px(2.))
        .rounded_md()
        .bg(rgb(BORDER))
        .text_xs()
        .text_color(rgb(tone))
        .child(text.to_string())
}

fn tone_for_state(state: &str) -> u32 {
    match state {
        "ok" | "working" | "connected" => OK,
        "error" | "failed" => WARN,
        _ => MUTED,
    }
}

/// Columns scaled to the largest value. Replaces the line chart for now.
fn column_chart(values: &[f32]) -> impl IntoElement {
    let max = values.iter().cloned().fold(1.0_f32, f32::max);
    div()
        .flex()
        .items_end()
        .gap_1()
        .w_full()
        .h(px(160.))
        .children(values.iter().map(|v| div().flex_1().h(relative(v / max)).rounded_sm().bg(rgb(ACCENT))))
}

/// Name and value on each line.
fn rows<S: AsRef<str>>(items: &[(S, S)]) -> impl IntoElement {
    div().flex().flex_col().children(items.iter().map(|(name, value)| {
        div()
            .flex()
            .justify_between()
            .py_1()
            .border_b_1()
            .border_color(rgb(BORDER))
            .child(div().child(name.as_ref().to_string()))
            .child(div().text_color(rgb(MUTED)).child(value.as_ref().to_string()))
    }))
}

/// A row of selectable chips. `on_pick` runs with the chip index when clicked.
fn chips(
    cx: &mut Context<Spike>,
    ids: &'static [&'static str],
    labels: &[String],
    selected: usize,
    on_pick: fn(&mut Spike, usize),
) -> impl IntoElement {
    div().flex().flex_wrap().gap_2().children(labels.iter().enumerate().map(|(i, label)| {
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
            .child(label.clone())
            .on_click(cx.listener(move |this, _event, _window, cx| {
                on_pick(this, i);
                cx.notify();
            }));
        stateful
    }))
}

/// On/off switch. `pick` runs with `index` when clicked.
fn switch(cx: &mut Context<Spike>, id: &'static str, on: bool, index: usize, pick: fn(&mut Spike, usize)) -> impl IntoElement {
    div()
        .id(id)
        .w(px(36.))
        .h(px(20.))
        .p(px(3.))
        .rounded_full()
        .cursor_pointer()
        .bg(rgb(if on { ACCENT } else { TRACK }))
        .child(div().w(px(14.)).h(px(14.)).rounded_full().bg(rgb(0xffffff)).when(on, |d| d.ml(px(16.))))
        .on_click(cx.listener(move |this, _event, _window, cx| {
            pick(this, index);
            cx.notify();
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

fn dashboard(data: &Snapshot) -> impl IntoElement {
    let mut cards: Vec<AnyElement> = data
        .limits
        .iter()
        .take(3)
        .map(|l| limit_card(&l.title, &l.value, &l.detail, l.fraction).into_any_element())
        .collect();
    if cards.is_empty() {
        cards.push(panel().flex_1().min_w(px(0.)).child(section_title("Limits")).child(muted("No limits reported yet.")).into_any_element());
    }
    let (today_tokens, today_cost, series14) = match &data.summary {
        Some(s) => (
            data::fmt_tokens(s.today.total_tokens),
            data::fmt_cost(s.today.estimated_cost_usd),
            s.series_14d.iter().map(|p| p.total_tokens as f32 / 1e6).collect::<Vec<f32>>(),
        ),
        None => ("—".into(), "—".into(), Vec::new()),
    };
    cards.push(
        limit_card("Today, all tools", &today_tokens, &format!("tokens · {today_cost} estimated"), 0.0).into_any_element(),
    );

    let connections: Vec<(String, String)> = data
        .providers
        .iter()
        .map(|p| (p.name.clone(), format!("{} · last {}", p.state, p.last)))
        .collect();

    div()
        .flex()
        .flex_col()
        .gap_4()
        .child(div().flex().gap_3().children(cards))
        .child(panel().child(section_title("Tokens, last 14 days (millions)")).child(column_chart(&series14)))
        .child(
            panel()
                .child(section_title("Connections"))
                .child(if connections.is_empty() { muted("No tools connected yet.").into_any_element() } else { rows(&connections).into_any_element() }),
        )
}

fn providers(this: &Spike, cx: &mut Context<Spike>) -> AnyElement {
    if let Some(i) = this.provider_detail {
        if let Some(p) = this.data.providers.get(i) {
            return provider_detail(this, i, p, cx).into_any_element();
        }
    }
    if this.data.providers.is_empty() {
        return panel().child(muted("No tools connected yet. Run a collection in TokenPulse first.")).into_any_element();
    }
    // Cards in a wrapping grid, two per row at the default window width.
    div()
        .flex()
        .flex_wrap()
        .gap_3()
        .children(this.data.providers.iter().enumerate().map(|(i, p)| {
            div()
                .id(PROVIDER_IDS[i % PROVIDER_IDS.len()])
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
                        .child(div().text_base().font_weight(FontWeight::SEMIBOLD).child(p.name.clone()))
                        .child(tag(&p.state, tone_for_state(&p.state))),
                )
                .child(div().text_xs().text_color(rgb(MUTED)).child(format!("Last successful read: {}", p.last)))
                .child(
                    div()
                        .flex()
                        .justify_between()
                        .text_xs()
                        .text_color(rgb(MUTED))
                        .child(format!("Tokens, 7 days: {}", p.tokens7))
                        .child(format!("Cost, 7 days: {}", p.cost7)),
                )
                .on_click(cx.listener(move |this, _event, _window, cx| {
                    this.provider_detail = Some(i);
                    cx.notify();
                }))
        }))
        .into_any_element()
}

fn provider_detail(this: &Spike, i: usize, p: &data::ProviderView, cx: &mut Context<Spike>) -> impl IntoElement {
    let limits: Vec<&data::LimitView> = this.data.limits.iter().filter(|l| l.provider_id == p.id).collect();
    let limits_view = if limits.is_empty() {
        muted("No limits recorded for this provider").into_any_element()
    } else {
        div()
            .flex()
            .gap_3()
            .children(limits.iter().map(|l| limit_card(&l.title, &l.value, &l.detail, l.fraction)))
            .into_any_element()
    };

    div()
        .flex()
        .flex_col()
        .gap_4()
        .child(back_button(cx))
        .child(div().text_xl().font_weight(FontWeight::SEMIBOLD).child(p.name.clone()))
        .child(muted(&format!("Status: {} · Last successful read: {}", p.state, p.last)))
        .child(panel().child(section_title("Limits")).child(limits_view))
        .child(
            panel()
                .child(section_title("Measured on this computer (not a limit)"))
                .child(
                    div()
                        .flex()
                        .gap_3()
                        .child(stat("Tokens, 7 days", &p.tokens7, "from local history"))
                        .child(stat("Requests, 7 days", &p.requests7, "calls recorded"))
                        .child(stat("Cost, 7 days", &p.cost7, "estimate at list price")),
                ),
        )
}

fn opencode(this: &Spike, cx: &mut Context<Spike>) -> impl IntoElement {
    let body = match &this.data.opencode {
        None => muted("No OpenCode usage in the last 30 days.").into_any_element(),
        Some((tokens, cost, requests)) => match this.opencode_tab {
            0 => div()
                .flex()
                .gap_3()
                .child(stat("Tokens", tokens, "last 30 days"))
                .child(stat("Cost", cost, "estimate at list price"))
                .child(stat("Requests", requests, "calls made through OpenCode"))
                .into_any_element(),
            1 => rows(&this.data.by_provider).into_any_element(),
            _ => {
                let models: Vec<(String, String)> = this
                    .data
                    .models
                    .iter()
                    .filter(|m| m.tool == "OpenCode")
                    .map(|m| (m.name.clone(), format!("{:.1}M", m.tokens)))
                    .collect();
                if models.is_empty() {
                    muted("No models used through OpenCode.").into_any_element()
                } else {
                    rows(&models).into_any_element()
                }
            }
        },
    };

    div()
        .flex()
        .flex_col()
        .gap_4()
        .child(muted("Claude requests made through OpenCode also appear under Claude Code, and count once in the totals. Last 30 days."))
        .child(chips(cx, &OC_TAB_IDS, &strings(&OC_TABS), this.opencode_tab, |s, i| s.opencode_tab = i))
        .child(panel().child(body))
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
    // Tool filter: "All tools" plus each tool seen in the data.
    let mut tool_names: Vec<String> = this.data.models.iter().map(|m| m.tool.clone()).collect();
    tool_names.sort();
    tool_names.dedup();
    tool_names.truncate(MODEL_TOOL_IDS.len() - 1);
    let mut tool_labels = vec!["All tools".to_string()];
    tool_labels.extend(tool_names.iter().cloned());
    let sel = this.model_tool.min(tool_labels.len() - 1);

    let query = this.search.to_lowercase();
    let mut rows_data: Vec<&data::ModelView> = this
        .data
        .models
        .iter()
        .filter(|m| sel == 0 || m.tool == tool_labels[sel])
        .filter(|m| query.is_empty() || m.name.to_lowercase().contains(&query) || m.tool.to_lowercase().contains(&query))
        .collect();
    match this.model_sort {
        0 => rows_data.sort_by(|a, b| b.tokens.total_cmp(&a.tokens)),
        1 => rows_data.sort_by(|a, b| b.cost.total_cmp(&a.cost)),
        _ => rows_data.sort_by(|a, b| a.name.cmp(&b.name)),
    }
    let max_tokens = rows_data.iter().map(|m| m.tokens).fold(0.0_f32, f32::max).max(0.001);

    let header = |text: &'static str| cell().text_xs().text_color(rgb(MUTED)).child(text);

    let table = if rows_data.is_empty() {
        muted("No models found. Models appear here after a tool has used them.").into_any_element()
    } else {
        div()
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
            .children(rows_data.iter().map(|m| {
                div()
                    .flex()
                    .py_2()
                    .child(cell().font_weight(FontWeight::SEMIBOLD).child(m.name.clone()))
                    .child(cell().text_color(rgb(MUTED)).child(m.tool.clone()))
                    .child(cell().child(format!("{:.1}M", m.input)))
                    .child(cell().child(format!("{:.1}M", m.output)))
                    .child(cell().child(format!("{:.1}M", m.cache)))
                    .child(cell().child(format!("${:.2}", m.cost)))
            }))
            .into_any_element()
    };

    let bars = div().flex().flex_col().gap_2().children(rows_data.iter().map(|m| {
        div()
            .flex()
            .items_center()
            .gap_3()
            .child(div().w(px(180.)).flex_none().truncate().text_xs().text_color(rgb(MUTED)).child(m.name.clone()))
            .child(
                div()
                    .h(px(8.))
                    .flex_1()
                    .rounded_full()
                    .bg(rgb(TRACK))
                    .child(div().h_full().w(relative(m.tokens / max_tokens)).rounded_full().bg(rgb(ACCENT))),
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
                        .child(chips(cx, &MODEL_TOOL_IDS, &tool_labels, sel, |s, i| s.model_tool = i)),
                )
                .child(
                    div()
                        .flex()
                        .gap_2()
                        .child(div().text_xs().text_color(rgb(MUTED)).child("Sort:"))
                        .child(chips(cx, &MODEL_SORT_IDS, &strings(&MODEL_SORTS), this.model_sort, |s, i| s.model_sort = i)),
                )
                .child(table),
        )
        .child(panel().child(section_title("Tokens by model (millions)")).child(bars))
}

fn analytics(this: &Spike, cx: &mut Context<Spike>) -> impl IntoElement {
    let all = &this.data.series30;
    let days = [7usize, 14, 30][this.analytics_range.min(2)];
    let values: Vec<f32> = all[all.len().saturating_sub(days)..].to_vec();
    div()
        .flex()
        .flex_col()
        .gap_4()
        .child(chips(cx, &ARANGE_IDS, &strings(&ARANGES), this.analytics_range, |s, i| s.analytics_range = i))
        .child(
            panel()
                .child(section_title("Token use (millions per day)"))
                .child(muted(&format!("Showing the last {} days.", values.len())))
                .child(if values.is_empty() { muted("No usage recorded yet.").into_any_element() } else { column_chart(&values).into_any_element() }),
        )
        .child(
            div()
                .flex()
                .gap_4()
                .child(panel().flex_1().min_w(px(0.)).child(section_title("Cost by tool, last 30 days")).child(rows(&this.data.by_provider)))
                .child(panel().flex_1().min_w(px(0.)).child(section_title("Projects, last 30 days")).child(rows(&this.data.projects))),
        )
}

fn sessions(this: &Spike, cx: &mut Context<Spike>) -> impl IntoElement {
    if this.data.sessions.is_empty() {
        return panel().child(muted("No sessions recorded yet.")).into_any_element();
    }
    let sel = this.session.min(this.data.sessions.len() - 1);
    let list = panel()
        .flex_1()
        .min_w(px(0.))
        .child(section_title("Recent sessions"))
        .children(this.data.sessions.iter().enumerate().take(SESSION_IDS.len()).map(|(i, s)| {
            div()
                .id(SESSION_IDS[i])
                .flex()
                .flex_col()
                .p_2()
                .rounded_md()
                .cursor_pointer()
                .when(i == sel, |d| d.bg(rgb(0x23304f)))
                .hover(|d| d.bg(rgb(0x232836)))
                .child(div().font_weight(FontWeight::SEMIBOLD).child(s.title.clone()))
                .child(div().text_xs().text_color(rgb(MUTED)).child(format!("{} · {} · {}", s.project, s.tool, s.when)))
                .on_click(cx.listener(move |this, _event, _window, cx| {
                    this.session = i;
                    cx.notify();
                }))
        }));

    let s = &this.data.sessions[sel];
    let info: Vec<(String, String)> = vec![
        ("Tool".to_string(), s.tool.clone()),
        ("Last activity".to_string(), s.when.clone()),
        ("Tokens".to_string(), s.tokens.clone()),
        ("Cost".to_string(), format!("{} (estimate)", s.cost)),
        ("Models".to_string(), s.models.clone()),
    ];
    let detail = panel()
        .flex_1()
        .min_w(px(0.))
        .child(section_title(&s.title))
        .child(muted(&s.project))
        .child(rows(&info));

    div().flex().gap_4().child(list).child(detail).into_any_element()
}

fn alerts(this: &Spike, cx: &mut Context<Spike>) -> impl IntoElement {
    let rules = panel()
        .flex_1()
        .min_w(px(0.))
        .child(section_title("Rules (sample data, not connected yet)"))
        .children(SAMPLE_RULES.iter().enumerate().map(|(i, (name, detail))| {
            div()
                .flex()
                .justify_between()
                .items_center()
                .py_2()
                .border_b_1()
                .border_color(rgb(BORDER))
                .child(
                    div()
                        .flex()
                        .flex_col()
                        .child(div().font_weight(FontWeight::SEMIBOLD).child(name.to_string()))
                        .child(div().text_xs().text_color(rgb(MUTED)).child(detail.to_string())),
                )
                .child(switch(cx, ALERT_IDS[i], this.alerts_on[i], i, |s, i| s.alerts_on[i] = !s.alerts_on[i]))
        }));
    div()
        .flex()
        .gap_4()
        .child(rules)
        .child(panel().flex_1().min_w(px(0.)).child(section_title("Recent (sample)")).child(rows(&SAMPLE_HISTORY)))
}

fn setting_row(label: &str, hint: &str, control: AnyElement) -> impl IntoElement {
    div()
        .flex()
        .justify_between()
        .items_center()
        .py_2()
        .border_b_1()
        .border_color(rgb(BORDER))
        .child(
            div()
                .flex()
                .flex_col()
                .child(div().font_weight(FontWeight::SEMIBOLD).child(label.to_string()))
                .child(div().text_xs().text_color(rgb(MUTED)).child(hint.to_string())),
        )
        .child(control)
}

fn settings(this: &Spike) -> impl IntoElement {
    let value = |text: String| div().text_sm().text_color(rgb(MUTED)).child(text).into_any_element();
    panel()
        .child(setting_row(
            "Check every",
            "How often your AI tools are read. Saved in TokenPulse; change it there for now.",
            value(format!("{} min", this.data.refresh_secs / 60)),
        ))
        .child(setting_row(
            "Start with Windows",
            "Saved in TokenPulse; change it there for now.",
            value(if this.data.start_with_windows { "On".into() } else { "Off".into() }),
        ))
        .child(setting_row("Appearance", "Dark only for now. Light and system themes come with the theme port.", value("Dark".into())))
        .child(setting_row("Data folder", "Your history and settings stay on this PC.", value(this.data.data_dir.clone())))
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

        let content: AnyElement = match current_page {
            Page::Dashboard => dashboard(&self.data).into_any_element(),
            Page::Providers => providers(self, cx),
            Page::OpenCode => opencode(self, cx).into_any_element(),
            Page::Models => models(self, focused, cx).into_any_element(),
            Page::Analytics => analytics(self, cx).into_any_element(),
            Page::Sessions => sessions(self, cx).into_any_element(),
            Page::Alerts => alerts(self, cx).into_any_element(),
            Page::Settings => settings(self).into_any_element(),
        };

        let error_banner = self.data.error.clone().map(|e| {
            div()
                .p_3()
                .rounded_md()
                .bg(rgb(CARD))
                .border_1()
                .border_color(rgb(WARN))
                .text_sm()
                .text_color(rgb(WARN))
                .child(e)
        });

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
                    .flex_none()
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
                    // Without a minimum of 0, wide content pushes the page past the window edge.
                    .flex_1()
                    .min_w(px(0.))
                    .h_full()
                    .p_5()
                    .gap_4()
                    .child(
                        div()
                            .flex()
                            .justify_between()
                            .items_center()
                            .child(div().text_xl().font_weight(FontWeight::SEMIBOLD).child(current_page.title()))
                            .child(
                                div()
                                    .flex()
                                    .items_center()
                                    .gap_3()
                                    .child(muted(&format!("Read at {}", self.data.loaded_at)))
                                    .child(
                                        div()
                                            .id("refresh")
                                            .px_3()
                                            .py_1()
                                            .rounded_md()
                                            .border_1()
                                            .border_color(rgb(BORDER))
                                            .bg(rgb(CARD))
                                            .cursor_pointer()
                                            .child("Refresh")
                                            .on_click(cx.listener(|this, _event, _window, cx| {
                                                this.data = data::load();
                                                cx.notify();
                                            })),
                                    ),
                            ),
                    )
                    .children(error_banner)
                    // A new page starts at its top, because its id is new.
                    .child(
                        div()
                            .id(("page", current_page as usize))
                            .flex_1()
                            .min_h(px(0.))
                            .overflow_y_scroll()
                            .child(content),
                    ),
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

    // `--page <name>` opens that page first (names match the nav).
    let start_page = match args.iter().position(|a| a == "--page").and_then(|p| args.get(p + 1)).map(String::as_str) {
        Some("providers") => Page::Providers,
        Some("opencode") => Page::OpenCode,
        Some("models") => Page::Models,
        Some("analytics") => Page::Analytics,
        Some("sessions") => Page::Sessions,
        Some("alerts") => Page::Alerts,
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
                    data: data::load(),
                    model_tool: 0,
                    model_sort: 0,
                    search: String::new(),
                    search_focus: cx.focus_handle(),
                    provider_detail: None,
                    opencode_tab: 0,
                    analytics_range: 2,
                    session: 0,
                    alerts_on: [true, true, false],
                })
            },
        )
        .detach_and_log_err(cx);
        cx.activate(true);
    });
}
