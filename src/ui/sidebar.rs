// SPDX-License-Identifier: GPL-3.0-only
//! The download sidebar: the 320-wide right column, its filters, one row per
//! task, and the collapsed form the「≡」button leaves behind (spec §5.3, plan
//! Task 16).
//!
//! # The sidebar is a reader, never a driver
//!
//! Every row comes from [`Queue::snapshot`](crate::download::queue::Queue::snapshot)
//! through the shell's `downloads` signal, which the shell's interval (Task 14)
//! republishes every 250ms. This module starts **no timer of its own**: an
//! interval here would either duplicate the driver or, worse, be owned by the
//! window's content region and stop the downloads when the column collapses.
//! Collapsing, filtering and switching tabs therefore change only what is
//! painted — the queue keeps advancing, which the headless test pins.
//!
//! The only queue methods this view can reach are the user's own actions:
//! `pause`, `resume` (which is also a retry), `cancel` and `remove_all_done`,
//! all handed in through [`SidebarEvents`] by `App`. Nothing here schedules,
//! ticks or re-prioritises.
//!
//! # The progress contract (R9)
//!
//! `total == None` means the library never stated a size (HLS, live, no
//! `Content-Length`): [`TaskView::pct`] is meaningless then, so
//! [`progress_of`] drops it and the row paints bytes plus speed plus fragment
//! count instead of a bar and a `0%`. An `approx` total says the number was
//! printed after `~` and is labelled 「约」.
//!
//! # Names are disk names
//!
//! `spec.out_stem` is the `-o` template with its `%%` escaping;
//! [`TaskView::save_path`] is the file as it sits on the disk. Every file
//! action here — open folder, copy name, delete — uses the disk name, so
//! `50%% off.mp4` can never reach the clipboard or the filesystem (Task 10's
//! hand-off). The row never shows the template at all.
//!
//! # The playback notice
//!
//! A finished row renders the [`HintKey`] the queue settled at completion
//! (Task 11's `playback_hint` over the real on-disk suffix). The sidebar does
//! not look at codecs, containers or the OS: recomputing it here would be a
//! second judge of "will the system player open this". `links_pro == false`
//! (Linux, spec §13.4) draws no link.
//!
//! # Failure text
//!
//! `task.error` is an [`ErrorKind`], and the sentence is `t!(kind.t_key())`
//! (spec §7.4's four-plus-one). The raw tail goes through
//! [`scrub_tool_names`](crate::download::progress::scrub_tool_names`) before
//! it is painted, and the block is labelled "the last N lines", never
//! "in order": stdout and stderr are read by two threads, so arrival order is
//! not the child's write order (Task 10's `BufferedLine` rule).
//!
//! # Two columns in the squeezed layout (Windows)
//!
//! The panel squeezes only on Windows, where it takes [`PANEL_COLUMN_WIDTH`]
//! (340) and the sidebar takes [`SIDEBAR_WIDTH`] (320): both open is 660 of the
//! window before a single pixel of page. **Both stay occupiable** rather than
//! one auto-hiding behind the other — the panel is the download entry, the
//! sidebar is the progress view, and an entry that vanishes because another
//! panel opened is a bug the user cannot see coming. The cost is paid once, in
//! [`min_window_width`]: the window cannot be resized below both columns plus
//! [`MIN_PAGE_WIDTH`] of page, which `App` sets as the window's minimum size.
//! macOS and Linux never pay it: their panel is a floating overlay.

use std::path::{Path, PathBuf};
use std::rc::Rc;

use nsh_base::theme;
use nsh_core::prelude::*;

use crate::download::finish::HintKey;
use crate::download::progress::scrub_tool_names;
use crate::download::queue::{LAST_LINES, TaskState, TaskView};
use crate::error::ErrorKind;
use crate::ui::panel::pro_link;
use crate::ui::settings::format_bytes;
use crate::ui::shell::PANEL_COLUMN_WIDTH;

/// The column's width (spec §5.3: 右侧一列 320).
pub const SIDEBAR_WIDTH: f32 = 320.0;

/// The narrowest page the app will promise beside both squeezed columns.
pub const MIN_PAGE_WIDTH: f32 = 360.0;

/// The window's minimum width: both squeezed columns and a usable page.
/// `App` puts this on the window (this module's own geometry rule).
pub const MIN_WINDOW_HEIGHT: f32 = 480.0;

/// The window width [`min_window_width`] would need, as a constant for `App`.
pub const MIN_WINDOW_WIDTH: f32 = PANEL_COLUMN_WIDTH + SIDEBAR_WIDTH + MIN_PAGE_WIDTH;

/// The shell chrome above the sidebar column: the tab strip and the toolbar.
const CHROME_HEIGHT: f32 = 96.0;

/// The sidebar's own fixed head: the title row, the filters and the actions.
const HEAD_HEIGHT: f32 = 92.0;

/// The least the list is ever given, so a short window still scrolls.
const MIN_LIST_HEIGHT: f32 = 160.0;

/// The bubble's diameter, and the gap it keeps from the content's corner.
const BUBBLE_SIZE: f32 = 44.0;
const BUBBLE_MARGIN: f32 = 12.0;

/// The row's inner padding and the track's width (multiples of 4, spec §5).
const ROW_PADDING: f32 = 8.0;
const PROGRESS_HEIGHT: f32 = 4.0;

/// The window's minimum width: the panel column, the sidebar column and a page
/// beside them (spec §5.2's squeeze, spec §5.3's 320).
pub fn min_window_width() -> f32 {
    MIN_WINDOW_WIDTH
}

/// The list's height for a window of `window_height`: the window less the
/// shell chrome less the sidebar's own head, floored at [`MIN_LIST_HEIGHT`].
///
/// A native scroll view measures **zero** without a definite height (plan Task
/// 15's finding, Global Constraints), so the list is sized from the window
/// rather than left to its content. The height is a parameter, not `window()`,
/// so the arithmetic is testable without an engine.
pub fn list_height_for(window_height: f32) -> f32 {
    (window_height - CHROME_HEIGHT - HEAD_HEIGHT).max(MIN_LIST_HEIGHT)
}

/// The track's width: the column less the row's and the list's padding.
fn track_width() -> f32 {
    SIDEBAR_WIDTH - 2.0 * ROW_PADDING - 2.0 * ROW_PADDING - 40.0
}

// --- The model --------------------------------------------------------------

/// Which rows the column shows (spec §5.3's 筛选). There is no「系列」tab:
/// batch downloads are not this build (spec §2, §5.3).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Filter {
    #[default]
    All,
    Active,
    Done,
    Failed,
}

impl Filter {
    /// Every tab, in the order the head row paints them.
    pub const ALL: [Filter; 4] = [Filter::All, Filter::Active, Filter::Done, Filter::Failed];

    pub fn label_key(self) -> &'static str {
        match self {
            Filter::All => "sidebar.filter.all",
            Filter::Active => "sidebar.filter.active",
            Filter::Done => "sidebar.filter.done",
            Filter::Failed => "sidebar.filter.failed",
        }
    }

    /// The copy an empty list of this filter shows: "nothing failed" is not the
    /// same sentence as "nothing downloaded yet".
    pub fn empty_key(self) -> &'static str {
        match self {
            Filter::All => "sidebar.empty.all",
            Filter::Active => "sidebar.empty.active",
            Filter::Done => "sidebar.empty.done",
            Filter::Failed => "sidebar.empty.failed",
        }
    }

    /// Whether one row belongs to this tab. A cancelled row belongs to none:
    /// it is on its way out of the list, and painting it would promise a
    /// download that will not resume.
    pub fn matches(self, state: TaskState) -> bool {
        if state == TaskState::Cancelled {
            return false;
        }
        match self {
            Filter::All => true,
            Filter::Active => !matches!(state, TaskState::Done | TaskState::Failed),
            Filter::Done => state == TaskState::Done,
            Filter::Failed => state == TaskState::Failed,
        }
    }
}

