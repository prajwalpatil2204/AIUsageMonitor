//! What each page of the dashboard looks like.

use super::input::{Kind, Moment};
use super::settings::{self, SECTIONS};
use super::theme::{icon_font, u, Theme};
use super::types::*;
use super::widgets::*;
use super::{with_ui, PageView, Ui};
use gpui::{div, prelude::*, AnyElement, App, Context, Div, Role, SharedString, Stateful, Window};
use std::rc::Rc;

pub const OPENCODE_RANGES: [&str; 4] = ["Last 7 days", "Last 30 days", "Last 90 days", "All time"];
const OPENCODE_TABS: [&str; 3] = ["Overall usage", "By provider", "By model"];
const MODEL_SORTS: [&str; 4] = ["Most tokens", "Most requests", "Highest cost", "Name"];
pub const ANALYTICS_RANGES: [&str; 5] = ["Last 7 days", "Last 14 days", "Last 30 days", "Last 90 days", "Last year"];
pub const ANALYTICS_BUCKETS: [&str; 4] = ["Hourly", "Daily", "Weekly", "Monthly"];
/// Fields of a new price: name, example, and how wide it is.
const PRICE_FIELDS: [(&str, &str, f32); 6] = [
    ("Model name or part of it", "claude-opus-4-5", 2.),
    ("Provider (optional)", "any", 2.),
    ("Input", "0", 1.),
    ("Output", "0", 1.),
    ("Cache write", "0", 1.),
    ("Cache read", "0", 1.),
];

/// Space between cards.
const GAP: f32 = 12.;
/// Width from which a page puts its side panel beside its main content.
const WIDE_ROOM: f32 = 860.;
/// The same for the sessions, whose table has more columns.
const SESSIONS_ROOM: f32 = 1200.;

/// What a click does.
fn act(action: impl Fn(&mut Ui, &mut Context<Ui>) + 'static) -> impl Fn(&mut Window, &mut App) + 'static {
    let action = Rc::new(action);
    move |_, cx| {
        let action = action.clone();
        with_ui(cx, move |ui, cx| action(ui, cx));
    }
}

/// A card with a title. The title also tells the parts of a page apart.
fn panel(t: &Theme, title: &str, note: &str) -> Stateful<Div> {
    named_card(t, title).child(heading(t, title.to_string(), note.to_string()))
}

fn panel_with(t: &Theme, title: &str, note: &str, end: impl IntoElement) -> Stateful<Div> {
    named_card(t, title).child(heading_with(t, title.to_string(), note.to_string(), end))
}

fn named_card(t: &Theme, name: &str) -> Stateful<Div> {
    card(t).id(SharedString::from(format!("card {name}")))
}

/// Two cards next to each other and equally high.
fn pair(weights: (f32, f32), left: Stateful<Div>, right: Stateful<Div>) -> Div {
    let fill = |weight, card: Stateful<Div>| share(weight).child(card.flex_grow(1.));
    beside(GAP).child(fill(weights.0, left)).child(fill(weights.1, right))
}

/// A chart, or a sentence when there is nothing to draw.
fn plot(t: &Theme, id: &'static str, chart: &Chart, missing: &str, note: &str) -> AnyElement {
    if chart.points.is_empty() {
        empty(t, missing, note).into_any_element()
    } else {
        Plot { id, chart: chart.clone() }.into_any_element()
    }
}

fn costs(t: &Theme, shown: bool, chart: &Chart, missing: &str) -> AnyElement {
    if shown {
        plot(t, "costs", chart, missing, "")
    } else {
        empty(t, "Cost estimates are turned off in Settings", "").into_any_element()
    }
}

/// How many cards of this width fit next to each other.
fn fitting(room: f32, width: f32, most: usize) -> usize {
    ((room / width) as usize).clamp(1, most)
}

/// Columns for the cards of limits. Four cards do not leave one alone in a row.
fn limit_columns(room: f32, cards: usize) -> usize {
    match fitting(room, 215., 4).min(cards) {
        3 if cards == 4 => 2,
        columns => columns,
    }
}

fn select(
    id: &'static str,
    label: &'static str,
    width: f32,
    options: Vec<String>,
    index: usize,
    choose: impl Fn(&mut Ui, usize, &mut Context<Ui>) + 'static,
) -> AnyElement {
    let choose = Rc::new(choose);
    let choose = move |index: usize, cx: &mut App| {
        let choose = choose.clone();
        with_ui(cx, move |ui, cx| choose(ui, index, cx));
    };
    Select { id: id.into(), label: label.into(), options, index, width, choose: Rc::new(choose) }.into_any_element()
}

fn strings(names: &[&str]) -> Vec<String> {
    names.iter().map(|name| name.to_string()).collect()
}

/// "All" and the names of a filter, and the place of the chosen one.
fn filter<'a>(all: &str, names: impl Iterator<Item = (&'a String, &'a String)>, chosen: Option<&String>) -> (Vec<String>, usize) {
    let (mut options, mut index) = (vec![all.to_string()], 0);
    for (key, name) in names {
        if Some(key) == chosen {
            index = options.len();
        }
        options.push(name.clone());
    }
    (options, index)
}

