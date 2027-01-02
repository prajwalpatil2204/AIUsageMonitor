//! The dashboard, and what the tray icon, the overlay and the taskbar rings show.
//!
//! Everything here runs on the main thread. Database work runs on one worker
//! thread and hands its result back, so the interface never waits for a
//! collection. The dashboard window only exists while it is open, and the
//! graphics card is only used then, which keeps memory low.

// The Linux overlay. macOS has no overlay yet, so it is left out there.
#[cfg(all(not(windows), not(target_os = "macos")))]
mod linux_overlay;
mod input;
mod pages;
mod panels;
mod settings;
mod theme;
pub mod types;
mod views;
mod widgets;

use crate::backend::{self, ProviderDetail, ProviderInfo};
use crate::format as f;
use crate::overlay;
#[cfg(windows)]
use crate::rings;
use crate::state::{monitor_status, run_collection, start_background_workers, AppState};
use crate::tray;
use crate::win;
use aim_core::db::repo::queries::{AlertConfigRow, NotificationRow, SessionRow, UsageFilter};
use aim_core::engine::MonitorStatus;
use aim_core::pricing::PriceRow;
use aim_core::quota::QuotaOverview;
use aim_core::settings::{AppSettings, Material};
use aim_core::types::{AlertKind, Theme as ThemeSetting};
use aim_core::usage::{DashboardSummary, ModelDirectoryEntry, OpenCodeOverview, SessionDetail};
use chrono::Utc;
use futures::channel::mpsc::{unbounded, UnboundedSender};
use futures::StreamExt as _;
use gpui::{
    actions, div, img, point, prelude::*, px, size, AnyElement, AnyWindowHandle, App, AsyncApp, Bounds, Context, Div, Entity,
    FocusHandle, Global, GraphicalEnvironment, Hsla, Image, ImageFormat, KeyBinding, QuitMode, Role, ScrollHandle, Stateful,
    Task, TitlebarOptions, Window, WindowBounds, WindowControlArea, WindowOptions, WindowingRequest,
};
use settings::{Change, Extra};
use std::collections::HashMap;
use std::sync::mpsc::{channel, Sender};
use std::sync::{Arc, OnceLock};
use std::time::Duration;
use theme::{text_font, u, Theme};
use types::*;
use views::Pages;
use widgets::{banner, button, column, icon, line, small, Scrollbar, STRONG};

const RANGES: [i64; 4] = [7, 30, 90, 3650];
const ANALYTICS_DAYS: [i64; 5] = [7, 14, 30, 90, 365];
const BUCKETS: [&str; 4] = ["hour", "day", "week", "month"];
const TICK: Duration = Duration::from_secs(5);
/// Ticks between periodic reloads (6 x 5 s = 30 s).
const RELOAD_TICKS: u32 = 6;
/// How often the rings follow changes of the taskbar that Windows does not announce.
const RINGS_CHECK: Duration = Duration::from_secs(1);
/// How long the pointer rests on a ring before the info box appears.
#[cfg(windows)]
const HINT_DELAY: Duration = Duration::from_millis(350);
const SAVE_DELAY: Duration = Duration::from_millis(400);
const NOTICE_TIME: Duration = Duration::from_secs(8);

/// Wanted and smallest size of the window in logical pixels.
const WINDOW: (f64, f64) = (1180.0, 760.0);
const SMALLEST: (f32, f32) = (760.0, 480.0);
/// Width of the menu, and below which width of the window it only has icons.
const MENU: f32 = 232.0;
const MENU_ICONS: f32 = 60.0;
const MENU_FROM: f32 = 960.0;
/// Space around the page.
const EDGE: f32 = 20.0;

actions!(dashboard, [NextField, PreviousField, PageUp, PageDown]);

type Job = Box<dyn FnOnce(&AppState) + Send>;
type UiJob = Box<dyn FnOnce(&mut Ui, &mut Context<Ui>) + Send>;
type Outcome<T> = Result<T, String>;

static POST: OnceLock<UnboundedSender<UiJob>> = OnceLock::new();

/// Runs `job` on the main thread soon. Can be called from any thread, and also
/// while Windows or GPUI is in the middle of something.
fn post(job: impl FnOnce(&mut Ui, &mut Context<Ui>) + Send + 'static) {
    if let Some(sender) = POST.get() {
        let _ = sender.unbounded_send(Box::new(job));
    }
}

struct Handle(Entity<Ui>);

impl Global for Handle {}

/// Runs `action` now, for what happens inside the window.
fn with_ui(cx: &mut App, action: impl FnOnce(&mut Ui, &mut Context<Ui>)) {
    let ui = cx.global::<Handle>().0.clone();
    ui.update(cx, action);
}

/// Opens the dashboard. Can be called from any thread.
pub fn request_show() {
    post(|ui, cx| ui.open_main(None, cx));
}

/// Shows or hides the overlay. Can be called from any thread.
fn request_toggle_overlay() {
    post(|ui, cx| ui.toggle_overlay(cx));
}

/// Moves the rings to the free room on the taskbar. Can be called from any thread.
#[cfg(windows)]
fn request_place_rings() {
    post(|_, cx| panels::later(cx, |p| p.place_rings()));
}

/// Shows changed data. Can be called from any thread.
pub fn request_reload() {
    post(|ui, cx| {
        ui.show_overlay(false, cx);
        ui.reload(cx);
        ui.reload_overlay();
        cx.notify();
    });
}

/// Finds a page by its name in the menu, and for "settings/3" one of its parts.
fn page_named(name: &str) -> Option<(Page, usize)> {
    let (page, section) = name.split_once('/').unwrap_or((name, "0"));
    let found = MENU_ITEMS.iter().find(|item| item.1.eq_ignore_ascii_case(page))?;
    Some((found.0, section.parse().ok().filter(|i| *i < settings::SECTIONS.len())?))
}

/// Runs the app until the user ends it. `page` is opened first if there is one.
pub fn run(state: Arc<AppState>, autostarted: bool, page: Option<String>) -> Result<(), String> {
    let (jobs, inbox) = channel::<Job>();
    let worker_state = state.clone();
    std::thread::Builder::new()
        .name("aim-queries".into())
        .spawn(move || inbox.into_iter().for_each(|job| job(&worker_state)))
        .map_err(|e| e.to_string())?;
    let (sender, mut posted) = unbounded::<UiJob>();
    let _ = POST.set(sender);

    // Without a window the graphics card is left alone, see `open_window`.
    let app = gpui_platform::application()
        .with_windowing(WindowingRequest::Headless)
        .with_quit_mode(QuitMode::Explicit);
    app.run(move |cx: &mut App| {
        input::bind_keys(cx);
        cx.bind_keys([
            KeyBinding::new("tab", NextField, None),
            KeyBinding::new("shift-tab", PreviousField, None),
            KeyBinding::new("pageup", PageUp, None),
            KeyBinding::new("pagedown", PageDown, None),
        ]);
        let ui = cx.new(|cx| Ui::new(state.clone(), jobs, cx));
        cx.set_global(Handle(ui.clone()));
        ui.update(cx, |ui, cx| ui.start(autostarted, page.as_deref().and_then(page_named), cx));
        cx.spawn(async move |cx| {
            while let Some(job) = posted.next().await {
                ui.update(cx, |ui, cx| job(ui, cx));
            }
        })
        .detach();
        start_background_workers(&state);
    });
    Ok(())
}

/// What the user chose on the pages.
struct ViewState {
    page: Page,
    provider: String,
    opencode_tab: usize,
    opencode_range: usize,
    model_search: String,
    model_provider: Option<String>,
    model_sort: usize,
    analytics_days: usize,
    analytics_bucket: usize,
    analytics_provider: Option<String>,
    session_tool: Option<String>,
    session: Option<String>,
    model: Option<String>,
    section: usize,
    pages: Pages,
    snippet: String,
    /// Values behind the entries of the filter lists, without "all".
    model_providers: Vec<String>,
    analytics_providers: Vec<(String, String)>,
    session_tools: Vec<(String, String)>,
}