/// The rows a filter shows, in the queue's creation order (the snapshot's own
/// order — the sidebar never re-sorts, that is the queue's priority rule).
///
/// `query` is a substring match over the title, the host and the disk name,
/// case-folded; `None` and an empty query both mean "no filter".
pub fn visible(tasks: &[TaskView], filter: Filter, query: Option<&str>) -> Vec<TaskView> {
    let needle = query.map(str::trim).filter(|text| !text.is_empty());
    tasks
        .iter()
        .filter(|task| filter.matches(task.state))
        .filter(|task| match needle {
            None => true,
            Some(needle) => {
                let needle = needle.to_lowercase();
                task.media_title.to_lowercase().contains(&needle)
                    || task.source_host.to_lowercase().contains(&needle)
                    || task.page_url.to_lowercase().contains(&needle)
                    || disk_name(&task.save_path).to_lowercase().contains(&needle)
            }
        })
        .cloned()
        .collect()
}

/// The「≡」badge: the tasks the queue has not finished with, i.e. the ones a
/// user would expect to still be moving (spec §5.1's `[≡ 5]`).
///
/// Paused is deliberately **not** counted: a parked row asks for nothing, and
/// a badge that stays lit after the user paused everything is a badge they
/// learn to ignore.
pub fn badge(tasks: &[TaskView]) -> usize {
    tasks
        .iter()
        .filter(|task| matches!(task.state, TaskState::Pending | TaskState::Downloading))
        .count()
}

/// What the collapsed bubble shows: the badge's number and the water level of
/// the bytes that are actually moving.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Bubble {
    pub count: usize,
    /// `None` when nothing running stated a total: the bubble shows a number
    /// and no water rather than a made-up level.
    pub pct: Option<f32>,
}

/// The bubble's data, read off the **whole** snapshot — never off the filtered
/// rows, which is why a filter change cannot make tasks disappear from the
/// count.
///
/// The level aggregates only running rows whose total is known: a `Pending` row
/// with 0 bytes down would drag the water to the bottom, and an unknown-total
/// row has no denominator to add.
pub fn bubble_state(tasks: &[TaskView]) -> Bubble {
    let mut done = 0u64;
    let mut total = 0u64;
    for task in tasks {
        if task.state != TaskState::Downloading {
            continue;
        }
        if let Some(size) = task.total_size.filter(|size| *size > 0) {
            done += task.done_size.min(size);
            total += size;
        }
    }
    Bubble {
        count: badge(tasks),
        pct: (total > 0).then(|| done as f32 / total as f32 * 100.0),
    }
}

/// The button a row offers, as the plan's table spells it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Act {
    Start,
    Pause,
    Resume,
    Retry,
    Play,
}

/// A row's state button: the word and what pressing it asks of the queue.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct RowAction {
    pub label_key: &'static str,
    pub action: Act,
}

impl RowAction {
    /// Whether the button plays the file instead of asking the queue for
    /// something (Done rows do, and the file operation needs no queue lock).
    pub fn is_play(self) -> bool {
        self.action == Act::Play
    }
}

/// The one rule for the state button (spec §5.3): 开始 / 暂停 / 继续 / 重试 / 播放.
///
/// A failed row says「重试」, never「继续」: continuing implies the bytes pick up
/// where they stopped, while the queue restarts the attempt and re-spends the
/// retry budget (Task 10's `resume` on a `Failed` row).
pub fn row_state_button(state: &TaskState) -> RowAction {
    let (label_key, action) = match state {
        TaskState::Pending => ("sidebar.row.start", Act::Start),
        TaskState::Downloading => ("sidebar.row.pause", Act::Pause),
        TaskState::Paused => ("sidebar.row.resume", Act::Resume),
        TaskState::Failed => ("sidebar.row.retry", Act::Retry),
        TaskState::Done => ("sidebar.row.play", Act::Play),
        // On its way out of the list; there is nothing left to press.
        TaskState::Cancelled => ("sidebar.row.start", Act::Start),
    };
    RowAction { label_key, action }
}

/// What a row knows about how far along it is, and which of the two shapes it
/// therefore paints.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct RowProgress {
    /// `None` = unknown size: no bar, no percentage (R9's contract).
    pub pct: Option<f32>,
    pub done: u64,
    /// `None` = the library never stated a size; `Some(0)` is treated as none.
    pub total: Option<u64>,
    pub speed: Option<u64>,
    pub fragments: Option<(u32, u32)>,
    /// The total was printed after `~`.
    pub approx: bool,
}

/// The row's progress, read off the snapshot only. A total of zero (a task the
/// library sized at nothing) is the unknown case, never a division.
pub fn progress_of(task: &TaskView) -> RowProgress {
    let total = task.total_size.filter(|size| *size > 0);
    RowProgress {
        pct: total.map(|size| (task.done_size.min(size) as f32 / size as f32 * 100.0).min(100.0)),
        done: task.done_size,
        total,
        speed: task.speed.filter(|speed| *speed > 0),
        fragments: task.fragments,
        approx: task.approx,
    }
}

/// The width of the filled part of the bar, `0.0` for an unknown total.
pub fn bar_width(task: &TaskView) -> f32 {
    progress_of(task)
        .pct
        .map(|pct| track_width() * pct / 100.0)
        .unwrap_or(0.0)
}

/// The file name as it is on disk. `None`-ish paths answer empty rather than
/// leaking a directory into a "copied file name".
pub fn disk_name(path: &Path) -> String {
    path.file_name()
        .map(|name| name.to_string_lossy().into_owned())
        .unwrap_or_default()
}

/// The folder to reveal a task's file in: its parent, or the path itself when
/// the row somehow carries no parent.
pub fn disk_folder(path: &Path) -> PathBuf {
    path.parent()
        .filter(|parent| !parent.as_os_str().is_empty())
        .unwrap_or(path)
        .to_path_buf()
}

/// The human sentence for a failed row: the mapped kind, never the tool's own
/// words (spec §7.4). An unmapped failure is `error.unknown`.
pub fn error_key(task: &TaskView) -> &'static str {
    task.error.unwrap_or(ErrorKind::Unknown).t_key()
}

/// The last [`LAST_LINES`] lines of a failure, scrubbed of tool names.
///
/// The scrub runs over the whole text before the split so a name broken
/// across the cut cannot survive, and the tail is what is kept: the interesting
/// part of a failure is its end.
pub fn raw_tail(raw: &str) -> Vec<String> {
    let scrubbed = scrub_tool_names(raw);
    let lines: Vec<&str> = scrubbed.lines().collect();
    let start = lines.len().saturating_sub(LAST_LINES);
    lines[start..].iter().map(|line| line.to_string()).collect()
}

/// The finished row's playback notice: the owner's sentence and, where a pro
/// build exists to link to, that link (spec §7.3, §13.4).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct HintLine {
    /// The `player.unsupported.*` key the queue stored at completion.
    pub key: &'static str,
    /// The `%{format}` value: the wall's user word.
    pub format: String,
    pub pro_url: Option<String>,
}

/// The notice for a stored [`HintKey`], as **data**: the sentence is translated
/// where it is painted, so this rule is testable without an engine. Nothing
/// here decides whether the system player can open the file — that answer was
/// settled at completion (Task 11's hand-off).
pub fn hint_line(hint: &HintKey) -> HintLine {
    HintLine {
        key: hint.key,
        format: hint.format.clone(),
        pro_url: hint.links_pro.then(|| pro_link("format-hint")),
    }
}