fn open_provider(id: &str, cx: &mut App) {
    let id = id.to_string();
    with_ui(cx, move |ui, cx| ui.open_provider(&id, cx));
}

/// Title of the current page, its explanation, and its own controls.
pub fn title(ui: &Ui, t: &Theme) -> (String, String, Vec<AnyElement>) {
    let view = &ui.view;
    let simple = |title: &str, note: &str| (title.to_string(), note.to_string(), Vec::new());
    match view.page {
        Page::Dashboard => match &ui.shown {
            Some(PageView::Dashboard(d)) => simple("Dashboard", &d.updated),
            _ => simple("Dashboard", ""),
        },
        Page::Providers => simple("Providers", ""),
        Page::Provider => match &ui.shown {
            Some(PageView::Provider(p)) => simple(&p.name, &p.description),
            _ => simple("Provider", ""),
        },
        Page::Opencode => {
            let range = select("range", "Period", 150., strings(&OPENCODE_RANGES), view.opencode_range, |ui, i, cx| {
                ui.choose(cx, |v| {
                    v.opencode_range = i;
                    v.pages.clear();
                })
            });
            let note = "Claude requests made through OpenCode also appear under Claude Code, and count once in the totals.";
            ("OpenCode".into(), note.into(), vec![range])
        }
        Page::Models => simple("Models", ""),
        Page::Analytics => {
            let (names, index) = filter(
                "All providers",
                view.analytics_providers.iter().map(|p| (&p.0, &p.1)),
                view.analytics_provider.as_ref(),
            );
            let controls = vec![
                select("range", "Period", 135., strings(&ANALYTICS_RANGES), view.analytics_days, |ui, i, cx| {
                    ui.choose(cx, |v| v.analytics_days = i)
                }),
                select("bucket", "Group by", 105., strings(&ANALYTICS_BUCKETS), view.analytics_bucket, |ui, i, cx| {
                    ui.choose(cx, |v| v.analytics_bucket = i)
                }),
                select("provider", "Provider", 160., names, index, |ui, i, cx| {
                    ui.choose(cx, |v| v.analytics_provider = super::picked(&v.analytics_providers, i).map(|p| p.0))
                }),
            ];
            ("Analytics".into(), String::new(), controls)
        }
        Page::Sessions => {
            let (names, index) =
                filter("All tools", view.session_tools.iter().map(|p| (&p.0, &p.1)), view.session_tool.as_ref());
            let tool = select("tool", "Tool", 170., names, index, |ui, i, cx| {
                ui.choose(cx, |v| {
                    v.session_tool = super::picked(&v.session_tools, i).map(|t| t.0);
                    v.session = None;
                    v.pages.clear();
                })
            });
            ("Sessions".into(), String::new(), vec![tool])
        }
        Page::Alerts => {
            let read = button("read", "Mark all read").on(t, act(|ui, cx| ui.mark_read(cx)));
            ("Alerts".into(), String::new(), vec![read])
        }
        Page::Settings => simple("Settings", "Changes are saved right away."),
    }
}