impl Default for ViewState {
    fn default() -> Self {
        ViewState {
            page: Page::Dashboard,
            provider: String::new(),
            opencode_tab: 0,
            opencode_range: 1,
            model_search: String::new(),
            model_provider: None,
            model_sort: 0,
            analytics_days: 1,
            analytics_bucket: 1,
            analytics_provider: None,
            session_tool: None,
            session: None,
            model: None,
            section: 0,
            pages: Pages::new(),
            snippet: String::new(),
            model_providers: Vec::new(),
            analytics_providers: Vec::new(),
            session_tools: Vec::new(),
        }
    }
}

enum PageData {
    Dashboard(Box<(DashboardSummary, QuotaOverview, Vec<ProviderInfo>)>),
    Providers(Vec<ProviderInfo>),
    Provider(Box<ProviderDetail>),
    OpenCode(Box<OpenCodeOverview>),
    Models(Vec<ModelDirectoryEntry>),
    Analytics(Box<backend::AnalyticsResponse>, Vec<ProviderInfo>),
    Sessions { shown: Vec<SessionRow>, all: Vec<SessionRow>, detail: Option<Box<SessionDetail>> },
    Alerts { rules: Vec<AlertConfigRow>, history: Vec<NotificationRow> },
    Settings(Box<Extra>),
}

/// The same, ready to draw.
enum PageView {
    Dashboard(DashboardView),
    Providers(Vec<ProviderCard>),
    Provider(Box<ProviderView>),
    OpenCode(OpenCodeView),
    Models(ModelsView),
    Analytics(AnalyticsView),
    Sessions(SessionsView),
    Alerts(AlertsView),
    Settings(SettingsView),
}

struct Ui {
    window: Option<AnyWindowHandle>,
    /// The same window for calls to Windows.
    handle: Option<isize>,
    opening: bool,
    focus: FocusHandle,
    scroll: ScrollHandle,
    view: ViewState,
    /// Data of the current page, kept to sort, search and page without a query.
    data: Option<(PageData, MonitorStatus)>,
    shown: Option<PageView>,
    sync_text: String,
    monitor_text: String,
    notice: Tag,
    /// Typed, but not stored yet.
    secret: String,
    price: [String; 6],
    new_warning: i32,

    overview: Option<QuotaOverview>,
    /// For the rings of providers without a limit.
    tokens_today: HashMap<String, i64>,
    /// Tokens per minute of the providers in use right now.
    pace: HashMap<String, i64>,
    /// A newer version of the app.
    update: Option<String>,
    /// Provider under the pointer and the middle of its ring.
    #[cfg(windows)]
    hovered: Option<(String, f64)>,

    loading: bool,
    reload_again: bool,
    /// Skipped while the window was minimized.
    reload_missed: bool,
    /// Changes with every page visit, so a late answer is not shown elsewhere.
    visit: usize,
    ticks: u32,
    // Timers. Dropping one stops it.
    rings_check: Option<Task<()>>,
    #[cfg(windows)]
    hint_delay: Option<Task<()>>,
    notice_time: Option<Task<()>>,
    save: Option<Task<()>>,

    settings: AppSettings,
    jobs: Sender<Job>,
    state: Arc<AppState>,
}

impl Ui {
    fn new(state: Arc<AppState>, jobs: Sender<Job>, cx: &mut Context<Self>) -> Ui {
        Ui {
            window: None,
            handle: None,
            opening: false,
            focus: cx.focus_handle(),
            scroll: ScrollHandle::new(),
            view: ViewState::default(),
            data: None,
            shown: None,
            sync_text: String::new(),
            monitor_text: String::new(),
            notice: Tag::default(),
            secret: String::new(),
            price: Default::default(),
            new_warning: 80,
            overview: None,
            tokens_today: HashMap::new(),
            pace: HashMap::new(),
            update: None,
            #[cfg(windows)]
            hovered: None,
            loading: false,
            reload_again: false,
            reload_missed: false,
            visit: 0,
            ticks: 0,
            rings_check: None,
            #[cfg(windows)]
            hint_delay: None,
            notice_time: None,
            save: None,
            settings: state.settings(),
            jobs,
            state,
        }
    }

    fn start(&mut self, autostarted: bool, page: Option<(Page, usize)>, cx: &mut Context<Self>) {
        cx.set_global(self.theme());
        self.show_tray(cx);
        self.reload_overlay();
        cx.spawn(async move |this, cx| loop {
            cx.background_executor().timer(TICK).await;
            if this.update(cx, |ui, cx| ui.on_tick(cx)).is_err() {
                break;
            }
        })
        .detach();
        if !win::set_shortcut(self.settings.overlay.shortcut, request_toggle_overlay) {
            tracing::warn!("the keys of the overlay could not be registered");
        }
        if let Some((page, section)) = page {
            self.view.section = section;
            self.open_main(Some(page), cx);
        } else if !autostarted && !self.settings.start_minimized {
            self.open_main(None, cx);
        } else if !autostarted {
            // Tell the user where the app went.
            std::thread::spawn(|| {
                let _ = win::toast("TokenPulse is running", "Click its icon in the tray to open the dashboard.");
            });
        }
    }