/// The per-row UI state: one row's menu, one row's delete confirmation, one
/// row's failure detail.
///
/// It lives in one signal rather than in each row because rows come and go with
/// the filter and the list re-keys; a per-row signal would let two menus be
/// open at once after a filter switch, and would outlive a deleted row.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct SidebarUi {
    /// The row whose「⋯」menu is open.
    pub menu: Option<String>,
    /// The row whose deletion is being confirmed (stage one of two).
    pub confirm: Option<String>,
    /// Whether that confirmation has the "also delete the file" box ticked.
    /// Owned here, and reset when a new row asks, so a tick left over from the
    /// last deletion cannot silently delete this one's file.
    pub delete_file: bool,
    /// The failed row whose raw tail is unfolded.
    pub details: Option<String>,
}

impl SidebarUi {
    pub fn menu_open(&self, id: &str) -> bool {
        self.menu.as_deref() == Some(id)
    }

    pub fn details_open(&self, id: &str) -> bool {
        self.details.as_deref() == Some(id)
    }

    /// The「⋯」button: opens this row, closes any other, and drops a pending
    /// confirmation with the menu it belonged to.
    pub fn toggle_menu(&mut self, id: &str) {
        let open = self.menu_open(id);
        self.menu = (!open).then(|| id.to_string());
        self.confirm = None;
        self.delete_file = false;
    }

    pub fn close_menu(&mut self) {
        self.menu = None;
        self.confirm = None;
        self.delete_file = false;
    }

    /// Stage one of a deletion: ask. The file box starts unticked (spec §5.3:
    /// 默认不勾) because deleting bytes is the irreversible half.
    pub fn ask_delete(&mut self, id: &str) {
        self.menu = Some(id.to_string());
        self.confirm = Some(id.to_string());
        self.delete_file = false;
    }

    pub fn set_delete_file(&mut self, on: bool) {
        self.delete_file = on;
    }

    /// Stage two: the row confirms. Answers the flag and clears the ask, so a
    /// double press cannot delete twice or delete after the row is gone.
    pub fn take_confirmed(&mut self) -> Option<(String, bool)> {
        let id = self.confirm.take()?;
        let delete_file = self.delete_file;
        self.delete_file = false;
        self.menu = None;
        Some((id, delete_file))
    }

    pub fn cancel_delete(&mut self) {
        self.confirm = None;
        self.delete_file = false;
    }

    /// The raw tail of a failure: one row at a time.
    pub fn toggle_details(&mut self, id: &str) {
        let open = self.details_open(id);
        self.details = (!open).then(|| id.to_string());
    }
}

/// The sidebar's own signals: the column, the tab, the row state.
#[derive(Clone)]
pub struct SidebarState {
    /// Whether the column is open. The shell's「≡」button owns this signal
    /// (Task 14); [`sidebar_slot`] reads it.
    pub open: Signal<bool>,
    pub filter: Signal<Filter>,
    pub ui: Signal<SidebarUi>,
}

impl SidebarState {
    pub fn new(open: Signal<bool>) -> Self {
        Self {
            open,
            filter: signal(Filter::default()),
            ui: signal(SidebarUi::default()),
        }
    }
}

/// What the column may ask of the app. `App` wires these to the queue, the
/// tabs, the settings and the OS (spec §7.6's file operations).
#[derive(Clone)]
pub struct SidebarEvents {
    /// A row's state button, other than play.
    pub on_action: Rc<ActionFn>,
    /// 「播放」: hand the disk file to the system player.
    pub on_play: Rc<PathFn>,
    /// 「打开目录」for one row.
    pub on_open_folder: Rc<PathFn>,
    /// 「复制文件名」: the disk name, never the template.
    pub on_copy_name: Rc<PathFn>,
    /// 删除: `Queue::cancel(id, delete_file)`.
    pub on_delete: Rc<DeleteFn>,
    /// The source chip: open the task's page.
    pub on_open_page: Rc<dyn Fn(&str)>,
    /// 清空已完成: `Queue::remove_all_done`.
    pub on_clear_done: Rc<dyn Fn()>,
    /// The head's「打开下载目录」: the settings' download folder.
    pub on_open_downloads_dir: Rc<dyn Fn()>,
    /// The pro link on a playback notice (never drawn when the key forbids it).
    pub on_open_pro: Rc<dyn Fn(&str)>,
}

/// A callback that takes the row's **disk** path (`save_path`), never the
/// `-o` template.
pub type PathFn = dyn Fn(&Path) + 'static;

/// A row's state-button action, handed to the queue.
pub type ActionFn = dyn Fn(&str, Act) + 'static;

/// 删除: the row id and the「同时删除文件」flag.
pub type DeleteFn = dyn Fn(&str, bool) + 'static;

impl Default for SidebarEvents {
    fn default() -> Self {
        Self {
            on_action: Rc::new(|_, _| {}),
            on_play: Rc::new(|_: &Path| {}),
            on_open_folder: Rc::new(|_: &Path| {}),
            on_copy_name: Rc::new(|_: &Path| {}),
            on_delete: Rc::new(|_, _| {}),
            on_open_page: Rc::new(|_| {}),
            on_clear_done: Rc::new(|| {}),
            on_open_downloads_dir: Rc::new(|| {}),
            on_open_pro: Rc::new(|_| {}),
        }
    }
}

// --- The view ---------------------------------------------------------------

/// The column, or the collapsed bubble, in one element for
/// [`ShellSlots::sidebar`](crate::ui::shell::ShellSlots).
///
/// Collapsed paints **no list at all** (spec §5.3): the badge's number and the
/// water bubble are the whole thing, and neither starts a timer.
pub fn sidebar_slot(
    tasks: Signal<Vec<TaskView>>,
    state: &SidebarState,
    events: &SidebarEvents,
) -> AnyElement {
    let state = state.clone();
    let events = events.clone();
    dynamic(move || {
        if state.open.get() {
            sidebar_view(tasks, &state, &events)
        } else {
            collapsed_bubble(tasks, &state)
        }
    })
}

/// The open column (spec §5.3): head, filters, actions, then the rows.
pub fn sidebar_view(
    tasks: Signal<Vec<TaskView>>,
    state: &SidebarState,
    events: &SidebarEvents,
) -> AnyElement {
    let row_state = SidebarState::clone(state);
    let row_events = SidebarEvents::clone(events);
    let filter = state.filter;
    let clear = Rc::clone(&events.on_clear_done);
    let open_dir = Rc::clone(&events.on_open_downloads_dir);
    let rows = {
        let filter = state.filter;
        move || visible(&tasks.get(), filter.get(), None)
    };

    view()
        .flex_col()
        .w(px(SIDEBAR_WIDTH))
        .h_full()
        .overflow_hidden()
        .bg(move || theme().sidebar)
        .border_l(px(1.0))
        .border_color(move || theme().sidebar_border)
        .child(head(state))
        .child(filter_row(state))
        .child(action_row(clear, open_dir, tasks))
        .child(
            scroll().h(px(list_height_for(window().height.0))).child(
                view()
                    .flex_col()
                    .gap(px(4.0))
                    .p(px(ROW_PADDING))
                    .child(empty_note(filter, tasks))
                    .child(each(
                        rows,
                        |task| task.id.clone(),
                        move |task, _| row(task, &row_state, &row_events),
                    )),
            ),
        )
        .into_element()
}

