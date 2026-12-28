//! Tray icon, taskbar rings, overlay and dashboard.
//!
//! Windows live on the main thread. Database work runs on one worker thread and
//! hands its result back, so the interface never waits for a collection. The
//! dashboard window only exists while it is open, which keeps memory low.

mod settings;
mod views;

mod gen {
    #![allow(clippy::all, unused_qualifications)]
    slint::include_modules!();
}

use crate::backend::{self, ProviderDetail, ProviderInfo};
use crate::format as f;
use crate::state::{monitor_status, run_collection, start_background_workers, AppState};
use crate::taskbar;
use crate::win;
use aim_core::db::repo::queries::{AlertConfigRow, NotificationRow, SessionRow, UsageFilter};
use aim_core::engine::MonitorStatus;
use aim_core::pricing::PriceRow;
use aim_core::quota::QuotaOverview;
use aim_core::settings::AppSettings;
use aim_core::types::{AlertKind, Theme as ThemeSetting};
use aim_core::usage::{DashboardSummary, ModelDirectoryEntry, OpenCodeOverview, SessionDetail};
use chrono::Utc;
use gen::*;
use settings::{Change, Extra};
use slint::winit_030::winit::platform::windows::WindowAttributesExtWindows;
use slint::{CloseRequestResponse, ComponentHandle, PlatformError, SharedString, Timer, TimerMode};
use std::cell::{Cell, RefCell};
use std::collections::HashMap;
use std::rc::Rc;
use std::sync::mpsc::{channel, Sender};
use std::sync::Arc;
use std::time::Duration;
use views::{Context, Pages};

const OVERLAY_WIDTH: f64 = 340.0;
const RANGES: [i64; 4] = [7, 30, 90, 3650];
const ANALYTICS_DAYS: [i64; 5] = [7, 14, 30, 90, 365];
const BUCKETS: [&str; 4] = ["hour", "day", "week", "month"];
const TICK: Duration = Duration::from_secs(5);
/// A shown window exists for Windows only after the next turn of the event loop.
const WINDOW_RETRY: Duration = Duration::from_millis(10);
/// How often a placed overlay is checked and corrected, see `check_overlay`.
const OVERLAY_CHECKS: u8 = 5;
/// How often the rings follow changes of the taskbar that Windows does not announce.
const RINGS_CHECK: Duration = Duration::from_secs(1);
/// How long the pointer rests on a ring before the info box appears.
const HINT_DELAY: Duration = Duration::from_millis(350);

type Job = Box<dyn FnOnce(&AppState) + Send>;
type Outcome<T> = Result<T, String>;

thread_local! {
    static UI: RefCell<Option<Rc<Ui>>> = const { RefCell::new(None) };
    /// True while the overlay or the rings are being created: `run` gives their
    /// windows other attributes than the dashboard.
    static CREATING_PANEL: Cell<bool> = const { Cell::new(false) };
}

fn with_ui(action: impl FnOnce(&Rc<Ui>)) {
    let ui = UI.with(|slot| slot.borrow().clone());
    if let Some(ui) = ui {
        action(&ui);
    }
}

/// Opens the dashboard. Can be called from any thread.
pub fn request_show() {
    let _ = slint::invoke_from_event_loop(|| with_ui(|ui| ui.open_main(None)));
}

/// Shows or hides the overlay. Can be called from any thread.
fn request_toggle_overlay() {
    let _ = slint::invoke_from_event_loop(|| with_ui(|ui| ui.toggle_overlay()));
}

/// Moves the rings to the free room on the taskbar. Can be called from any thread.
fn request_place_rings() {
    let _ = slint::invoke_from_event_loop(|| with_ui(|ui| ui.place_rings()));
}

/// Tells a window the scaling of the monitor it was moved to.
fn set_scale(window: &slint::Window, factor: f64) {
    let scale_factor = factor as f32;
    if (window.scale_factor() - scale_factor).abs() > 0.01 {
        let _ = window.dispatch_event_with_result(slint::platform::WindowEvent::ScaleFactorChanged { scale_factor });
    }
}

/// Shows changed data. Can be called from any thread.
pub fn request_reload() {
    let _ = slint::invoke_from_event_loop(|| {
        with_ui(|ui| {
            ui.show_collecting();
            ui.reload();
            ui.reload_overlay();
        })
    });
}

pub fn run(state: Arc<AppState>, autostarted: bool) -> Result<(), PlatformError> {
    slint::BackendSelector::new()
        .backend_name("winit".into())
        .renderer_name("software".into())
        .with_winit_window_attributes_hook(|attributes| {
            if CREATING_PANEL.get() {
                attributes.with_active(false).with_skip_taskbar(true)
            } else {
                attributes
            }
        })
        .select()?;

    let (jobs, inbox) = channel::<Job>();
    let worker_state = state.clone();
    std::thread::Builder::new()
        .name("aim-queries".into())
        .spawn(move || inbox.into_iter().for_each(|job| job(&worker_state)))
        .map_err(|e| PlatformError::Other(e.to_string()))?;

    let settings = state.settings();
    let ui = Rc::new(Ui {
        tray: Tray::new()?,
        main: RefCell::default(),
        overlay: RefCell::default(),
        rings: RefCell::default(),
        rings_check: Timer::default(),
        rings_bar: Cell::default(),
        rings_outdated: Cell::default(),
        hint: RefCell::default(),
        hint_delay: Timer::default(),
        hovered: RefCell::default(),
        tokens_today: RefCell::default(),
        pace: RefCell::default(),
        view: RefCell::default(),
        data: RefCell::default(),
        overview: RefCell::default(),
        update: RefCell::default(),
        loading: Cell::default(),
        reload_again: Cell::default(),
        visit: Cell::default(),
        ticks: Cell::default(),
        tick: Timer::default(),
        notice: Timer::default(),
        save: Timer::default(),
        settings: RefCell::new(settings.clone()),
        jobs,
        state: state.clone(),
    });
    UI.with(|slot| *slot.borrow_mut() = Some(ui.clone()));

    ui.connect_tray();
    ui.tick.start(TimerMode::Repeated, TICK, || with_ui(|ui| ui.on_tick()));
    ui.reload_overlay();
    if !win::set_shortcut(settings.overlay.shortcut, request_toggle_overlay) {
        tracing::warn!("another app uses the keys of the overlay");
    }
    if !autostarted && !settings.start_minimized {
        ui.open_main(None);
    } else if !autostarted {
        // Tell the user where the app went.
        let _ = win::toast("TokenPulse is running", "Click its icon in the tray to open the dashboard.");
    }
    start_background_workers(&state);

    let result = slint::run_event_loop_until_quit();
    ui.save_now();
    UI.with(|slot| slot.borrow_mut().take());
    result
}