    /// Runs `work` on the worker thread and `done` with its result on this one.
    fn query<T: Send + 'static>(
        &self,
        work: impl FnOnce(&AppState) -> T + Send + 'static,
        done: impl FnOnce(&mut Ui, T, &mut Context<Ui>) + Send + 'static,
    ) {
        let _ = self.jobs.send(Box::new(move |state| {
            let result = work(state);
            post(move |ui, cx| done(ui, result, cx));
        }));
    }

    /// Runs a change, reports it and shows the new data.
    fn change(&self, work: impl FnOnce(&AppState) -> Outcome<String> + Send + 'static) {
        self.query(work, |ui, result, cx| {
            match result {
                Ok(message) => ui.show_notice(&message, Tone::Info, cx),
                Err(message) => ui.show_notice(&message, Tone::Danger, cx),
            }
            ui.reload(cx);
        });
    }

    fn theme(&self) -> Theme {
        let wanted = self.settings.material;
        let shown = if win::has_material(wanted) && win::transparency_is_on() { wanted } else { Material::Opaque };
        let dark = self.is_dark();
        Theme::new(dark).on(shown, win::tint_over(shown, dark))
    }

    fn is_dark(&self) -> bool {
        match self.settings.theme {
            ThemeSetting::Dark => true,
            ThemeSetting::Light => false,
            ThemeSetting::System => win::system_is_dark(),
        }
    }

    fn on_tick(&mut self, cx: &mut Context<Self>) {
        self.apply_theme(cx);
        self.show_tray(cx);
        self.ticks = self.ticks.wrapping_add(1);
        // New data arrives through `request_reload` when a collection ends. The
        // periodic reload only refreshes the time-based labels ("4 min ago",
        // countdowns), which change by the minute, so it runs every 30 s.
        // Settings stay as they are unless data changed.
        let periodic = self.ticks % RELOAD_TICKS == 0;
        if self.reload_missed || periodic && self.view.page != Page::Settings {
            self.reload(cx);
        }
        if periodic {
            self.reload_overlay();
        }
    }

    fn apply_theme(&mut self, cx: &mut Context<Self>) {
        let theme = self.theme();
        let before = Theme::of(cx);
        if before != theme {
            cx.set_global(theme);
            if let Some(window) = self.window.filter(|_| before.material != theme.material) {
                cx.defer(move |cx| {
                    let _ = window.update(cx, |_, window, _| win::set_material(window, theme.material));
                });
            }
            cx.refresh_windows();
            self.show_overlay(false, cx);
        }
        if let Some(handle) = self.handle {
            // Also without a change: GPUI sets it when the theme of Windows does.
            panels::later(cx, move |_| win::set_dark_title_bar(handle, theme.dark));
        }
    }

    // ----------------------------------------------------------------- tray

    fn on_tray(&mut self, command: tray::Command, cx: &mut Context<Self>) {
        use tray::Command::*;
        match command {
            OpenLast => self.open_main(None, cx),
            OpenDashboard => self.open_main(Some(Page::Dashboard), cx),
            OpenSettings => self.open_main(Some(Page::Settings), cx),
            ToggleOverlay => self.toggle_overlay(cx),
            ToggleRings => {
                let on = !self.settings.taskbar.enabled;
                self.on_change("rings", Change::On(on), cx);
            }
            Collect => self.collect(None),
            ToggleAutostart => self.on_change("autostart", Change::On(!win::autostart_enabled()), cx),
            GetUpdate => match aim_core::updates::ready_installer() {
                Some(_) => self.install_update(cx),
                None => win::open(aim_core::updates::DOWNLOAD_PAGE),
            },
            Quit => self.quit(cx),
        }
    }

    fn show_tray(&self, cx: &App) {
        let shown = tray::Shown {
            summary: self.overview.as_ref().map_or(aim_core::APP_NAME.into(), views::tray_summary),
            overlay: self.settings.overlay.enabled,
            rings: self.settings.taskbar.enabled,
            autostart: win::autostart_enabled(),
            update: self.new_version().unwrap_or_default().into(),
        };
        panels::later(cx, move |p| p.show_tray(shown));
    }

    fn new_version(&self) -> Option<&str> {
        self.update.as_deref().filter(|_| self.settings.check_for_updates)
    }

    /// Runs the downloaded installer. It replaces the app and starts it again.
    fn install_update(&mut self, cx: &mut Context<Self>) {
        let Some((_, path)) = aim_core::updates::ready_installer() else { return };
        match win::run_installer_silently(&path) {
            Ok(()) => self.quit(cx),
            Err(e) => self.notice = views::tag(format!("The update could not be started: {e}"), Tone::Danger),
        }
    }

    fn quit(&mut self, cx: &mut Context<Self>) {
        // A change may still wait to be written.
        if self.save.take().is_some() {
            if let Ok(db) = self.state.lock_db() {
                let _ = self.settings.save(&db);
            }
        }
        cx.spawn(async move |_, cx| {
            panels::run(|p| p.close());
            cx.update(|cx| cx.quit());
        })
        .detach();
    }

    // -------------------------------------------------------------- overlay

    fn toggle_overlay(&mut self, cx: &mut Context<Self>) {
        let on = !self.settings.overlay.enabled;
        self.on_change("overlay", Change::On(on), cx);
    }

    fn on_overlay(&mut self, event: overlay::Event, cx: &mut Context<Self>) {
        use overlay::Event::*;
        match event {
            Refresh => self.collect(None),
            ToggleCompact => {
                let compact = !self.settings.overlay.compact;
                self.on_change("compact", Change::On(compact), cx);
            }
            OpenDashboard => self.open_main(Some(Page::Dashboard), cx),
            Hide => self.on_change("overlay", Change::On(false), cx),
            OpenProvider(id) => self.open_provider(&id, cx),
        }
    }

    /// Reads the limits for the overlay, the taskbar rings and the tray icon.
    fn reload_overlay(&self) {
        self.query(
            |state| {
                let overview = backend::get_quota_overview(state)?;
                let today = backend::get_tokens_today(state, &overview)?;
                let pace = backend::get_pace(state, &overview)?;
                Outcome::Ok((overview, today, pace, backend::get_update(state)?))
            },
            |ui, result, cx| match result {
                Ok((overview, today, pace, update)) => {
                    ui.overview = Some(overview);
                    (ui.tokens_today, ui.pace, ui.update) = (today, pace, update);
                    ui.show_tray(cx);
                    ui.show_overlay(false, cx);
                    ui.show_rings(cx);
                    cx.notify();
                }
                Err(e) => tracing::warn!(error = %e, "limits not read"),
            },
        );
    }

    /// Providers left out of the overlay and the rings: hidden there, or switched
    /// off completely.
    fn hidden_providers(&self) -> Vec<String> {
        [self.settings.overlay.hidden_providers.as_slice(), &self.settings.disabled_providers].concat()
    }

    /// Shows, updates or removes the overlay. `anchor` moves it back to its
    /// configured place; otherwise it stays where the user dragged it.
    fn show_overlay(&self, anchor: bool, cx: &App) {
        let settings = self.settings.overlay.clone();
        if settings.enabled && self.overview.is_none() {
            return;
        }
        let overview = self.overview.as_ref().filter(|_| settings.enabled);
        let content = overview.map(|overview| {
            let now = Utc::now();
            let hidden = self.hidden_providers();
            let (blocks, message) =
                views::overlay_blocks(overview, &hidden, settings.compact, settings.show_most_room, now);
            overlay::Content {
                blocks,
                message,
                updated: format!("updated {}", f::relative(Some(&overview.generated_at), now)),
                collecting: self.collecting(),
                compact: settings.compact,
                bars: settings.show_progress_bars,
                resets: settings.show_reset_times,
                dark: self.is_dark(),
                opacity: settings.opacity,
                scale: settings.scale,
            }
        });
        #[cfg(windows)]
        panels::later(cx, move |p| p.show_overlay(content, &settings, anchor));
        #[cfg(all(not(windows), not(target_os = "macos")))]
        {
            let _ = anchor;
            linux_overlay::show(cx, content);
        }
        #[cfg(target_os = "macos")]
        {
            let _ = (anchor, content);
        }
    }

    // -------------------------------------------------------- taskbar rings

    /// Shows, updates or removes the rings on the taskbar.
    fn show_rings(&mut self, cx: &mut Context<Self>) {
        let settings = self.settings.taskbar.clone();
        let list = match &self.overview {
            Some(overview) if settings.enabled => {
                views::rings(overview, &self.hidden_providers(), &self.tokens_today, Utc::now())
            }
            _ => Vec::new(),
        };
        let on = !list.is_empty();
        if on != self.rings_check.is_some() {
            self.rings_check = on.then(|| {
                cx.spawn(async move |_, cx| loop {
                    cx.background_executor().timer(RINGS_CHECK).await;
                    panels::run(|p| p.place_rings());
                })
            });
        }
        panels::later(cx, move |p| p.show_rings(list, settings));
    }

    #[cfg(windows)]
    fn on_ring(&mut self, event: rings::Event, cx: &mut Context<Self>) {
        match event {
            rings::Event::Entered(id, center) => {
                self.hovered = Some((id, center));
                self.hint_delay = Some(cx.spawn(async move |this, cx| {
                    cx.background_executor().timer(HINT_DELAY).await;
                    let _ = this.update(cx, |ui, cx| ui.show_hint(cx));
                }));
            }
            rings::Event::Left => {
                self.hovered = None;
                self.hint_delay = None;
                panels::later(cx, |p| p.hide_hint());
            }
            rings::Event::Clicked(id) => self.open_provider(&id, cx),
        }
    }

    /// Shows every limit of the provider under the pointer.
    #[cfg(windows)]
    fn show_hint(&self, cx: &App) {
        let (Some((id, center)), Some(overview)) = (&self.hovered, &self.overview) else { return };
        let Some(block) = overview.providers.iter().find(|p| p.provider_id == *id) else { return };
        let (today, pace) = (self.tokens_today.get(id).copied(), self.pace.get(id).copied());
        let lines = views::hint(block, today, pace, Utc::now());
        let (name, dark, center) = (block.provider_name.clone(), self.is_dark(), *center);
        panels::later(cx, move |p| p.show_hint(&name, &lines, dark, center));
    }

    // ------------------------------------------------------------ dashboard

    fn open_main(&mut self, page: Option<Page>, cx: &mut Context<Self>) {
        if self.opening || self.window.is_some() {
            if let Some(page) = page {
                self.go_to(page, cx);
            }
            if let Some(window) = self.window {
                cx.defer(move |cx| {
                    let _ = window.update(cx, |_, window, _| window.activate_window());
                });
            }
            return;
        }
        self.opening = true;
        self.go_to(page.unwrap_or(Page::Dashboard), cx);
        let ui = cx.entity();
        cx.spawn(async move |_, cx| {
            let opened = open_window(ui.clone(), cx).await;
            let failed = opened.as_ref().err().map(|e| format!("The dashboard could not be opened: {e:#}"));
            ui.update(cx, |ui, cx| {
                ui.opening = false;
                if let Ok((window, handle)) = opened {
                    (ui.window, ui.handle) = (Some(window), handle);
                    ui.apply_theme(cx);
                    tracing::info!("dashboard window opened");
                } else {
                    ui.close_main(cx);
                }
            });
            if let Some(message) = failed {
                win::error_box(&message);
            }
        })
        .detach();
    }

    /// The user closed the window.
    fn on_closed(&mut self, cx: &mut Context<Self>) {
        self.close_main(cx);
        if !self.settings.close_to_tray {
            self.quit(cx);
            return;
        }
        // On Linux the icon may be missing (GNOME without the AppIndicator extension).
        // Then the app keeps running with no visible sign, so say so.
        #[cfg(not(windows))]
        if !tray::host_available() {
            let _ = win::toast(
                "TokenPulse is still running",
                "This desktop shows no tray icon, so start TokenPulse again to open the dashboard.",
            );
        }
    }

    fn close_main(&mut self, cx: &mut Context<Self>) {
        (self.window, self.handle) = (None, None);
        self.visit += 1;
        (self.data, self.shown) = (None, None);
        self.view = ViewState::default();
        self.forget_typed();
        // Gives the memory of the graphics card back once the window is gone.
        cx.spawn(async move |this, cx| loop {
            cx.background_executor().timer(Duration::from_millis(200)).await;
            let done = this.update(cx, |ui, cx| {
                if ui.opening || ui.window.is_some() || cx.graphical_environment().is_none() {
                    return true;
                }
                let closed = cx.windows().is_empty();
                if closed {
                    cx.request_windowing(WindowingRequest::Headless).detach();
                }
                closed
            });
            if done.unwrap_or(true) {
                break;
            }
        })
        .detach();
    }

    fn forget_typed(&mut self) {
        self.secret.clear();
        self.price = Default::default();
        self.new_warning = 80;
    }

    fn go_to(&mut self, page: Page, cx: &mut Context<Self>) {
        let old = std::mem::take(&mut self.view);
        // Filter lists start at "all" again when their page is opened.
        self.view = ViewState {
            page,
            provider: old.provider,
            section: old.section,
            opencode_tab: old.opencode_tab,
            opencode_range: old.opencode_range,
            analytics_days: old.analytics_days,
            analytics_bucket: old.analytics_bucket,
            ..Default::default()
        };
        self.forget_typed();
        self.visit += 1;
        (self.data, self.shown) = (None, None);
        self.scroll.set_offset(point(px(0.), px(0.)));
        self.reload(cx);
        cx.notify();
    }

    fn open_provider(&mut self, id: &str, cx: &mut Context<Self>) {
        // Usage lists contain providers without an integration of their own.
        let known = aim_core::engine::provider_names().contains_key(id);
        if known {
            self.view.provider = id.into();
        }
        self.open_main(Some(if known { Page::Provider } else { Page::Providers }), cx);
    }

    /// Changes a choice that needs other data.
    fn choose(&mut self, cx: &mut Context<Self>, change: impl FnOnce(&mut ViewState)) {
        change(&mut self.view);
        self.reload(cx);
        cx.notify();
    }

    /// Changes a choice that only affects how loaded data is shown.
    fn filter(&mut self, table: &str, cx: &mut Context<Self>, change: impl FnOnce(&mut ViewState)) {
        change(&mut self.view);
        self.view.pages.remove(table);
        self.rebuild(cx);
    }

    fn turn_page(&mut self, table: &str, step: i32, cx: &mut Context<Self>) {
        let page = self.view.pages.entry(table.into()).or_default();
        *page = page.saturating_add_signed(step as isize);
        self.rebuild(cx);
    }

    fn on_row_clicked(&mut self, table: &str, key: &str, cx: &mut Context<Self>) {
        match table {
            "oc-providers" => self.open_provider(key, cx),
            "models" => self.choose(cx, |v| v.model = Some(key.into())),
            "sessions" => {
                self.choose(cx, |v| v.session = Some(key.into()));
                // The details are above the list.
                self.scroll.set_offset(point(px(0.), px(0.)));
            }
            _ => {}
        }
    }

    // ----------------------------------------------------------------- data

    /// Reads the data of the current page again.
    fn reload(&mut self, cx: &mut Context<Self>) {
        if self.window.is_none() && !self.opening {
            return;
        }
        self.reload_missed = self.handle.is_some_and(win::is_minimized);
        if self.reload_missed {
            return;
        }
        if std::mem::replace(&mut self.loading, true) {
            self.reload_again = true;
            return;
        }
        let visit = self.visit;
        self.query(loader(&self.view), move |ui, result, cx| {
            ui.loading = false;
            let current = ui.visit == visit;
            if current {
                match result {
                    Ok(data) => {
                        ui.data = Some(data);
                        ui.rebuild(cx);
                    }
                    Err(e) => ui.show_notice(&format!("The data could not be read: {e}"), Tone::Danger, cx),
                }
            }
            if std::mem::take(&mut ui.reload_again) || !current {
                ui.reload(cx);
            }
        });
        cx.notify();
    }

    /// Prepares the loaded data for drawing, with the current choices.
    fn rebuild(&mut self, cx: &mut Context<Self>) {
        cx.notify();
        let Ui { data, view, settings, shown, .. } = self;
        let Some((data, status)) = data.as_ref() else { return };
        let ctx = views::Context { now: Utc::now(), estimates: settings.show_cost_estimates };
        *shown = Some(match data {
            PageData::Dashboard(d) => PageView::Dashboard(views::dashboard(&d.0, &d.1, &d.2, status, ctx)),
            PageData::Providers(list) => PageView::Providers(views::provider_cards(list, ctx)),
            PageData::Provider(d) => PageView::Provider(Box::new(views::provider(d, &view.snippet, ctx))),
            PageData::OpenCode(o) => PageView::OpenCode(views::opencode(o, &view.pages, ctx)),
            PageData::Models(list) => {
                view.model_providers = list.iter().map(|m| m.provider_id.clone()).collect();
                view.model_providers.sort();
                view.model_providers.dedup();
                PageView::Models(views::models(&filter_models(list, view), &view.pages, ctx, view.model.as_deref()))
            }
            PageData::Analytics(a, providers) => {
                view.analytics_providers =
                    providers.iter().map(|p| (p.provider_id.clone(), p.display_name.clone())).collect();
                PageView::Analytics(views::analytics(a, BUCKETS[view.analytics_bucket], &view.pages, ctx))
            }
            PageData::Sessions { shown, all, detail } => {
                view.session_tools = all.iter().map(|s| (s.tool_id.clone(), s.tool_name.clone())).collect();
                view.session_tools.sort_by(|a, b| a.1.cmp(&b.1));
                view.session_tools.dedup();
                PageView::Sessions(views::sessions(shown, detail.as_deref(), &view.pages, ctx))
            }
            PageData::Alerts { rules, history } => {
                let (thresholds, events) = settings::alert_rows(rules);
                let history = views::notification_table(history, &view.pages);
                PageView::Alerts(AlertsView { thresholds, events, history })
            }
            PageData::Settings(extra) => {
                PageView::Settings(settings::section(view.section, settings, status, extra, &view.pages))
            }
        });
        let every = f::countdown(status.refresh_interval_secs as i64);
        let active = views::plural(status.providers_active as i64, "provider");
        let every = every.trim_end_matches(" 0m");
        let last = status.last_run_at.as_ref().map(|at| format!("Last collected {}", f::relative(Some(at), ctx.now)));
        self.monitor_text = format!("{active} active, checked every {every}");
        self.sync_text = last.unwrap_or_else(|| "Waiting for the first collection".into());
    }

    fn collecting(&self) -> bool {
        self.state.single_flight.is_running()
    }

    fn collect(&self, provider: Option<String>) {
        let state = self.state.clone();
        std::thread::spawn(move || {
            if let Err(e) = run_collection(&state, "manual", provider.as_deref()) {
                let message = format!("The collection failed: {e}");
                post(move |ui, cx| ui.show_notice(&message, Tone::Danger, cx));
            }
        });
    }

    fn show_notice(&mut self, message: &str, tone: Tone, cx: &mut Context<Self>) {
        self.notice = views::tag(message, tone);
        self.notice_time = Some(cx.spawn(async move |this, cx| {
            cx.background_executor().timer(NOTICE_TIME).await;
            let _ = this.update(cx, |ui, cx| {
                ui.notice = Tag::default();
                cx.notify();
            });
        }));
        cx.notify();
    }

    // -------------------------------------------------------------- changes

    fn on_change(&mut self, id: &str, change: Change, cx: &mut Context<Self>) {
        if let Some(rule) = id.strip_prefix("alert:") {
            if let Change::On(on) = change {
                self.switch_alert(rule, on, cx);
            }
            return;
        }
        if let (Some(key), Change::Text(value)) = (id.strip_prefix("config:"), &change) {
            return self.save_provider_field(key, value);
        }
        if let ("autostart", Change::On(on)) = (id, &change) {
            if let Err(e) = win::set_autostart(*on) {
                self.show_notice(&format!("Start with Windows could not be changed: {e}"), Tone::Danger, cx);
            }
            self.settings.start_with_windows = win::autostart_enabled();
            self.show_tray(cx);
            self.save_soon(cx);
            return self.reload(cx);
        }

        if !settings::apply(&mut self.settings, id, &change) {
            return tracing::warn!(id, ?change, "unknown setting");
        }
        self.save_soon(cx);
        self.apply_theme(cx);
        self.show_tray(cx);
        match id {
            // Content changed: the overlay keeps its place and fits itself.
            "compact" | "resets" | "bars" | "most-room" => self.show_overlay(false, cx),
            "overlay" | "topmost" | "anchor" | "monitor" | "opacity" | "scale" => self.show_overlay(true, cx),
            "rings" | "ring-names" | "ring-position" => self.show_rings(cx),
            "shortcut" => {
                if !win::set_shortcut(self.settings.overlay.shortcut, request_toggle_overlay) {
                    self.show_notice("Another app already uses these keys. Choose different ones.", Tone::Danger, cx);
                }
            }
            _ if id.starts_with("show:") || id.starts_with("provider:") => {
                self.show_overlay(false, cx);
                self.show_rings(cx);
            }
            _ => {}
        }
        // The list of providers has a copy of its switches.
        if let (Some((PageData::Providers(list), _)), Change::On(on)) = (&mut self.data, &change) {
            let provider = id.strip_prefix("provider:");
            for info in list.iter_mut().filter(|info| Some(info.provider_id.as_str()) == provider) {
                info.enabled = *on;
            }
        }
        self.rebuild(cx);
    }

    /// Writes the settings shortly after the last change.
    fn save_soon(&mut self, cx: &mut Context<Self>) {
        self.save = Some(cx.spawn(async move |this, cx| {
            cx.background_executor().timer(SAVE_DELAY).await;
            let _ = this.update(cx, |ui, _| {
                ui.save = None;
                ui.save_settings();
            });
        }));
    }

    fn save_settings(&self) {
        let settings = self.settings.clone();
        self.query(
            move |state| state.lock_db().and_then(|db| settings.save(&db)).map_err(|e| e.to_string()),
            |ui, result, cx| {
                if let Err(e) = result {
                    ui.show_notice(&format!("The settings could not be saved: {e}"), Tone::Danger, cx);
                }
            },
        );
    }

    fn save_provider_field(&self, key: &str, value: &str) {
        let Some((PageData::Provider(detail), _)) = &self.data else { return };
        let id = detail.info.provider_id.clone();
        let (key, value) = (key.to_string(), value.trim().to_string());
        self.change(move |state| backend::set_provider_field(state, &id, &key, &value).map(|()| "Saved".into()));
    }

    fn store_secret(&mut self, cx: &mut Context<Self>) {
        let (id, secret) = (self.view.provider.clone(), std::mem::take(&mut self.secret));
        self.change(move |s| backend::set_provider_secret(s, id, secret).map(|()| "Key stored".into()));
        cx.notify();
    }

    fn clear_secret(&mut self, _: &mut Context<Self>) {
        let id = self.view.provider.clone();
        self.change(move |s| backend::clear_provider_secret(s, id).map(|()| "Key removed".into()));
    }

    fn show_snippet(&mut self, cx: &mut Context<Self>) {
        self.view.snippet = backend::get_claude_bridge_snippet(&self.state);
        self.rebuild(cx);
    }

    fn mark_read(&mut self, _: &mut Context<Self>) {
        self.change(|s| backend::mark_notifications_read(s).map(|()| "All notifications marked as read".into()));
    }

    fn alert_rule(&mut self, id: &str) -> Option<&mut AlertConfigRow> {
        match &mut self.data {
            Some((PageData::Alerts { rules, .. }, _)) => rules.iter_mut().find(|r| r.id == id),
            _ => None,
        }
    }

    fn switch_alert(&mut self, id: &str, on: bool, cx: &mut Context<Self>) {
        let Some(rule) = self.alert_rule(id) else { return };
        rule.enabled = on;
        let rule = rule.clone();
        self.rebuild(cx);
        self.query(
            move |state| backend::save_alert_config(state, rule),
            |ui, result, cx| {
                if let Err(e) = result {
                    ui.show_notice(&format!("The alert could not be changed: {e}"), Tone::Danger, cx);
                }
                ui.reload(cx);
            },
        );
    }

    fn remove_alert(&mut self, id: &str, _: &mut Context<Self>) {
        let Some(rule) = id.strip_prefix("alert:").and_then(|id| self.alert_rule(id)).cloned() else { return };
        let label = f::percent(rule.threshold);
        self.change(move |s| backend::delete_alert_config(s, rule.id).map(|()| format!("Warning at {label} removed")));
    }

    fn add_threshold(&mut self, cx: &mut Context<Self>) {
        let share = self.new_warning;
        let exists = match &self.data {
            Some((PageData::Alerts { rules, .. }, _)) => {
                rules.iter().any(|r| r.kind == AlertKind::Threshold.as_str() && r.threshold == Some(share as f64))
            }
            _ => false,
        };
        if exists {
            return self.show_notice(&format!("There already is a warning at {share}%"), Tone::Warn, cx);
        }
        let rule = AlertConfigRow {
            id: format!("threshold-{share}"),
            provider_id: None,
            kind: AlertKind::Threshold.as_str().into(),
            threshold: Some(share as f64),
            enabled: true,
            cooldown_minutes: 30,
        };
        self.change(move |s| backend::save_alert_config(s, rule).map(|()| format!("Warning at {share}% added")));
    }

    fn add_price(&mut self, cx: &mut Context<Self>) {
        let [pattern, provider, rates @ ..] = &self.price;
        let (pattern, provider) = (pattern.trim(), provider.trim());
        if pattern.is_empty() {
            return self.show_notice("Enter the name of the model, or a part of it", Tone::Danger, cx);
        }
        let [Some(input), Some(output), Some(write), Some(read)] = rates.each_ref().map(|text| parse_rate(text)) else {
            return self.show_notice("Prices must be numbers of 0 or more, for example 2.5", Tone::Danger, cx);
        };
        let price = PriceRow {
            id: 0,
            provider_id: if provider.is_empty() { "*".into() } else { provider.into() },
            model_pattern: pattern.into(),
            effective_from: aim_core::util_time::now_utc(),
            input_per_mtok: input,
            output_per_mtok: output,
            cache_write_per_mtok: write,
            cache_read_per_mtok: read,
            source: "user".into(),
            note: None,
        };
        self.change(move |s| {
            let done = format!("Price for {} added, and past costs calculated again", price.model_pattern);
            backend::save_price(s, price).map(|()| done)
        });
        self.price = Default::default();
        cx.notify();
    }

    fn remove_price(&mut self, key: &str, _: &mut Context<Self>) {
        let Ok(id) = key.parse::<i64>() else { return };
        self.change(move |s| {
            backend::delete_price(s, id).map(|()| "Price removed, and past costs calculated again".into())
        });
    }

    fn on_button(&mut self, id: &str, cx: &mut Context<Self>) {
        match id {
            "open-folder" => win::open(&self.state.env.app_data_dir().display().to_string()),
            "open-log" => match &self.state.log_path {
                Some(path) => win::open(&path.display().to_string()),
                None => self.show_notice("There is no log file", Tone::Warn, cx),
            },
            "backup" => self.change(|s| backend::backup_database(s).map(|path| format!("Backup saved: {path}"))),
            "export-json" => self.change(|s| backend::export_data(s, "json").map(|path| format!("Exported: {path}"))),
            "export-csv" => self.change(|s| backend::export_data(s, "csv").map(|path| format!("Exported: {path}"))),
            "restore" => {
                // The dialog blocks its thread until a file is chosen.
                std::thread::spawn(|| {
                    if let Some(path) = win::pick_database() {
                        post(move |ui, _| ui.restore(path));
                    }
                });
            }
            "copy-mcp-claude" => self.copy(backend::mcp_setup(true), cx),
            "copy-mcp-json" => self.copy(backend::mcp_setup(false), cx),
            other => tracing::warn!(id = other, "unknown button"),
        }
    }

    fn copy(&mut self, text: String, cx: &mut Context<Self>) {
        match win::copy_text(&text) {
            Ok(()) => self.show_notice(&format!("Copied: {text}"), Tone::Info, cx),
            Err(e) => self.show_notice(&format!("Windows did not copy the text: {e}"), Tone::Danger, cx),
        }
    }

    fn restore(&self, path: String) {
        self.query(
            move |state| {
                // The current data is kept, so a wrong choice can be undone.
                let saved = backend::backup_database(state)?;
                backend::restore_database(state, path)?;
                Ok::<_, String>((saved, state.settings()))
            },
            |ui, result, cx| {
                match result {
                    Ok((saved, settings)) => {
                        ui.settings = settings;
                        let message = format!("Backup restored. The previous data was saved: {saved}");
                        ui.show_notice(&message, Tone::Info, cx);
                    }
                    Err(e) => ui.show_notice(&format!("The backup could not be restored: {e}"), Tone::Danger, cx),
                }
                ui.apply_theme(cx);
                ui.reload(cx);
                ui.reload_overlay();
                // The backup knows nothing about the time since it was made.
                ui.collect(None);
            },
        );
    }
}

