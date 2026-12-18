// SPDX-License-Identifier: GPL-3.0-only
//! The app's Rust UI: its root component, which `nsh run`, `nsh package`
//! and `cargo run` mount.

pub mod account;
pub mod cfg;
pub mod components;
pub mod datadir;
pub mod download;
pub mod error;
pub mod pageprobe;
pub mod proc;
pub mod promo;
pub mod settings;
pub mod site_icons;
pub mod sites;
pub mod sniff;
pub mod store;
pub mod translations;
pub mod ui;
pub mod updater;

use std::cell::RefCell;
use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::time::Duration;

use nsh_core::file_dialog::OpenDialog;
use nsh_core::{
    desktop::{TitleBarOptions, TitleBarStyle, WindowAttributes},
    element::desktop::window as app_window,
    prelude::*,
};

use crate::components::{BinPaths, Comp};
use crate::download::args::DownloadSpec;
use crate::download::queue::{Clock, Task};
use crate::error::ErrorKind;
use crate::promo::{DenyList, PromoInput};
use crate::settings::Settings;
use crate::sites::{PageKind, SiteHit};
use crate::sniff::oembed::{self, PanelHeader};
use crate::sniff::{
    MediaInfo, SniffCache, SniffError, dump_json_args, parse_dump, user_error_kind,
};
use crate::ui::panel::{
    PanelEvents, PanelKind, PanelOwner, PanelState, locked_by_ceiling, pro_link,
};
use crate::ui::pro_prompt::ProPrompt;
use crate::ui::settings::{SettingsState, UpdateStatus, download_dir, initial_update_status};
use crate::ui::shell::{
    Address, MediaPress, ShellSlots, ShellState, TabModel, Tabs, bin_paths, promo_input, today_now,
};

/// The app's UI set (`nsh.json` `"rust"`): what a TSX entry may import from
/// `medioloader-lite/native`.
#[native_module("medioloader-lite/native")]
fn native(registry: &mut Registry) {
    registry.register::<App>();
}