/// What the user chose on the pages.
struct ViewState {
    page: Page,
    provider: String,
    opencode_range: usize,
    model_search: String,
    model_provider: Option<String>,
    model_sort: usize,
    analytics_days: usize,
    analytics_bucket: usize,
    analytics_provider: Option<String>,
    session_tool: Option<String>,
    session: Option<String>,
    section: i32,
    pages: Pages,
    snippet: String,
    /// Provider whose fields are on screen: they are not replaced while the
    /// user may be typing.
    fields_of: String,
    /// Values behind the entries of the filter lists; the first entry is "all".
    model_providers: Vec<String>,
    analytics_providers: Vec<(String, String)>,
    session_tools: Vec<(String, String)>,
}

impl Default for ViewState {
    fn default() -> Self {
        ViewState {
            page: Page::Dashboard,
            provider: String::new(),
            opencode_range: 1,
            model_search: String::new(),
            model_provider: None,
            model_sort: 0,
            analytics_days: 1,
            analytics_bucket: 1,
            analytics_provider: None,
            session_tool: None,
            session: None,
            section: 0,
            pages: Pages::new(),
            snippet: String::new(),
            fields_of: String::new(),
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

struct Ui {
    tray: Tray,
    main: RefCell<Option<MainWindow>>,
    overlay: RefCell<Option<OverlayWindow>>,
    rings: RefCell<Option<TaskbarWindow>>,
    rings_check: Timer,
    /// The taskbar the window of the rings was made for.
    rings_bar: Cell<Option<isize>>,
    rings_outdated: Cell<bool>,
    hint: RefCell<Option<HintWindow>>,
    hint_delay: Timer,
    /// Provider under the pointer and the middle of its ring.
    hovered: RefCell<Option<(String, f64)>>,
    /// For the rings of providers without a limit.
    tokens_today: RefCell<HashMap<String, i64>>,
    /// Tokens per minute of the providers in use right now.
    pace: RefCell<HashMap<String, i64>>,
    view: RefCell<ViewState>,
    /// Data of the current page, kept to sort, search and page without a query.
    data: RefCell<Option<(PageData, MonitorStatus)>>,
    overview: RefCell<Option<QuotaOverview>>,
    /// A newer version of the app.
    update: RefCell<Option<String>>,
    loading: Cell<bool>,
    reload_again: Cell<bool>,
    /// Changes with every page visit, so a late answer is not shown elsewhere.
    visit: Cell<u64>,
    ticks: Cell<u32>,
    tick: Timer,
    notice: Timer,
    save: Timer,
    settings: RefCell<AppSettings>,
    jobs: Sender<Job>,
    state: Arc<AppState>,
}

impl Ui {
    /// Runs `work` on the worker thread and `done` with its result on this one.
    fn query<T: Send + 'static>(
        &self,
        work: impl FnOnce(&AppState) -> T + Send + 'static,
        done: impl FnOnce(&Rc<Ui>, T) + Send + 'static,
    ) {
        let _ = self.jobs.send(Box::new(move |state| {
            let result = work(state);
            let _ = slint::invoke_from_event_loop(move || with_ui(|ui| done(ui, result)));
        }));
    }

    /// Runs a change, reports it and shows the new data.
    fn change(&self, work: impl FnOnce(&AppState) -> Outcome<String> + Send + 'static) {
        self.query(work, |ui, result| {
            match result {
                Ok(message) => ui.show_notice(&message, Tone::Info),
                Err(message) => ui.show_notice(&message, Tone::Danger),
            }
            ui.reload();
        });
    }

    fn context(&self) -> Context {
        Context { now: Utc::now(), estimates: self.settings.borrow().show_cost_estimates }
    }

    fn is_dark(&self) -> bool {
        match self.settings.borrow().theme {
            ThemeSetting::Dark => true,
            ThemeSetting::Light => false,
            ThemeSetting::System => win::system_is_dark(),
        }
    }

    fn on_tick(self: &Rc<Self>) {
        self.apply_theme();
        self.show_tray();
        let ticks = self.ticks.get().wrapping_add(1);
        self.ticks.set(ticks);
        // Alerts, Settings and open filters stay as they are unless data changed.
        if ticks % 2 == 0 && self.view.borrow().page != Page::Settings {
            self.reload();
        }
        if ticks % 6 == 0 {
            self.reload_overlay();
        }
    }

    fn apply_theme(&self) {
        let dark = self.is_dark();
        if let Some(main) = self.main.borrow().as_ref() {
            if main.get_dark() != dark {
                main.set_dark(dark);
                if let Some(hwnd) = win::hwnd_of(main.window()) {
                    win::set_dark_title_bar(hwnd, dark);
                }
            }
        }
        if let Some(overlay) = self.overlay.borrow().as_ref() {
            overlay.set_dark(dark);
        }
        if let Some(rings) = self.rings.borrow().as_ref() {
            rings.set_dark(win::taskbar_is_dark());
            rings.set_accent(win::taskbar_has_accent_color());
        }
    }

    // ----------------------------------------------------------------- tray

    fn connect_tray(&self) {
        let tray = &self.tray;
        tray.on_open_last(|| with_ui(|ui| ui.open_main(None)));
        tray.on_open(|page| with_ui(|ui| ui.open_main(Some(page))));
        tray.on_refresh(|| with_ui(|ui| ui.collect(None)));
        tray.on_toggle_overlay(|| with_ui(|ui| ui.toggle_overlay()));
        tray.on_toggle_rings(|| {
            with_ui(|ui| {
                let on = !ui.settings.borrow().taskbar.enabled;
                ui.on_change("rings", Change::On(on));
            })
        });
        tray.on_toggle_autostart(|| with_ui(|ui| ui.on_change("autostart", Change::On(!win::autostart_enabled()))));
        tray.on_get_update(|| win::open(aim_core::updates::DOWNLOAD_PAGE));
        tray.on_quit(|| {
            let _ = slint::quit_event_loop();
        });
        tray.set_summary(aim_core::APP_NAME.into());
        self.show_tray();
        if let Err(e) = tray.show() {
            tracing::error!(error = %e, "tray icon not shown");
        }
    }

    fn show_tray(&self) {
        self.tray.set_autostart(win::autostart_enabled());
        self.tray.set_overlay_visible(self.settings.borrow().overlay.enabled);
        self.tray.set_rings_visible(self.settings.borrow().taskbar.enabled);
    }

    // -------------------------------------------------------------- overlay

    fn toggle_overlay(self: &Rc<Self>) {
        let on = !self.settings.borrow().overlay.enabled;
        self.on_change("overlay", Change::On(on));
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
            |ui, result| match result {
                Ok((overview, today, pace, update)) => {
                    *ui.update.borrow_mut() = update;
                    ui.show_update();
                    ui.tray.set_summary(views::tray_summary(&overview).into());
                    *ui.overview.borrow_mut() = Some(overview);
                    *ui.tokens_today.borrow_mut() = today;
                    *ui.pace.borrow_mut() = pace;
                    ui.show_overlay(false);
                    ui.show_rings();
                }
                Err(e) => tracing::warn!(error = %e, "limits not read"),
            },
        );
    }

    /// Shows or hides the news about a newer version in the tray and dashboard.
    fn show_update(&self) {
        let wanted = self.settings.borrow().check_for_updates;
        let version: SharedString = self.update.borrow().as_deref().filter(|_| wanted).unwrap_or_default().into();
        self.tray.set_update(version.clone());
        self.app(|app| app.set_update(version));
    }

    /// Providers left out of the overlay and the rings: hidden there, or switched
    /// off completely.
    fn hidden_providers(&self) -> Vec<String> {
        let settings = self.settings.borrow();
        [settings.overlay.hidden_providers.as_slice(), &settings.disabled_providers].concat()
    }

    /// Creates, updates or removes the overlay. `anchor` moves it back to its
    /// configured place; otherwise it stays where the user dragged it.
    fn show_overlay(&self, anchor: bool) {
        let settings = self.settings.borrow().overlay.clone();
        if !settings.enabled {
            // Dropping the window also frees its memory.
            if let Some(overlay) = self.overlay.borrow_mut().take() {
                let _ = overlay.hide();
            }
            return;
        }
        let overview = self.overview.borrow();
        let Some(overview) = overview.as_ref() else { return };

        let created = self.overlay.borrow().is_none();
        if created {
            CREATING_PANEL.set(true);
            let overlay = self.create_overlay();
            CREATING_PANEL.set(false);
            match overlay {
                Ok(overlay) => *self.overlay.borrow_mut() = Some(overlay),
                Err(e) => return tracing::error!(error = %e, "overlay not created"),
            }
        }
        let overlay = self.overlay.borrow();
        let Some(overlay) = overlay.as_ref() else { return };
        let now = Utc::now();
        let (blocks, message) =
            views::overlay_blocks(overview, &self.hidden_providers(), settings.compact, settings.show_most_room, now);
        overlay.set_compact(settings.compact);
        overlay.set_bars(settings.show_progress_bars);
        overlay.set_resets(settings.show_reset_times);
        overlay.set_message(message.into());
        overlay.set_blocks(blocks);
        overlay.set_updated(format!("updated {}", f::relative(Some(&overview.generated_at), now)).into());

        if created {
            if let Err(e) = overlay.show() {
                return tracing::error!(error = %e, "overlay not shown");
            }
        }
        if created || anchor {
            self.place_overlay(overlay, OVERLAY_CHECKS);
        }
    }

    fn create_overlay(&self) -> Result<OverlayWindow, PlatformError> {
        let overlay = OverlayWindow::new()?;
        let window = overlay.window();
        window.set_size(slint::LogicalSize::new(OVERLAY_WIDTH as f32, 100.0));
        // Out of sight until `place_overlay` knows the monitor and the height.
        window.set_position(slint::PhysicalPosition::new(-32_000, -32_000));
        overlay.set_dark(self.is_dark());
        overlay.on_refresh(|| with_ui(|ui| ui.collect(None)));
        overlay.on_toggle_compact(|| {
            with_ui(|ui| {
                let compact = !ui.settings.borrow().overlay.compact;
                ui.on_change("compact", Change::On(compact));
            })
        });
        overlay.on_open_dashboard(|| with_ui(|ui| ui.open_main(Some(Page::Dashboard))));
        overlay.on_hide_overlay(|| with_ui(|ui| ui.on_change("overlay", Change::On(false))));
        overlay.on_height_changed(|| with_ui(|ui| ui.fit_overlay()));
        overlay.global::<Actions>().on_open_provider(|id| with_ui(|ui| ui.open_provider(&id)));
        Ok(overlay)
    }

    fn place_overlay(&self, overlay: &OverlayWindow, checks: u8) {
        let Some(hwnd) = win::hwnd_of(overlay.window()) else {
            return Timer::single_shot(WINDOW_RETRY, move || {
                with_ui(|ui| {
                    if let Some(overlay) = ui.overlay.borrow().as_ref() {
                        ui.place_overlay(overlay, checks);
                    }
                })
            });
        };
        let settings = self.settings.borrow().overlay.clone();
        win::style_overlay(hwnd, settings.opacity);
        let height = overlay.get_wanted_height() as f64 * settings.scale;
        let dpi = win::anchor_overlay(hwnd, &settings, OVERLAY_WIDTH * settings.scale, height);
        // The chosen size enlarges everything in the overlay, like a higher DPI.
        set_scale(overlay.window(), dpi * settings.scale);
        if checks > 0 {
            Timer::single_shot(WINDOW_RETRY * 4, move || with_ui(|ui| ui.check_overlay(checks - 1)));
        }
    }

    /// The window library may undo a size it did not choose itself, using the
    /// scale factor of the monitor. Places the overlay again when that happened.
    fn check_overlay(&self, checks: u8) {
        let overlay = self.overlay.borrow();
        let Some(overlay) = overlay.as_ref() else { return };
        let Some((width, height)) = win::hwnd_of(overlay.window()).and_then(win::size_of) else { return };
        let factor = overlay.window().scale_factor() as f64;
        let differs = |actual: i32, wanted: f64| (actual as f64 - wanted * factor).abs() > 2.0;
        if differs(width, OVERLAY_WIDTH) || differs(height, overlay.get_wanted_height() as f64) {
            self.place_overlay(overlay, checks);
        }
    }

    /// Follows the height of the content.
    fn fit_overlay(&self) {
        if let Some(overlay) = self.overlay.borrow().as_ref() {
            if let Some(hwnd) = win::hwnd_of(overlay.window()) {
                let factor = overlay.window().scale_factor() as f64;
                let height = overlay.get_wanted_height() as f64;
                win::resize_overlay(hwnd, &self.settings.borrow().overlay, height, factor);
            }
        }
    }

    // -------------------------------------------------------- taskbar rings

    /// Creates, updates or removes the rings on the taskbar.
    fn show_rings(&self) {
        let settings = self.settings.borrow().taskbar.clone();
        let hidden = self.hidden_providers();
        let rings = match self.overview.borrow().as_ref() {
            Some(overview) if settings.enabled => {
                views::rings(overview, &hidden, &self.tokens_today.borrow(), Utc::now())
            }
            _ => Vec::new(),
        };
        if rings.is_empty() {
            self.rings_check.stop();
            taskbar::watch(false, request_place_rings);
            self.hide_hint();
            let window = self.rings.borrow_mut().take();
            if let Some(window) = window {
                let _ = window.hide();
            }
            return;
        }
        let created = self.rings.borrow().is_none();
        if created {
            CREATING_PANEL.set(true);
            let window = self.create_rings();
            CREATING_PANEL.set(false);
            match window {
                Ok(window) => *self.rings.borrow_mut() = Some(window),
                Err(e) => return tracing::error!(error = %e, "taskbar rings not created"),
            }
        }
        if let Some(window) = self.rings.borrow().as_ref() {
            window.set_rings(views::model(rings));
            if created {
                if let Err(e) = window.show() {
                    return tracing::error!(error = %e, "taskbar rings not shown");
                }
            }
        }
        if created {
            taskbar::watch(true, request_place_rings);
            self.rings_check.start(TimerMode::Repeated, RINGS_CHECK, || with_ui(|ui| ui.place_rings()));
        }
        self.place_rings();
    }

    fn create_rings(&self) -> Result<TaskbarWindow, PlatformError> {
        let rings = TaskbarWindow::new()?;
        // Out of sight until `place_rings` found the taskbar.
        rings.window().set_position(slint::PhysicalPosition::new(-32_000, -32_000));
        rings.set_dark(win::taskbar_is_dark());
        rings.set_accent(win::taskbar_has_accent_color());
        rings.on_length_changed(|| with_ui(|ui| ui.place_rings()));
        rings.on_hovered(|id, on, center| with_ui(|ui| ui.on_ring_hovered(&id, on, center as f64)));
        rings.global::<Actions>().on_open_provider(|id| with_ui(|ui| ui.open_provider(&id)));
        Ok(rings)
    }

    /// Keeps the rings on the taskbar. Cheap when nothing changed.
    fn place_rings(&self) {
        // Windows may call this while the window is being replaced.
        let Ok(rings) = self.rings.try_borrow() else { return };
        let Some(rings) = rings.as_ref() else { return };
        let Some(hwnd) = win::hwnd_of(rings.window()) else {
            return Timer::single_shot(WINDOW_RETRY, || with_ui(|ui| ui.place_rings()));
        };
        if !taskbar::exists(hwnd) {
            // The taskbar was closed and took the window along.
            return self.replace_rings_soon();
        }
        let settings = self.settings.borrow().taskbar.clone();
        let Some(bar) = taskbar::visible() else {
            self.hide_hint();
            return taskbar::hide(hwnd);
        };
        if self.rings_bar.replace(Some(bar.id())).is_some_and(|id| id != bar.id()) {
            // The old window may have been left in the layer of a lifted taskbar.
            return self.replace_rings_soon();
        }
        rings.set_vertical(bar.vertical);
        rings.set_small(bar.small);
        let (full, short) = (rings.get_full_length() as f64, rings.get_short_length() as f64);
        let with_names = settings.show_names && !bar.vertical;
        let Some((start, names)) = bar.find_room(with_names.then_some(full), short, settings.position) else {
            self.hide_hint();
            return taskbar::hide(hwnd);
        };
        rings.set_names(names);
        bar.show(hwnd, start, if names { full } else { short });
        set_scale(rings.window(), bar.factor);
    }

    /// Not at once, because the caller still uses the window.
    fn replace_rings_soon(&self) {
        if !self.rings_outdated.replace(true) {
            Timer::single_shot(WINDOW_RETRY, || with_ui(|ui| ui.replace_rings()));
        }
    }

    fn replace_rings(&self) {
        self.hide_hint();
        let window = self.rings.borrow_mut().take();
        if let Some(window) = window {
            let _ = window.hide();
        }
        self.rings_bar.set(None);
        self.rings_outdated.set(false);
        self.show_rings();
    }

    fn on_ring_hovered(&self, id: &str, on: bool, center: f64) {
        if on {
            *self.hovered.borrow_mut() = Some((id.to_string(), center));
            self.hint_delay.start(TimerMode::SingleShot, HINT_DELAY, || with_ui(|ui| ui.show_hint()));
        } else if self.hovered.borrow().as_ref().is_some_and(|(hovered, _)| hovered == id) {
            self.hide_hint();
        }
    }

    fn hide_hint(&self) {
        self.hint_delay.stop();
        *self.hovered.borrow_mut() = None;
        let hint = self.hint.borrow_mut().take();
        if let Some(hint) = hint {
            let _ = hint.hide();
        }
    }

    /// Shows every limit of the provider under the pointer.
    fn show_hint(&self) {
        let Some((id, _)) = self.hovered.borrow().clone() else { return };
        if self.hint.borrow().is_none() {
            CREATING_PANEL.set(true);
            let hint = HintWindow::new();
            CREATING_PANEL.set(false);
            match hint {
                Ok(hint) => {
                    hint.window().set_position(slint::PhysicalPosition::new(-32_000, -32_000));
                    hint.set_dark(self.is_dark());
                    *self.hint.borrow_mut() = Some(hint);
                }
                Err(e) => return tracing::error!(error = %e, "info box not created"),
            }
        }
        let hint = self.hint.borrow();
        let Some(hint) = hint.as_ref() else { return };
        let overview = self.overview.borrow();
        let Some(block) = overview.as_ref().and_then(|o| o.providers.iter().find(|p| p.provider_id == id)) else {
            return;
        };
        hint.set_name(block.provider_name.as_str().into());
        let (today, pace) = (self.tokens_today.borrow().get(&id).copied(), self.pace.borrow().get(&id).copied());
        hint.set_lines(views::model(views::hint(block, today, pace, Utc::now())));
        if let Err(e) = hint.show() {
            return tracing::error!(error = %e, "info box not shown");
        }
        self.place_hint(hint);
    }

    fn place_hint(&self, hint: &HintWindow) {
        let Some(hwnd) = win::hwnd_of(hint.window()) else {
            return Timer::single_shot(WINDOW_RETRY, || {
                with_ui(|ui| {
                    if let Some(hint) = ui.hint.borrow().as_ref() {
                        ui.place_hint(hint);
                    }
                })
            });
        };
        let rings = self.rings.borrow().as_ref().and_then(|r| win::hwnd_of(r.window()));
        let hovered = self.hovered.borrow().clone();
        let (Some(rings), Some((_, center)), Some(bar)) = (rings, hovered, taskbar::visible()) else { return };
        win::style_panel(hwnd);
        win::round_corners(hwnd);
        let size = (hint.get_wanted_width() as f64, hint.get_wanted_height() as f64);
        bar.show_hint(hwnd, rings, center, size);
        set_scale(hint.window(), bar.factor);
        // What was drawn before the window had its size and place may be lost.
        hint.window().request_redraw();
    }

    // ------------------------------------------------------------ dashboard

    fn open_main(self: &Rc<Self>, page: Option<Page>) {
        let created = self.main.borrow().is_none();
        if created {
            match self.create_main() {
                Ok(main) => *self.main.borrow_mut() = Some(main),
                Err(e) => return win::error_box(&format!("The dashboard could not be opened: {e}")),
            }
            self.go_to(page.unwrap_or(Page::Dashboard));
        } else if let Some(page) = page {
            self.go_to(page);
        }
        let main = self.main.borrow();
        let Some(main) = main.as_ref() else { return };
        if let Err(e) = main.show() {
            return tracing::error!(error = %e, "dashboard not shown");
        }
        main.window().set_minimized(false);
        self.focus_main(main, created);
    }

    fn focus_main(&self, main: &MainWindow, created: bool) {
        match win::hwnd_of(main.window()) {
            Some(hwnd) => {
                if created {
                    win::center(hwnd);
                }
                win::set_dark_title_bar(hwnd, main.get_dark());
                win::bring_to_front(hwnd);
            }
            None => Timer::single_shot(WINDOW_RETRY, move || {
                with_ui(|ui| {
                    if let Some(main) = ui.main.borrow().as_ref() {
                        ui.focus_main(main, created);
                    }
                })
            }),
        }
    }

    fn close_main(&self) {
        self.visit.set(self.visit.get() + 1);
        *self.data.borrow_mut() = None;
        *self.view.borrow_mut() = ViewState::default();
        if let Some(main) = self.main.borrow_mut().take() {
            let _ = main.hide();
        }
    }

    fn create_main(self: &Rc<Self>) -> Result<MainWindow, PlatformError> {
        let main = MainWindow::new()?;
        main.set_dark(self.is_dark());
        main.window().on_close_requested(|| {
            with_ui(|ui| {
                if ui.settings.borrow().close_to_tray {
                    // The window cannot be dropped inside its own callback.
                    Timer::single_shot(Duration::ZERO, || with_ui(|ui| ui.close_main()));
                } else {
                    let _ = slint::quit_event_loop();
                }
            });
            CloseRequestResponse::HideWindow
        });

        let actions = main.global::<Actions>();
        actions.on_open_provider(|id| with_ui(|ui| ui.open_provider(&id)));
        actions.on_turn_page(|table, step| with_ui(|ui| ui.turn_page(&table, step)));
        actions.on_row_clicked(|table, key| with_ui(|ui| ui.on_row_clicked(&table, &key)));
        actions.on_row_action(|_, key| with_ui(|ui| ui.remove_price(&key)));
        actions.on_set_on(|id, on| with_ui(|ui| ui.on_change(&id, Change::On(on))));
        actions.on_set_value(|id, value| with_ui(|ui| ui.on_change(&id, Change::Value(value))));
        actions.on_set_text(|id, text| with_ui(|ui| ui.on_change(&id, Change::Text(text.into()))));
        actions.on_set_choice(|id, index| with_ui(|ui| ui.on_change(&id, Change::Choice(index.max(0) as usize))));
        actions.on_remove(|id| with_ui(|ui| ui.remove_alert(&id)));
        actions.on_run(|id| with_ui(|ui| ui.on_button(&id)));

        let app = main.global::<App>();
        app.set_version(aim_core::APP_VERSION.into());
        app.set_author(env!("CARGO_PKG_AUTHORS").into());
        app.set_opencode_range(self.view.borrow().opencode_range as i32);
        app.set_analytics_days(self.view.borrow().analytics_days as i32);
        app.set_analytics_bucket(self.view.borrow().analytics_bucket as i32);
        app.on_navigate(|page| with_ui(|ui| ui.go_to(page)));
        app.on_collect(|| with_ui(|ui| ui.collect(None)));
        app.on_toggle_overlay(|| with_ui(|ui| ui.toggle_overlay()));
        app.on_get_update(|| win::open(aim_core::updates::DOWNLOAD_PAGE));
        app.on_opencode_range_chosen(|i| {
            with_ui(|ui| {
                ui.app(|app| app.set_opencode_range(i));
                ui.choose(|v| {
                    v.opencode_range = i.max(0) as usize;
                    v.pages.clear();
                })
            })
        });
        app.on_models_search(|text| with_ui(|ui| ui.filter("models", |v| v.model_search = text.trim().to_lowercase())));
        app.on_models_provider(|i| {
            with_ui(|ui| ui.filter("models", |v| v.model_provider = picked(&v.model_providers, i)))
        });
        app.on_models_sort(|i| with_ui(|ui| ui.filter("models", |v| v.model_sort = i.max(0) as usize)));
        app.on_analytics_days_chosen(|i| with_ui(|ui| ui.choose(|v| v.analytics_days = i.max(0) as usize)));
        app.on_analytics_bucket_chosen(|i| with_ui(|ui| ui.choose(|v| v.analytics_bucket = i.max(0) as usize)));
        app.on_analytics_provider(|i| {
            with_ui(|ui| ui.choose(|v| v.analytics_provider = picked(&v.analytics_providers, i).map(|p| p.0)))
        });
        app.on_sessions_tool(|i| {
            with_ui(|ui| {
                ui.choose(|v| {
                    v.session_tool = picked(&v.session_tools, i).map(|t| t.0);
                    v.session = None;
                    v.pages.clear();
                })
            })
        });
        app.on_close_session(|| with_ui(|ui| ui.choose(|v| v.session = None)));
        app.on_add_threshold(|share| with_ui(|ui| ui.add_threshold(share)));
        app.on_mark_read(|| {
            with_ui(|ui| ui.change(|s| backend::mark_notifications_read(s).map(|()| "All notifications marked as read".into())))
        });
        app.on_open_section(|i| {
            with_ui(|ui| {
                ui.view.borrow_mut().section = i;
                ui.go_to(Page::Settings);
            })
        });
        app.on_add_price(|pattern, provider, input, output, write, read| {
            let rates = [input, output, write, read].map(|t| parse_rate(&t));
            let mut added = false;
            with_ui(|ui| added = ui.add_price(pattern.trim(), provider.trim(), rates));
            added
        });
        app.on_collect_provider(|| {
            with_ui(|ui| {
                let id = ui.view.borrow().provider.clone();
                ui.collect(Some(id));
            })
        });
        app.on_save_secret(|secret| {
            with_ui(|ui| {
                let id = ui.view.borrow().provider.clone();
                ui.change(move |s| backend::set_provider_secret(s, id, secret.into()).map(|()| "Key stored".into()));
            })
        });
        app.on_clear_secret(|| {
            with_ui(|ui| {
                let id = ui.view.borrow().provider.clone();
                ui.change(move |s| backend::clear_provider_secret(s, id).map(|()| "Key removed".into()));
            })
        });
        app.on_show_snippet(|| {
            with_ui(|ui| {
                ui.view.borrow_mut().snippet = backend::get_claude_bridge_snippet(&ui.state);
                ui.render();
            })
        });
        app.on_open_docs(|| {
            with_ui(|ui| {
                if let Some((PageData::Provider(detail), _)) = ui.data.borrow().as_ref() {
                    if let Some(url) = &detail.info.docs_url {
                        win::open(url);
                    }
                }
            })
        });
        Ok(main)
    }

    fn app(&self, action: impl FnOnce(&App)) {
        if let Some(main) = self.main.borrow().as_ref() {
            action(&main.global::<App>());
        }
    }

    fn go_to(&self, page: Page) {
        {
            let mut view = self.view.borrow_mut();
            // Filter lists start at "all" again when their page is opened.
            *view = ViewState {
                page,
                provider: std::mem::take(&mut view.provider),
                section: view.section,
                opencode_range: view.opencode_range,
                analytics_days: view.analytics_days,
                analytics_bucket: view.analytics_bucket,
                ..Default::default()
            };
        }
        self.visit.set(self.visit.get() + 1);
        *self.data.borrow_mut() = None;
        if let Some(main) = self.main.borrow().as_ref() {
            let app = main.global::<App>();
            app.set_loaded(false);
            app.set_settings_section(self.view.borrow().section);
            if page == Page::Provider {
                main.global::<Views>().set_provider(ProviderView::default());
                main.global::<Views>().set_provider_fields(views::model(Vec::new()));
            }
            app.set_page(page);
        }
        self.reload();
    }

    fn open_provider(self: &Rc<Self>, id: &str) {
        // Usage lists contain providers without an integration of their own.
        let known = aim_core::engine::provider_names().contains_key(id);
        if known {
            self.view.borrow_mut().provider = id.into();
        }
        self.open_main(Some(if known { Page::Provider } else { Page::Providers }));
    }

    /// Changes a choice that needs other data.
    fn choose(&self, change: impl FnOnce(&mut ViewState)) {
        change(&mut self.view.borrow_mut());
        self.reload();
    }

    /// Changes a choice that only affects how loaded data is shown.
    fn filter(&self, table: &str, change: impl FnOnce(&mut ViewState)) {
        {
            let mut view = self.view.borrow_mut();
            change(&mut view);
            view.pages.remove(table);
        }
        self.render();
    }

    fn turn_page(&self, table: &str, step: i32) {
        {
            let mut view = self.view.borrow_mut();
            let page = view.pages.entry(table.into()).or_default();
            *page = page.saturating_add_signed(step as isize);
        }
        self.render();
    }

    fn on_row_clicked(self: &Rc<Self>, table: &str, key: &str) {
        match table {
            "oc-providers" => self.open_provider(key),
            "sessions" => self.choose(|v| v.session = Some(key.into())),
            _ => {}
        }
    }

    // ----------------------------------------------------------------- data

    /// Reads the data of the current page again.
    fn reload(&self) {
        match self.main.borrow().as_ref() {
            Some(main) if !main.window().is_minimized() => {}
            _ => return,
        }
        if self.loading.replace(true) {
            self.reload_again.set(true);
            return;
        }
        let visit = self.visit.get();
        let load = loader(&self.view.borrow());
        self.query(load, move |ui, result| {
            ui.loading.set(false);
            let current = ui.visit.get() == visit;
            if current {
                match result {
                    Ok(data) => {
                        *ui.data.borrow_mut() = Some(data);
                        ui.render();
                    }
                    Err(e) => ui.show_notice(&format!("The data could not be read: {e}"), Tone::Danger),
                }
            }
            if ui.reload_again.take() || !current {
                ui.reload();
            }
        });
    }

    /// Shows the loaded data with the current choices.
    fn render(&self) {
        let main = self.main.borrow();
        let data = self.data.borrow();
        let (Some(main), Some((data, status))) = (main.as_ref(), data.as_ref()) else { return };
        let app = main.global::<App>();
        let out = main.global::<Views>();
        let ctx = self.context();
        let mut view = self.view.borrow_mut();
        let view = &mut *view;

        match data {
            PageData::Dashboard(d) => out.set_dashboard(views::dashboard(&d.0, &d.1, &d.2, status, ctx)),
            PageData::Providers(list) => out.set_providers(views::provider_cards(list, ctx)),
            PageData::Provider(d) => {
                out.set_provider(views::provider(d, &view.snippet, ctx));
                if view.fields_of != d.info.provider_id {
                    view.fields_of = d.info.provider_id.clone();
                    out.set_provider_fields(views::model(settings::provider_fields(&d.info)));
                }
            }
            PageData::OpenCode(o) => out.set_opencode(views::opencode(o, &view.pages, ctx)),
            PageData::Models(list) => {
                let mut providers: Vec<String> = list.iter().map(|m| m.provider_id.clone()).collect();
                providers.sort();
                providers.dedup();
                if view.model_providers != providers {
                    app.set_model_providers(options("All providers", providers.iter()));
                    view.model_providers = providers;
                }
                out.set_models(views::models(&filter_models(list, view), &view.pages, ctx));
            }
            PageData::Analytics(a, providers) => {
                let known: Vec<(String, String)> =
                    providers.iter().map(|p| (p.provider_id.clone(), p.display_name.clone())).collect();
                if view.analytics_providers != known {
                    app.set_analytics_providers(options("All providers", known.iter().map(|p| &p.1)));
                    view.analytics_providers = known;
                }
                out.set_analytics(views::analytics(a, BUCKETS[view.analytics_bucket], &view.pages, ctx));
            }
            PageData::Sessions { shown, all, detail } => {
                let mut tools: Vec<(String, String)> =
                    all.iter().map(|s| (s.tool_id.clone(), s.tool_name.clone())).collect();
                tools.sort_by(|a, b| a.1.cmp(&b.1));
                tools.dedup();
                if view.session_tools != tools {
                    app.set_session_tools(options("All tools", tools.iter().map(|t| &t.1)));
                    view.session_tools = tools;
                }
                out.set_sessions(views::sessions(shown, detail.as_deref(), &view.pages, ctx));
            }
            PageData::Alerts { rules, history } => {
                let (thresholds, events) = settings::alert_rows(rules);
                let history = views::notification_table(history, &view.pages);
                out.set_alerts(AlertsView { thresholds, events, history });
            }
            PageData::Settings(extra) => {
                out.set_settings(settings::section(view.section, &self.settings.borrow(), status, extra, &view.pages));
            }
        }
        app.set_loaded(true);
        app.set_overlay_visible(self.settings.borrow().overlay.enabled);
        app.set_monitor_text(
            format!(
                "{} providers active\nChecked every {}",
                status.providers_active,
                f::countdown(status.refresh_interval_secs as i64).trim_end_matches(" 0m")
            )
            .into(),
        );
        app.set_sync_text(match &status.last_run_at {
            Some(ts) => format!("Last collected {}", f::relative(Some(ts), ctx.now)).into(),
            None => "Waiting for the first collection".into(),
        });
        drop((app, out));
        self.show_update();
        self.show_collecting();
    }

    fn show_collecting(&self) {
        let collecting = self.state.single_flight.is_running();
        self.app(|app| {
            app.set_collecting(collecting);
            if collecting {
                app.set_sync_text("Collecting data from your AI tools…".into());
            }
        });
        if let Some(overlay) = self.overlay.borrow().as_ref() {
            overlay.set_collecting(collecting);
        }
    }

    fn collect(&self, provider: Option<String>) {
        let state = self.state.clone();
        std::thread::spawn(move || {
            if let Err(e) = run_collection(&state, "manual", provider.as_deref()) {
                let message = format!("The collection failed: {e}");
                let _ = slint::invoke_from_event_loop(move || with_ui(|ui| ui.show_notice(&message, Tone::Danger)));
            }
        });
    }

    fn show_notice(&self, message: &str, tone: Tone) {
        self.app(|app| app.set_notice(views::tag(message, tone)));
        self.notice.start(TimerMode::SingleShot, Duration::from_secs(8), || {
            with_ui(|ui| ui.app(|app| app.set_notice(Tag::default())))
        });
    }

    // -------------------------------------------------------------- changes

    fn on_change(self: &Rc<Self>, id: &str, change: Change) {
        if let Some(rule) = id.strip_prefix("alert:") {
            if let Change::On(on) = change {
                self.switch_alert(rule, on);
            }
            return;
        }
        if let (Some(key), Change::Text(value)) = (id.strip_prefix("config:"), &change) {
            return self.save_provider_field(key, value);
        }
        if let ("autostart", Change::On(on)) = (id, &change) {
            if let Err(e) = win::set_autostart(*on) {
                self.show_notice(&format!("Start with Windows could not be changed: {e}"), Tone::Danger);
            }
            self.settings.borrow_mut().start_with_windows = win::autostart_enabled();
            self.show_tray();
            self.save_soon();
            return self.reload();
        }

        if !settings::apply(&mut self.settings.borrow_mut(), id, &change) {
            return tracing::warn!(id, ?change, "unknown setting");
        }
        self.save_soon();
        self.apply_theme();
        self.show_tray();
        let enabled = self.settings.borrow().overlay.enabled;
        self.app(|app| app.set_overlay_visible(enabled));
        match id {
            // Content changed: the overlay keeps its place and fits itself.
            "compact" | "resets" | "bars" | "most-room" => self.show_overlay(false),
            "overlay" | "topmost" | "anchor" | "monitor" | "opacity" | "scale" => self.show_overlay(true),
            "rings" | "ring-names" | "ring-position" => self.show_rings(),
            "updates" => self.show_update(),
            "shortcut" => {
                let keys = self.settings.borrow().overlay.shortcut;
                if !win::set_shortcut(keys, request_toggle_overlay) {
                    self.show_notice("Another app already uses these keys. Choose different ones.", Tone::Danger);
                }
            }
            _ if id.starts_with("show:") || id.starts_with("provider:") => {
                self.show_overlay(false);
                self.show_rings();
            }
            _ => {}
        }
        // Switches show the stored value, so they need the new one. Number and
        // text fields already show what was typed.
        if matches!(change, Change::On(_)) {
            self.show_switch(id);
        }
    }

    /// Updates the switch rows in place, which keeps the other fields intact.
    fn show_switch(&self, id: &str) {
        use slint::Model;
        let main = self.main.borrow();
        let Some(main) = main.as_ref() else { return };
        let out = main.global::<Views>();
        let update = |cards: slint::ModelRc<SettingCard>, on: &dyn Fn(&str) -> bool| {
            for card in cards.iter() {
                for i in 0..card.rows.row_count() {
                    if let Some(mut row) = card.rows.row_data(i).filter(|r| r.id == id) {
                        row.on = on(&row.id);
                        card.rows.set_row_data(i, row);
                    }
                }
            }
        };
        let settings = self.settings.borrow();
        let on = |id: &str| stored_switch(&settings, id);
        let view = out.get_settings();
        update(view.left, &on);
        update(view.right, &on);
        let cards = out.get_providers();
        for i in 0..cards.row_count() {
            if let Some(mut card) = cards.row_data(i).filter(|c| id.strip_prefix("provider:") == Some(&c.id)) {
                card.enabled = on(id);
                cards.set_row_data(i, card);
            }
        }
    }

    /// Writes the settings shortly after the last change.
    fn save_soon(&self) {
        self.save.start(TimerMode::SingleShot, Duration::from_millis(400), || with_ui(|ui| ui.save_settings()));
    }

    fn save_settings(&self) {
        let settings = self.settings.borrow().clone();
        self.query(
            move |state| state.lock_db().and_then(|db| settings.save(&db)).map_err(|e| e.to_string()),
            |ui, result| {
                if let Err(e) = result {
                    ui.show_notice(&format!("The settings could not be saved: {e}"), Tone::Danger);
                }
            },
        );
    }

    /// Used on exit, when a change may still wait to be written.
    fn save_now(&self) {
        if self.save.running() {
            if let Ok(db) = self.state.lock_db() {
                let _ = self.settings.borrow().save(&db);
            }
        }
    }

    fn save_provider_field(&self, key: &str, value: &str) {
        let data = self.data.borrow();
        let Some((PageData::Provider(detail), _)) = data.as_ref() else { return };
        let id = detail.info.provider_id.clone();
        let (key, value) = (key.to_string(), value.trim().to_string());
        self.change(move |state| {
            backend::set_provider_field(state, &id, &key, &value).map(|()| "Saved".into())
        });
    }

    fn alert_rule(&self, id: &str) -> Option<AlertConfigRow> {
        match self.data.borrow().as_ref() {
            Some((PageData::Alerts { rules, .. }, _)) => rules.iter().find(|r| r.id == id).cloned(),
            _ => None,
        }
    }

    fn switch_alert(&self, id: &str, on: bool) {
        let Some(mut rule) = self.alert_rule(id) else { return };
        rule.enabled = on;
        self.query(move |state| backend::save_alert_config(state, rule), |ui, result| {
            if let Err(e) = result {
                ui.show_notice(&format!("The alert could not be changed: {e}"), Tone::Danger);
            }
            ui.reload();
        });
    }

    fn remove_alert(&self, id: &str) {
        let Some(rule) = id.strip_prefix("alert:").and_then(|id| self.alert_rule(id)) else { return };
        let label = f::percent(rule.threshold);
        self.change(move |s| backend::delete_alert_config(s, rule.id).map(|()| format!("Warning at {label} removed")));
    }

    fn add_threshold(&self, share: i32) {
        let id = format!("threshold-{share}");
        let exists = match self.data.borrow().as_ref() {
            Some((PageData::Alerts { rules, .. }, _)) => {
                rules.iter().any(|r| r.kind == AlertKind::Threshold.as_str() && r.threshold == Some(share as f64))
            }
            _ => false,
        };
        if exists {
            return self.show_notice(&format!("There already is a warning at {share}%"), Tone::Warn);
        }
        let rule = AlertConfigRow {
            id,
            provider_id: None,
            kind: AlertKind::Threshold.as_str().into(),
            threshold: Some(share as f64),
            enabled: true,
            cooldown_minutes: 30,
        };
        self.change(move |s| backend::save_alert_config(s, rule).map(|()| format!("Warning at {share}% added")));
    }

    fn add_price(&self, pattern: &str, provider: &str, rates: [Option<f64>; 4]) -> bool {
        let [Some(input), Some(output), Some(write), Some(read)] = rates else {
            self.show_notice("Prices must be numbers of 0 or more, for example 2.5", Tone::Danger);
            return false;
        };
        let (pattern, provider) = (pattern.trim(), provider.trim());
        if pattern.is_empty() {
            self.show_notice("Enter the name of the model, or a part of it", Tone::Danger);
            return false;
        }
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
        true
    }

    fn remove_price(&self, key: &str) {
        let Ok(id) = key.parse::<i64>() else { return };
        self.change(move |s| {
            backend::delete_price(s, id).map(|()| "Price removed, and past costs calculated again".into())
        });
    }

    fn on_button(&self, id: &str) {
        match id {
            "open-folder" => win::open(&self.state.env.app_data_dir().display().to_string()),
            "open-log" => match &self.state.log_path {
                Some(path) => win::open(&path.display().to_string()),
                None => self.show_notice("There is no log file", Tone::Warn),
            },
            "backup" => self.change(|s| backend::backup_database(s).map(|path| format!("Backup saved: {path}"))),
            "export-json" => self.change(|s| backend::export_data(s, "json").map(|path| format!("Exported: {path}"))),
            "export-csv" => self.change(|s| backend::export_data(s, "csv").map(|path| format!("Exported: {path}"))),
            "restore" => {
                // The dialog blocks its thread until a file is chosen.
                std::thread::spawn(|| {
                    if let Some(path) = win::pick_database() {
                        let _ = slint::invoke_from_event_loop(move || with_ui(|ui| ui.restore(path)));
                    }
                });
            }
            other => tracing::warn!(id = other, "unknown button"),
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
            |ui, result| {
                match result {
                    Ok((saved, settings)) => {
                        *ui.settings.borrow_mut() = settings;
                        ui.show_notice(&format!("Backup restored. The previous data was saved: {saved}"), Tone::Info);
                    }
                    Err(e) => ui.show_notice(&format!("The backup could not be restored: {e}"), Tone::Danger),
                }
                ui.apply_theme();
                ui.reload();
                ui.reload_overlay();
                // The backup knows nothing about the time since it was made.
                ui.collect(None);
            },
        );
    }
}

/// The value behind an entry of a filter list, or none for "all".
fn picked<T: Clone>(values: &[T], index: i32) -> Option<T> {
    usize::try_from(index - 1).ok().and_then(|i| values.get(i)).cloned()
}

fn options<'a>(all: &str, names: impl Iterator<Item = &'a String>) -> slint::ModelRc<SharedString> {
    views::model(std::iter::once(all.into()).chain(names.map(|n| n.as_str().into())).collect())
}