/// Everything below the title. `room` is the width there is.
pub fn content(ui: &Ui, t: &Theme, room: f32) -> AnyElement {
    let page = column(GAP);
    let page = match &ui.shown {
        // Loading takes a moment only, so nothing is said about it.
        None => page,
        Some(PageView::Dashboard(v)) => dashboard(page, t, v, room),
        Some(PageView::Providers(cards)) => page.child(
            grid(fitting(room, 380., 3), cards.iter().map(|card| provider_card(t, card))),
        ),
        Some(PageView::Provider(v)) => provider(page, ui, t, v, room),
        Some(PageView::OpenCode(v)) => opencode(page, ui, t, v, room),
        Some(PageView::Models(v)) => models(page, ui, t, v, room),
        Some(PageView::Analytics(v)) => analytics(page, t, v),
        Some(PageView::Sessions(v)) => sessions(page, t, v, room),
        Some(PageView::Alerts(v)) => alerts(page, ui, t, v),
        Some(PageView::Settings(v)) => settings_page(page, ui, t, v, room),
    };
    page.into_any_element()
}

fn quota_cards(t: &Theme, blocks: &[QuotaBlock], room: f32) -> Div {
    // Providers without a limit come last, so that the numbers stay together.
    let (with, without): (Vec<_>, Vec<_>) = blocks.iter().partition(|block| !block.rows.is_empty());
    let cards: Vec<AnyElement> = with.into_iter().chain(without).flat_map(|block| limits(t, block, true)).collect();
    // Few cards share the whole width.
    grid(limit_columns(room, cards.len()), cards)
}

fn dashboard(page: Div, t: &Theme, v: &DashboardView, room: f32) -> Div {
    let head = (!v.blocks.is_empty()).then(|| heading_with(t, "Subscription limits", "", badge(t, &v.reported)));
    let limits = if v.blocks.is_empty() {
        empty(t, "No limits yet. Choose Collect now", "Percentages are never estimated from token counts.")
            .into_any_element()
    } else {
        quota_cards(t, &v.blocks, room).into_any_element()
    };
    let usage = panel(t, "Token usage, last 14 days", "")
        .child(plot(t, "usage", &v.usage, "No usage in the last 14 days", ""));
    let cost = panel(t, "Cost trend", "Estimates from list prices, and cost reported by providers.")
        .child(costs(t, v.show_costs, &v.costs, "No cost data yet"));
    let models = panel(t, "Top models, 7 days", "").map(|d| {
        if v.models.is_empty() {
            d.child(empty(t, "No model usage yet", ""))
        } else {
            d.child(items(t, &v.models, None))
        }
    });
    let providers = panel(t, "Providers, 7 days", "").map(|d| {
        if v.providers.is_empty() {
            d.child(empty(t, "No provider usage yet", ""))
        } else {
            d.child(items(t, &v.providers, Some(open_provider)))
        }
    });
    let connections = panel(t, "Connections", "What each tool delivers on this computer.")
        .when(!v.attention.is_empty(), |d| {
            d.child(banner(t, &Tag { text: v.attention.clone(), tone: Tone::Warn }, None))
        })
        .child(div().flex().flex_col().children(v.health.iter().enumerate().map(|(i, card)| connection(t, card, i == 0))));
    // Until something has been recorded, the charts would only be empty frames.
    let idle = v.usage.points.is_empty() && v.models.is_empty() && v.providers.is_empty();
    let charts = if idle {
        named_card(t, "usage")
            .child(empty(t, "No usage recorded yet", "Charts and rankings appear after your first request."))
            .into_any_element()
    } else {
        pair((2., 1.), usage, cost).into_any_element()
    };
    let rankings = (!idle).then(|| pair((1., 1.), models, providers));
    page.children(head)
        .child(limits)
        .child(tiles(t, fitting(room, 200., 4), &v.tiles))
        .child(charts)
        .children(rankings)
        .child(connections)
        .child(small(t, v.disclaimer.clone()).text_size(u(11.)))
}

/// One line about a provider.
fn connection(t: &Theme, card: &ProviderCard, first: bool) -> Stateful<Div> {
    let id = card.id.clone();
    let text = if card.message.is_empty() { &card.description } else { &card.message };
    line(14.)
        .id(SharedString::from(format!("connection {}", card.id)))
        .role(Role::Button)
        .aria_label(format!("{}, {}, {}", card.name, card.state.text, card.activity))
        .focusable()
        .tab_stop(true)
        .cursor_pointer()
        .min_h(u(38.))
        .px(u(6.))
        .when(!first, |d| d.border_t_1().border_color(t.line))
        .hover(|s| s.bg(t.hover()))
        .focus_visible(|s| s.bg(t.soft))
        .on_click(move |_, _, cx| open_provider(&id, cx))
        .child(div().flex_none().w(u(150.)).truncate().font_weight(MEDIUM).child(card.name.clone()))
        .child(div().flex().flex_none().w(u(110.)).child(badge(t, &card.state)))
        .child(small(t, text.clone()).flex_1().min_w_0().truncate())
        .child(small(t, card.activity.clone()).flex_none())
}