/// The application's root component: the browser shell (`nsh.json` `"root"`).
///
/// The state later tasks share is built here, once, in this component's scope:
/// the tabs, the address field, settings, the download queue, the panel's
/// anchor refs, and the slot signals Task 15/16 write. `ui/shell.rs` owns the
/// layout.
///
/// The queue's interval is started here too, **not** inside the window's
/// content region: on macOS closing the window leaves the process running, and
/// an interval owned by that region would stop downloads with it.
#[component]
pub fn App() -> impl IntoElement {
    // The system's title bar goes: the app draws its own, spec §5.1.
    let mut title_bar = TitleBarOptions::default();
    title_bar.style = TitleBarStyle::Hidden;
    title_bar.height = Some(px(42.0));
    let mut attributes = WindowAttributes::default();
    attributes.title_bar = Some(title_bar);
    // Both floating panels occupy a column only on Windows (spec §5.2's
    // squeeze): the panel's 340 plus the sidebar's 320 (spec §5.3) leaves a
    // usable page beside them, which the window promises by refusing to go
    // narrower (Task 16's coexistence rule, pinned by
    // `sidebar::tests::the_squeezed_layout_promises_room_for_both_columns`).
    attributes.min_size = Some(Some(nsh_core::geometry::size(
        px(crate::ui::sidebar::MIN_WINDOW_WIDTH),
        px(crate::ui::sidebar::MIN_WINDOW_HEIGHT),
    )));

    let dir = nsh_core::data_dir().unwrap_or_default();
    let clock = Clock::system();
    let today = crate::ui::shell::today_now(&clock);
    let loaded = crate::settings::load(&dir, &today);

    // The chosen theme and language go in before any view is built: both
    // calls land in the engine's first update (`set_color_scheme` queues a
    // mount item, `set_locale` the engine's locale request), so the first
    // frame already draws in them. See `ui::first_run` for the timing and
    // thread rules.
    crate::ui::first_run::apply_startup(&loaded);
    let settings = signal(loaded.clone());
    let downloads = signal(Vec::new());
    let settings_open = signal(false);
    let settings_state = crate::ui::settings::SettingsState::new(
        settings,
        downloads.read_only(),
        dir.clone(),
        settings_open,
    );

    // The passive update notice (Task 19): the last signed check's result,
    // when it is still newer than this build, plus a dismissal recorded
    // through the settings saver. It never downloads or restarts by itself;
    // installing stays the About page's `install_on_quit`.
    let update_notice = signal(
        crate::updater::load_state(&dir)
            .info()
            .map(|info| info.version),
    );
    let dismiss_update: Rc<dyn Fn()> = {
        let saver = settings_state.clone();
        Rc::new(move || {
            if let Some(version) = update_notice.get() {
                saver.dismiss_update(&version);
            }
            update_notice.set(None);
        })
    };
    let agree_notice: Rc<dyn Fn()> = {
        let saver = settings_state.clone();
        Rc::new(move || saver.agree_notice())
    };

    // The locked press being confirmed — a >720p row in the panel, a 🔒 tile
    // on the new tab page — answered by `ui::pro_prompt`'s modal (spec §5.2).
    let pro_prompt = signal(None::<ProPrompt>);
    let on_pro_ok = {
        let prompt = pro_prompt;
        Rc::new(move || {
            if let Some(kind) = prompt.get_untracked() {
                drop(open_url(pro_link(kind.utm_medium())));
            }
            prompt.set(None);
        })
    };
    let on_pro_cancel = {
        let prompt = pro_prompt;
        Rc::new(move || prompt.set(None))
    };
    let state = ShellState {
        tabs: signal(Tabs::new(dir.clone(), clock.clone())),
        address: signal(Address::default()),
        settings,
        downloads,
        media_request: signal(None::<MediaPress>),
        sidebar_open: signal(false),
        queue: Rc::new(RefCell::new(crate::ui::shell::build_queue(&dir, &loaded))),
        deny: Rc::new(crate::promo::DenyList::load()),
        dir,
        clock,
        // Task 15 anchors its panel to `state.media_button`; both refs live in
        // this component, so they survive the window's content being remade.
        media_button: element_ref(),
        address_field: element_ref(),
        update_notice,
        dismiss_update,
        pro_prompt,
    };
    let _ticker = crate::ui::shell::start_queue_ticker(Rc::clone(&state.queue), state.downloads);

    // The packaged components are laid into `dataDir/bin` before anything can
    // use them (spec §9.1). Off the engine thread — three copies of a 120 MB set
    // is not a first frame — and under the app's own owner, so the lay outlives
    // the window that started it (a spawned task ends with its owner).
    let _bundled = {
        let dir = state.dir.clone();
        Owner::current().run(|| {
            spawn(async move {
                if !blocking(move || install_bundled(&dir))
                    .await
                    .unwrap_or(false)
                {
                    log::warn!("bundled components are missing; downloads will fail");
                }
            })
        })
    };
    let check_state = settings_state.clone();
    let check_dir = state.dir.clone();
    let check_settings = state.settings;
    let on_check_updates = Rc::new(move || {
        let locale = check_settings
            .with(|settings| settings.locale.clone())
            .unwrap_or_else(|| nsh_core::element::locale().to_string());
        let shown = check_state.clone();
        crate::updater::check_now(check_dir.clone(), Some(locale), move |status| {
            shown.set_update_status(UpdateStatus::from_platform(status));
        });
    });
    // `download` owns the spawn, the runtime's progress callback and the
    // state-file write; this closure only turns its two answers into the
    // About page's state (spec §10).
    let on_download_update: Rc<dyn Fn()> = {
        let dir = state.dir.clone();
        let ui = settings_state.clone();
        Rc::new(move || {
            let progress = ui.clone();
            let finished = ui.clone();
            let finished_dir = dir.clone();
            crate::updater::download(
                &dir,
                move |fraction| progress.set_update_status(UpdateStatus::Downloading(fraction)),
                move |result| match result {
                    Ok(()) => {
                        if let Some(info) = crate::updater::load_state(&finished_dir).info() {
                            finished.set_update_status(UpdateStatus::Ready {
                                version: info.version,
                            });
                        }
                    }
                    Err(error) => {
                        log::warn!("update: the download failed: {error}");
                        finished
                            .status
                            .set(Some(crate::ui::settings::Status::UpdateFailed));
                        if let Some(status) =
                            initial_update_status(&crate::updater::load_state(&finished_dir))
                        {
                            finished.set_update_status(status);
                        }
                    }
                },
            );
        })
    };
    let on_restart_update: Rc<dyn Fn()> = Rc::new(crate::updater::install_and_restart);
    let on_install_on_quit: Rc<dyn Fn()> = Rc::new(crate::updater::install_on_quit);
    let on_open_release: Rc<dyn Fn()> = Rc::new(crate::updater::open_release_page);

    // The components section's actions (spec §9.2): `components::update` owns
    // the requests, the hashing and the swap, and writes back the signals the
    // page holds. `Owner::current()` here is `App`'s own — taken in its
    // component body — so a check or a download outlives both the settings
    // page and the window, the rule `updater::start` follows for the same
    // reason.
    let app_owner = Owner::current();
    let on_check_component = {
        let data = state.dir.clone();
        let ui = settings_state.component_ui(app_owner);
        Rc::new(move |comp: Comp| crate::components::update::check_async(comp, data.clone(), ui))
            as Rc<dyn Fn(Comp)>
    };
    let on_download_component = {
        let data = state.dir.clone();
        let ui = settings_state.component_ui(app_owner);
        Rc::new(move |comp: Comp| crate::components::update::download_async(comp, data.clone(), ui))
            as Rc<dyn Fn(Comp)>
    };
    let on_component_channel = {
        let data = state.dir.clone();
        let ui = settings_state.component_ui(app_owner);
        Rc::new(move |channel| crate::components::update::set_channel(channel, &data, ui))
            as Rc<dyn Fn(crate::components::update::Channel)>
    };
    let settings_events = crate::ui::settings::SettingsEvents {
        on_check_updates,
        on_download_update,
        on_restart_update,
        on_install_on_quit,
        on_open_release,
        on_check_component,
        on_download_component,
        on_component_channel,
    };

    // The quiet startup check belongs to this component's owner, not the
    // window's content: closing the window must not cancel it (Task 20's rule).
    let update_state = settings_state.clone();
    crate::updater::start(state.dir.clone(), move |info| {
        update_notice.set(Some(info.version.clone()));
        update_state.set_update_status(UpdateStatus::Available {
            version: info.version,
            can_install: info.can_install,
        });
    });

    // The components' scheduled check (spec §9.2's 后台策略): ten seconds after
    // launch, then once a day, and only ever a read. Its whole output is the
    // version text on the settings rows and one dot on the gear — the download
    // stays behind its button, because an open-source app fetching 40 MB of
    // binaries by itself is the accident the spec names. Both handles are held by
    // this component, so the schedule ends with the app, not with a window.
    let sweep_ui = settings_state.component_ui(app_owner);
    let sweep_dir = state.dir.clone();
    let _sweep_first = Owner::current().run(|| {
        let dir = sweep_dir.clone();
        set_timeout(COMPONENT_SWEEP_DELAY, move || {
            crate::components::update::sweep(dir.clone(), sweep_ui);
        })
    });
    let _sweep_daily = Owner::current().run(|| {
        set_interval(COMPONENT_SWEEP_PERIOD, move || {
            crate::components::update::sweep(sweep_dir.clone(), sweep_ui);
        })
    });

    // Task 16's download column. It reads the snapshot the driver above
    // publishes and writes back only through the queue's own user actions
    // (`pause` / `resume` / `cancel` / `remove_all_done`): no tick, no timer,
    // no scheduling here (spec §5.3, plan Task 14's hand-off).
    let sidebar_state = crate::ui::sidebar::SidebarState::new(state.sidebar_open);
    let sidebar_events = {
        use crate::ui::sidebar::{Act, disk_folder, disk_name};
        let queue = Rc::clone(&state.queue);
        let downloads = state.downloads;
        let on_action = Rc::new(move |id: &str, act: Act| {
            let snapshot = {
                let mut queue = queue.borrow_mut();
                match act {
                    Act::Pause => queue.pause(id),
                    // 「重试」 is `resume` with the automatic budget re-spent
                    // (Task 10's `resume` on a `Failed` row).
                    Act::Resume | Act::Retry => queue.resume(id),
                    // A queued row starts on the driver's next tick, and a
                    // finished row's play never reaches the queue.
                    Act::Start | Act::Play => {}
                }
                queue.snapshot()
            };
            downloads.set(snapshot);
        });
        let queue = Rc::clone(&state.queue);
        let downloads = state.downloads;
        let on_delete = Rc::new(move |id: &str, delete_file: bool| {
            let snapshot = {
                let mut queue = queue.borrow_mut();
                // Deletion goes through the queue so both dedupe keys are
                // released, and it unlinks the row's `save_path` (spec §5.3).
                queue.cancel(id, delete_file);
                queue.snapshot()
            };
            downloads.set(snapshot);
        });
        let queue = Rc::clone(&state.queue);
        let downloads = state.downloads;
        let on_clear_done = Rc::new(move || {
            let snapshot = {
                let mut queue = queue.borrow_mut();
                queue.remove_all_done();
                queue.snapshot()
            };
            downloads.set(snapshot);
        });
        let tabs = state.tabs;
        let on_open_page = Rc::new(move |url: &str| {
            tabs.update(|tabs| {
                tabs.open(url);
            });
        });
        let on_open_downloads_dir = Rc::new(move || {
            let Some(dir) = crate::ui::settings::download_dir() else {
                return;
            };
            let _ = std::fs::create_dir_all(&dir);
            drop(open_path(dir));
        });
        crate::ui::sidebar::SidebarEvents {
            on_action,
            on_delete,
            on_clear_done,
            on_open_page,
            on_open_downloads_dir,
            on_play: Rc::new(|path: &Path| drop(open_path(path.to_path_buf()))),
            on_open_folder: Rc::new(|path: &Path| drop(open_path(disk_folder(path)))),
            on_copy_name: Rc::new(|path: &Path| drop(set_clipboard_text(disk_name(path)))),
            on_open_pro: Rc::new(|url: &str| drop(open_url(url))),
        }
    };

    // Task 15's panel, mounted for real: the media panel, its sniff runner and
    // the effects that feed it (spec §5.2, §7.2). It lives in this component's
    // scope, beside the queue's ticker, because the requests it waits on are
    // cancelled when the task holding them is dropped, and closing the window
    // must not cancel them with it.
    let panel = MediaPanel::new(&state, &settings_state);
    panel.start();

    let shell_state = state.clone();
    let gear_state = settings_state.clone();
    let overlay_state = settings_state;
    let overlay_events = settings_events;
    let pro_prompt_view = crate::ui::pro_prompt::prompt_view;
    let pro_prompt_sig = state.pro_prompt;

    app_window()
        .id("main")
        // Opens at the desktop app's size (1280×800); `min_size` above is what
        // the two squeezed columns need on Windows, not a preference.
        .default_size(nsh_core::geometry::size(px(1280.0), px(800.0)))
        .attributes(attributes)
        .content(move || {
            let gear = gear_state.clone();
            let overlay = overlay_state.clone();
            let events = overlay_events.clone();
            let sidebar = sidebar_state.clone();
            let sidebar_events = sidebar_events.clone();
            let agree = agree_notice.clone();
            let pro_ok = on_pro_ok.clone();
            let pro_cancel = on_pro_cancel.clone();
            view()
                .size_full()
                .child(crate::ui::shell::shell(
                    shell_state.clone(),
                    ShellSlots {
                        panel: panel.slot(),
                        sidebar: Some(crate::ui::sidebar::sidebar_slot(
                            shell_state.downloads,
                            &sidebar,
                            &sidebar_events,
                        )),
                    },
                ))
                .child(when(
                    move || !settings_open.get(),
                    move || crate::ui::settings::settings_gear(&gear),
                ))
                .child(when(
                    move || settings_open.get(),
                    move || crate::ui::settings::settings_overlay(&overlay, &events),
                ))
                // The first-run notice (spec §14.1) is drawn by the same
                // frame as the shell: it is a view, not an engine dialog, so
                // the browser behind it is painted and usable while it is up.
                .child(crate::ui::first_run::notice_view(settings, agree))
                // The pro-version confirmation, same rule: 确定 opens the pro
                // site in the system browser, 取消 leaves the app untouched.
                .child(pro_prompt_view(pro_prompt_sig, pro_ok, pro_cancel))
                .into_element()
        })
}