// ---------------------------------------------------------------------------
// Window
// ---------------------------------------------------------------------------

/// Opens the dashboard and returns the window with its Windows handle.
async fn open_window(ui: Entity<Ui>, cx: &mut AsyncApp) -> gpui::Result<(AnyWindowHandle, Option<isize>)> {
    if cx.update(|cx| cx.graphical_environment().is_none()) {
        let request = WindowingRequest::Windowed(GraphicalEnvironment::detect());
        cx.update(|cx| cx.request_windowing(request)).await?;
    }
    let (x, y, width, height) = win::centered(WINDOW.0, WINDOW.1);
    let logical = |length: f64| px(length as f32);
    let bounds = Bounds::new(point(logical(x), logical(y)), size(logical(width), logical(height)));
    let options = WindowOptions {
        window_bounds: Some(WindowBounds::Windowed(bounds)),
        titlebar: Some(TitlebarOptions {
            title: Some(aim_core::APP_NAME.into()),
            appears_transparent: true,
            ..Default::default()
        }),
        window_min_size: Some(size(px(SMALLEST.0), px(SMALLEST.1))),
        // Linux: the app draws its own title bar, so the desktop does not add one.
        #[cfg(not(windows))]
        window_decorations: Some(gpui::WindowDecorations::Client),
        ..Default::default()
    };
    let window = cx
        .open_window(options, move |window, cx| {
            window.on_window_should_close(cx, |_, cx| {
                with_ui(cx, |ui, cx| ui.on_closed(cx));
                true
            });
            win::set_material(window, Theme::of(cx).material);
            let focus = ui.read(cx).focus.clone();
            window.focus(&focus, cx);
            ui
        })
        .await?;
    let handle = window.update(cx, |_, window, _| {
        window.activate_window();
        win::handle_of(window)
    })?;
    Ok((window.into(), handle))
}