fn provider_card(t: &Theme, provider: &ProviderCard) -> Stateful<Div> {
    let (id, switch_id) = (provider.id.clone(), format!("provider:{}", provider.id));
    let change = {
        let id = switch_id.clone();
        move |on: bool, cx: &mut App| {
            let id = id.clone();
            with_ui(cx, move |ui, cx| ui.on_change(&id, settings::Change::On(on), cx));
        }
    };
    let top = line(8.)
        .child(div().min_w_0().truncate().text_size(u(14.)).font_weight(STRONG).child(provider.name.clone()))
        .child(badge(t, &provider.state))
        .when(!provider.plan.is_empty(), |d| {
            d.child(badge(t, &Tag { text: provider.plan.clone(), tone: Tone::Info }))
        })
        .child(div().flex_1())
        .child(switch(t, &switch_id, &format!("Collect {}", provider.name), provider.enabled, change));
    let abilities = div().flex().flex_wrap().gap_x(u(14.)).gap_y(u(2.)).children(provider.abilities.iter().map(|ability| {
        let has = ability.tone == Tone::Ok;
        let (symbol, color) = if has { ("\u{e73e}", t.tone(Tone::Ok)) } else { ("\u{e711}", t.subtle) };
        line(5.)
            .child(div().font_family(icon_font()).text_size(u(10.)).text_color(color).child(symbol))
            .child(small(t, ability.label.clone()).when(has, |d| d.text_color(t.ink)))
    }));
    let details = button("details", "Details").small().hint(format!("Details of {}", provider.name));
    named_card(t, &provider.id)
        .gap(u(10.))
        .child(top)
        .child(small(t, provider.description.clone()).text_color(t.muted))
        .child(abilities)
        .when(!provider.message.is_empty(), |d| {
            d.child(small(t, provider.message.clone()).p(u(9.)).rounded(u(6.)).bg(t.soft).text_color(t.muted))
        })
        .when(!provider.error.is_empty(), |d| {
            d.child(small(t, provider.error.clone()).text_color(t.tone(Tone::Danger)))
        })
        // Cards in a row are equally high, and their last lines are level.
        .child(div().flex_1())
        .child(
            line(8.)
                .child(small(t, provider.activity.clone()).flex_1().min_w_0().truncate())
                .child(details.on(t, move |_, cx| open_provider(&id, cx))),
        )
}

fn provider(page: Div, ui: &Ui, t: &Theme, v: &ProviderView, room: f32) -> Div {
    let title = heading(t, "Limits", "What the provider reports, kept apart from usage measured on this computer.");
    let wide = room >= WIDE_ROOM;
    // The room of the limits and of what is measured, which are below each other.
    let main = if wide { (room - GAP) * 2. / 3. } else { room };
    let limits = if v.has_quota {
        let cards = limits(t, &v.quota, false);
        grid(limit_columns(main, cards.len()), cards).into_any_element()
    } else {
        named_card(t, "limits").child(empty(t, "No limits recorded for this provider", "")).into_any_element()
    };
    let measured = v.local.iter().map(|item| Tile {
        label: item.title.clone(),
        value: item.value.clone(),
        hint: item.value_sub.clone(),
        ..Default::default()
    });
    let measured: Vec<Tile> = measured.collect();

    let connection = panel(t, "Connection", "").child(facts(t, &v.facts));
    let files = panel(t, "Files read", "They are never changed.")
        .child(small(t, v.sources.clone()).text_color(t.muted));
    let left = column(GAP).child(title).child(limits).when(!measured.is_empty(), |d| {
        d.child(heading(t, "Measured on this computer", "From local usage records. Not a limit."))
            .child(tiles(t, fitting(main, 150., 4), &measured))
    });
    let right = column(GAP).child(connection).child(files);
    let top = if wide {
        beside(GAP).child(share(2.).child(left)).child(share(1.).child(right))
    } else {
        column(GAP).child(left).child(right)
    };
    let usage = panel(t, "Token usage, 30 days", "")
        .child(plot(t, "usage", &v.usage, "No usage in the last 30 days", ""));
    let history = panel(t, "Limit history", "")
        .child(plot(t, "history", &v.history, "No history yet", "It builds up with every collection."));
    let models = panel(t, "Models used, 30 days", "").map(|d| {
        if v.models.is_empty() {
            d.child(empty(t, "No models used in the last 30 days", ""))
        } else {
            d.child(items(t, &v.models, None))
        }
    });

    let back = button("back", "Back to providers").icon("\u{e72b}").small();
    page.child(div().flex().child(back.on(t, act(|ui, cx| ui.go_to(Page::Providers, cx)))))
        .when(!v.banner.text.is_empty(), |d| d.child(banner(t, &v.banner, None)))
        .child(top)
        .child(pair((2., 1.), usage, history))
        .child(models)
        .when(v.needs_secret || !v.fields.is_empty(), |d| d.child(configuration(ui, t, v)))
        .when(v.is_claude, |d| d.child(claude_snippet(t, &v.snippet)))
}