// --- The media panel --------------------------------------------------------

/// How long one metadata read may take before the panel gives up on it.
/// spec §7.2 costs the phase 5-20 s; this is the hard deadline the child is
/// killed at, not an expectation.
const SNIFF_DEADLINE: Duration = Duration::from_secs(60);

/// Spec §9.2's background policy: the first component check runs ten seconds
/// after launch, the rest once every 24 hours.
const COMPONENT_SWEEP_DELAY: Duration = Duration::from_secs(10);
const COMPONENT_SWEEP_PERIOD: Duration = Duration::from_secs(24 * 60 * 60);

/// One page's metadata read, off the engine thread (spec §7.2 step 2): the
/// library's argv, its stdout parsed into rows, and the named walls of
/// spec §7.4 read back out of the failure.
fn sniff_page(page_url: &str, bins: &BinPaths, cookies: &Path) -> Result<MediaInfo, SniffError> {
    let args = dump_json_args(page_url, bins, cookies.exists().then_some(cookies));
    let out = match crate::proc::run(&bins.ytdlp, &args, SNIFF_DEADLINE) {
        Ok(out) => out,
        // The library never answered in time, or never started (no installed
        // copy): the panel has one sentence for a wait and the last-resort one
        // for anything else, and 「更新」 is the action either way (spec §9).
        Err(crate::proc::ProcError::Timeout) => return Err(SniffError::Timeout),
        Err(error) => {
            log::debug!("sniff: {error}");
            return Err(SniffError::Kind(ErrorKind::Unknown));
        }
    };
    let error = match parse_dump(&out.stdout, page_url) {
        Ok(info) => return Ok(info),
        Err(error) => error,
    };
    // A dump with no rows is often a wall the library named in its prose: the
    // bot check, a login, a version the site has outgrown (spec §7.4). Those
    // sentences the panel can act on; "no formats" it cannot.
    if matches!(error, SniffError::NoFormats | SniffError::Parse(_))
        && let Some(kind) = user_error_kind(&out.stderr)
    {
        return Err(SniffError::Kind(kind));
    }
    Err(error)
}