const MENU_ITEMS: [(Page, &str, &str); 8] = [
    (Page::Dashboard, "Dashboard", "\u{f246}"),
    (Page::Providers, "Providers", "\u{e71d}"),
    (Page::Opencode, "OpenCode", "\u{e943}"),
    (Page::Models, "Models", "\u{e950}"),
    (Page::Analytics, "Analytics", "\u{e9d2}"),
    (Page::Sessions, "Sessions", "\u{e81c}"),
    (Page::Alerts, "Alerts", "\u{ea8f}"),
    (Page::Settings, "Settings", "\u{e713}"),
];

/// A Windows caption button. Windows does the clicking, so the area is marked, not handled,
/// which keeps snap layouts and the close-to-tray check working.
fn caption(
    id: &'static str,
    symbol: &'static str,
    area: WindowControlArea,
    t: &Theme,
) -> Stateful<Div> {
    let close = matches!(area, WindowControlArea::Close);
    let hover: Hsla = if close { gpui::rgb(0xc42b1c).into() } else { t.hover() };
    let hover_ink: Hsla = if close { gpui::rgb(0xffffff).into() } else { t.ink };
    div()
        .id(id)
        .window_control_area(area)
        .flex()
        .items_center()
        .justify_center()
        .w(u(46.))
        .h_full()
        .text_color(t.ink)
        .hover(move |s| s.bg(hover).text_color(hover_ink))
        .on_click(move |_, window, cx| caption_action(area, window, cx))
        .child(icon(symbol, 10.))
}