/// Empty means 0. Both "2.5" and "2,5" are understood.
fn parse_rate(text: &str) -> Option<f64> {
    let text = text.trim().replace(',', ".");
    if text.is_empty() {
        return Some(0.0);
    }
    text.parse::<f64>().ok().filter(|v| v.is_finite() && *v >= 0.0)
}

fn stored_switch(s: &AppSettings, id: &str) -> bool {
    match id {
        "costs" => s.show_cost_estimates,
        "start-minimized" => s.start_minimized,
        "close-to-tray" => s.close_to_tray,
        "overlay" => s.overlay.enabled,
        "compact" => s.overlay.compact,
        "topmost" => s.overlay.always_on_top,
        "resets" => s.overlay.show_reset_times,
        "bars" => s.overlay.show_progress_bars,
        "rings" => s.taskbar.enabled,
        "ring-names" => s.taskbar.show_names,
        "notify" => s.notifications.enabled,
        _ => match id.split_once(':') {
            Some(("show", provider)) => !s.overlay.hidden_providers.iter().any(|p| p == provider),
            Some(("provider", provider)) => s.provider_enabled(provider),
            _ => false,
        },
    }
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
        assert_eq!(picked(&values, -1), None);
        assert_eq!(picked(&values, 9), None);
    }
}