/// Lay the packaged copies of the three binaries into `dataDir/bin` (spec §9.1),
/// then finish any update the last run could not swap in. Two callers, one
/// rule: `App` runs it once at startup, because the queue and the panel's
/// metadata read both take their paths from there and a fresh install would
/// otherwise fail its first download; and the panel's「更新」runs it when the sites
/// have outgrown the installed copy, which is the honest repair this build can
/// offer beside the settings page's own check and download (spec §9.2).
fn install_bundled(dir: &Path) -> bool {
    let Ok(exe) = std::env::current_exe() else {
        return false;
    };
    let Some(exe_dir) = exe.parent() else {
        return false;
    };
    let laid =
        match crate::components::ensure_installed(&crate::components::bundled_dir(exe_dir), dir) {
            Ok(_) => true,
            Err(error) => {
                log::warn!("media library not installed: {error:?}");
                false
            }
        };
    // After the packaged lay, so the older bundled copy never overwrites a
    // downloaded one: this is the "重启后生效" half of spec §9.2, the staged
    // part a running Windows `.exe` would not give up.
    crate::components::update::finish_pending(dir);
    laid
}

/// The header to answer a sniff with: the panel's own when it already holds one
/// for this page (Task 7's settle-once header must not be painted over), the
/// page's host when it does not (spec §7.2's fallback, never a second name for a
/// site).
fn header_for(state: &PanelState, page: &str) -> PanelHeader {
    if state.page_url == page {
        return state.header.clone();
    }
    PanelHeader {
        title: String::new(),
        author: None,
        thumbnail: None,
        subtitle: promo::root_host(page),
        ready: true,
    }
}

/// The header a tab answers a press with: the panel's when the page has not
/// changed, else the endpoint's pending frame for a whitelisted site (Task 7's
/// hand-off: paint it **before** the request goes out), else the page's own
/// title with its host.
fn header_of(state: &PanelState, tab: &TabModel) -> PanelHeader {
    if !tab.url.is_empty() && state.page_url == tab.url {
        return state.header.clone();
    }
    match tab.site {
        Some(hit) => oembed::pending_header(hit.site, tab.title.clone()),
        None => PanelHeader {
            title: tab.title.clone(),
            author: None,
            thumbnail: None,
            subtitle: promo::root_host(&tab.url),
            ready: true,
        },
    }
}

/// The panel's 「已导入」 stamp, to the minute (spec §12.1), read through the
/// clock the app runs on so a test's manual clock moves it.
fn clock_time(clock: &Clock) -> String {
    let secs = (clock.now_ms() / 1000) % 86_400;
    format!("{:02}:{:02}", secs / 3600, (secs % 3600) / 60)
}

/// The panel's metadata reads (spec §7.2 step 2): one per page, cached for
/// `cfg::SNIFF_CACHE_TTL_SECS`, with the in-flight handle held by the panel's
/// owner so closing the panel ends it.
struct Sniffer {
    owner: Rc<RefCell<PanelOwner>>,
    /// `App`'s own reactive owner, captured while its component body ran. The
    /// reads are spawned under it, not under whoever asked: an effect ends the
    /// tasks it spawned when it runs again, which would cancel a metadata read
    /// the instant the press that started it was cleared.
    app: Owner,
    bins: BinPaths,
    dir: PathBuf,
    clock: Clock,
    cache: RefCell<SniffCache>,
    /// The page a read is running for: a second request for the same page while
    /// one is going is a no-op, not a second `yt-dlp`.
    running: RefCell<Option<String>>,
}

impl Sniffer {
    /// The panel's state, copied out of the owner so no borrow is ever held
    /// across a write (a write re-renders the panel region).
    fn state(&self) -> Signal<PanelState> {
        self.owner.borrow().state
    }

    /// `PanelOwner::close` ended the read in flight (it calls `Spawned::cancel`;
    /// dropping the handle would not), so forget the page it was for and let the
    /// same page be read again.
    fn cancel(&self) {
        *self.running.borrow_mut() = None;
    }