/// Does what a caption button says. On Windows the system does the clicking and
/// the window gets the same message as its close button, so the close rules apply.
#[cfg(windows)]
fn caption_action(area: WindowControlArea, window: &mut Window, _cx: &mut App) {
    let Some(handle) = win::handle_of(window) else { return };
    match area {
        WindowControlArea::Min => win::minimize(handle),
        WindowControlArea::Max => win::toggle_maximize(handle),
        _ => win::close(handle),
    }
}

/// On Linux the title bar is drawn by the app, so the app does the work itself.
/// Closing follows the same rules as the close button of the window: the dashboard
/// closes, and the app stays in the tray when that setting is on.
#[cfg(not(windows))]
fn caption_action(area: WindowControlArea, window: &mut Window, cx: &mut App) {
    match area {
        WindowControlArea::Min => window.minimize_window(),
        WindowControlArea::Max => window.zoom_window(),
        _ => {
            with_ui(cx, |ui, cx| ui.on_closed(cx));
            window.remove_window();
        }
    }
}

/// The heading that starts a group of pages in the sidebar.
fn group_label(page: Page) -> Option<&'static str> {
    match page {
        Page::Dashboard => Some("Overview"),
        Page::Providers => Some("Providers"),
        Page::Opencode => Some("Usage"),
        Page::Alerts => Some("Watch"),
        _ => None,
    }
}