/// The head: the column's name and the control that puts it away again.
fn head(state: &SidebarState) -> AnyElement {
    let open = state.open;
    let collapse = move || open.set(false);
    view()
        .flex_row()
        .items_center()
        .gap(px(4.0))
        .px(px(ROW_PADDING))
        .pt(px(ROW_PADDING))
        .pb(px(4.0))
        .child(
            text(move || t!("sidebar.title"))
                .flex_1()
                .text_size(px(12.0))
                .text_color(move || theme().sidebar_foreground),
        )
        .child(
            view()
                .test_id("sidebar-collapse")
                .window_drag(false)
                .on_press(collapse)
                .child(
                    text(move || t!("sidebar.collapse"))
                        .text_size(px(11.0))
                        .text_color(move || theme().muted_foreground),
                ),
        )
        .into_element()
}

/// The four filter tabs (spec §5.3). No fifth tab: there is no「系列」in this
/// build.
fn filter_row(state: &SidebarState) -> AnyElement {
    let mut row = view()
        .flex_row()
        .items_center()
        .gap(px(4.0))
        .px(px(ROW_PADDING))
        .pb(px(4.0));
    for filter in Filter::ALL {
        row = row.child(filter_tab(filter, state));
    }
    row.into_element()
}

/// The headless tests' stable name for a filter tab, independent of the
/// catalogue's current wording.
fn filter_test_id(filter: Filter) -> &'static str {
    match filter {
        Filter::All => "sidebar-filter-all",
        Filter::Active => "sidebar-filter-active",
        Filter::Done => "sidebar-filter-done",
        Filter::Failed => "sidebar-filter-failed",
    }
}

fn filter_tab(filter: Filter, state: &SidebarState) -> AnyElement {
    let current = state.filter;
    let set = move || current.set(filter);
    view()
        .px(px(8.0))
        .py(px(4.0))
        .test_id(filter_test_id(filter))
        .rounded(move || theme().radius)
        .bg(move || {
            if current.get() == filter {
                theme().sidebar_accent
            } else {
                theme().sidebar
            }
        })
        .window_drag(false)
        .on_press(set)
        .child(
            text(move || t!(filter.label_key()))
                .text_size(px(11.0))
                .text_color(move || {
                    if current.get() == filter {
                        theme().sidebar_accent_foreground
                    } else {
                        theme().muted_foreground
                    }
                }),
        )
        .into_element()
}

/// 清空已完成 + 打开下载目录 (spec §5.3's head).
fn action_row(
    clear: Rc<dyn Fn()>,
    open_dir: Rc<dyn Fn()>,
    tasks: Signal<Vec<TaskView>>,
) -> AnyElement {
    view()
        .flex_row()
        .items_center()
        .gap(px(4.0))
        .px(px(ROW_PADDING))
        .pb(px(4.0))
        .child(soft_button("sidebar.clear_done", move || clear()))
        .child(soft_button("sidebar.open_folder", move || open_dir()))
        .child(
            text(move || badge(&tasks.get()).to_string())
                .flex_1()
                .text_size(px(10.0))
                .text_color(move || theme().muted_foreground),
        )
        .into_element()
}

fn soft_button(key: &'static str, press: impl Fn() + 'static) -> impl IntoElement {
    view()
        .px(px(8.0))
        .py(px(4.0))
        .rounded(move || theme().radius)
        .bg(move || theme().muted)
        .window_drag(false)
        .on_press(press)
        .child(
            text(move || t!(key))
                .text_size(px(11.0))
                .text_color(move || theme().foreground),
        )
}

/// The empty state, per tab (spec §14's "empty is a state, not a blank").
fn empty_note(filter: Signal<Filter>, tasks: Signal<Vec<TaskView>>) -> AnyElement {
    dynamic(move || {
        if !visible(&tasks.get(), filter.get(), None).is_empty() {
            return view().into_element();
        }
        let key = filter.get().empty_key();
        text(move || t!(key))
            .text_size(px(11.0))
            .text_color(move || theme().muted_foreground)
            .into_element()
    })
}

/// One task row: title, state button, progress, source, menu, and the two
/// blocks that only some states have.
fn row(task: ReadSignal<TaskView>, state: &SidebarState, events: &SidebarEvents) -> AnyElement {
    let id = task.get().id.clone();
    let press = {
        let events = events.clone();
        move || {
            let task = task.get();
            let action = row_state_button(&task.state);
            if action.is_play() {
                (events.on_play)(&task.save_path);
            } else {
                (events.on_action)(&task.id, action.action);
            }
        }
    };
    let open_menu = {
        let ui = state.ui;
        let id = id.clone();
        move || ui.update(|ui| ui.toggle_menu(&id))
    };

    view()
        .flex_col()
        .gap(px(4.0))
        .p(px(ROW_PADDING))
        .rounded(move || theme().radius)
        .bg(move || theme().card)
        .border(px(1.0))
        .border_color(move || theme().sidebar_border)
        // 1. Title, one line, ellipsised.
        .child(
            view()
                .flex_row()
                .items_center()
                .gap(px(4.0))
                .child(
                    text(move || task.get().media_title)
                        .flex_1()
                        .number_of_lines(1)
                        .text_size(px(12.0))
                        .text_color(move || theme().foreground),
                )
                .child(
                    text(move || t!(row_state_button(&task.get().state).label_key))
                        .px(px(8.0))
                        .py(px(4.0))
                        .rounded(move || theme().radius)
                        .bg(move || theme().muted)
                        .text_size(px(11.0))
                        .text_color(move || theme().foreground)
                        .window_drag(false)
                        .on_press(press),
                ),
        )
        // 2. Progress: a bar and a percentage, or the unknown-size shape.
        .child(when(
            move || progress_of(&task.get()).pct.is_some(),
            move || {
                view()
                    .flex_row()
                    .items_center()
                    .gap(px(4.0))
                    .child(
                        view()
                            .w(px(track_width()))
                            .h(px(PROGRESS_HEIGHT))
                            .rounded_full()
                            .bg(move || theme().muted)
                            .overflow_hidden()
                            .child(
                                view()
                                    .w(move || px(bar_width(&task.get())))
                                    .h(px(PROGRESS_HEIGHT))
                                    .rounded_full()
                                    .bg(move || theme().primary),
                            ),
                    )
                    .child(
                        text(move || {
                            format!("{:.0}%", progress_of(&task.get()).pct.unwrap_or(0.0))
                        })
                        .text_size(px(10.0))
                        .text_color(move || theme().muted_foreground),
                    )
            },
        ))
        .child(
            text(move || amount_line(&progress_of(&task.get())))
                .text_size(px(10.0))
                .number_of_lines(1)
                .text_color(move || theme().muted_foreground),
        )
        // 3. Source chip and the row menu.
        .child(
            view()
                .flex_row()
                .items_center()
                .gap(px(4.0))
                .child(
                    text(move || task.get().source_host.clone())
                        .text_size(px(10.0))
                        .text_color(move || theme().primary)
                        .window_drag(false)
                        .on_press({
                            let events = events.clone();
                            move || {
                                let task = task.get();
                                if !task.page_url.is_empty() {
                                    (events.on_open_page)(&task.page_url);
                                }
                            }
                        }),
                )
                .child(
                    text(move || t!("sidebar.menu.open"))
                        .flex_1()
                        .text_size(px(11.0))
                        .text_color(move || theme().muted_foreground)
                        .window_drag(false)
                        .on_press(open_menu),
                ),
        )
        // 4. The menu, with its two-stage delete.
        .child(menu_block(task, state, events, id.clone()))
        // 5. A failure's sentence and raw tail.
        .child(failure_block(task, state, id.clone()))
        // 6. A finished row's playback notice.
        .child(hint_block(task, events))
        .into_element()
}