    /// Reads `page_url`. The cache answers at once; otherwise the library runs
    /// on a blocking thread and the panel is filled when it answers. `force` is
    /// 「重新扫描」, which must not trust the cache (spec §5.2).
    fn run(self: &Rc<Self>, page_url: &str, force: bool) {
        if page_url.is_empty() {
            return;
        }
        let panel = self.state();
        if !force {
            let cached = self
                .cache
                .borrow_mut()
                .get(page_url, self.clock.now_ms())
                .cloned();
            if let Some(info) = cached {
                panel.update(|state| {
                    state.sniff_answered(page_url, header_for(state, page_url), Ok(info));
                });
                return;
            }
            if self.running.borrow().as_deref() == Some(page_url) {
                return;
            }
        }
        *self.running.borrow_mut() = Some(page_url.to_string());
        let reader = Rc::clone(self);
        let read = page_url.to_string();
        let answered = page_url.to_string();
        let bins = self.bins.clone();
        let cookies = crate::account::cookies_path(&self.dir);
        let task = self.app.run(|| {
            spawn(async move {
                let read = blocking(move || sniff_page(&read, &bins, &cookies)).await;
                // A blocking task that panicked left nothing to show: the
                // last-resort sentence, never a panel stuck on 解析中.
                let answer = read.unwrap_or(Err(SniffError::Kind(ErrorKind::Unknown)));
                if let Ok(info) = answer.as_ref() {
                    let at = reader.clock.now_ms();
                    reader.cache.borrow_mut().put(&answered, info.clone(), at);
                }
                *reader.running.borrow_mut() = None;
                panel.update(|state| {
                    state.sniff_answered(&answered, header_for(state, &answered), answer);
                });
            })
        });
        self.owner.borrow_mut().hold_sniff(task);
    }

    /// The panel's「更新」for a too-old library (spec §9.2's in-place fix):
    /// reinstall the packaged binaries off the engine thread, void the cached
    /// rows, and read the page again.
    fn repair(self: &Rc<Self>, page_url: &str) {
        let reader = Rc::clone(self);
        let page = page_url.to_string();
        let task = self.app.run(|| {
            spawn(async move {
                let dir = reader.dir.clone();
                if blocking(move || install_bundled(&dir))
                    .await
                    .unwrap_or(false)
                {
                    reader.cache.borrow_mut().clear();
                }
                reader.cancel();
                reader.run(&page, true);
            })
        });
        self.owner.borrow_mut().hold_sniff(task);
    }
}

/// The media panel as the running app uses it: the owner (its state and the two
/// requests it holds), the view's callbacks, and the four feeds that write it.
///
/// It is built in `App`'s component body, never in the window's content region:
/// `spawn` attaches a task to the current owner (plan Task 20's note on
/// [`crate::ui::shell::start_queue_ticker`] and [`crate::updater`], whose check
/// is started for the same reason), so a panel made inside the content would
/// cancel its own first screen and its own metadata read when the window
/// closes — which on macOS ends the panel, not the app.
struct MediaPanel {
    /// The panel's state, taken out of the owner once. Every writer uses this
    /// copy, so an owner borrow is never held across a write.
    state: Signal<PanelState>,
    owner: Rc<RefCell<PanelOwner>>,
    sniffer: Rc<Sniffer>,
    events: PanelEvents,
    media_button: ElementRef,
    /// The page a first-screen request was made for, with the title it was made
    /// with: one request per page, and a page that names itself later re-asks.
    first_screen: Rc<RefCell<Option<(String, String)>>>,
    tabs: Signal<Tabs>,
    settings: Signal<Settings>,
    media_request: Signal<Option<MediaPress>>,
    deny: Rc<DenyList>,
    dir: PathBuf,
    clock: Clock,
}