fn configuration(ui: &Ui, t: &Theme, v: &ProviderView) -> Stateful<Div> {
    let note = "Changes save as you leave a field. Keys are encrypted by Windows and never written to the database or logs.";
    let docs = v.docs_url.clone();
    let docs = (!docs.is_empty())
        .then(|| button("docs", "Provider docs").on(t, move |_, _| crate::win::open(&docs)));
    let secret = v.needs_secret.then(|| {
        let kind = Kind {
            label: "API key or token".into(),
            placeholder: if v.has_secret { "A key is stored" } else { "Paste the key" }.into(),
            secret: true,
            ..Default::default()
        };
        let field = Field {
            id: "secret".into(),
            kind,
            width: 280.,
            stored: ui.secret.clone().into(),
            on_event: Rc::new(|moment, text, cx| {
                if moment == Moment::Edited {
                    let text = text.to_string();
                    with_ui(cx, move |ui, cx| {
                        ui.secret = text;
                        cx.notify();
                    });
                }
            }),
        };
        let store = button("store", "Store").primary().hint("Store key").enabled(!ui.secret.trim().is_empty());
        line(10.)
            .py(u(4.))
            .child(div().flex_1().font_weight(MEDIUM).child("API key or token"))
            .child(field)
            .child(store.on(t, act(|ui, cx| ui.store_secret(cx))))
            .when(v.has_secret, |d| {
                d.child(button("clear", "Remove key").on(t, act(|ui, cx| ui.clear_secret(cx))))
            })
    });
    panel_with(t, "Configuration", note, line(0.).children(docs)).children(secret).child(settings(t, &v.fields))
}

fn claude_snippet(t: &Theme, snippet: &str) -> Stateful<Div> {
    let note = "Claude Code does not save its limits to disk. Add the snippet to ~/.claude/settings.json yourself, and \
                TokenPulse reads the 5-hour and weekly limits from it. TokenPulse never changes your Claude settings.";
    let end = if snippet.is_empty() {
        button("show", "Show snippet").on(t, act(|ui, cx| ui.show_snippet(cx)))
    } else {
        let text = snippet.to_string();
        button("copy", "Copy snippet").on(t, act(move |ui, cx| ui.copy(text.clone(), cx)))
    };
    panel_with(t, "Optional: Claude limits without OpenCode", note, end).when(!snippet.is_empty(), |d| {
        d.child(
            div()
                .id("snippet")
                .p(u(10.))
                .rounded(u(6.))
                .bg(t.content)
                .border_1()
                .border_color(t.line)
                .font_family("Consolas")
                .text_size(u(12.))
                .line_height(u(17.))
                .child(snippet.to_string()),
        )
    })
}