/// The row's amounts, in the language the app shows.
fn amount_line(progress: &RowProgress) -> String {
    let mut parts: Vec<String> = Vec::new();
    let done = format_bytes(progress.done);
    match progress.total {
        Some(total) => {
            let total = format_bytes(total);
            let key = if progress.approx {
                "sidebar.row.of_approx"
            } else {
                "sidebar.row.of"
            };
            parts.push(t!(key, done = done, total = total).to_string());
        }
        None => parts.push(t!("sidebar.row.downloaded", done = done).to_string()),
    }
    if let Some(speed) = progress.speed {
        parts.push(t!("sidebar.row.speed", size = format_bytes(speed)).to_string());
    }
    if let Some((index, count)) = progress.fragments {
        parts.push(t!("sidebar.row.fragments", index = index, count = count).to_string());
    }
    parts.join(" · ")
}

/// The「⋯」menu: 播放 / 打开目录 / 复制文件名 / 删除, with the delete
/// confirmation under it.
fn menu_block(
    task: ReadSignal<TaskView>,
    state: &SidebarState,
    events: &SidebarEvents,
    id: String,
) -> AnyElement {
    let shown = {
        let ui = state.ui;
        let id = id.clone();
        move || ui.with(|ui| ui.menu_open(&id))
    };
    let body = {
        let events = events.clone();
        let state = state.clone();
        let id = id.clone();
        move || menu_body(task, &state, &events, id.clone())
    };
    when(shown, body).into_element()
}

fn menu_body(
    task: ReadSignal<TaskView>,
    state: &SidebarState,
    events: &SidebarEvents,
    id: String,
) -> AnyElement {
    let close = {
        let ui = state.ui;
        let id = id.clone();
        move || ui.update(|ui| ui.toggle_menu(&id))
    };
    let path = task.get().save_path.clone();
    let playable = task.get().state == TaskState::Done;
    let play_path = path.clone();
    let play = {
        let events = events.clone();
        Rc::new(move || (events.on_play)(&play_path))
    };
    let folder_path = path.clone();
    let open_folder = {
        let events = events.clone();
        Rc::new(move || (events.on_open_folder)(&folder_path))
    };
    let copy_path = path.clone();
    let copy = {
        let events = events.clone();
        Rc::new(move || (events.on_copy_name)(&copy_path))
    };
    let ask = {
        let ui = state.ui;
        let id = id.clone();
        move || ui.update(|ui| ui.ask_delete(&id))
    };

    view()
        .flex_col()
        .gap(px(4.0))
        .mt(px(4.0))
        .p(px(4.0))
        .rounded(move || theme().radius)
        .bg(move || theme().popover)
        .border(px(1.0))
        .border_color(move || theme().border)
        .child(menu_item("sidebar.menu.play", playable, play))
        .child(menu_item("sidebar.menu.open_folder", true, open_folder))
        .child(menu_item("sidebar.menu.copy_name", true, copy))
        .child(menu_item("sidebar.menu.delete", true, Rc::new(ask)))
        .child(confirm_block(task, state, events, id))
        .child(
            text(move || t!("sidebar.menu.close"))
                .self_end()
                .text_size(px(10.0))
                .text_color(move || theme().muted_foreground)
                .window_drag(false)
                .on_press(close),
        )
        .into_element()
}

fn menu_item(key: &'static str, enabled: bool, press: Rc<dyn Fn()>) -> AnyElement {
    view()
        .flex_row()
        .px(px(4.0))
        .py(px(4.0))
        .rounded(move || theme().radius)
        .bg(move || {
            if enabled {
                theme().sidebar
            } else {
                theme().muted
            }
        })
        .window_drag(false)
        .disabled(!enabled)
        .on_press(move || press())
        .child(
            text(move || t!(key))
                .text_size(px(11.0))
                .text_color(move || {
                    if enabled {
                        theme().foreground
                    } else {
                        theme().muted_foreground
                    }
                }),
        )
        .into_element()
}

/// Stage two of a deletion. The box starts unticked, and the label says which
/// of the two things pressing「删除」will do.
fn confirm_block(
    task: ReadSignal<TaskView>,
    state: &SidebarState,
    events: &SidebarEvents,
    id: String,
) -> AnyElement {
    let ui = state.ui;
    let shown = move || ui.with(|ui| ui.confirm.as_deref() == Some(id.as_str()));
    let body = {
        let events = events.clone();
        let state = state.clone();
        move || {
            let path = task.get().save_path.clone();
            let tick = {
                let ui = state.ui;
                move || ui.update(|ui| ui.set_delete_file(!ui.delete_file))
            };
            let yes = {
                let ui = state.ui;
                let events = events.clone();
                move || {
                    let mut asked = None;
                    ui.update(|ui| {
                        asked = ui.take_confirmed();
                    });
                    if let Some((id, delete_file)) = asked {
                        (events.on_delete)(&id, delete_file);
                    }
                }
            };
            let no = {
                let ui = state.ui;
                move || ui.update(SidebarUi::cancel_delete)
            };
            view()
                .flex_col()
                .gap(px(4.0))
                .mt(px(4.0))
                .pt(px(4.0))
                .border_t(px(1.0))
                .border_color(move || theme().border)
                .child(
                    text(move || t!("sidebar.delete.question", name = disk_name(&path)))
                        .text_size(px(11.0))
                        .number_of_lines(2)
                        .text_color(move || theme().foreground),
                )
                .child(
                    view()
                        .flex_row()
                        .items_center()
                        .gap(px(4.0))
                        .window_drag(false)
                        .on_press(tick)
                        .child(
                            view()
                                .w(px(14.0))
                                .h(px(14.0))
                                .rounded(px(2.0))
                                .border(px(1.0))
                                .border_color(move || theme().input)
                                .bg(move || {
                                    if ui.with(|ui| ui.delete_file) {
                                        theme().primary
                                    } else {
                                        theme().background
                                    }
                                })
                                .items_center()
                                .justify_center()
                                .child(
                                    text(move || {
                                        if ui.with(|ui| ui.delete_file) {
                                            "✓"
                                        } else {
                                            ""
                                        }
                                    })
                                    .text_size(px(10.0))
                                    .text_color(move || theme().primary_foreground),
                                ),
                        )
                        .child(
                            text(move || t!("sidebar.delete.file"))
                                .text_size(px(11.0))
                                .text_color(move || theme().foreground),
                        ),
                )
                .child(
                    view()
                        .flex_row()
                        .gap(px(4.0))
                        .child(
                            text(move || t!("sidebar.delete.confirm"))
                                .px(px(8.0))
                                .py(px(4.0))
                                .rounded(move || theme().radius)
                                .bg(move || theme().destructive)
                                .text_size(px(11.0))
                                .text_color(move || theme().primary_foreground)
                                .window_drag(false)
                                .on_press(yes),
                        )
                        .child(
                            text(move || t!("common.cancel"))
                                .px(px(8.0))
                                .py(px(4.0))
                                .rounded(move || theme().radius)
                                .bg(move || theme().muted)
                                .text_size(px(11.0))
                                .text_color(move || theme().foreground)
                                .window_drag(false)
                                .on_press(no),
                        ),
                )
                .into_element()
        }
    };
    when(shown, body).into_element()
}