impl MediaPanel {
    fn new(shell: &ShellState, saver: &SettingsState) -> Rc<Self> {
        let owner = Rc::new(RefCell::new(PanelOwner::new(PanelState::closed(
            PanelHeader {
                title: String::new(),
                author: None,
                thumbnail: None,
                subtitle: String::new(),
                ready: true,
            },
        ))));
        let state = owner.borrow().state;
        let sniffer = Rc::new(Sniffer {
            owner: Rc::clone(&owner),
            app: Owner::current(),
            bins: bin_paths(&shell.dir),
            dir: shell.dir.clone(),
            clock: shell.clock.clone(),
            cache: RefCell::new(SniffCache::new()),
            running: RefCell::new(None),
        });
        let import: Rc<RefCell<Option<Spawned<()>>>> = Rc::new(RefCell::new(None));
        // Closing the panel drops the metadata read in flight (the owner's
        // handle), so the page stops looking busy at the same moment.
        let stop = {
            let owner = Rc::clone(&owner);
            let sniffer = Rc::clone(&sniffer);
            Rc::new(move || {
                sniffer.cancel();
                owner.borrow_mut().close();
            })
        };
        let events = PanelEvents {
            on_auto_toggle: {
                let panel = state;
                let saver = saver.clone();
                Rc::new(move || {
                    panel.update(PanelState::toggle_auto);
                    // The switch is the stored half of the same bit (spec §5.2,
                    // §7.2's manual mode): the settings page must show it too.
                    saver.set_auto_sniff(panel.get_untracked().auto);
                })
            },
            on_select: {
                let panel = state;
                Rc::new(move |id: &str| {
                    panel.update(|state| {
                        let _ = state.select(id);
                    });
                })
            },
            on_download: {
                let panel = state;
                let stop = Rc::clone(&stop);
                let queue = Rc::clone(&shell.queue);
                let downloads = shell.downloads;
                let settings = shell.settings;
                let prompt = shell.pro_prompt;
                Rc::new(move |id: &str| {
                    let shown = panel.get_untracked();
                    let Some(format) = shown.format(id) else {
                        return;
                    };
                    if locked_by_ceiling(format) {
                        // The grid cannot pick a locked row, and a stale id
                        // must still not buy a pro-version file here.
                        prompt.set(Some(ProPrompt::Resolution));
                        return;
                    }
                    let st = settings.get_untracked();
                    // The free edition has a fixed folder (spec §6.2); a first
                    // run has not created it yet, and a task must not fail on
                    // a directory the app itself owns.
                    let Some(out_dir) = download_dir() else {
                        return;
                    };
                    if let Err(error) = std::fs::create_dir_all(&out_dir) {
                        log::warn!("download folder not created: {error}");
                    }
                    // The user's own language, from the same source the update
                    // check uses: `download_subtitles` with no system language
                    // asks for nothing at all (`args.rs::subtitle_lang`).
                    let sys_lang = st
                        .locale
                        .clone()
                        .unwrap_or_else(|| nsh_core::element::locale().to_string());
                    let page_url = shown.page_url.clone();
                    let task = Task::new(
                        DownloadSpec {
                            page_url: page_url.clone(),
                            format: format.clone(),
                            out_dir,
                            // `Queue::enqueue` reserves the unique stem itself
                            // (queue.rs): an empty one means "name it for me".
                            out_stem: String::new(),
                            // The name the file and the row show: the panel's
                            // own rule, which prefers the library's title over
                            // the endpoint's guess (`HeaderContent::of`).
                            title: crate::ui::panel::HeaderContent::of(&shown).title,
                            source_host: promo::root_host(&page_url),
                            // The dump names no language for the item, so the
                            // "already in the user's language" shortcut cannot
                            // run: subtitles are asked for whenever the setting
                            // is on (spec §7.3).
                            video_lang: None,
                            sys_lang: Some(sys_lang),
                        },
                        format.approx_size,
                    );
                    let (accepted, snapshot) = {
                        let mut queue = queue.borrow_mut();
                        // Duplicates are the queue's rule, not the panel's
                        // (spec §7.5): a format already listed is refused there.
                        let outcome = queue.enqueue(vec![task]);
                        (!outcome.accepted.is_empty(), queue.snapshot())
                    };
                    downloads.set(snapshot);
                    // A task the queue took belongs to the sidebar from here
                    // (spec §5.3), so the panel steps aside.
                    if accepted {
                        stop();
                    }
                })
            },
            on_rescan: {
                let panel = state;
                let sniffer = Rc::clone(&sniffer);
                Rc::new(move || {
                    let page = panel.get_untracked().page_url.clone();
                    // Back to the waiting frame, and the cached answer is void:
                    // the user is saying the page changed (spec §5.2).
                    panel.update(|state| {
                        state.info = None;
                        state.selected = None;
                        state.hint = None;
                        state.error = None;
                        state.card = None;
                        state.kind = PanelKind::Detecting;
                    });
                    sniffer.run(&page, true);
                })
            },
            on_locked_row: {
                let prompt = shell.pro_prompt;
                Rc::new(move |_id: &str| {
                    // Above the free ceiling the download is the pro
                    // version's: one confirmation, then its site.
                    prompt.set(Some(ProPrompt::Resolution));
                })
            },
            on_update_library: {
                let panel = state;
                let sniffer = Rc::clone(&sniffer);
                Rc::new(move || {
                    let page = panel.get_untracked().page_url.clone();
                    sniffer.repair(&page);
                })
            },
            on_import_account: {
                let panel = state;
                let sniffer = Rc::clone(&sniffer);
                let import = Rc::clone(&import);
                Rc::new(move |browser: crate::account::BrowserChoice| {
                    // One at a time (spec §12.1): a macOS import can wait two
                    // minutes on a consent sheet, and a second press would
                    // stack another. The button says 正在导入… meanwhile.
                    let mut began = false;
                    panel.update(|state| began = state.begin_import());
                    if !began {
                        return;
                    }
                    let reader = Rc::clone(&sniffer);
                    let page = panel.get_untracked().page_url.clone();
                    let clock = reader.clock.clone();
                    let task = sniffer.app.run(|| {
                        spawn(async move {
                            let bins = reader.bins.clone();
                            let dir = reader.dir.clone();
                            let answer = blocking(move || {
                                crate::account::import_from_browser(
                                    browser,
                                    &bins,
                                    &dir,
                                    crate::account::IMPORT_TIMEOUT,
                                )
                            })
                            .await
                            .unwrap_or(Err(crate::account::ImportError::Unknown));
                            let at = clock_time(&clock);
                            panel.update(|state| state.finish_import(answer, &at));
                            // The wall the cookies were behind may be gone now.
                            reader.run(&page, true);
                        })
                    });
                    // Held by the panel, not by the owner: closing the panel
                    // must not abandon an import that is already waiting on the
                    // user's browser.
                    *import.borrow_mut() = Some(task);
                })
            },
            on_browser_choice: {
                let panel = state;
                Rc::new(move |browser: crate::account::BrowserChoice| {
                    panel.update(|state| state.browser = browser);
                })
            },
            on_import_file: {
                let panel = state;
                let sniffer = Rc::clone(&sniffer);
                let import = Rc::clone(&import);
                Rc::new(move || {
                    // The picker can stay open indefinitely, so the state keeps
                    // the last line and puts it back on cancel.
                    let mut began = false;
                    panel.update(|state| began = state.begin_manual_import());
                    if !began {
                        return;
                    }
                    let reader = Rc::clone(&sniffer);
                    let page = panel.get_untracked().page_url.clone();
                    let clock = reader.clock.clone();
                    let task = sniffer.app.run(|| {
                        spawn(async move {
                            let picked = pick_paths(OpenDialog::files()).await;
                            let path = match picked {
                                Ok(Some(paths)) => paths.into_iter().next(),
                                _ => None,
                            };
                            let Some(path) = path else {
                                panel.update(|state| state.cancel_manual_import());
                                return;
                            };
                            let dir = reader.dir.clone();
                            let answer = blocking(move || crate::account::import_path(&dir, &path))
                                .await
                                .unwrap_or(Err(crate::account::FileImportError::Read));
                            let at = clock_time(&clock);
                            panel.update(|state| state.finish_file_import(answer, &at));
                            // The same page read as after a browser import.
                            reader.run(&page, true);
                        })
                    });
                    *import.borrow_mut() = Some(task);
                })
            },
            on_clear_account: {
                let panel = state;
                let dir = shell.dir.clone();
                Rc::new(move || {
                    let cleared = match crate::account::clear(&dir) {
                        Ok(()) => true,
                        Err(error) => {
                            log::warn!("account: could not clear the sign-in: {error}");
                            false
                        }
                    };
                    panel.update(|state| state.finish_clear(cleared));
                })
            },
            on_open_pro: Rc::new(|url: &str| drop(open_url(url))),
            on_close: {
                let stop = Rc::clone(&stop);
                Rc::new(move || stop())
            },
        };
        // The jar a previous run installed, so 「清除登录状态」 is reachable for it
        // (spec §12.2). Read **once**, off the engine thread: counting the file's rows
        // is IO, and a sniff runs per page — while the answer only changes when this
        // session imports or clears, and both write the flag directly. The handle is
        // dropped with this scope, which is harmless: nsh 0.9's `spawn` detaches, so
        // the read still runs, and it ends with `App`'s owner.
        let _seed = {
            let panel = state;
            let dir = shell.dir.clone();
            sniffer.app.run(|| {
                spawn(async move {
                    let present = blocking(move || {
                        matches!(
                            crate::account::import_status(&dir),
                            crate::account::ImportStatus::Loaded { .. }
                        )
                    })
                    .await
                    .unwrap_or(false);
                    panel.update(|state| state.set_account_present(present));
                })
            })
        };
        Rc::new(Self {
            state,
            owner,
            sniffer,
            events,
            media_button: shell.media_button,
            first_screen: Rc::new(RefCell::new(None)),
            tabs: shell.tabs,
            settings: shell.settings,
            media_request: shell.media_request,
            deny: Rc::clone(&shell.deny),
            dir: shell.dir.clone(),
            clock: shell.clock.clone(),
        })
    }