fn logo() -> Arc<Image> {
    static LOGO: OnceLock<Arc<Image>> = OnceLock::new();
    let load = || Arc::new(Image::from_bytes(ImageFormat::Png, include_bytes!("../../icons/128x128.png").to_vec()));
    LOGO.get_or_init(load).clone()
}

impl Ui {
    fn menu(&self, t: &Theme, wide: bool) -> Div {
        let current = if self.view.page == Page::Provider { Page::Providers } else { self.view.page };
        let entries = MENU_ITEMS.iter().flat_map(|(page, title, symbol)| {
            let (page, on) = (*page, *page == current);
            let label = group_label(page).filter(|_| wide).map(|text| small(t, text).text_color(t.muted).px(u(12.)).pt(u(10.)).pb(u(2.)).into_any_element());
            let entry = line(12.)
                .id(*title)
                .role(Role::Tab)
                .aria_label(*title)
                .aria_selected(on)
                .focusable()
                .tab_stop(true)
                .h(u(34.))
                .px(u(12.))
                .rounded(u(6.))
                .border_1()
                .border_color(t.base.opacity(0.))
                .cursor_pointer()
                .when(on, |d| d.bg(t.soft).text_color(t.accent).font_weight(STRONG))
                .when(!on, |d| d.hover(|s| s.bg(t.hover())))
                .focus_visible(|s| s.border_color(t.accent))
                .on_click(move |_, _, cx| with_ui(cx, |ui, cx| ui.go_to(page, cx)))
                .child(icon(*symbol, 15.).when(!on, |d| d.text_color(t.muted)))
                .when(wide, |d| d.child(*title))
                .into_any_element();
            label.into_iter().chain(std::iter::once(entry)).collect::<Vec<AnyElement>>()
        });
        let overlay = if self.settings.overlay.enabled { "Hide overlay" } else { "Show overlay" };
        let overlay = button("overlay", if wide { overlay } else { "" })
            .icon("\u{e8a7}")
            .hint(overlay)
            .small()
            .on(t, |_, cx| with_ui(cx, |ui, cx| ui.toggle_overlay(cx)));
        column(2.)
            .flex_none()
            .w(u(if wide { MENU } else { MENU_ICONS }))
            .h_full()
            .px(u(8.))
            .py(u(14.))
            .child(column(2.).id("menu").role(Role::TabList).children(entries))
            .child(div().flex_1())
            .child(div().flex().flex_col().child(overlay))
    }

    /// The line at the bottom of the window: what is monitored, and the last collection.
    fn status_bar(&self, t: &Theme) -> Div {
        let sync = if self.collecting() { "Collecting data…".to_string() } else { self.sync_text.clone() };
        line(0.)
            .flex_none()
            .h(u(28.))
            .px(u(EDGE))
            .border_t_1()
            .border_color(t.line)
            .child(small(t, self.monitor_text.clone()).truncate())
            .child(div().flex_1())
            .child(small(t, sync).truncate())
    }

    fn header(&self, t: &Theme) -> Div {
        let (title, note, controls) = pages::title(self, t);
        let collecting = self.collecting();
        let only_this = self.view.page == Page::Provider;
        let what = match (collecting, only_this) {
            (true, _) => "Collecting…",
            (_, true) => "Collect this provider",
            _ => "Collect now",
        };
        let collect = button("collect", what).icon("\u{e72c}").primary().enabled(!collecting).on(t, move |_, cx| {
            with_ui(cx, |ui, _| ui.collect(only_this.then(|| ui.view.provider.clone())));
        });
        line(16.)
            .flex_none()
            .min_h(u(64.))
            .px(u(EDGE))
            .py(u(10.))
            .child(
                column(1.)
                    .flex_1()
                    .min_w_0()
                    .child(
                        div()
                            .id("title")
                            .role(Role::Heading)
                            .aria_level(1)
                            .aria_label(title.clone())
                            .text_size(u(20.))
                            .line_height(u(26.))
                            .font_weight(STRONG)
                            .child(title),
                    )
                    .when(!note.is_empty(), |d| d.child(small(t, note))),
            )
            .child(line(8.).flex_none().children(controls).child(collect))
    }

    /// The window's own title bar: the app, then the Windows caption buttons.
    fn titlebar(&self, t: &Theme, window: &Window) -> Div {
        let zoom = if window.is_maximized() { "\u{e923}" } else { "\u{e922}" };
        line(0.)
            .flex_none()
            .h(u(36.))
            .w_full()
            .child(
                // Only the free part moves the window: GPUI takes the first area under the
                // pointer, so an area around the buttons would take their clicks.
                line(8.)
                    .window_control_area(WindowControlArea::Drag)
                    .flex_1()
                    .h_full()
                    .pl(u(12.))
                    .child(img(logo()).flex_none().size(u(16.)))
                    .child(div().text_size(u(12.)).text_color(t.muted).child(aim_core::APP_NAME)),
            )
            .child(caption("min", "\u{e921}", WindowControlArea::Min, t))
            .child(caption("max", zoom, WindowControlArea::Max, t))
            .child(caption("close", "\u{e8bb}", WindowControlArea::Close, t))
    }

    /// Moves the page by a part of what can be seen of it.
    fn scroll_by(&mut self, share: f32, cx: &mut Context<Self>) {
        let (now, most) = (self.scroll.offset(), self.scroll.max_offset().y);
        let way = self.scroll.bounds().size.height * share;
        self.scroll.set_offset(point(now.x, (now.y - way).min(px(0.)).max(-most)));
        cx.notify();
    }
}

impl Render for Ui {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let t = &Theme::of(cx);
        let width = window.viewport_size().width / px(1.);
        let wide = width >= MENU_FROM;
        // The page is on a card with a margin of 12 on its right.
        let room = width - if wide { MENU } else { MENU_ICONS } - 12. - 2. * EDGE;

        let update = self.new_version().map(|version| {
            use aim_core::updates::Progress;
            let (text, action) = match aim_core::updates::progress(version) {
                Some(Progress::Ready(_)) => (
                    format!("Version {version} is ready. Restart to finish the update: TokenPulse opens again by itself."),
                    Some(button("install", "Restart to update").small().primary().on(t, |_, cx| {
                        with_ui(cx, |ui, cx| ui.install_update(cx))
                    })),
                ),
                Some(Progress::Failed) => (
                    format!("Version {version} could not be downloaded automatically. You have version {}.", aim_core::APP_VERSION),
                    Some(button("get", "Get it").small().on(t, |_, _| win::open(aim_core::updates::DOWNLOAD_PAGE))),
                ),
                _ => (
                    format!("Version {version} is available. It downloads in the background. You have version {}.", aim_core::APP_VERSION),
                    None,
                ),
            };
            banner(t, &Tag { text, tone: Tone::Info }, action)
        });
        let notice = (!self.notice.text.is_empty()).then(|| banner(t, &self.notice, None));
        let has_messages = update.is_some() || notice.is_some();
        let messages = column(8.).flex_none().px(u(EDGE)).pb(u(12.)).children(update).children(notice);