/// A failed row: the mapped sentence, and the raw tail on request (spec §7.4).
fn failure_block(task: ReadSignal<TaskView>, state: &SidebarState, id: String) -> AnyElement {
    let failed = move || task.get().state == TaskState::Failed;
    let shown = {
        let ui = state.ui;
        let id = id.clone();
        move || ui.with(|ui| ui.details_open(&id))
    };
    let toggle = {
        let ui = state.ui;
        let id = id.clone();
        move || ui.update(|ui| ui.toggle_details(&id))
    };
    let tail = move || raw_lines(task);
    let body = move || {
        let toggle = toggle.clone();
        let shown = shown.clone();
        view()
            .flex_col()
            .gap(px(4.0))
            .child(
                text(move || t!(error_key(&task.get())))
                    .text_size(px(11.0))
                    .text_color(move || theme().destructive),
            )
            .child(
                text(move || t!("sidebar.row.details"))
                    .text_size(px(10.0))
                    .text_color(move || theme().muted_foreground)
                    .window_drag(false)
                    .on_press(toggle),
            )
            .child(when(shown, tail))
            .into_element()
    };
    when(failed, body).into_element()
}

/// The raw tail block: labelled as a tail, not as a timeline.
fn raw_lines(task: ReadSignal<TaskView>) -> AnyElement {
    let lines = raw_tail(&task.get().error_raw.clone().unwrap_or_default());
    let has_lines = !lines.is_empty();
    view()
        .flex_col()
        .gap(px(4.0))
        .p(px(4.0))
        .rounded(move || theme().radius)
        .bg(move || theme().muted)
        .children(lines.into_iter().map(|line| {
            text(line)
                .text_size(px(10.0))
                .number_of_lines(1)
                .text_color(move || theme().foreground)
                .into_element()
        }))
        .when(has_lines, |block| {
            block.child(
                text(move || t!("sidebar.row.details_note", count = LAST_LINES))
                    .text_size(px(10.0))
                    .text_color(move || theme().muted_foreground),
            )
        })
        .into_element()
}

/// A finished row's notice: the stored key's sentence, plus the link only where
/// a pro build exists (spec §7.3, §13.4).
fn hint_block(task: ReadSignal<TaskView>, events: &SidebarEvents) -> AnyElement {
    let shown = {
        let events = events.clone();
        move || {
            let task = task.get();
            let Some(hint) = task.hint.clone() else {
                return view().into_element();
            };
            let line = hint_line(&hint);
            let open = Rc::clone(&events.on_open_pro);
            let key = line.key;
            let format = line.format.clone();
            view()
                .flex_col()
                .gap(px(4.0))
                .child(
                    text(move || t!(key, format = format))
                        .text_size(px(10.0))
                        .text_color(move || theme().destructive),
                )
                .when(line.pro_url.is_some(), |block| {
                    let url = line.pro_url.clone().unwrap_or_default();
                    block.child(
                        text(move || t!("panel.get_pro"))
                            .text_size(px(10.0))
                            .text_color(move || theme().primary)
                            .window_drag(false)
                            .on_press(move || open(&url)),
                    )
                })
                .into_element()
        }
    };
    when(move || task.get().hint.is_some(), shown).into_element()
}

/// The collapsed form: the badge's number in a circle whose water level is the
/// running bytes (spec §5.3).
fn collapsed_bubble(tasks: Signal<Vec<TaskView>>, state: &SidebarState) -> AnyElement {
    let open = state.open;
    let bubble = bubble_state(&tasks.get());
    let fill = bubble
        .pct
        .map(|pct| BUBBLE_SIZE * pct / 100.0)
        .unwrap_or(0.0);
    view()
        .absolute()
        .left(px(BUBBLE_MARGIN))
        .bottom(px(BUBBLE_MARGIN))
        .z_index(20)
        .child(
            view()
                .w(px(BUBBLE_SIZE))
                .h(px(BUBBLE_SIZE))
                .rounded_full()
                .test_id("sidebar-bubble")
                .overflow_hidden()
                .border(px(1.0))
                .border_color(move || theme().primary)
                .bg(move || theme().sidebar)
                .window_drag(false)
                .on_press(move || open.set(true))
                .child(
                    view()
                        .absolute()
                        .left(px(0.0))
                        .right(px(0.0))
                        .bottom(px(0.0))
                        .h(px(fill))
                        .bg(move || theme().primary)
                        .opacity(0.85_f32),
                )
                .child(
                    view()
                        .absolute()
                        .inset(px(0.0))
                        .items_center()
                        .justify_center()
                        .child(
                            text(bubble.count.to_string())
                                .text_size(px(12.0))
                                .text_color(move || theme().sidebar_foreground),
                        ),
                ),
        )
        .into_element()
}

#[cfg(test)]
mod tests {
    use std::time::{Duration, SystemTime};

    use super::*;

    fn row_for(id: &str, state: TaskState, total: Option<u64>, done: u64) -> TaskView {
        TaskView {
            id: id.to_string(),
            page_url: format!("https://www.youtube.com/watch?v={id}"),
            media_title: format!("A title {id}"),
            format_label: "1080p".to_string(),
            save_path: PathBuf::from(format!("/tmp/Downloads/video-{id}.mp4")),
            total_size: total,
            done_size: done,
            speed: None,
            state,
            error: None,
            error_raw: None,
            source_host: "youtube.com".to_string(),
            created_at_ms: 0,
            retries: 0,
            hint: None,
            pct: total.map(|total| done as f32 / total as f32 * 100.0),
            approx: false,
            fragments: None,
        }
    }

    // --- The filters --------------------------------------------------------

    #[test]
    fn filter_active_excludes_done_and_failed() {
        let tasks = vec![
            row_for("pending", TaskState::Pending, Some(10), 1),
            row_for("running", TaskState::Downloading, Some(10), 5),
            row_for("paused", TaskState::Paused, Some(10), 5),
            row_for("done", TaskState::Done, Some(10), 10),
            row_for("failed", TaskState::Failed, Some(10), 3),
        ];
        let active: Vec<String> = visible(&tasks, Filter::Active, None)
            .iter()
            .map(|task| task.id.clone())
            .collect();
        assert_eq!(active, ["pending", "running", "paused"]);
        assert_eq!(
            visible(&tasks, Filter::Done, None).len(),
            1,
            "the finished tab holds the finished row"
        );
        assert_eq!(
            visible(&tasks, Filter::Failed, None).len(),
            1,
            "the failures are their own tab"
        );
        assert_eq!(visible(&tasks, Filter::All, None).len(), tasks.len());
    }

    #[test]
    fn a_cancelled_row_shows_in_no_tab() {
        let tasks = vec![row_for("gone", TaskState::Cancelled, Some(10), 1)];
        for filter in Filter::ALL {
            assert!(
                visible(&tasks, filter, None).is_empty(),
                "{filter:?} painted a row the queue is dropping"
            );
        }
    }

    #[test]
    fn query_matches_title_host_and_disk_name_case_insensitively() {
        let mut row = row_for("q", TaskState::Downloading, Some(10), 5);
        row.media_title = "Big Buck Bunny".to_string();
        let tasks = vec![row];
        assert_eq!(visible(&tasks, Filter::All, Some("buck")).len(), 1);
        assert_eq!(visible(&tasks, Filter::All, Some("YOUTUBE")).len(), 1);
        assert_eq!(visible(&tasks, Filter::All, Some("video-q")).len(), 1);
        assert!(visible(&tasks, Filter::All, Some("nothing")).is_empty());
        assert_eq!(visible(&tasks, Filter::All, Some("  ")).len(), tasks.len());
    }

    #[test]
    fn every_tab_has_its_own_empty_copy() {
        let keys: Vec<&'static str> = Filter::ALL.iter().map(|f| f.empty_key()).collect();
        assert_eq!(
            keys.iter().collect::<std::collections::HashSet<_>>().len(),
            4
        );
        assert!(keys.iter().all(|key| key.starts_with("sidebar.empty.")));
    }