    /// The shell's panel slot (spec §5.2): the panel while its state is open,
    /// nothing while it is not.
    ///
    /// It is a `dynamic`, not a decision made here, because the window's content
    /// region is built once and the panel opens and closes after that. It follows
    /// the sidebar's shape (Task 16), and with it the shell's squeezed column on
    /// Windows stays reserved while the panel is closed: the column comes from
    /// the slot being there at all. Recorded for Task 21's device pass; on
    /// macOS and Linux the panel floats and nothing is reserved.
    fn slot(&self) -> Option<AnyElement> {
        let panel = self.state;
        let events = self.events.clone();
        let media_button = self.media_button;
        Some(dynamic(move || {
            let state = panel.get();
            if !state.open {
                return view().into_element();
            }
            crate::ui::panel::panel_slot(&state, &events, &media_button)
        }))
    }

    /// The feeds the panel reads. `App` calls this from its own body so every
    /// effect is owned by the app, not by the window's content region (the rule
    /// the queue's ticker and [`crate::updater::start`] follow).
    fn start(self: &Rc<Self>) {
        self.watch_press();
        self.watch_probe();
        self.watch_first_screen();
        self.watch_auto();
    }

    /// 「媒体」/「下载」 was pressed (plan Task 14's [`MediaPress`], Task 15's half of
    /// the protocol): open what the press asked for and take the request back out
    /// of the shell, so one press opens once. The badge was already consumed by
    /// the button ([`crate::ui::shell::media_click_now`]); this only charges a
    /// card that really reached the screen.
    fn watch_press(self: &Rc<Self>) {
        let this = Rc::clone(self);
        let request = self.media_request;
        effect(move || {
            let Some(press) = request.get() else {
                return;
            };
            request.set(None);
            let tab = this.tab_for(&press);
            if matches!(press, MediaPress::Hub(..)) {
                // 「媒体资源」: the panel opens and *this* is the detection —
                // with Auto off nothing else has measured the page (spec §5.2).
                this.detect_now(&tab);
                return;
            }
            if tab.url.is_empty() {
                return;
            }
            let url = tab.url.clone();
            let header = header_of(&this.state.get_untracked(), &tab);
            let panel = this.state;
            let mut opened = false;
            panel.update(|state| opened = state.pressed(&url, header, &press));
            match press {
                MediaPress::Card(..) if opened => this.record_showing(&url),
                // Open on a page with no answer yet: go and get one (spec §7.2
                // step 2), and name the page while the endpoint answers. A
                // cached page answers from memory at once; with Auto off this
                // press is the only thing that asks anything.
                MediaPress::Panel(..) if opened => {
                    this.ensure_first_screen(&tab);
                    this.sniffer.run(&url, false);
                }
                MediaPress::None => this.rearm_if_unmeasured(&tab),
                _ => {}
            }
        });
    }

    /// The「媒体资源」press: open the float on `tab`'s page and detect now,
    /// whatever Auto says (spec §5.2 — 关闭时不主动侦测，点浮窗按钮时才侦测
    /// 可下载资源). A free single-video page goes to the format read; every
    /// other page answers with the card it earned at the manual threshold —
    /// any non-free site, the four pro sites included, is the B card's
    /// subject — or with the empty sentence. The new tab page has nothing to
    /// detect and opens the empty panel.
    fn detect_now(self: &Rc<Self>, tab: &TabModel) {
        let url = tab.url.clone();
        let header = header_of(&self.state.get_untracked(), tab);
        let panel = self.state;
        if url.is_empty() {
            panel.update(|state| state.hub_nothing(&url, header));
            return;
        }
        if matches!(
            tab.site,
            Some(SiteHit {
                kind: PageKind::Single,
                ..
            })
        ) {
            let mut opened = false;
            panel.update(|state| {
                opened = state.pressed(&url, header, &MediaPress::Panel(tab.id));
            });
            if opened {
                self.ensure_first_screen(tab);
                self.sniffer.run(&url, false);
            }
            return;
        }
        let settings = self.settings.get_untracked();
        let today = today_now(&self.clock);
        let card = promo::decide_manual(&promo_input(tab, &settings, &today), &self.deny);
        let mut opened = card.is_none();
        match card {
            Some(card) => panel.update(|state| {
                opened = state.pressed(&url, header, &MediaPress::Card(tab.id, card));
            }),
            None => panel.update(|state| state.hub_nothing(&url, header)),
        }
        if opened && card.is_some() {
            self.record_showing(&url);
        }
    }