fn opencode(page: Div, ui: &Ui, t: &Theme, v: &OpenCodeView, room: f32) -> Div {
    let columns = fitting(room, 200., 4);
    let page = page.child(tiles(t, columns, &v.tiles)).when(!v.blocks.is_empty(), |d| {
        d.child(heading(t, "Usage remaining", v.quota_note.clone())).child(quota_cards(t, &v.blocks, room))
    });
    let tabs = segments(t, "tabs", &OPENCODE_TABS, ui.view.opencode_tab, |i, cx| {
        with_ui(cx, move |ui, cx| {
            ui.view.opencode_tab = i;
            cx.notify();
        })
    });
    let page = page.child(div().flex().child(tabs));
    if !v.has_usage {
        return page.child(named_card(t, "none").child(empty(
            t,
            "No OpenCode usage in this period",
            "Use OpenCode once, or choose a longer period, and every provider and model it calls appears here.",
        )));
    }
    match ui.view.opencode_tab {
        0 => page.child(tiles(t, columns, &v.totals)).child(
            panel(t, "Overall OpenCode usage", &v.shared_note).child(plot(t, "usage", &v.usage, "No usage in this period", "")),
        ),
        1 => page.child(panel(t, "Usage by provider", "Choose one to see its details.").child(table(t, &v.providers))),
        _ => page
            .child(panel(t, "Usage by model", "").child(table(t, &v.models)))
            .when(!v.switches.is_empty(), |d| {
                d.child(panel(t, "Sessions that switched models", "").child(items(t, &v.switches, None)))
            })
            .child(panel(t, "Sessions", "").child(table(t, &v.sessions))),
    }
}

fn models(page: Div, ui: &Ui, t: &Theme, v: &ModelsView, room: f32) -> Div {
    let view = &ui.view;
    let (names, index) =
        filter("All providers", view.model_providers.iter().map(|p| (p, p)), view.model_provider.as_ref());
    let controls = line(8.)
        .child(Search {
            label: "Search models",
            width: 210.,
            on_edit: |text, cx| {
                let text = text.trim().to_lowercase();
                with_ui(cx, move |ui, cx| ui.filter("models", cx, |v| v.model_search = text));
            },
        })
        .child(select("provider", "Provider", 170., names, index, |ui, i, cx| {
            ui.filter("models", cx, |v| v.model_provider = super::picked(&v.model_providers, i))
        }))
        .child(select("sort", "Sort by", 150., strings(&MODEL_SORTS), view.model_sort, |ui, i, cx| {
            ui.filter("models", cx, |v| v.model_sort = i)
        }));
    let list = panel_with(t, "Model list", "", controls).map(|d| {
        if v.table.rows.is_empty() {
            d.child(empty(t, "No models found", "Models appear here as soon as one of your AI tools has used them."))
        } else {
            d.child(table(t, &v.table))
        }
    });
    let wide = room >= WIDE_ROOM;
    let shares = panel(t, "Tokens by model", "").child(if wide { narrow_bars(t, &v.bars) } else { bars(t, &v.bars) });
    let detail = v.has_detail.then(|| panel(t, &v.detail_title, &v.detail_sub).child(facts(t, &v.detail_facts)));
    let side = column(GAP).children(detail).when(!v.bars.is_empty(), |d| d.child(shares));
    let page = page.child(tiles(t, 4, &v.tiles));
    if !v.has_detail && v.bars.is_empty() {
        page.child(list)
    } else if wide {
        page.child(beside(GAP).child(share(3.).child(list)).child(share(1.).child(side)))
    } else {
        page.child(list).child(side)
    }
}

fn analytics(page: Div, t: &Theme, v: &AnalyticsView) -> Div {
    let tokens = panel(t, "Tokens", &v.per).child(plot(t, "usage", &v.usage, "No usage in this period", ""));
    let cost = panel(t, "Cost", "Estimates from list prices, and cost reported by providers.")
        .child(costs(t, v.show_costs, &v.costs, "No cost data in this period"));
    let chart = |title: &str, list: &[Bar], missing: &str| {
        panel(t, title, "").map(|d| {
            if list.is_empty() {
                d.child(empty(t, missing, ""))
            } else {
                d.child(bars(t, list))
            }
        })
    };
    let providers = chart("Tokens by provider", &v.providers, "No provider usage in this period");
    let models = chart("Tokens by model", &v.models, "No model usage in this period");
    let folders = "The folder each tool worked in. Folders with the same name count as one project.";
    page.child(tiles(t, 4, &v.tiles))
        .child(pair((1., 1.), tokens, cost))
        .child(pair((1., 1.), providers, models))
        .when(!v.projects.rows.is_empty(), |d| d.child(panel(t, "Projects", folders).child(table(t, &v.projects))))
        .when(!v.table.rows.is_empty(), |d| {
            let note = "Costs are estimates unless the provider reported its own.";
            d.child(panel(t, "All models", note).child(table(t, &v.table)))
        })
}