    // --- The badge and the bubble ------------------------------------------

    #[test]
    fn badge_counts_downloading_and_pending_only() {
        let tasks = vec![
            row_for("a", TaskState::Pending, Some(10), 0),
            row_for("b", TaskState::Downloading, Some(10), 5),
            row_for("c", TaskState::Paused, Some(10), 5),
            row_for("d", TaskState::Done, Some(10), 10),
            row_for("e", TaskState::Failed, Some(10), 1),
        ];
        assert_eq!(badge(&tasks), 2);
        assert_eq!(bubble_state(&tasks).count, 2);
    }

    #[test]
    fn the_bubble_levels_on_running_bytes_only() {
        let tasks = vec![
            row_for("pending", TaskState::Pending, Some(100), 0),
            row_for("running", TaskState::Downloading, Some(100), 50),
            row_for("unknown", TaskState::Downloading, None, 30),
        ];
        let bubble = bubble_state(&tasks);
        assert_eq!(bubble.count, 3);
        assert_eq!(
            bubble.pct,
            Some(50.0),
            "a queued row must not lower the level"
        );
    }

    #[test]
    fn an_all_unknown_level_shows_no_water() {
        let tasks = vec![row_for("hls", TaskState::Downloading, None, 1_000_000)];
        let bubble = bubble_state(&tasks);
        assert_eq!(bubble.count, 1);
        assert_eq!(bubble.pct, None, "no denominator, no percentage");
    }

    // --- The state button --------------------------------------------------

    #[test]
    fn failed_row_label_is_retry_not_resume() {
        let retry = row_state_button(&TaskState::Failed);
        assert_eq!(retry.label_key, "sidebar.row.retry");
        assert_eq!(retry.action, Act::Retry);
        assert_ne!(
            retry.action,
            Act::Resume,
            "a retry restarts, a resume picks up"
        );
        assert_eq!(
            row_state_button(&TaskState::Paused).label_key,
            "sidebar.row.resume"
        );
    }

    #[test]
    fn the_button_table_covers_every_state() {
        let cases = [
            (TaskState::Pending, "sidebar.row.start", Act::Start),
            (TaskState::Downloading, "sidebar.row.pause", Act::Pause),
            (TaskState::Paused, "sidebar.row.resume", Act::Resume),
            (TaskState::Failed, "sidebar.row.retry", Act::Retry),
            (TaskState::Done, "sidebar.row.play", Act::Play),
            (TaskState::Cancelled, "sidebar.row.start", Act::Start),
        ];
        for (state, key, action) in cases {
            let button = row_state_button(&state);
            assert_eq!(button.label_key, key, "{state:?}");
            assert_eq!(button.action, action, "{state:?}");
        }
    }

    // --- The progress contract --------------------------------------------

    #[test]
    fn an_unknown_total_paints_no_bar_and_keeps_the_fragments() {
        let mut row = row_for("hls", TaskState::Downloading, None, 12 * 1024 * 1024);
        row.speed = Some(1_200_000);
        row.fragments = Some((170, 340));
        // A stale percentage from a row that has no size must not survive.
        row.pct = Some(42.0);
        let progress = progress_of(&row);
        assert_eq!(progress.pct, None, "no total, no percentage");
        assert_eq!(progress.total, None);
        assert_eq!(progress.done, 12 * 1024 * 1024);
        assert_eq!(progress.speed, Some(1_200_000));
        assert_eq!(progress.fragments, Some((170, 340)));
        assert_eq!(bar_width(&row), 0.0, "the bar draws nothing");
    }

    #[test]
    fn a_zero_total_is_the_unknown_case_not_a_division() {
        let row = row_for("zero", TaskState::Downloading, Some(0), 1_000);
        let progress = progress_of(&row);
        assert_eq!(progress.pct, None);
        assert_eq!(progress.total, None);
    }

    #[test]
    fn a_known_total_shares_its_percentage_and_clamps() {
        let row = row_for("mp4", TaskState::Downloading, Some(1000), 250);
        assert_eq!(progress_of(&row).pct, Some(25.0));
        assert_eq!(bar_width(&row), track_width() * 0.25);
        let mut over = row_for("over", TaskState::Downloading, Some(1000), 4_000);
        over.pct = Some(400.0);
        assert!(
            progress_of(&over).pct <= Some(100.0),
            "a bar cannot overflow"
        );
    }

    #[test]
    fn an_estimated_total_is_marked_as_one() {
        let mut row = row_for("approx", TaskState::Downloading, Some(1000), 500);
        row.approx = true;
        assert!(progress_of(&row).approx);
        assert!(!progress_of(&row_for("exact", TaskState::Downloading, Some(1), 1)).approx);
    }

    #[test]
    fn a_stalled_speed_is_not_painted_as_zero() {
        let mut row = row_for("slow", TaskState::Paused, Some(1000), 500);
        row.speed = Some(0);
        assert_eq!(progress_of(&row).speed, None);
    }

    #[test]
    fn the_list_is_always_given_a_definite_height() {
        assert!(list_height_for(0.0) >= MIN_LIST_HEIGHT);
        assert_eq!(list_height_for(800.0), 612.0);
        assert!(track_width() > 0.0 && track_width() < SIDEBAR_WIDTH);
    }

    // --- The row menu and deletion -----------------------------------------

    #[test]
    fn only_one_menu_is_open_at_a_time() {
        let mut ui = SidebarUi::default();
        ui.toggle_menu("a");
        assert!(ui.menu_open("a"));
        ui.toggle_menu("b");
        assert!(!ui.menu_open("a"), "the first row's menu follows its row");
        assert!(ui.menu_open("b"));
        ui.toggle_menu("b");
        assert!(!ui.menu_open("b"));
    }

    #[test]
    fn delete_is_confirmed_in_two_stages_and_keeps_the_file_by_default() {
        let mut ui = SidebarUi::default();
        ui.toggle_menu("a");
        ui.ask_delete("a");
        assert!(ui.menu_open("a"), "the menu stays while the ask is open");
        assert_eq!(ui.confirm.as_deref(), Some("a"));
        assert!(
            !ui.delete_file,
            "「同时删除文件」defaults to off (spec §5.3)"
        );
        assert_eq!(
            ui.take_confirmed(),
            Some(("a".to_string(), false)),
            "the answer carries the flag the row was shown"
        );
        assert!(ui.confirm.is_none() && ui.menu.is_none());
        assert_eq!(ui.take_confirmed(), None, "one ask deletes once");
    }

    #[test]
    fn the_file_flag_can_be_ticked_and_does_not_leak_to_the_next_row() {
        let mut ui = SidebarUi::default();
        ui.ask_delete("a");
        ui.set_delete_file(true);
        assert!(ui.confirm.as_deref() == Some("a") && ui.delete_file);
        ui.cancel_delete();
        assert!(!ui.delete_file, "a cancelled ask leaves no tick behind");
        ui.ask_delete("b");
        assert!(!ui.delete_file, "a fresh ask starts unticked");
    }

    #[test]
    fn opening_another_menu_drops_a_pending_confirmation() {
        let mut ui = SidebarUi::default();
        ui.ask_delete("a");
        ui.set_delete_file(true);
        ui.toggle_menu("b");
        assert!(
            ui.confirm.is_none(),
            "a tick cannot outlive the row it asked about"
        );
        assert!(!ui.delete_file);
    }