        // A page starts with new fields, because its id is new.
        let page: Stateful<Div> = div()
            .id(("page", self.visit))
            .flex_1()
            .min_w_0()
            .h_full()
            .overflow_y_scroll()
            .track_scroll(&self.scroll)
            .child(div().pl(u(EDGE)).pr(u(EDGE - 12.)).pb(u(EDGE)).child(pages::content(self, t, room)));
        let page = div().flex().flex_1().min_h_0().child(page).child(Scrollbar(self.scroll.clone()));

        div()
            .id("app")
            .track_focus(&self.focus)
            .on_action(|_: &NextField, window, cx| window.focus_next(cx))
            .on_action(|_: &PreviousField, window, cx| window.focus_prev(cx))
            .on_action(cx.listener(|ui, _: &PageUp, _, cx| ui.scroll_by(-0.9, cx)))
            .on_action(cx.listener(|ui, _: &PageDown, _, cx| ui.scroll_by(0.9, cx)))
            .size_full()
            .flex()
            .flex_col()
            .bg(t.window)
            .font_family(text_font())
            .font_weight(gpui::FontWeight::NORMAL)
            .text_size(u(13.))
            .line_height(u(18.))
            .text_color(t.ink)
            .child(self.titlebar(t, window))
            .child(
                div()
                    .flex()
                    .flex_1()
                    .min_h_0()
                    .child(self.menu(t, wide))
                    .child(
                        div()
                            .flex()
                            .flex_col()
                            .flex_1()
                            .min_w_0()
                            .h_full()
                            .pr(u(12.))
                            .pb(u(12.))
                            .child(
                                div()
                                    .flex()
                                    .flex_col()
                                    .flex_1()
                                    .min_h_0()
                                    .rounded(u(8.))
                                    .bg(t.page)
                                    .overflow_hidden()
                                    .child(self.header(t))
                                    .when(has_messages, |d| d.child(messages))
                                    .child(page)
                                    .child(self.status_bar(t)),
                            ),
                    ),
            )
    }
}

/// The value behind an entry of a filter list, or none for "all".
fn picked<T: Clone>(values: &[T], index: usize) -> Option<T> {
    index.checked_sub(1).and_then(|i| values.get(i)).cloned()
}

/// Empty means 0. Both "2.5" and "2,5" are understood.
fn parse_rate(text: &str) -> Option<f64> {
    let text = text.trim().replace(',', ".");
    if text.is_empty() {
        return Some(0.0);
    }
    text.parse::<f64>().ok().filter(|v| v.is_finite() && *v >= 0.0)
}

fn filter_models<'a>(list: &'a [ModelDirectoryEntry], view: &ViewState) -> Vec<&'a ModelDirectoryEntry> {
    let mut shown: Vec<&ModelDirectoryEntry> = list
        .iter()
        .filter(|m| view.model_provider.as_ref().is_none_or(|p| *p == m.provider_id))
        .filter(|m| {
            [&m.model_id, &m.display_name, &m.provider_display_name]
                .iter()
                .any(|text| text.to_lowercase().contains(&view.model_search))
        })
        .collect();
    match view.model_sort {
        0 => shown.sort_by_key(|m| std::cmp::Reverse(m.total_tokens)),
        1 => shown.sort_by_key(|m| std::cmp::Reverse(m.requests)),
        2 => shown.sort_by(|a, b| b.estimated_cost_usd.total_cmp(&a.estimated_cost_usd)),
        _ => shown.sort_by_key(|m| m.display_name.to_lowercase()),
    }
    shown
}

/// The query of the current page, with its choices copied for the worker.
fn loader(view: &ViewState) -> Box<dyn FnOnce(&AppState) -> Outcome<(PageData, MonitorStatus)> + Send> {
    let page = view.page;
    let provider = view.provider.clone();
    let range = RANGES[view.opencode_range.min(RANGES.len() - 1)];
    let days = ANALYTICS_DAYS[view.analytics_days.min(ANALYTICS_DAYS.len() - 1)];
    let bucket = BUCKETS[view.analytics_bucket.min(BUCKETS.len() - 1)];
    let analytics_provider = view.analytics_provider.clone();
    let (tool, session) = (view.session_tool.clone(), view.session.clone());
    let section = view.section;
    Box::new(move |s| {
        let data = match page {
            Page::Dashboard => PageData::Dashboard(Box::new((
                backend::get_dashboard_summary(s)?,
                backend::get_quota_overview(s)?,
                backend::get_providers(s)?,
            ))),
            Page::Providers => PageData::Providers(backend::get_providers(s)?),
            Page::Provider => PageData::Provider(Box::new(backend::get_provider_detail(s, provider, 30)?)),
            Page::Opencode => PageData::OpenCode(Box::new(backend::get_opencode_overview(s, range)?)),
            Page::Models => PageData::Models(backend::get_models(s, UsageFilter::default())?),
            Page::Analytics => {
                let filter = UsageFilter { provider_id: analytics_provider, ..Default::default() };
                PageData::Analytics(
                    Box::new(backend::get_analytics(s, days, bucket, filter)?),
                    backend::get_providers(s)?,
                )
            }
            Page::Sessions => {
                let all = backend::get_sessions(s, None, views::SESSION_LIMIT)?;
                let shown = match tool {
                    Some(tool) => backend::get_sessions(s, Some(&tool), views::SESSION_LIMIT)?,
                    None => all.clone(),
                };
                let detail = session.map(|id| backend::get_session_detail(s, id)).transpose()?.map(Box::new);
                PageData::Sessions { shown, all, detail }
            }
            Page::Alerts => PageData::Alerts {
                rules: backend::get_alert_configs(s)?,
                history: backend::get_notifications(s, 200)?,
            },
            Page::Settings => {
                let mut extra = Extra {
                    providers: backend::get_providers(s)?,
                    autostart: win::autostart_enabled(),
                    ..Default::default()
                };
                match section {
                    settings::DATABASE => extra.diagnostics = Some(backend::get_diagnostics(s)?),
                    settings::PRICING => extra.prices = backend::get_prices(s)?,
                    settings::ABOUT => {
                        extra.diagnostics = Some(backend::get_diagnostics(s)?);
                        extra.syncs = backend::get_sync_history(s, 100)?;
                    }
                    _ => {}
                }
                PageData::Settings(Box::new(extra))
            }
        };
        let db = s.lock_db().map_err(|e| e.to_string())?;
        let status = monitor_status(s, &db, &AppSettings::load(&db));
        Ok((data, status))
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rates_are_parsed() {
        assert_eq!(parse_rate(""), Some(0.0));
        assert_eq!(parse_rate(" 2.5 "), Some(2.5));
        assert_eq!(parse_rate("2,5"), Some(2.5));
        assert_eq!(parse_rate("-1"), None);
        assert_eq!(parse_rate("abc"), None);
        assert_eq!(parse_rate("inf"), None);
    }

    #[test]
    fn the_first_entry_of_a_filter_means_all() {
        let values = ["a".to_string(), "b".to_string()];
        assert_eq!(picked(&values, 0), None);
        assert_eq!(picked(&values, 2).as_deref(), Some("b"));
        assert_eq!(picked(&values, 9), None);
    }

    #[test]
    fn pages_are_found_by_name() {
        assert_eq!(page_named("models"), Some((Page::Models, 0)));
        assert_eq!(page_named("settings/5"), Some((Page::Settings, 5)));
        assert_eq!(page_named("settings/99"), None);
        assert_eq!(page_named("nothing"), None);
    }
}