fn sessions(page: Div, t: &Theme, v: &SessionsView, room: f32) -> Div {
    let list = panel(t, "Session history", "").map(|d| {
        if v.table.rows.is_empty() {
            d.child(empty(t, "No sessions recorded yet", "Sessions appear here once you have used one of your AI tools."))
        } else {
            d.child(table(t, &v.table))
        }
    });
    let wide = room >= SESSIONS_ROOM;
    let details = v.has_detail.then(|| {
        let close = button("close", "").icon("\u{e711}").hint("Close session details").ghost().small();
        let close = close.on(t, act(|ui, cx| ui.choose(cx, |v| v.session = None)));
        let models = column(6.).child(small(t, "Models in this session")).child(items(t, &v.detail_models, None));
        let facts = facts(t, &v.detail_facts);
        let content = if wide {
            column(16.).child(facts).child(models)
        } else {
            beside(32.).child(share(1.).child(facts)).child(share(1.).child(models))
        };
        panel_with(t, "Session details", &v.detail_id, close).child(content)
    });
    let page = page.child(tiles(t, 4, &v.tiles));
    match details {
        Some(details) if wide => page.child(beside(GAP).items_start().child(share(2.).child(list)).child(share(1.).child(details))),
        Some(details) => page.child(details).child(list),
        None => page.child(list),
    }
}

fn alerts(page: Div, ui: &Ui, t: &Theme, v: &AlertsView) -> Div {
    let add = line(8.)
        .flex_wrap()
        .pt(u(12.))
        .border_t_1()
        .border_color(t.line)
        .child(div().flex_1().min_w(u(120.)).font_weight(MEDIUM).child("Add a warning at"))
        .child(Number {
            id: "new warning".into(),
            label: "new warning in percent".into(),
            value: ui.new_warning,
            range: (1, 100),
            step: 5,
            change: Rc::new(|value, cx| {
                with_ui(cx, move |ui, cx| {
                    ui.new_warning = value;
                    cx.notify();
                })
            }),
        })
        .child(small(t, "% used"))
        .child(button("add", "Add").primary().hint("Add warning").on(t, act(|ui, cx| ui.add_threshold(cx))));
    let warnings = panel(t, "Limit warnings", "Warn when a limit reaches this share. Only the highest one is announced.")
        .map(|d| {
            if v.thresholds.is_empty() {
                d.child(empty(t, "No warnings set", ""))
            } else {
                d.child(settings(t, &v.thresholds))
            }
        })
        .child(add);
    let events = panel(t, "Other events", "").child(settings(t, &v.events));
    let history = panel(t, "Notification history", "").map(|d| {
        if v.history.rows.is_empty() {
            d.child(empty(t, "No notifications yet", ""))
        } else {
            d.child(table(t, &v.history))
        }
    });
    page.child(pair((1., 1.), warnings, events)).child(history)
}

/// The file with the licenses, which the installer puts next to the app.
fn licenses() -> Option<&'static str> {
    static FILE: std::sync::OnceLock<Option<String>> = std::sync::OnceLock::new();
    let find = || {
        let file = std::env::current_exe().ok()?.with_file_name("licenses.html");
        file.exists().then(|| file.display().to_string())
    };
    FILE.get_or_init(find).as_deref()
}

fn setting_card(t: &Theme, card: &SettingCard) -> Stateful<Div> {
    panel(t, &card.title, &card.subtitle)
        .when(!card.facts.is_empty(), |d| d.child(facts(t, &card.facts)))
        .when(!card.rows.is_empty(), |d| d.child(settings(t, &card.rows)))
        .when(!card.buttons.is_empty(), |d| {
            d.child(div().flex().flex_wrap().gap(u(8.)).children(card.buttons.iter().map(|one| {
                let key = one.key.clone();
                button(one.key.clone(), one.title.clone()).on(t, act(move |ui, cx| ui.on_button(&key, cx)))
            })))
        })
        .when(!card.note.is_empty(), |d| d.child(small(t, card.note.clone())))
}