    #[test]
    fn details_open_one_row_at_a_time() {
        let mut ui = SidebarUi::default();
        ui.toggle_details("a");
        assert!(ui.details_open("a"));
        ui.toggle_details("b");
        assert!(!ui.details_open("a") && ui.details_open("b"));
        ui.toggle_details("b");
        assert!(!ui.details_open("b"));
    }

    // --- Disk names, never templates ---------------------------------------

    #[test]
    fn the_row_names_the_file_as_the_disk_has_it() {
        let path = Path::new("/tmp/Downloads/50% off.mp4");
        assert_eq!(disk_name(path), "50% off.mp4");
        assert!(
            !disk_name(path).contains("%%"),
            "a template name leaked into the row's copy"
        );
        assert_eq!(disk_folder(path), PathBuf::from("/tmp/Downloads"));
        assert_eq!(disk_name(Path::new("")), "");
    }

    // --- The failure block -------------------------------------------------

    #[test]
    fn a_failure_shows_the_mapped_sentence() {
        let mut row = row_for("f", TaskState::Failed, Some(10), 1);
        assert_eq!(error_key(&row), "error.unknown");
        row.error = Some(ErrorKind::SiteLoginRequired);
        assert_eq!(error_key(&row), "error.site_login_required");
    }

    #[test]
    fn the_tail_is_the_last_twenty_lines_without_a_tool_name() {
        let mut lines: Vec<String> = (0..40).map(|index| format!("line {index}")).collect();
        lines[39] = "ERROR: yt-dlp gave up on this".to_string();
        let tail = raw_tail(&lines.join("\n"));
        assert_eq!(tail.len(), LAST_LINES, "spec §7.4 keeps the last twenty");
        assert_eq!(tail.first().unwrap(), "line 20");
        assert!(tail.last().unwrap().contains("gave up on this"));
        let joined = tail.join("\n");
        for banned in crate::download::progress::TOOL_NAMES {
            assert!(!joined.contains(banned), "{banned} reached the row");
        }
    }

    #[test]
    fn an_empty_or_short_tail_stays_empty() {
        assert!(raw_tail("").is_empty());
        assert_eq!(raw_tail("one\ntwo").len(), 2);
    }

    // --- The playback notice ----------------------------------------------

    #[test]
    fn a_notice_links_pro_only_when_the_key_allows_it() {
        let linking = HintKey {
            key: "player.unsupported.mac",
            format: "webm".to_string(),
            links_pro: true,
        };
        let line = hint_line(&linking);
        assert_eq!(line.key, "player.unsupported.mac");
        assert_eq!(line.format, "webm");
        let url = line.pro_url.expect("macOS offers the pro build");
        assert!(url.contains("utm_medium=format-hint"), "{url}");

        let quiet = HintKey {
            key: "player.unsupported.linux",
            format: "webm".to_string(),
            links_pro: false,
        };
        let quiet = hint_line(&quiet);
        assert_eq!(quiet.key, "player.unsupported.linux");
        assert_eq!(
            quiet.pro_url, None,
            "there is no Linux pro build to link to (spec §13.4)"
        );
    }

    // --- The queue stays the driver ----------------------------------------

    #[test]
    fn the_squeezed_layout_promises_room_for_both_columns() {
        assert_eq!(PANEL_COLUMN_WIDTH + SIDEBAR_WIDTH, 660.0);
        assert_eq!(min_window_width(), 1_020.0);
        assert!(
            min_window_width() > PANEL_COLUMN_WIDTH + SIDEBAR_WIDTH,
            "the page gets its own pixels beside both columns"
        );
    }

    /// The badge and the bubble are the collapsed column's only numbers, so
    /// they are read off the **whole** snapshot. A tab that hides the running
    /// rows must not hide their count — reading the visible rows here is the
    /// bug this pins (the Done tab would answer 0 while three downloads run).
    #[test]
    fn the_badge_never_reads_the_filtered_rows() {
        let tasks = vec![
            row_for("running", TaskState::Downloading, Some(1000), 500),
            row_for("pending", TaskState::Pending, Some(1000), 0),
            row_for("done", TaskState::Done, Some(1000), 1000),
            row_for("failed", TaskState::Failed, Some(1000), 10),
        ];
        let expected = Bubble {
            count: 2,
            pct: Some(50.0),
        };
        for filter in Filter::ALL {
            // Whatever tab is picked, the head's numbers do not move.
            let _ = visible(&tasks, filter, None);
            assert_eq!(bubble_state(&tasks), expected, "{filter:?}");
        }
        assert_eq!(
            badge(&visible(&tasks, Filter::Done, None)),
            0,
            "the filtered rows are not what the badge reads"
        );
    }

    /// The column consumes the shell driver's snapshot and never becomes a
    /// driver of its own: `Queue::tick` and the 250ms interval belong to
    /// Task 14's `App`. An interval owned by the column would freeze
    /// downloads every time it collapsed, and a second `tick` caller would
    /// advance the queue twice per frame (plan Task 14's hand-off).
    ///
    /// A compile-time-shaped guard rather than a runtime one, because the
    /// absence of a timer is exactly the thing a test cannot otherwise observe:
    /// the shell's own test (`ui::shell::tests::app_installs_exactly_one…`)
    /// counts drivers for the real app.
    #[test]
    fn the_column_holds_no_driver_of_its_own() {
        let module = include_str!("sidebar.rs")
            .split("#[cfg(test)]")
            .next()
            .unwrap_or_default();
        for banned in [
            ".tick(",
            "tick_at(",
            "start_queue_ticker",
            "set_interval(",
            "set_timeout(",
        ] {
            assert!(
                !module.contains(banned),
                "the sidebar reached for the queue driver: {banned}"
            );
        }
    }

    /// A column of its own, mounted without the shell or the queue: the open
    /// form paints its filter tabs, the collapsed form paints no list
    /// (spec §5.3). Deliberately not `crate::App` — the shell's driver counters
    /// are process-wide, and this test has nothing to do with them.
    #[component]
    fn SidebarHost() -> impl IntoElement {
        let tasks = signal(vec![
            row_for("running", TaskState::Downloading, Some(1000), 500),
            row_for("hls", TaskState::Downloading, None, 12 * 1024 * 1024),
        ]);
        let state = SidebarState::new(signal(true));
        view()
            .size_full()
            .bg(move || theme().background)
            .child(sidebar_slot(tasks, &state, &SidebarEvents::default()))
            .into_element()
    }

    #[test]
    fn the_collapsed_column_paints_no_list() {
        let dir = std::env::temp_dir().join(format!(
            "medioloader-sidebar-host-{}",
            SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        std::fs::create_dir_all(&dir).unwrap();
        let mut config =
            nsh_engine::EngineConfig::new(nsh_core::element::Root::of::<SidebarHost>());
        config.clock = nsh_core::time::Clock::manual(SystemTime::now());
        config.data_dir = Some(dir.clone());
        let mut app = nsh_testing::Headless::start(config).expect("headless engine starts");

        app.run_for(Duration::from_millis(16)).expect("mount");
        app.press("id:sidebar-filter-active")
            .expect("the open column paints its tabs");
        app.run_for(Duration::from_millis(16)).expect("render");

        app.press("id:sidebar-collapse")
            .expect("the head's collapse control");
        app.run_for(Duration::from_millis(16)).expect("render");
        assert!(
            app.press("id:sidebar-filter-active").is_err(),
            "the collapsed column still paints the list"
        );
        // The bubble is pressable again, and opens the column back up.
        app.press("id:sidebar-bubble")
            .expect("the bubble reopens the column");
        app.run_for(Duration::from_millis(16)).expect("render");
        app.press("id:sidebar-filter-active")
            .expect("the column came back");

        std::fs::remove_dir_all(&dir).unwrap();
    }
}