    /// The endpoint read that names a whitelisted single page (spec §7.2
    /// step 1, Task 7's hand-off), asked once per page and title: the
    /// automatic path and「媒体资源」 call the same function so the pending
    /// frame is painted **before** the request goes out on both.
    fn ensure_first_screen(self: &Rc<Self>, tab: &TabModel) {
        let Some(hit) = tab.site else {
            return;
        };
        if hit.kind != PageKind::Single || tab.url.is_empty() {
            return;
        }
        let asked = Some((tab.url.clone(), tab.title.clone()));
        if *self.first_screen.borrow() == asked {
            return;
        }
        *self.first_screen.borrow_mut() = asked;
        let owner = Rc::clone(&self.owner);
        let url = tab.url.clone();
        let title = tab.title.clone();
        self.sniffer.app.run(move || {
            owner.borrow_mut().begin_first_screen(hit.site, &url, title);
        });
    }

    /// The automatic path (spec §5.2, §8.1.6): the page has been measured, and
    /// only while the panel's Auto switch is on does that open anything.
    /// `PanelState::probe_answered` is what refuses with Auto off, so the
    /// judgement stays the panel's, not a copy of it here.
    fn watch_probe(self: &Rc<Self>) {
        let this = Rc::clone(self);
        let tabs = self.tabs;
        let settings = self.settings;
        let deny = Rc::clone(&self.deny);
        let clock = self.clock.clone();
        effect(move || {
            let tab = tabs.get().active().clone();
            let Some(report) = tab.probe.clone() else {
                return;
            };
            if tab.url.is_empty() {
                return;
            }
            // A whitelisted single item is the grid's subject, never a card's
            // (spec §7.1's boundary): go and read its formats instead.
            if matches!(
                tab.site,
                Some(SiteHit {
                    kind: PageKind::Single,
                    ..
                })
            ) {
                // Auto reads nothing until the user asks while the switch is off
                // (spec §5.2's manual mode); a press is what starts the read then.
                if this.state.get_untracked().auto {
                    this.sniffer.run(&tab.url, false);
                }
                return;
            }
            let today = today_now(&clock);
            let shown = settings.get();
            let Some(card) = promo::decide(
                &PromoInput::from_probe(&tab.url, &report, &shown, &today),
                &deny,
            ) else {
                return;
            };
            let url = tab.url.clone();
            let header = header_of(&this.state.get_untracked(), &tab);
            let panel = this.state;
            let mut opened = false;
            panel.update(|state| opened = state.probe_answered(&url, header, Some(card)));
            if opened {
                this.record_showing(&url);
            }
        });
    }

    /// The two-phase first screen of the **automatic** path (spec §7.2 step
    /// 1, Task 7's hand-off): with Auto on, a whitelisted single-video page
    /// paints its pending header **before** the endpoint is asked. With Auto
    /// off this effect asks nothing at all —「媒体资源」 answers that page
    /// through [`Self::ensure_first_screen`] when the user opens the panel.
    fn watch_first_screen(self: &Rc<Self>) {
        let this = Rc::clone(self);
        let tabs = self.tabs;
        effect(move || {
            if !this.state.get_untracked().auto {
                return;
            }
            let tab = tabs.get().active().clone();
            this.ensure_first_screen(&tab);
        });
    }

    /// `settings.auto_sniff` is the stored half of the panel's switch
    /// (spec §5.2, §7.2's manual mode): the settings page changes it, the panel
    /// follows, and the panel's own toggle writes it back (see `on_auto_toggle`).
    fn watch_auto(&self) {
        let settings = self.settings;
        let panel = self.state;
        effect(move || {
            let on = settings.with(|settings| settings.auto_sniff);
            if panel.get_untracked().auto == on {
                return;
            }
            panel.update(|state| state.follow_settings(&settings.get_untracked()));
        });
    }

    /// The tab a press was made on: its id rides in the press so a late answer
    /// is still recorded against the page the user clicked (plan Task 14).
    fn tab_for(&self, press: &MediaPress) -> TabModel {
        let id = match press {
            MediaPress::Panel(id) | MediaPress::Card(id, _) | MediaPress::Hub(id) => *id,
            MediaPress::None => 0,
        };
        let tabs = self.tabs.get_untracked();
        tabs.get(id)
            .cloned()
            .unwrap_or_else(|| tabs.active().clone())
    }

    /// A card that reached the screen is charged there and then: the site's
    /// entry in `promo_seen` and the day's budget, through
    /// [`promo::after_shown`] — the protocol's one recording point (spec §8.1.5).
    fn record_showing(&self, url: &str) {
        let mut updated = self.settings.get_untracked();
        promo::after_shown(&mut updated, url, &today_now(&self.clock));
        self.save_settings(updated);
    }

    /// The press earned nothing because this document was never measured — the
    /// navigation race plan Task 14 describes. Give the site its dot back; a
    /// page that was measured and earned no card stays consumed (spec §8.1.7).
    fn rearm_if_unmeasured(&self, tab: &TabModel) {
        if tab.reported() {
            return;
        }
        let mut updated = self.settings.get_untracked();
        if !promo::rearm_badge(&mut updated, &tab.url) {
            return;
        }
        self.save_settings(updated);
    }

    /// Writes the settings signal and the file behind it: the same pair the
    /// toolbar's badge press does (`ui/shell.rs`'s `on_media`), so the promo
    /// accounting survives a restart either way.
    fn save_settings(&self, updated: Settings) {
        self.settings.set(updated.clone());
        if let Err(error) = settings::save(&self.dir, &updated) {
            log::warn!("settings not saved after the panel's card: {error}");
        }
    }
}