fn settings_page(page: Div, ui: &Ui, t: &Theme, v: &SettingsView, room: f32) -> Div {
    let section = ui.view.section;
    let sections = segments(t, "sections", &SECTIONS, section, |i, cx| {
        with_ui(cx, move |ui, cx| {
            ui.view.section = i;
            ui.go_to(Page::Settings, cx);
        })
    });
    let author = (section == settings::ABOUT).then(|| {
        let made = format!("Developed by {}", env!("CARGO_PKG_AUTHORS"));
        let open = licenses().map(|path| {
            div().flex().child(button("licenses", "Licenses of the libraries").on(t, move |_, _| crate::win::open(path)))
        });
        panel(t, &made, &format!("TokenPulse {}, MIT License.", aim_core::APP_VERSION))
            .child(small(t, "The dashboard is drawn with GPUI by Zed Industries, Apache License 2.0."))
            .children(open)
    });
    let left = v.left.iter().map(|card| setting_card(t, card));
    let right = v.right.iter().map(|card| setting_card(t, card)).chain(author);
    let cards = if room >= 760. {
        // Next to each other, and each as high as it needs to be.
        div()
            .flex()
            .items_start()
            .gap(u(GAP))
            .child(share(1.).gap(u(GAP)).children(left))
            .child(share(1.).gap(u(GAP)).children(right))
    } else {
        column(GAP).children(left).children(right)
    };
    page.child(div().flex().child(sections))
        .when(!v.left.is_empty() || !v.right.is_empty(), |d| d.child(cards))
        .when(section == settings::PRICING, |d| d.child(price_form(ui, t)))
        .when(!v.table_title.is_empty(), |d| {
            d.child(panel(t, &v.table_title, &v.table_note).child(table(t, &v.table)))
        })
}

fn price_form(ui: &Ui, t: &Theme) -> Stateful<Div> {
    let fields = PRICE_FIELDS.iter().enumerate().map(|(i, (label, example, weight))| {
        let field = Field {
            id: SharedString::from(format!("price {i}")),
            kind: Kind { label: (*label).into(), placeholder: (*example).into(), ..Default::default() },
            width: 0.,
            stored: ui.price[i].clone().into(),
            on_event: Rc::new(move |moment, text, cx| {
                if moment == Moment::Edited {
                    let text = text.to_string();
                    with_ui(cx, move |ui, cx| {
                        ui.price[i] = text;
                        cx.notify();
                    });
                }
            }),
        };
        share(*weight).gap(u(4.)).child(small(t, *label).truncate().text_color(t.muted)).child(field)
    });
    let add = button("add", "Add").primary().hint("Add price").enabled(!ui.price[0].trim().is_empty());
    panel(t, "Add a price", "US dollars per million tokens. It replaces the built-in price for matching models.").child(
        beside(10.).items_end().children(fields).child(add.on(t, act(|ui, cx| ui.add_price(cx)))),
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_filter_starts_with_all() {
        let names = strings(&["claude", "codex"]);
        let of = |chosen: Option<&String>| filter("All tools", names.iter().map(|n| (n, n)), chosen);
        assert_eq!(of(None), (strings(&["All tools", "claude", "codex"]), 0));
        assert_eq!(of(Some(&names[1])).1, 2);
        assert_eq!(of(Some(&"gone".to_string())).1, 0);
    }

    #[test]
    fn cards_use_the_room_there_is() {
        assert_eq!([100., 480., 900., 5000.].map(|room| fitting(room, 230., 4)), [1, 2, 3, 4]);
    }

    #[test]
    fn four_limits_leave_no_hole() {
        assert_eq!([500., 700., 900.].map(|room| limit_columns(room, 4)), [2, 2, 4]);
        assert_eq!([700., 900.].map(|room| limit_columns(room, 3)), [3, 3]);
        assert_eq!(limit_columns(900., 1), 1);
    }

    #[test]
    fn lists_match_what_they_stand_for() {
        assert_eq!(OPENCODE_RANGES.len(), super::super::RANGES.len());
        assert_eq!(ANALYTICS_RANGES.len(), super::super::ANALYTICS_DAYS.len());
        assert_eq!(ANALYTICS_BUCKETS.len(), super::super::BUCKETS.len());
    }
}
