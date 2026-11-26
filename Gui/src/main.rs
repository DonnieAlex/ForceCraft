//! ForceCraft desktop client.
//!
//! A thin egui front end over the clean-room `forcecraft-client` core: the same
//! framing, TLS trust, tickets, password mangling, and transfer code as `fcc`.
//! Commands run on a worker thread and stream output events back to the UI.
//!
//! The window chrome, palette and per-tab layouts follow a classic multi-pane VCS client layout
//! specification in `docs/ui-spec/` (black-box observations; no vendor assets).

use eframe::egui::{
    self, Align, Align2, Color32, CursorIcon, FontFamily, FontId, Id, Layout, Pos2, Rect, RichText,
    Sense, Stroke, Vec2,
};
mod file_status;

use file_status::{combine, overlay_icon, FileStatus};
use forcecraft_client::net;
use forcecraft_client::session::{Config, Session};
use forcecraft_client::ui::Ui;
use std::collections::{BTreeMap, BTreeSet, VecDeque};
use std::sync::mpsc::{channel, Receiver, Sender};
use std::time::{Duration, Instant};

// ---------------------------------------------------------------------------
// Palette (docs/ui-spec/08-visual-tokens.md)
// ---------------------------------------------------------------------------

const BG: Color32 = Color32::from_rgb(0x33, 0x33, 0x34);
const BG_ALT: Color32 = Color32::from_rgb(0x36, 0x36, 0x37);
const BG_RAISED: Color32 = Color32::from_rgb(0x3A, 0x3A, 0x3B);
const BG_POPUP: Color32 = Color32::from_rgb(0x33, 0x33, 0x34);
const BG_PRESSED: Color32 = Color32::from_rgb(0x2B, 0x2B, 0x2B);
const BG_FILTER: Color32 = Color32::from_rgb(0x2E, 0x2E, 0x2F);
const HAIRLINE: Color32 = Color32::from_rgb(0x44, 0x44, 0x44);
const HAIRLINE_DARK: Color32 = Color32::from_rgb(0x22, 0x22, 0x22);
const DIVIDER: Color32 = Color32::from_rgb(0x44, 0x44, 0x44);
const HEADER_BG: Color32 = Color32::from_rgb(0x71, 0x72, 0x75);
const HEADER_TOP: Color32 = Color32::from_rgb(0x87, 0x88, 0x8B);
const HEADER_MID: Color32 = Color32::from_rgb(0x71, 0x72, 0x75);
const HEADER_BOTTOM: Color32 = Color32::from_rgb(0x6D, 0x6E, 0x70);
const HEADER_LINE_TOP: Color32 = Color32::from_rgb(0x3D, 0x3C, 0x3C);
const HEADER_LINE_BOTTOM: Color32 = Color32::from_rgb(0x47, 0x48, 0x4A);
const HEADER_TEXT: Color32 = Color32::from_rgb(0x2B, 0x2B, 0x2B);
const TEXT: Color32 = Color32::from_rgb(0xD1, 0xD3, 0xD6);
const TEXT_SOFT: Color32 = Color32::from_rgb(0xCE, 0xCC, 0xCC);
const TEXT_DIM: Color32 = Color32::from_rgb(0xAA, 0xAA, 0xAA);
const TEXT_MUTED: Color32 = Color32::from_rgb(0x88, 0x88, 0x88);
const TEXT_DISABLED: Color32 = Color32::from_rgb(0x64, 0x65, 0x66);
const ACCENT: Color32 = Color32::from_rgb(0x00, 0x88, 0xCC);
const RED: Color32 = Color32::from_rgb(0xD4, 0x39, 0x35);
const SELECTION: Color32 = Color32::from_rgb(0x20, 0x68, 0x83);
const SELECTION_UNFOCUSED: Color32 = Color32::from_rgb(0x64, 0x65, 0x66);
const SELECTION_LINE: Color32 = Color32::from_rgb(0x45, 0x49, 0x4C);
const HOVER: Color32 = Color32::from_rgb(0x3D, 0x3D, 0x3E);
const LOG_TEXT: Color32 = Color32::from_rgb(0x88, 0x88, 0x88);
const TOOLTIP_BG: Color32 = Color32::from_rgb(0x4C, 0x4C, 0x4C);
const ACTIVITY_BG: Color32 = Color32::from_rgb(0x40, 0x40, 0x40);
const FIELD_BG: Color32 = Color32::from_rgb(0x20, 0x20, 0x20);
const FIELD_BORDER: Color32 = Color32::from_rgb(0x4A, 0x4B, 0x4D);

// Integrated diff viewer (P0-4). Added/removed tints are derived from the
// neutral panel palette and the existing red accent so the window keeps the
// same visual language as the log/details panes.
const DIFF_ADD: Color32 = Color32::from_rgb(0x86, 0xC0, 0x86);
const DIFF_REMOVE: Color32 = Color32::from_rgb(0xE0, 0x7A, 0x76);
const DIFF_ADD_BG: Color32 = Color32::from_rgb(0x2E, 0x3E, 0x2E);
const DIFF_REMOVE_BG: Color32 = Color32::from_rgb(0x45, 0x2F, 0x2F);
const DIFF_HUNK_BG: Color32 = Color32::from_rgb(0x2C, 0x35, 0x3A);
const DIFF_GUTTER: Color32 = Color32::from_rgb(0x2B, 0x2B, 0x2C);
const DIFF_MAX_LINES: usize = 50_000;
const DIFF_MAX_BYTES: usize = 8 * 1024 * 1024;
const DIFF_DEFAULT_SIZE: (f32, f32) = (1120.0, 720.0);
const DIFF_DEFAULT_POS: (f32, f32) = (220.0, 120.0);

// Shelve/unshelve dialogs (P0-5). Geometry and the supported side-effect
// toggles are persisted with the other UI state keys.
const SHELVE_DEFAULT_SIZE: (f32, f32) = (720.0, 560.0);
const SHELVE_DEFAULT_POS: (f32, f32) = (230.0, 130.0);
const UNSHELVE_DEFAULT_SIZE: (f32, f32) = (720.0, 620.0);
const UNSHELVE_DEFAULT_POS: (f32, f32) = (250.0, 140.0);

// Resolve workflow (P0-6). The reference uses a two-page wizard (auto +
// interactive); the window geometry, record/diff splitter, page and auto
// strategy are persisted with the other UI state keys.
const RESOLVE_DEFAULT_SIZE: (f32, f32) = (1180.0, 760.0);
const RESOLVE_DEFAULT_POS: (f32, f32) = (190.0, 100.0);
const RESOLVE_AUTO_LIMIT: usize = 100;
const RESOLVE_MAX_EDIT_BYTES: u64 = 2 * 1024 * 1024;

// Structured workspace editor (P0-7). Geometry and section expansion are
// independent of the main window, mirroring the reference workspace dialog.
const WORKSPACE_DEFAULT_SIZE: (f32, f32) = (760.0, 640.0);
const WORKSPACE_DEFAULT_POS: (f32, f32) = (190.0, 100.0);

// Rename/move, filetype and read-only properties (P0-8). Each dialog keeps
// its own geometry, persisted like the shelve/resolve/workspace windows.
const RENAME_DEFAULT_SIZE: (f32, f32) = (640.0, 340.0);
const RENAME_DEFAULT_POS: (f32, f32) = (240.0, 140.0);
const FILETYPE_DEFAULT_SIZE: (f32, f32) = (520.0, 360.0);
const FILETYPE_DEFAULT_POS: (f32, f32) = (260.0, 150.0);
const PROPERTIES_DEFAULT_SIZE: (f32, f32) = (620.0, 520.0);
const PROPERTIES_DEFAULT_POS: (f32, f32) = (250.0, 120.0);

/// Common p4 filetype modifiers offered by the change-filetype picker. The
/// server stores the type string verbatim, so unknown modifiers already on a
/// file are preserved when the dialog re-emits the type.
const FILETYPE_MODIFIERS: [(&str, &str); 8] = [
    ("x", "executable (+x)"),
    ("w", "writable (+w)"),
    ("l", "exclusive open (+l)"),
    ("k", "keyword expansion (+k)"),
    ("C", "compressed (+C)"),
    ("S", "only head revision (+S)"),
    ("m", "modtime (+m)"),
    ("F", "full content (+F)"),
];

// Background refresh, command activity and the error window (P0-10).
// The reference client stores its refresh interval in minutes; this store keeps
// seconds so the timer can be configured more finely. The built-in default is
// one minute because the pre-P0-10 client had no automated refresh at all.
const DEFAULT_REFRESH_SECS: u64 = 60;
const MAX_REFRESH_SECS: u64 = 86_400;
const ACTIVITY_LIMIT: usize = 100;
const ACTIVITY_POPUP_ROWS: usize = 10;
const COMMAND_QUEUE_LIMIT: usize = 64;
const ERROR_LIMIT: usize = 100;
const ERROR_DEFAULT_SIZE: (f32, f32) = (760.0, 420.0);
const ERROR_DEFAULT_POS: (f32, f32) = (250.0, 150.0);

// Demo/sample content used until a server reply populates the tables. The
// strings mirror the observations recorded in docs/ui-spec so the shell can be
// compared with the reference captures.
const DEMO_USER: &str = "demo.user";
const DEMO_HOST: &str = "demo-host";
const DEMO_ROOT: &str = "/work/project";
const DEMO_DEPOT_CONFIG: &str =
    "//depot/main/src/configuration/";

const DEPOT_TYPES: [&str; 6] = [
    "Entire Depot Tree",
    "Local",
    "Stream",
    "Spec",
    "Remote",
    "Graph",
];


// ---------------------------------------------------------------------------
// Commands / worker plumbing (unchanged architecture)
// ---------------------------------------------------------------------------

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Job {
    Info,
    Files,
    Opened,
    Have,
    Changes,
    Sync,
    Login,
    Logout,
    Trust,
    Diff,
    GetClientSpec,
    SaveClientSpec,
    Edit,
    Revert,
    Submit,
    RevertAll,
    Clients,
    Streams,
    Add,
    Delete,
    Lock,
    Unlock,
    ReconcilePreview,
    Reconcile,
    PendingChanges,
    DescribeChange,
    SaveChange,
    DeleteChange,
    Reopen,
    Move,
    ReopenType,
    FstatProps,
    Fix,
    Fixes,
    SubmitCheck,
    SubmitJobs,
    Shelves,
    Shelve,
    Unshelve,
    DeleteShelf,
    ResolvePreview,
    ResolveApply,
    ResolveDiff,
    ResolvePrintSource,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum MainTab {
    Files,
    Pending,
    History,
    Workspaces,
    Submitted,
    Streams,
    Branches,
    Labels,
    Jobs,
    StreamGraph,
}

impl MainTab {
    const ALL: [MainTab; 6] = [
        MainTab::Files,
        MainTab::Pending,
        MainTab::History,
        MainTab::Workspaces,
        MainTab::Submitted,
        MainTab::Streams,
    ];
    const ALL_TABS: [MainTab; 10] = [
        MainTab::Files,
        MainTab::Pending,
        MainTab::History,
        MainTab::Workspaces,
        MainTab::Submitted,
        MainTab::Streams,
        MainTab::Branches,
        MainTab::Labels,
        MainTab::Jobs,
        MainTab::StreamGraph,
    ];

    fn index(self) -> usize {
        match self {
            MainTab::Files => 0,
            MainTab::Pending => 1,
            MainTab::History => 2,
            MainTab::Workspaces => 3,
            MainTab::Submitted => 4,
            MainTab::Streams => 5,
            MainTab::Branches => 6,
            MainTab::Labels => 7,
            MainTab::Jobs => 8,
            MainTab::StreamGraph => 9,
        }
    }

    /// Display label shared by the tab strip, the View menu, the "+" menu and
    /// tab context menus. The stable storage key stays `persist_key`.
    fn label(self) -> &'static str {
        match self {
            MainTab::Files => "Files in Folder",
            MainTab::Pending => "Pending Changelists",
            MainTab::History => "History",
            MainTab::Workspaces => "Workspaces",
            MainTab::Submitted => "Submitted Changelists",
            MainTab::Streams => "Streams",
            MainTab::Branches => "Branch Mappings",
            MainTab::Labels => "Labels",
            MainTab::Jobs => "Jobs",
            MainTab::StreamGraph => "Stream Graph",
        }
    }

    /// Stable key used by the settings store. Never derive persisted state from
    /// `index()` or the display label: both are allowed to change without
    /// invalidating a saved layout.
    fn persist_key(self) -> &'static str {
        match self {
            MainTab::Files => "files",
            MainTab::Pending => "pending",
            MainTab::History => "history",
            MainTab::Workspaces => "workspaces",
            MainTab::Submitted => "submitted",
            MainTab::Streams => "streams",
            MainTab::Branches => "branches",
            MainTab::Labels => "labels",
            MainTab::Jobs => "jobs",
            MainTab::StreamGraph => "streamgraph",
        }
    }

    fn from_persist_key(key: &str) -> Option<MainTab> {
        match key.trim().to_ascii_lowercase().as_str() {
            "files" => Some(MainTab::Files),
            "pending" => Some(MainTab::Pending),
            "history" => Some(MainTab::History),
            "workspaces" => Some(MainTab::Workspaces),
            "submitted" => Some(MainTab::Submitted),
            "streams" => Some(MainTab::Streams),
            "branches" => Some(MainTab::Branches),
            "labels" => Some(MainTab::Labels),
            "jobs" => Some(MainTab::Jobs),
            "streamgraph" | "stream_graph" => Some(MainTab::StreamGraph),
            _ => None,
        }
    }

    fn icon(self) -> &'static str {
        match self {
            MainTab::Files => "files",
            MainTab::Pending => "pending",
            MainTab::History => "history",
            MainTab::Workspaces => "workspaces",
            MainTab::Submitted => "submitted",
            MainTab::Streams => "streams",
            MainTab::Branches => "branch",
            MainTab::Labels => "label",
            MainTab::Jobs => "job",
            MainTab::StreamGraph => "streamgraph",
        }
    }

    fn width(self) -> f32 {
        match self {
            MainTab::Files => 132.0,
            MainTab::Pending => 162.0,
            MainTab::History => 96.0,
            MainTab::Workspaces => 124.0,
            MainTab::Submitted => 172.0,
            MainTab::Streams => 102.0,
            MainTab::Branches => 150.0,
            MainTab::Labels => 90.0,
            MainTab::Jobs => 80.0,
            MainTab::StreamGraph => 135.0,
        }
    }

    fn row_height(self) -> f32 {
        match self {
            MainTab::Workspaces
            | MainTab::Streams
            | MainTab::Branches
            | MainTab::Labels
            | MainTab::Jobs => 21.0,
            _ => 23.0,
        }
    }

    /// Canonical column schema for the view. Order here is the default order
    /// and row cells are indexed by this order, independent of what the user
    /// has hidden or moved. Persisted state refers to `Column::id`, never to a
    /// positional index, so schema edits do not corrupt saved layouts.
    fn columns(self) -> Vec<Column> {
        match self {
            MainTab::Files => vec![
                Column::new("file", "File", 343.0),
                Column::new("revision", "Revision", 100.0),
                Column::new("date_modified", "Date Modified", 100.0),
                Column::new("size", "Size", 100.0),
                Column::new("ext", "Ext.", 100.0),
                Column::flex("filetype", "FileType", 200.0),
                Column::new("depot_location", "Depot Location", 200.0),
                Column::new("have_revision", "Have Revision", 100.0),
                Column::new("revision_status", "Revision Status", 110.0),
                Column::new("pending_action", "Pending Action", 100.0),
                Column::new("latest_changelist", "Latest Changelist", 110.0),
            ],
            MainTab::Pending => vec![
                Column::new("change", "Change", 100.0),
                Column::new("user", "User", 100.0),
                Column::flex("description", "Description", 1559.0),
                // TODO(P0-14): pending rows come from the `opened` file list,
                // which has no changelist description/user/date/client/
                // stream/shelved/job metadata. Files is available from the
                // grouped rows; the missing columns wait for a change-spec
                // fetch instead of being filled with placeholders.
                Column::new("files", "Files", 60.0),
            ],
            MainTab::History => vec![
                Column::new("change", "Revision (Changelist)", 100.0),
                Column::new("date_submitted", "Date Submitted", 201.0),
                Column::new("submitted_by", "Submitted By", 100.0),
                Column::flex("description", "Description", 1358.0),
            ],
            MainTab::Workspaces => vec![
                Column::new("workspace", "Workspace", 429.0),
                Column::new("date_accessed", "Date accessed", 100.0),
                Column::new("owner", "Owner", 221.0),
                Column::flex("host", "Host", 1009.0),
                Column::new("root", "Root", 180.0),
                // TODO(P0-14): `user-clients` returns only name/date/root/title;
                // Stream and Options need a client-spec fetch and are not
                // guessed from the current workspace.
            ],
            MainTab::Submitted => vec![
                Column::new("change", "Change", 100.0),
                Column::new("date_submitted", "Date Submitted", 100.0),
                Column::new("submitted_by", "Submitted By", 100.0),
                Column::flex("description", "Description", 1445.0),
                Column::new("client", "Client", 100.0),
                // TODO(P0-14): the `changes` reply carries no stream/spec or
                // per-change file/job data, so those columns are not added
                // until the server reply is extended. Values are never
                // synthesized.
            ],
            MainTab::Streams => vec![
                Column::new("stream", "Stream", 203.0),
                Column::new("stream_root", "Stream Root", 125.0),
                Column::new("parent", "Parent", 100.0),
                Column::new("type", "Type", 100.0),
                Column::flex("description", "Description", 1231.0),
                // TODO(P0-14): `user-streams` only returns name/type/parent/
                // title, so Owner, Date and Options cannot be populated yet.
            ],
            // TODO(P0-14): Branches/Labels/Jobs have no live model or fetch at
            // all. Their reference columns (Description/Options, User/Date,
            // Global) must wait for their own view models rather than being
            // filled with placeholders.
            MainTab::Branches => vec![
                Column::new("branch_mapping", "Branch Mapping", 100.0),
                Column::new("date_accessed", "Date accessed", 100.0),
                Column::flex("owner", "Owner", 1559.0),
            ],
            MainTab::Labels => vec![
                Column::new("label", "Label", 100.0),
                Column::new("date_accessed", "Date accessed", 100.0),
                Column::flex("owner", "Owner", 1559.0),
            ],
            MainTab::Jobs => vec![
                Column::new("job", "Job", 100.0),
                Column::new("status", "Status", 100.0),
                Column::flex("description", "Description", 1559.0),
            ],
            MainTab::StreamGraph => Vec::new(),
        }
    }
}

#[derive(Clone, Copy)]
struct Column {
    /// Stable persistence/sort key. Never derive this from the title or index.
    id: &'static str,
    title: &'static str,
    width: f32,
    flexible: bool,
    default_visible: bool,
}

/// One persisted column preference. The order of these entries is the user's
/// column order and is persisted implicitly by their sequence in the value.
#[derive(Clone, Debug)]
struct ColumnState {
    id: String,
    width: f32,
    visible: bool,
}

/// Reference shortcut shown in both the View menu and the "+" menu. Views
/// without a reserved shortcut return an empty string.
fn tab_shortcut(tab: MainTab) -> &'static str {
    match tab {
        MainTab::Pending => "Ctrl+1",
        MainTab::Submitted => "Ctrl+2",
        MainTab::Branches => "Ctrl+3",
        MainTab::Labels => "Ctrl+4",
        MainTab::Workspaces => "Ctrl+5",
        MainTab::Jobs => "Ctrl+6",
        MainTab::Streams => "Ctrl+7",
        MainTab::StreamGraph => "Alt+7",
        MainTab::Files | MainTab::History => "",
    }
}

fn history_file_columns() -> Vec<Column> {
    vec![
        Column::new("revision", "Revision", 100.0),
        Column::new("changelist", "Changelist", 100.0),
        Column::new("date_submitted", "Date Submitted", 100.0),
        Column::new("submitted_by", "Submitted By", 100.0),
        Column::new("filetype", "FileType", 100.0),
        Column::flex("description", "Description", 1363.0),
    ]
}

impl Column {
    const fn new(id: &'static str, title: &'static str, width: f32) -> Self {
        Self {
            id,
            title,
            width,
            flexible: false,
            default_visible: true,
        }
    }

    const fn flex(id: &'static str, title: &'static str, width: f32) -> Self {
        Self {
            id,
            title,
            width,
            flexible: true,
            default_visible: true,
        }
    }
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum LeftTab {
    Depot,
    Workspace,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum BottomTab {
    Log,
    Dashboard,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Action {
    Noop,
    Exit,
    OpenConnection,
    Preferences,
    Search,
    FindFile,
    About,
    Info,
    Refresh,
    RefreshAll,
    GetLatest,
    SubmitDialog,
    Checkout,
    Add,
    Delete,
    Revert,
    Diff,
    DiffPrevious,
    Lock,
    Unlock,
    ReconcileDialog,
    RevertAll,
    Logout,
    EditClientSpec,
    EditWorkspace,
    SelectTab(MainTab),
    SelectLeft(LeftTab),
    CloseTab(MainTab),
    AddTab(MainTab),
    CloseLog,
    ToggleLog,
    ToggleToolbar,
    ToggleAddress,
    ToggleLeft,
    ToggleDetailsPane,
    ToggleTabs,
    ToggleTearOff,
    ToggleShowShelved,
    ToggleShowStreamCheck,
    ToggleWorkspaceOnly,
    ToggleMatchCase,
    ToggleShowDeletedStreams,
    FileViewList,
    StreamViewList,
    StreamViewTree,
    ClearFilter,
    RefreshFilter,
    ClearLog,
    CopyLog,
    LogFilterDialog,
    WorkspaceChoice(usize),
    DepotType(usize),
    ShowDashboard,
    ErrorWindow,
    NewWorkspace,
    ShowUnloadedStreams,
    NewChange,
    CtxOpen,
    CtxMarkAdd,
    CtxMarkDelete,
    CtxCheckout,
    CtxDeleteLocal,
    DeleteStreamSpec,
    EditPendingChange,
    PendingMoveFiles,
    PendingRemoveFiles,
    PendingDeleteChange,
    CtxRevertSelected,
    CtxRevertUnchangedSelected,
    RenameMove,
    ChangeFiletype,
    FileProperties,
    ShelveFiles,
    Unshelve,
    DeleteShelved,
    MakeShelfGlobal,
    ResolveDialog,
    ReResolveDialog,
    ShowIn(LeftTab),
    ShowInBrowser,
}

enum UiEvent {
    Line { text: String, error: bool },
    Text(Vec<u8>),
    Finished { job: Job, error: bool },
}

struct ChannelUi {
    tx: Sender<UiEvent>,
}

impl Ui for ChannelUi {
    fn line(&mut self, text: &str, error: bool) {
        let _ = self.tx.send(UiEvent::Line {
            text: text.to_string(),
            error,
        });
    }

    fn text(&mut self, data: &[u8]) {
        let _ = self.tx.send(UiEvent::Text(data.to_vec()));
    }

    fn debug(&mut self, text: &str) {
        let _ = self.tx.send(UiEvent::Line {
            text: text.to_string(),
            error: false,
        });
    }

    fn password(&mut self, _prompt: &str) -> Result<String, String> {
        Err("enter the password in the Connection dialog".to_string())
    }
}

struct LogLine {
    text: String,
    error: bool,
}

// ---------------------------------------------------------------------------
// Command activity + error list (P0-10)
// ---------------------------------------------------------------------------

#[derive(Clone, Copy, PartialEq, Eq)]
enum ActivityState {
    Running,
    Ok,
    Error,
}

#[derive(Clone)]
struct ActivityEntry {
    id: u64,
    command: String,
    started: Instant,
    finished: Option<Instant>,
    state: ActivityState,
    /// Parsed result rows for listing commands, or observed output lines for
    /// commands whose reply has no row schema (sync, submit, resolve, ...).
    items: usize,
    warnings: usize,
    errors: usize,
    last_output: String,
}

impl ActivityEntry {
    fn duration(&self) -> Duration {
        self.finished
            .unwrap_or_else(Instant::now)
            .saturating_duration_since(self.started)
    }

    fn detail(&self) -> String {
        let mut parts = vec![format_span(self.duration())];
        if self.items > 0 {
            parts.push(format!("{} item(s)", self.items));
        }
        if self.warnings > 0 {
            parts.push(format!("{} warning(s)", self.warnings));
        }
        if self.errors > 0 {
            parts.push(format!("{} error(s)", self.errors));
        }
        parts.join(" · ")
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum LogSeverity {
    Info,
    Warning,
    Error,
}

/// The `Ui` trait only exposes the command's error flag. The core maps both
/// server warnings (5xxx) and errors (8xxx) to `error=true`, so a message that
/// identifies itself as a warning is treated as one; everything else keeps the
/// core's error classification.
fn classify_line_severity(text: &str, error: bool) -> LogSeverity {
    if !error {
        return LogSeverity::Info;
    }
    let lower = text.to_ascii_lowercase();
    if lower.contains("warning") || lower.starts_with("warn:") {
        LogSeverity::Warning
    } else {
        LogSeverity::Error
    }
}

#[derive(Clone)]
struct ErrorEntry {
    message: String,
    command: String,
    at: Instant,
    warning: bool,
    count: usize,
}

#[derive(Default)]
struct ErrorState {
    open: bool,
    entries: Vec<ErrorEntry>,
    selected: usize,
    unread: usize,
    geometry: Option<Rect>,
}

#[derive(Clone)]
struct QueuedCommand {
    job: Job,
    func: String,
    args: Vec<String>,
    input_spec: Option<String>,
    /// Overrides `Config.client` for commands that edit a workspace other than
    /// the currently selected one.
    client: Option<String>,
    /// Overrides `Config.cwd` for commands whose core implementation resolves
    /// a target relative to the working directory.
    cwd: Option<String>,
    batch: Option<Vec<Vec<String>>>,
}

fn command_text(func: &str, args: &[String]) -> String {
    let mut text = String::from("fcc");
    if !func.is_empty() {
        text.push(' ');
        text.push_str(func);
    }
    for arg in args {
        text.push(' ');
        text.push_str(arg);
    }
    text
}

fn is_refresh_job(job: Job) -> bool {
    matches!(
        job,
        Job::Files | Job::Opened | Job::Changes | Job::Clients | Job::Streams
    )
}

fn format_span(span: Duration) -> String {
    let secs = span.as_secs_f32();
    if secs < 1.0 {
        format!("{:.0} ms", span.as_millis())
    } else if secs < 60.0 {
        format!("{:.1}s", secs)
    } else if secs < 3600.0 {
        format!("{}m {:02}s", span.as_secs() / 60, span.as_secs() % 60)
    } else {
        format!("{}h {:02}m", span.as_secs() / 3600, (span.as_secs() % 3600) / 60)
    }
}

fn format_age(at: Instant) -> String {
    let span = at.elapsed();
    if span.as_secs() < 2 {
        "just now".to_string()
    } else {
        format!("{} ago", format_span(span))
    }
}

#[derive(Clone, Default)]
struct FileEntry {
    depot: String,
    rev: u32,
    change: u32,
    action: String,
    kind: String,
    /// `opened`/`files` output marks a locked open with `*locked*`; fstat does
    /// not report lock state, so properties fall back to this pending value.
    locked: bool,
}

#[derive(Clone, Default)]
struct ChangeEntry {
    number: u32,
    date: String,
    user: String,
    client: String,
    description: String,
}

/// Editable view of a change specification loaded with `change -o`. The raw
/// form is retained so fields the editor does not expose survive a save.
#[derive(Clone, Default)]
struct ChangeSpec {
    raw: String,
    number: Option<u32>,
    date: String,
    client: String,
    user: String,
    status: String,
    description: String,
}

#[derive(Clone, Default)]
struct PendingEditor {
    /// Changelist being edited. `0` is the default changelist.
    target: u32,
    /// True for a brand-new numbered changelist (`Change: new` with no target).
    create: bool,
    spec: Option<ChangeSpec>,
    loading: bool,
    description: String,
    jobs: Vec<String>,
    job_input: String,
    selected_job: Option<String>,
    selected_files: BTreeSet<String>,
    error: Option<String>,
}

#[derive(Clone, Default)]
struct PendingMove {
    paths: Vec<String>,
    source: u32,
    target: String,
}

/// A file target resolved from the active table row or the selected tree node.
/// Depot paths are the primary identity; the local path is derived from the
/// have list (mapping-aware) or the //depot fallback mapping.
#[derive(Clone, Default)]
struct FileTarget {
    depot: String,
    local: String,
    tracked: bool,
    open: bool,
    open_change: u32,
    open_action: String,
    current_type: String,
    label: String,
}

/// Rename/move dialog state. `to_depot`/`to_local` are fixed when Apply is
/// pressed so the asynchronous finish path does not revalidate a destination
/// that the server has already created.
#[derive(Clone, Default)]
struct RenameDialog {
    from_depot: String,
    from_local: String,
    new_name: String,
    new_location: String,
    to_depot: String,
    to_local: String,
    confirm_overwrite: bool,
    submitting: bool,
    /// The source was not open, so Apply first ran `user-edit` and will chain
    /// `user-move` when that checkout succeeds.
    awaiting_checkout: bool,
    checked_out: bool,
    error: Option<String>,
}

#[derive(Clone, Default)]
struct RenamePreview {
    to_depot: String,
    to_local: String,
    error: Option<String>,
    destination_exists: bool,
}

#[derive(Clone, Default)]
struct FiletypeDialog {
    depot: String,
    local: String,
    label: String,
    current_type: String,
    base: String,
    modifiers: BTreeSet<String>,
    error: Option<String>,
    submitting: bool,
}

/// Read-only file properties. Rows are pre-rendered from an fstat record plus
/// local workspace metadata; nothing in this dialog is editable.
#[derive(Clone, Default)]
struct PropertiesDialog {
    depot: String,
    label: String,
    rows: Vec<(String, String)>,
    loading: bool,
    error: Option<String>,
    note: Option<String>,
}

/// A working copy of the submit window. It is deliberately independent of the
/// table indices so a refresh cannot silently change what will be submitted.
#[derive(Clone)]
struct SubmitFileState {
    depot: String,
    rev: u32,
    action: String,
    change: u32,
    included: bool,
    /// Populated by the non-mutating `fstat` validation pass.
    checked: bool,
    head_rev: Option<u32>,
    have_rev: Option<u32>,
    action_owner: Option<String>,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum SubmitUnchanged {
    Submit,
    SubmitReopen,
    Revert,
    RevertReopen,
    Leave,
    LeaveReopen,
}

impl SubmitUnchanged {
    const ALL: [SubmitUnchanged; 6] = [
        SubmitUnchanged::Submit,
        SubmitUnchanged::SubmitReopen,
        SubmitUnchanged::Revert,
        SubmitUnchanged::RevertReopen,
        SubmitUnchanged::Leave,
        SubmitUnchanged::LeaveReopen,
    ];

    fn label(self) -> &'static str {
        match self {
            SubmitUnchanged::Submit => "submitunchanged",
            SubmitUnchanged::SubmitReopen => "submitunchanged+reopen",
            SubmitUnchanged::Revert => "revertunchanged",
            SubmitUnchanged::RevertReopen => "revertunchanged+reopen",
            SubmitUnchanged::Leave => "leaveunchanged",
            SubmitUnchanged::LeaveReopen => "leaveunchanged+reopen",
        }
    }

    fn reopen(self) -> bool {
        matches!(
            self,
            SubmitUnchanged::SubmitReopen
                | SubmitUnchanged::RevertReopen
                | SubmitUnchanged::LeaveReopen
        )
    }
}

#[derive(Clone)]
struct SubmitState {
    /// `0` is the default changelist; a saved submit switches this to the
    /// concrete number returned by `change -i` / `submit`.
    change: u32,
    client: String,
    user: String,
    description: String,
    files: Vec<SubmitFileState>,
    jobs: Vec<String>,
    original_jobs: BTreeSet<String>,
    removed_jobs: BTreeSet<String>,
    job_input: String,
    unchanged: SubmitUnchanged,
    keep_open: bool,
    checking: bool,
    loading_jobs: bool,
    jobs_unavailable: bool,
    error: Option<String>,
    last_submitted: Option<u32>,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum SubmitStage {
    Idle,
    Saving,
    Fixing,
    Submitting,
}

/// One worker chain at a time: a default-changelist shelve first saves a
/// numbered change, then shelves it; the optional revert and delete-shelf
/// side effects are chained in the same worker lifecycle.
#[derive(Clone, Copy, PartialEq, Eq)]
enum ShelfStage {
    Idle,
    Saving,
    Shelving,
    Reverting,
    Unshelving,
    DeletingShelf,
}

#[derive(Clone, Default)]
struct ShelfInfo {
    change: u32,
    user: String,
    client: String,
    description: String,
    /// Best-known file list. The core reports shelved files while the shelf is
    /// created; later `changes -s shelved` replies only identify the shelf.
    files: Vec<String>,
}

#[derive(Clone, Default)]
struct ShelveDialog {
    target: u32,
    included: BTreeSet<String>,
    revert_after: bool,
    overwrite: bool,
    completed: bool,
    error: Option<String>,
}

#[derive(Clone, Default)]
struct UnshelveDialog {
    source: u32,
    target: u32,
    included: BTreeSet<String>,
    delete_after: bool,
    completed: bool,
    error: Option<String>,
}

#[derive(Clone)]
struct DeleteShelfConfirm {
    change: u32,
    error: Option<String>,
}

#[derive(Default)]
struct SubmitValidation {
    blockers: Vec<String>,
    warnings: Vec<String>,
    notes: Vec<String>,
    included: usize,
    total: usize,
    sync_known: usize,
    sync_stale: usize,
    sync_unknown: usize,
}

#[derive(Clone, Default)]
struct WorkspaceEntry {
    name: String,
    accessed: String,
    owner: String,
    host: String,
    root: String,
}

/// One line of a client view. The depot side is stored without the leading
/// `-`; `exclude` renders it back as `-//depot/... //client/...`.
#[derive(Clone, Default, PartialEq)]
struct ClientViewLine {
    depot: String,
    client: String,
    exclude: bool,
}

/// Editable copy of a client spec. `raw` keeps the server's complete text so
/// structured edits can rewrite only the fields the form understands and leave
/// every unknown field (Backup, ChangeView, LimitView, comments) untouched.
#[derive(Clone, Default)]
struct ClientSpecForm {
    raw: String,
    client: String,
    owner: String,
    host: String,
    root: String,
    alt_roots: String,
    options: String,
    submit_options: String,
    line_end: String,
    stream: String,
    stream_at_change: String,
    server_id: String,
    type_field: String,
    description: String,
    view: Vec<ClientViewLine>,
    errors: Vec<String>,
    notice: Option<String>,
    test_path: String,
    /// Resolved client (and local) path, or the reason it did not map.
    test_result: Option<(bool, String)>,
}

#[derive(Clone)]
struct WorkspaceEditor {
    form: ClientSpecForm,
    /// Server text as loaded, used to save it byte-for-byte when the structured
    /// fields were not edited.
    original_raw: String,
    /// Name used by `user-client` for load/save. Empty for a new workspace.
    editing_name: String,
    is_new: bool,
    switch_after: bool,
    loading: bool,
    saving: bool,
    load_error: Option<String>,
    /// Stream workspaces get their view from the server; a custom view needs
    /// an explicit confirmation before it is replaced.
    confirm_stream_save: bool,
    advanced: bool,
}

#[derive(Clone, Copy)]
struct WorkspaceSections {
    details: bool,
    mapping: bool,
    options: bool,
    advanced: bool,
}

impl Default for WorkspaceSections {
    fn default() -> Self {
        Self {
            details: true,
            mapping: true,
            options: false,
            advanced: false,
        }
    }
}

#[derive(Clone, Default)]
struct StreamEntry {
    name: String,
    root: String,
    parent: String,
    kind: String,
    description: String,
}

// ---------------------------------------------------------------------------
// Integrated diff viewer model (P0-4)
// ---------------------------------------------------------------------------

/// One side of a revision pair. `Workspace` is the local file; the other
/// variants resolve to a numeric depot revision. The client supports
/// workspace-vs-head through `user-diff` and arbitrary revision pairs through
/// `user-diff2`; combinations the core cannot express are disabled in the UI.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum DiffSide {
    Workspace,
    Have,
    Head,
    Previous,
    Selected,
}

impl DiffSide {
    const ALL: [DiffSide; 5] = [
        DiffSide::Head,
        DiffSide::Have,
        DiffSide::Previous,
        DiffSide::Selected,
        DiffSide::Workspace,
    ];

    fn label(self) -> &'static str {
        match self {
            DiffSide::Workspace => "Workspace",
            DiffSide::Have => "Have Revision",
            DiffSide::Head => "Head Revision",
            DiffSide::Previous => "Previous Revision",
            DiffSide::Selected => "Selected Revision",
        }
    }
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum DiffWhitespace {
    ShowAll,
    IgnoreLineEndings,
    IgnoreWhitespaceChanges,
    IgnoreWhitespace,
}

impl DiffWhitespace {
    const ALL: [DiffWhitespace; 4] = [
        DiffWhitespace::ShowAll,
        DiffWhitespace::IgnoreLineEndings,
        DiffWhitespace::IgnoreWhitespaceChanges,
        DiffWhitespace::IgnoreWhitespace,
    ];

    fn label(self) -> &'static str {
        match self {
            DiffWhitespace::ShowAll => "Show all differences",
            DiffWhitespace::IgnoreLineEndings => "Ignore Line Endings",
            DiffWhitespace::IgnoreWhitespaceChanges => "Ignore Whitespace Changes",
            DiffWhitespace::IgnoreWhitespace => "Ignore Whitespace",
        }
    }

    fn key(self) -> &'static str {
        match self {
            DiffWhitespace::ShowAll => "show_all",
            DiffWhitespace::IgnoreLineEndings => "ignore_line_endings",
            DiffWhitespace::IgnoreWhitespaceChanges => "ignore_whitespace_changes",
            DiffWhitespace::IgnoreWhitespace => "ignore_whitespace",
        }
    }

    fn from_key(value: &str) -> Option<Self> {
        match value.trim().to_ascii_lowercase().as_str() {
            "show_all" | "all" => Some(DiffWhitespace::ShowAll),
            "ignore_line_endings" | "line_endings" => {
                Some(DiffWhitespace::IgnoreLineEndings)
            }
            "ignore_whitespace_changes" | "whitespace_changes" => {
                Some(DiffWhitespace::IgnoreWhitespaceChanges)
            }
            "ignore_whitespace" | "whitespace" => {
                Some(DiffWhitespace::IgnoreWhitespace)
            }
            _ => None,
        }
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum DiffLineKind {
    Context,
    Add,
    Remove,
    Hunk,
}

#[derive(Clone)]
struct DiffRow {
    kind: DiffLineKind,
    left_no: Option<u32>,
    right_no: Option<u32>,
    text: String,
}

#[derive(Clone)]
struct DiffChunk {
    /// Row index of the `@@`/`NcM` header (or the first changed row when the
    /// server output has no hunk header).
    start: usize,
    label: String,
    added: usize,
    removed: usize,
}

#[derive(Clone, Default)]
struct DiffParse {
    rows: Vec<DiffRow>,
    binary: bool,
    truncated: bool,
    note: Option<String>,
}

#[derive(Clone, Default)]
struct DiffTarget {
    depot: String,
    head: Option<u32>,
    have: Option<u32>,
    selected: Option<u32>,
}

struct DiffCommand {
    func: &'static str,
    args: Vec<String>,
}

struct DiffWindow {
    open: bool,
    loading: bool,
    error: Option<String>,
    capture: String,
    capture_truncated: bool,

    depot: String,
    left: DiffSide,
    right: DiffSide,
    head: Option<u32>,
    have: Option<u32>,
    selected: Option<u32>,

    raw_rows: Vec<DiffRow>,
    rows: Vec<DiffRow>,
    chunks: Vec<DiffChunk>,
    added: usize,
    removed: usize,
    binary: bool,
    truncated: bool,
    note: Option<String>,

    combined: bool,
    whitespace: DiffWhitespace,
    split: f32,
    chunk: usize,
    jump: String,
    scroll_to: Option<usize>,
    show_chunks: bool,
    geometry: Option<Rect>,
    pending_reload: bool,
}

impl Default for DiffWindow {
    fn default() -> Self {
        Self {
            open: false,
            loading: false,
            error: None,
            capture: String::new(),
            capture_truncated: false,
            depot: String::new(),
            left: DiffSide::Head,
            right: DiffSide::Workspace,
            head: None,
            have: None,
            selected: None,
            raw_rows: Vec::new(),
            rows: Vec::new(),
            chunks: Vec::new(),
            added: 0,
            removed: 0,
            binary: false,
            truncated: false,
            note: None,
            combined: true,
            whitespace: DiffWhitespace::ShowAll,
            split: 0.5,
            chunk: 0,
            jump: String::new(),
            scroll_to: None,
            show_chunks: true,
            geometry: None,
            pending_reload: false,
        }
    }
}

// ---------------------------------------------------------------------------
// Resolve workflow model (P0-6)
// ---------------------------------------------------------------------------

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum ResolvePage {
    Auto,
    Interactive,
}

impl ResolvePage {
    fn label(self) -> &'static str {
        match self {
            ResolvePage::Auto => "Auto Resolve",
            ResolvePage::Interactive => "Interactive",
        }
    }

    fn key(self) -> &'static str {
        match self {
            ResolvePage::Auto => "auto",
            ResolvePage::Interactive => "interactive",
        }
    }

    fn from_key(value: &str) -> Option<Self> {
        match value.trim().to_ascii_lowercase().as_str() {
            "auto" | "automatic" => Some(ResolvePage::Auto),
            "interactive" => Some(ResolvePage::Interactive),
            _ => None,
        }
    }
}

/// Auto-resolve strategies exposed by the reference dialog. The flags map to
/// the classic `p4 resolve` options; a core that does not implement them still
/// receives the command so the UI and log record the requested action.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum ResolveStrategy {
    Safe,
    AcceptYours,
    AcceptTheirs,
    Merge,
}

impl ResolveStrategy {
    const ALL: [ResolveStrategy; 4] = [
        ResolveStrategy::Safe,
        ResolveStrategy::AcceptYours,
        ResolveStrategy::AcceptTheirs,
        ResolveStrategy::Merge,
    ];

    fn label(self) -> &'static str {
        match self {
            ResolveStrategy::Safe => "Safe resolve (auto-accept safe merges)",
            ResolveStrategy::AcceptYours => "Accept yours (target/workspace)",
            ResolveStrategy::AcceptTheirs => "Accept theirs (source revision)",
            ResolveStrategy::Merge => "Merge (accept auto-merged result)",
        }
    }

    fn short(self) -> &'static str {
        match self {
            ResolveStrategy::Safe => "safe",
            ResolveStrategy::AcceptYours => "yours",
            ResolveStrategy::AcceptTheirs => "theirs",
            ResolveStrategy::Merge => "merge",
        }
    }

    fn flag(self) -> &'static str {
        match self {
            ResolveStrategy::Safe => "-as",
            ResolveStrategy::AcceptYours => "-ay",
            ResolveStrategy::AcceptTheirs => "-at",
            ResolveStrategy::Merge => "-am",
        }
    }

    fn key(self) -> &'static str {
        self.short()
    }

    fn from_key(value: &str) -> Option<Self> {
        match value.trim().to_ascii_lowercase().as_str() {
            "safe" | "-as" => Some(ResolveStrategy::Safe),
            "yours" | "target" | "-ay" => Some(ResolveStrategy::AcceptYours),
            "theirs" | "source" | "-at" => Some(ResolveStrategy::AcceptTheirs),
            "merge" | "merged" | "-am" => Some(ResolveStrategy::Merge),
            _ => None,
        }
    }
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum ResolveAccept {
    Source,
    Target,
    Merged,
}

impl ResolveAccept {
    fn label(self) -> &'static str {
        match self {
            ResolveAccept::Source => "Source",
            ResolveAccept::Target => "Target",
            ResolveAccept::Merged => "Merged",
        }
    }

    fn flag(self) -> &'static str {
        match self {
            // `yours` is the workspace/target, `theirs` is the source side.
            ResolveAccept::Source => "-at",
            ResolveAccept::Target => "-ay",
            ResolveAccept::Merged => "-am",
        }
    }
}

#[derive(Clone, Default)]
struct ResolveRecord {
    depot: String,
    /// Resolve action or reason text reported by the preview.
    action: String,
    /// From-file reported by the preview, when the core provides one.
    source: String,
    reason: String,
    /// True when the core returned no record and this row was inferred from
    /// the pending changelist (a clearly labelled fallback).
    synthetic: bool,
    selected: bool,
    resolved: bool,
    resolved_by: String,
    result: Option<String>,
    local: String,

    merged: String,
    merged_dirty: bool,
    merged_loaded: bool,
    merged_binary: bool,
    merged_note: Option<String>,

    source_content: Option<String>,

    diff_loading: bool,
    diff_error: Option<String>,
    diff_note: Option<String>,
    diff_raw: Vec<DiffRow>,
    diff_rows: Vec<DiffRow>,
    diff_chunks: Vec<DiffChunk>,
    diff_added: usize,
    diff_removed: usize,
    diff_binary: bool,
    diff_truncated: bool,
    diff_chunk: usize,
    diff_scroll: Option<usize>,
}

#[derive(Clone)]
enum ResolveConfirmAction {
    Auto,
    Accept { depot: String, side: ResolveAccept },
    Close,
}

#[derive(Clone)]
struct ResolveConfirm {
    title: String,
    message: String,
    warning: Option<String>,
    action: ResolveConfirmAction,
}

#[derive(Clone)]
struct ResolveWindow {
    open: bool,
    page: ResolvePage,
    strategy: ResolveStrategy,
    save_default: bool,
    records: Vec<ResolveRecord>,
    /// Files resolved in this session. Used by Re-resolve… and the resolved
    /// list; the current client core does not persist resolve records.
    resolved: Vec<ResolveRecord>,
    selected: Option<usize>,

    previewing: bool,
    preview_is_resolved: bool,
    preview_note: Option<String>,
    core_unsupported: bool,
    error: Option<String>,

    requested_paths: Vec<String>,
    capture: String,
    capture_truncated: bool,
    diff_capture: String,
    diff_capture_truncated: bool,
    diff_target: Option<String>,
    source_capture: String,
    source_oversize: bool,
    source_target: Option<String>,

    applying: bool,
    apply_paths: Vec<String>,
    apply_strategy: Option<ResolveStrategy>,
    apply_accept: Option<(String, ResolveAccept)>,
    pending_accept: Option<(String, ResolveAccept)>,

    confirm: Option<ResolveConfirm>,
    split: f32,
    diff_split: f32,
    diff_combined: bool,
    diff_whitespace: DiffWhitespace,
    geometry: Option<Rect>,
}

impl Default for ResolveWindow {
    fn default() -> Self {
        Self {
            open: false,
            page: ResolvePage::Auto,
            strategy: ResolveStrategy::Safe,
            save_default: false,
            records: Vec::new(),
            resolved: Vec::new(),
            selected: None,
            previewing: false,
            preview_is_resolved: false,
            preview_note: None,
            core_unsupported: false,
            error: None,
            requested_paths: Vec::new(),
            capture: String::new(),
            capture_truncated: false,
            diff_capture: String::new(),
            diff_capture_truncated: false,
            diff_target: None,
            source_capture: String::new(),
            source_oversize: false,
            source_target: None,
            applying: false,
            apply_paths: Vec::new(),
            apply_strategy: None,
            apply_accept: None,
            pending_accept: None,
            confirm: None,
            split: 0.30,
            diff_split: 0.5,
            diff_combined: true,
            diff_whitespace: DiffWhitespace::ShowAll,
            geometry: None,
        }
    }
}

fn resolve_has_unsaved(window: &ResolveWindow) -> bool {
    window.records.iter().any(|record| record.merged_dirty)
}

/// Parse one `resolve -n` / `resolved` record. The server implementations in
/// this tree are stubs, but a compatible core prints lines beginning with the
/// depot path, so this parser keeps the UI ready without fabricating records.
fn resolve_candidate_action(action: &str) -> bool {
    let action = action.to_ascii_lowercase();
    action.contains("branch")
        || action.contains("integrate")
        || action.contains("merge")
        || action.contains("resolve")
        || action.contains("move/add")
        || action.contains("move/delete")
}

fn parse_resolve_record_line(line: &str) -> Option<ResolveRecord> {
    let raw = line.trim();
    let lower = raw.to_ascii_lowercase();
    if raw.is_empty()
        || !raw.starts_with("//")
        || lower.contains("no file(s) to resolve")
        || lower.contains("no file(s) resolved")
    {
        return None;
    }
    let token = raw.split_whitespace().next()?;
    let depot = token.split('#').next()?.to_string();
    if depot.is_empty() {
        return None;
    }
    let rest = raw[token.len()..].trim();
    let source = rest
        .split_whitespace()
        .find(|part| part.starts_with("//"))
        .unwrap_or("")
        .to_string();
    let rest_lower = rest.to_ascii_lowercase();
    let action = if rest_lower.contains("merging") || rest_lower.contains("merge") {
        "merge"
    } else if rest_lower.contains("branch") {
        "branch"
    } else if rest_lower.contains("integrat") {
        "integrate"
    } else if rest_lower.contains("yours") {
        "yours"
    } else if rest_lower.contains("theirs") {
        "theirs"
    } else if rest_lower.contains("resolve") {
        "resolve"
    } else {
        ""
    };
    Some(ResolveRecord {
        depot,
        action: action.to_string(),
        source,
        reason: rest.to_string(),
        selected: true,
        ..ResolveRecord::default()
    })
}

fn parse_resolve_result_line(line: &str) -> Option<(String, String)> {
    let raw = line.trim();
    if !raw.starts_with("//") {
        return None;
    }
    let depot = raw
        .split_whitespace()
        .next()?
        .split('#')
        .next()?
        .to_string();
    if depot.is_empty() {
        return None;
    }
    Some((depot, raw.to_string()))
}

fn settings_path() -> std::path::PathBuf {
    if let Ok(path) = std::env::var("FORCECRAFT_GUI_SETTINGS") {
        return std::path::PathBuf::from(path);
    }
    let home = std::env::var("HOME")
        .or_else(|_| std::env::var("USERPROFILE"))
        .unwrap_or_else(|_| ".".to_string());
    std::path::PathBuf::from(home).join(".forcecraft_gui.conf")
}

fn load_settings() -> std::collections::HashMap<String, String> {
    let mut values = std::collections::HashMap::new();
    if let Ok(text) = std::fs::read_to_string(settings_path()) {
        for line in text.lines() {
            let line = line.trim();
            if line.is_empty() || line.starts_with('#') {
                continue;
            }
            if let Some((key, value)) = line.split_once('=') {
                values.insert(key.trim().to_string(), value.trim().to_string());
            }
        }
    }
    values
}

fn save_settings(values: &std::collections::HashMap<String, String>) -> Result<(), String> {
    let path = settings_path();
    let mut text = String::from("# ForceCraft GUI settings\n");
    let mut keys: Vec<&String> = values.keys().collect();
    keys.sort();
    for key in keys {
        let value = &values[key];
        if !value.contains(['\n', '\r']) {
            text.push_str(&format!("{key}={value}\n"));
        }
    }
    std::fs::write(&path, text).map_err(|e| format!("write {}: {e}", path.display()))?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let _ = std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o600));
    }
    Ok(())
}

// ---------------------------------------------------------------------------
// UI-state encoding (P0-1)
//
// The settings file stays a flat `key=value` map. UI state is additive and
// versioned through `ui.version`; every value is a small self-describing
// string so a missing/malformed value falls back to the built-in default:
//
//   ui.tabs=files,pending,history          open tabs, in display order
//   ui.current_tab=pending                 stable tab key, validated on load
//   ui.window_w=2560 / ui.window_h=1391    best-effort inner window size
//   ui.left_width=789 / ui.bottom_height=273
//   ui.view.<tab>.columns=<name>:<width>:<visible>;...  column order/width/visibility
//   ui.view.historyfile.columns=...        History's per-file column set
//   ui.view.<tab>.cols=343.0,100.0,...     legacy positional widths (load-only)
//   ui.view.historyfile.cols=...           legacy History per-file widths
//   ui.view.<tab>.sort=<column-name>:1     sort column id + ascending flag
//   ui.view.historyfile.sort=...           History per-file sort
//   ui.view.<tab>.details=1                details pane expanded
//   ui.view.<tab>.filter=1;0;1;1;0:0:foo   expanded;flags;ws;ctx;rows
//   ui.diff.x=220 / ui.diff.y=120 / ui.diff.w=1120 / ui.diff.h=720
//   ui.diff.split=0.500 / ui.diff.combined=1 / ui.diff.whitespace=show_all
//   ui.diff.chunks=1                     integrated diff window geometry/mode
//   ui.shelve.x/y/w/h, ui.unshelve.x/y/w/h  shelve/unshelve window geometry
//   ui.shelve.revert_after=1             revert files after a successful shelve
//   ui.unshelve.delete_after=1           delete the shelf after unshelving
//   ui.resolve.x/y/w/h                   resolve window geometry
//   ui.resolve.split=0.300               record-list/detail splitter
//   ui.resolve.diff_split=0.500          embedded diff splitter (side-by-side)
//   ui.resolve.page=auto|interactive     active resolve page
//   ui.resolve.combined=1                embedded diff combined mode
//   ui.resolve.whitespace=show_all       embedded diff whitespace mode
//   ui.resolve.pref=safe|yours|theirs|merge  saved auto-resolve default
//   ui.resolve.save_default=1            remember the auto-resolve strategy
//   ui.workspace.x/y/w/h                 structured workspace editor geometry
//   ui.workspace.details/mapping/options expanded sections
//   ui.workspace.advanced=1              raw-spec section expanded
//   ui.rename.x/y/w/h                    rename/move dialog geometry
//   ui.filetype.x/y/w/h                  change-filetype dialog geometry
//   ui.properties.x/y/w/h                read-only properties dialog geometry
//   ui.refresh.interval=60               active-view auto-refresh seconds (0=off)
//   ui.error.x/y/w/h                     error-window geometry
//
// Column entries are stored in display order, so the sequence supplies the
// order and an explicit `:<order>` field is unnecessary. Names are the stable
// `Column::id` values; unknown saved names are dropped and newly added schema
// columns are appended with their defaults. The old `.cols` key and the old
// numeric `.sort` form are still read and migrated on the next save. Filter
// rows use `field:op:value` separated by `|`; values escape `\`, `|` and
// newlines. Unknown keys are preserved by `save_settings`' load-merge-write
// flow. The details pane is a fixed-height expand/collapse, not a splitter, so
// its height is not a separate value.
// ---------------------------------------------------------------------------

// The name-based column encoding is additive and every older key is still
// read, so the schema version does not change. A future incompatible encoding
// must bump this so `restore_ui_state` falls back to defaults instead.
const UI_VERSION: &str = "1";
const DEFAULT_WINDOW_SIZE: (f32, f32) = (2560.0, 1391.0);

fn parse_f32_list(text: &str) -> Option<Vec<f32>> {
    let mut values = Vec::new();
    for part in text.split(',') {
        let part = part.trim();
        if part.is_empty() {
            continue;
        }
        let value: f32 = part.parse().ok()?;
        if !value.is_finite() {
            return None;
        }
        // Match the UI's minimum column width and reject runaway values.
        values.push(value.clamp(50.0, 10000.0));
    }
    Some(values)
}

fn parse_bool(text: &str) -> Option<bool> {
    match text.trim().to_ascii_lowercase().as_str() {
        "1" | "true" | "yes" => Some(true),
        "0" | "false" | "no" => Some(false),
        _ => None,
    }
}

/// Read one optional numeric UI setting and clamp it to the range the widget
/// enforces. Missing, non-finite and unparseable values are indistinguishable
/// to the caller, which supplies the built-in default.
fn parse_setting_f32(
    settings: &std::collections::HashMap<String, String>,
    key: &str,
    min: f32,
    max: f32,
) -> Option<f32> {
    settings
        .get(key)
        .and_then(|value| value.parse::<f32>().ok())
        .filter(|value| value.is_finite())
        .map(|value| value.clamp(min, max))
}

#[derive(Clone, PartialEq, Eq, Debug)]
enum SortKey {
    /// Legacy `ui.view.<tab>.sort=<index>:<asc>` value.
    Index(usize),
    /// Current form: the stable `Column::id` name.
    Name(String),
}

fn parse_sort_state(text: &str) -> Option<(SortKey, bool)> {
    // Use the last separator: column ids never contain ':', but being lenient
    // here keeps an accidentally quoted title from breaking the flag.
    let (column, ascending) = text.rsplit_once(':')?;
    let column = column.trim();
    let ascending = parse_bool(ascending)?;
    if let Ok(index) = column.parse::<usize>() {
        Some((SortKey::Index(index), ascending))
    } else if column.is_empty() {
        None
    } else {
        Some((SortKey::Name(column.to_string()), ascending))
    }
}

fn resolve_sort_key(key: &SortKey, columns: &[Column]) -> Option<usize> {
    match key {
        SortKey::Index(index) => (*index < columns.len()).then_some(*index),
        SortKey::Name(name) => columns
            .iter()
            .position(|column| column.id == name.as_str())
            // Tolerate a save written with a display title by mistake.
            .or_else(|| columns.iter().position(|column| column.title == name.as_str())),
    }
}

fn default_column_state(columns: &[Column]) -> Vec<ColumnState> {
    columns
        .iter()
        .map(|column| ColumnState {
            id: column.id.to_string(),
            width: column.width,
            visible: column.default_visible,
        })
        .collect()
}

/// Parses `<name>:<width>:<visible>[;...]`. Bad entries are skipped; a value
/// that parses to nothing is treated as "no saved state" and reconciled to the
/// schema defaults by the caller.
fn parse_column_state(text: &str) -> Option<Vec<ColumnState>> {
    let mut state = Vec::new();
    for entry in text.split(';') {
        let entry = entry.trim();
        if entry.is_empty() {
            continue;
        }
        let mut fields = entry.split(':');
        let Some(id) = fields.next().map(|id| id.trim()) else {
            continue;
        };
        let Some(width) = fields
            .next()
            .and_then(|width| width.trim().parse::<f32>().ok())
        else {
            continue;
        };
        let Some(visible) = fields.next().and_then(parse_bool) else {
            continue;
        };
        if id.is_empty() || !width.is_finite() {
            continue;
        }
        state.push(ColumnState {
            id: id.to_string(),
            width: width.clamp(50.0, 10000.0),
            visible,
        });
    }
    Some(state)
}

/// Reconciles a saved column list against the current schema by name: unknown
/// names are dropped, missing schema columns are appended at their default
/// position/width/visibility, and at least one column stays visible.
fn reconcile_column_state(
    columns: &[Column],
    saved: Option<Vec<ColumnState>>,
) -> Vec<ColumnState> {
    let mut state: Vec<ColumnState> = Vec::with_capacity(columns.len());
    if let Some(saved) = saved {
        for entry in saved {
            if state.iter().any(|existing| existing.id == entry.id) {
                continue;
            }
            let Some(column) = columns.iter().find(|column| entry.id == column.id) else {
                continue;
            };
            let width = if entry.width.is_finite() {
                entry.width.clamp(50.0, 10000.0)
            } else {
                column.width
            };
            state.push(ColumnState {
                id: column.id.to_string(),
                width,
                visible: entry.visible,
            });
        }
    }
    for column in columns {
        if state.iter().any(|entry| entry.id == column.id) {
            continue;
        }
        state.push(ColumnState {
            id: column.id.to_string(),
            width: column.width,
            visible: column.default_visible,
        });
    }
    if !state.is_empty() && !state.iter().any(|entry| entry.visible) {
        state[0].visible = true;
    }
    state
}

fn format_column_state(state: &[ColumnState]) -> String {
    state
        .iter()
        .map(|entry| {
            let width = if entry.width.is_finite() {
                entry.width.clamp(50.0, 10000.0)
            } else {
                50.0
            };
            format!("{}:{:.1}:{}", entry.id, width, entry.visible as u8)
        })
        .collect::<Vec<_>>()
        .join(";")
}

fn format_sort_state(columns: &[Column], column: usize, ascending: bool) -> String {
    // Keep the old numeric form only for a view with no columns (nothing can
    // resolve it meaningfully, but the value remains parseable).
    let name = columns
        .get(column)
        .map(|column| column.id)
        .unwrap_or("0");
    format!("{}:{}", name, ascending as u8)
}

fn load_column_state(
    settings: &std::collections::HashMap<String, String>,
    prefix: &str,
    columns: &[Column],
) -> Vec<ColumnState> {
    if let Some(raw) = settings.get(&format!("{prefix}.columns")) {
        return reconcile_column_state(columns, parse_column_state(raw));
    }
    // Migration from the positional width list. The legacy schema is a prefix
    // of the current one (new columns are appended), so apply as many saved
    // widths as still line up and leave any appended columns at their defaults.
    let mut state = default_column_state(columns);
    if let Some(widths) = settings
        .get(&format!("{prefix}.cols"))
        .and_then(|raw| parse_f32_list(raw))
    {
        for (entry, width) in state.iter_mut().zip(widths) {
            entry.width = width;
        }
    }
    state
}

/// Reads the saved inner window size only for a recognised schema version.
/// Wayland compositors may ignore the requested size; this is best effort.
fn saved_window_size(settings: &std::collections::HashMap<String, String>) -> (f32, f32) {
    if settings.get("ui.version").map(String::as_str) != Some(UI_VERSION) {
        return DEFAULT_WINDOW_SIZE;
    }
    let width = settings
        .get("ui.window_w")
        .and_then(|value| value.parse::<f32>().ok())
        .filter(|value| value.is_finite())
        .unwrap_or(DEFAULT_WINDOW_SIZE.0)
        .clamp(1000.0, 10000.0);
    let height = settings
        .get("ui.window_h")
        .and_then(|value| value.parse::<f32>().ok())
        .filter(|value| value.is_finite())
        .unwrap_or(DEFAULT_WINDOW_SIZE.1)
        .clamp(700.0, 10000.0);
    (width, height)
}

fn icon_image(name: &str, size: f32) -> egui::Image<'static> {
    let (uri, bytes) = match name {
        "activity" => ("activity.svg", &include_bytes!("../../assets/icons/activity.svg")[..]),
        "add" => ("add.svg", &include_bytes!("../../assets/icons/add.svg")[..]),
        "bookmark" => ("bookmark.svg", &include_bytes!("../../assets/icons/bookmark.svg")[..]),
        "branch" => ("branch.svg", &include_bytes!("../../assets/icons/branch.svg")[..]),
        "cancel" => ("cancel.svg", &include_bytes!("../../assets/icons/cancel.svg")[..]),
        "change" => ("change.svg", &include_bytes!("../../assets/icons/change.svg")[..]),
        "changeset" => ("changeset.svg", &include_bytes!("../../assets/icons/changeset.svg")[..]),
        "checkout" => ("checkout.svg", &include_bytes!("../../assets/icons/checkout.svg")[..]),
        "chevron_down" => ("chevron_down.svg", &include_bytes!("../../assets/icons/chevron_down.svg")[..]),
        "chevron_up" => ("chevron_up.svg", &include_bytes!("../../assets/icons/chevron_up.svg")[..]),
        "clear" => ("clear.svg", &include_bytes!("../../assets/icons/clear.svg")[..]),
        "connection" => ("connection.svg", &include_bytes!("../../assets/icons/connection.svg")[..]),
        "copy" => ("copy.svg", &include_bytes!("../../assets/icons/copy.svg")[..]),
        "dashboard" => ("dashboard.svg", &include_bytes!("../../assets/icons/dashboard.svg")[..]),
        "delete" => ("delete.svg", &include_bytes!("../../assets/icons/delete.svg")[..]),
        "depot" => ("depot.svg", &include_bytes!("../../assets/icons/depot.svg")[..]),
        "depot_db" => ("depot_db.svg", &include_bytes!("../../assets/icons/depot_db.svg")[..]),
        "depot_tab" => ("depot_tab.svg", &include_bytes!("../../assets/icons/depot_tab.svg")[..]),
        "describe" => ("describe.svg", &include_bytes!("../../assets/icons/describe.svg")[..]),
        "diff" => ("diff.svg", &include_bytes!("../../assets/icons/diff.svg")[..]),
        "edit" => ("edit.svg", &include_bytes!("../../assets/icons/edit.svg")[..]),
        "file" => ("file.svg", &include_bytes!("../../assets/icons/file.svg")[..]),
        "file_json" => ("file_json.svg", &include_bytes!("../../assets/icons/file_json.svg")[..]),
        "file_python" => ("file_python.svg", &include_bytes!("../../assets/icons/file_python.svg")[..]),
        "file_text" => ("file_text.svg", &include_bytes!("../../assets/icons/file_text.svg")[..]),
        "files" => ("files.svg", &include_bytes!("../../assets/icons/files.svg")[..]),
        "filter" => ("filter.svg", &include_bytes!("../../assets/icons/filter.svg")[..]),
        "filter_apply" => ("filter_apply.svg", &include_bytes!("../../assets/icons/filter_apply.svg")[..]),
        "filter_clear" => ("filter_clear.svg", &include_bytes!("../../assets/icons/filter_clear.svg")[..]),
        "filter_funnel" => ("filter_funnel.svg", &include_bytes!("../../assets/icons/filter_funnel.svg")[..]),
        "filter_refresh" => ("filter_refresh.svg", &include_bytes!("../../assets/icons/filter_refresh.svg")[..]),
        "folder" => ("folder.svg", &include_bytes!("../../assets/icons/folder.svg")[..]),
        "folder_open" => ("folder_open.svg", &include_bytes!("../../assets/icons/folder_open.svg")[..]),
        "get_latest" => ("get_latest.svg", &include_bytes!("../../assets/icons/get_latest.svg")[..]),
        "help" => ("help.svg", &include_bytes!("../../assets/icons/help.svg")[..]),
        "history" => ("history.svg", &include_bytes!("../../assets/icons/history.svg")[..]),
        "job" => ("job.svg", &include_bytes!("../../assets/icons/job.svg")[..]),
        "label" => ("label.svg", &include_bytes!("../../assets/icons/label.svg")[..]),
        "log" => ("log.svg", &include_bytes!("../../assets/icons/log.svg")[..]),
        "logo" => (
            "forcecraft-mark.svg",
            &include_bytes!("../../assets/logo/forcecraft-mark.svg")[..],
        ),
        "login" => ("login.svg", &include_bytes!("../../assets/icons/login.svg")[..]),
        "logout" => ("logout.svg", &include_bytes!("../../assets/icons/logout.svg")[..]),
        "markdown" => ("markdown.svg", &include_bytes!("../../assets/icons/markdown.svg")[..]),
        "pending" => ("pending.svg", &include_bytes!("../../assets/icons/pending.svg")[..]),
        "print" => ("print.svg", &include_bytes!("../../assets/icons/print.svg")[..]),
        "refresh" => ("refresh.svg", &include_bytes!("../../assets/icons/refresh.svg")[..]),
        "revert" => ("revert.svg", &include_bytes!("../../assets/icons/revert.svg")[..]),
        "revgraph" => ("revgraph.svg", &include_bytes!("../../assets/icons/revgraph.svg")[..]),
        "revmark" => ("revmark.svg", &include_bytes!("../../assets/icons/revmark.svg")[..]),
        "save" => ("save.svg", &include_bytes!("../../assets/icons/save.svg")[..]),
        "search" => ("search.svg", &include_bytes!("../../assets/icons/search.svg")[..]),
        "settings" => ("settings.svg", &include_bytes!("../../assets/icons/settings.svg")[..]),
        "sort" => ("sort.svg", &include_bytes!("../../assets/icons/sort.svg")[..]),
        "stream" => ("stream.svg", &include_bytes!("../../assets/icons/stream.svg")[..]),
        "streamgraph" => ("streamgraph.svg", &include_bytes!("../../assets/icons/streamgraph.svg")[..]),
        "streams" => ("streams.svg", &include_bytes!("../../assets/icons/streams.svg")[..]),
        "submit" => ("submit.svg", &include_bytes!("../../assets/icons/submit.svg")[..]),
        "submitted" => ("submitted.svg", &include_bytes!("../../assets/icons/submitted.svg")[..]),
        "sync" => ("sync.svg", &include_bytes!("../../assets/icons/sync.svg")[..]),
        "status_add" => ("status_add.svg", &include_bytes!("../../assets/icons/status_add.svg")[..]),
        "status_checked_out" => ("status_checked_out.svg", &include_bytes!("../../assets/icons/status_checked_out.svg")[..]),
        "status_current" => ("status_current.svg", &include_bytes!("../../assets/icons/status_current.svg")[..]),
        "status_delete" => ("status_delete.svg", &include_bytes!("../../assets/icons/status_delete.svg")[..]),
        "status_not_latest" => ("status_not_latest.svg", &include_bytes!("../../assets/icons/status_not_latest.svg")[..]),
        "tearoff" => ("tearoff.svg", &include_bytes!("../../assets/icons/tearoff.svg")[..]),
        "timelapse" => ("timelapse.svg", &include_bytes!("../../assets/icons/timelapse.svg")[..]),
        "trust" => ("trust.svg", &include_bytes!("../../assets/icons/trust.svg")[..]),
        "update" => ("update.svg", &include_bytes!("../../assets/icons/update.svg")[..]),
        "view_list" => ("view_list.svg", &include_bytes!("../../assets/icons/view_list.svg")[..]),
        "view_tree" => ("view_tree.svg", &include_bytes!("../../assets/icons/view_tree.svg")[..]),
        "workspace" => ("workspace.svg", &include_bytes!("../../assets/icons/workspace.svg")[..]),
        "workspace_root" => ("workspace_root.svg", &include_bytes!("../../assets/icons/workspace_root.svg")[..]),
        "workspace_tab" => ("workspace_tab.svg", &include_bytes!("../../assets/icons/workspace_tab.svg")[..]),
        "workspaces" => ("workspaces.svg", &include_bytes!("../../assets/icons/workspaces.svg")[..]),
        _ => ("file.svg", &include_bytes!("../../assets/icons/file.svg")[..]),
    };
    egui::Image::from_bytes(format!("bytes://{uri}"), bytes)
        .fit_to_exact_size(egui::vec2(size, size))
}

fn banner_image(width: f32) -> egui::Image<'static> {
    let height = width * 480.0 / 1600.0;
    egui::Image::from_bytes(
        "bytes://forcecraft-banner.png",
        &include_bytes!("../../assets/logo/forcecraft-banner.png")[..],
    )
    .fit_to_exact_size(egui::vec2(width, height))
}

fn paint_status_overlay(
    ui: &egui::Ui,
    icon_center: Pos2,
    status: Option<FileStatus>,
    stale: bool,
) {
    if let Some(status) = status {
        if let Some(overlay) = overlay_icon(status) {
            let offset = match status {
                FileStatus::CheckedOut | FileStatus::MarkedAdd => Vec2::new(6.0, -6.0),
                _ => Vec2::new(6.0, 6.0),
            };
            icon_image(overlay, 18.0).paint_at(
                ui,
                Rect::from_center_size(icon_center + offset, Vec2::splat(18.0)),
            );
        }
    }
    if stale {
        icon_image("status_not_latest", 18.0).paint_at(
            ui,
            Rect::from_center_size(icon_center + Vec2::new(6.0, 6.0), Vec2::splat(18.0)),
        );
    }
}

fn trust_server(cfg: &Config) -> Result<String, String> {
    if !cfg.addr.tls {
        return Err("the server is not using TLS".to_string());
    }
    let link = net::connect(&cfg.addr, net::TrustPolicy::AcceptAny)?;
    let cert = link
        .cert
        .ok_or_else(|| "server did not present a certificate".to_string())?;
    let fingerprint = net::fingerprint(&cert);
    let mut store = net::TrustStore::load_from(&cfg.trust);
    store.set(&cfg.addr.key(), &fingerprint);
    Ok(format!("Pinned {} for {}", fingerprint, cfg.addr.key()))
}

fn parse_file_entry(line: &str) -> Option<FileEntry> {
    let raw = line.trim();
    if !raw.starts_with("//") {
        return None;
    }
    let (depot, tail) = raw.split_once('#')?;
    let (rev, tail) = tail.split_once(' ')?;
    let rev = rev.parse::<u32>().ok()?;
    let tail = tail.strip_prefix("- ")?;
    let (action, tail) = tail.split_once(' ')?;
    let kind = tail
        .rsplit_once('(')
        .and_then(|(_, rest)| rest.split_once(')').map(|(kind, _)| kind))
        .unwrap_or("")
        .trim()
        .to_string();
    let change = tail
        .split_once("change ")
        .and_then(|(_, rest)| rest.split_whitespace().next())
        .and_then(|value| value.parse::<u32>().ok())
        .unwrap_or(0);
    Some(FileEntry {
        depot: depot.to_string(),
        rev,
        change,
        action: action.to_string(),
        kind,
        locked: raw.contains("*locked*"),
    })
}

/// Parse the action/file pair emitted while `user-shelve` transfers a file,
/// e.g. `edit //depot/main/src/lib.rs#3`. `changes` later identifies a shelf
/// but does not enumerate its files, so this is the only live file report.
fn parse_shelved_action_line(line: &str) -> Option<String> {
    let raw = line.trim();
    let (action, rest) = raw.split_once(' ')?;
    if !matches!(
        action,
        "add"
            | "edit"
            | "delete"
            | "branch"
            | "move/add"
            | "move/delete"
            | "integrate"
            | "archive"
    ) {
        return None;
    }
    if !rest.starts_with("//") {
        return None;
    }
    let depot = rest
        .split_once('#')
        .map(|(depot, _)| depot)
        .unwrap_or(rest)
        .split_whitespace()
        .next()?;
    Some(depot.to_string())
}

fn parse_have_entry_full(line: &str) -> Option<(String, u32, String)> {
    let raw = line.trim();
    if !raw.starts_with("//") {
        return None;
    }
    let (depot, rest) = raw.split_once('#')?;
    let (rev, local) = rest.split_once(' ')?;
    let rev = rev.parse::<u32>().ok()?;
    let local = local
        .trim()
        .strip_prefix("- ")
        .unwrap_or(local.trim())
        .trim()
        .to_string();
    Some((depot.to_string(), rev, local))
}

fn parse_change_entry(line: &str) -> Option<ChangeEntry> {
    let rest = line.trim().strip_prefix("Change ")?;
    let (number, rest) = rest.split_once(' ')?;
    let number = number.parse::<u32>().ok()?;
    let rest = rest.strip_prefix("on ").unwrap_or(rest);
    let (date, rest) = if let Some((date, after)) = rest.split_once(" by ") {
        (date.to_string(), after.to_string())
    } else {
        (String::new(), rest.to_string())
    };
    let (who, description) = rest
        .split_once(" '")
        .map(|(who, desc)| (who, desc.trim_end_matches('\'')))
        .unwrap_or((rest.as_str(), ""));
    let (user, client) = who.split_once('@').unwrap_or((who, ""));
    let client = client.strip_suffix(" *pending*").unwrap_or(client);
    Some(ChangeEntry {
        number,
        date,
        user: user.to_string(),
        client: client.to_string(),
        description: description.to_string(),
    })
}

/// Read a field from a change specification, including indented multi-line
/// values such as `Description:`.
fn spec_value(spec: &str, key: &str) -> Option<String> {
    let prefix = format!("{key}:");
    let mut lines = spec.lines();
    while let Some(line) = lines.next() {
        let Some(rest) = line.strip_prefix(&prefix) else {
            continue;
        };
        let first = rest.trim();
        if !first.is_empty() {
            return Some(first.to_string());
        }
        let mut parts = Vec::new();
        for next in lines.by_ref() {
            if next.starts_with('\t') || next.starts_with("    ") {
                parts.push(next.trim().to_string());
            } else if next.trim().is_empty() {
                continue;
            } else {
                break;
            }
        }
        return Some(parts.join("\n"));
    }
    None
}

/// Keys the structured form owns. Everything else in the raw spec (Backup,
/// ChangeView, LimitView, comments, server-generated fields) is passed through
/// verbatim by `render_client_spec`.
const CLIENT_SPEC_FIELDS: [&str; 14] = [
    "Client",
    "Owner",
    "Host",
    "Root",
    "AltRoots",
    "Options",
    "SubmitOptions",
    "LineEnd",
    "Stream",
    "StreamAtChange",
    "ServerID",
    "Type",
    "Description",
    "View",
];

fn client_spec_key(line: &str) -> Option<&str> {
    if line.is_empty() || line.starts_with([' ', '\t', '#']) {
        return None;
    }
    let (key, _) = line.split_once(':')?;
    if key.is_empty() || key.contains(char::is_whitespace) {
        return None;
    }
    Some(key)
}

fn parse_client_view(text: &str) -> Vec<ClientViewLine> {
    text.lines()
        .filter_map(|line| {
            let trimmed = line.trim();
            if trimmed.is_empty() || trimmed.starts_with('#') {
                return None;
            }
            let mut parts = trimmed.split_whitespace();
            let raw_depot = parts.next().unwrap_or("");
            let client = parts.next().unwrap_or("").to_string();
            let (exclude, depot) = match raw_depot.strip_prefix('-') {
                Some(rest) => (true, rest),
                None => (false, raw_depot),
            };
            Some(ClientViewLine {
                depot: depot.to_string(),
                client,
                exclude,
            })
        })
        .collect()
}

/// Strip the help block the server prepends to every `client -o` reply. The
/// stored spec never contains it; without this, each save would accumulate a
/// new copy of the comments. Only the two known headers are treated as help,
/// so user comments after the first field are preserved.
fn client_spec_body(text: &str) -> String {
    let header = text
        .lines()
        .find(|line| !line.trim().is_empty())
        .map(str::trim)
        .unwrap_or("");
    if header != "# A Perforce Client Specification."
        && header != "# A ForceCraft Client Specification."
    {
        return text.to_string();
    }
    let mut out = Vec::new();
    let mut skipping = true;
    for line in text.lines() {
        if skipping {
            if line.starts_with('#') || line.trim().is_empty() {
                continue;
            }
            skipping = false;
        }
        out.push(line);
    }
    let mut body = out.join("\n");
    if !body.ends_with('\n') {
        body.push('\n');
    }
    body
}

fn parse_client_spec(raw: &str) -> ClientSpecForm {
    ClientSpecForm {
        raw: raw.to_string(),
        client: spec_value(raw, "Client").unwrap_or_default(),
        owner: spec_value(raw, "Owner").unwrap_or_default(),
        host: spec_value(raw, "Host").unwrap_or_default(),
        root: spec_value(raw, "Root").unwrap_or_default(),
        alt_roots: spec_value(raw, "AltRoots").unwrap_or_default(),
        options: spec_value(raw, "Options").unwrap_or_default(),
        submit_options: spec_value(raw, "SubmitOptions").unwrap_or_default(),
        line_end: spec_value(raw, "LineEnd").unwrap_or_default(),
        stream: spec_value(raw, "Stream").unwrap_or_default(),
        stream_at_change: spec_value(raw, "StreamAtChange").unwrap_or_default(),
        server_id: spec_value(raw, "ServerID").unwrap_or_default(),
        type_field: spec_value(raw, "Type").unwrap_or_default(),
        description: spec_value(raw, "Description").unwrap_or_default(),
        view: parse_client_view(&spec_value(raw, "View").unwrap_or_default()),
        ..ClientSpecForm::default()
    }
}

fn emit_client_spec_field(key: &str, form: &ClientSpecForm, out: &mut Vec<String>) {
    match key {
        "Client" => {
            if !form.client.trim().is_empty() {
                out.push(format!("Client:\t{}", form.client.trim()));
            }
        }
        "Owner" => {
            if !form.owner.trim().is_empty() {
                out.push(format!("Owner:\t{}", form.owner.trim()));
            }
        }
        "Host" => {
            if !form.host.trim().is_empty() {
                out.push(format!("Host:\t{}", form.host.trim()));
            }
        }
        "Root" => {
            if !form.root.trim().is_empty() {
                out.push(format!("Root:\t{}", form.root.trim()));
            }
        }
        "AltRoots" => {
            let roots: Vec<&str> = form
                .alt_roots
                .lines()
                .map(str::trim)
                .filter(|line| !line.is_empty())
                .collect();
            if !roots.is_empty() {
                out.push("AltRoots:".to_string());
                for root in roots {
                    out.push(format!("\t{root}"));
                }
            }
        }
        "Options" => {
            if !form.options.trim().is_empty() {
                out.push(format!("Options:\t{}", form.options.trim()));
            }
        }
        "SubmitOptions" => {
            if !form.submit_options.trim().is_empty() {
                out.push(format!("SubmitOptions:\t{}", form.submit_options.trim()));
            }
        }
        "LineEnd" => {
            if !form.line_end.trim().is_empty() {
                out.push(format!("LineEnd:\t{}", form.line_end.trim()));
            }
        }
        "Stream" => {
            if !form.stream.trim().is_empty() {
                out.push(format!("Stream:\t{}", form.stream.trim()));
            }
        }
        "StreamAtChange" => {
            if !form.stream_at_change.trim().is_empty() {
                out.push(format!("StreamAtChange:\t{}", form.stream_at_change.trim()));
            }
        }
        "ServerID" => {
            if !form.server_id.trim().is_empty() {
                out.push(format!("ServerID:\t{}", form.server_id.trim()));
            }
        }
        "Type" => {
            if !form.type_field.trim().is_empty() {
                out.push(format!("Type:\t{}", form.type_field.trim()));
            }
        }
        "Description" => {
            out.push("Description:".to_string());
            let mut wrote = false;
            for line in form.description.lines() {
                out.push(format!("\t{line}"));
                wrote = true;
            }
            if !wrote {
                out.push("\t".to_string());
            }
        }
        "View" => {
            // Stream workspaces have no explicit view: the server derives it.
            if form.view.is_empty() {
                return;
            }
            out.push("View:".to_string());
            for line in &form.view {
                let depot = line.depot.trim();
                let client = line.client.trim();
                if depot.is_empty() && client.is_empty() {
                    continue;
                }
                let depot = if line.exclude {
                    format!("-{depot}")
                } else {
                    depot.to_string()
                };
                out.push(format!("\t{depot} {client}"));
            }
        }
        _ => {}
    }
}

/// Rewrite only fields the structured form owns. Unknown fields and comments
/// are copied through, including their indented continuation lines.
fn render_client_spec(form: &ClientSpecForm) -> String {
    let mut out = Vec::new();
    let mut seen: BTreeSet<String> = BTreeSet::new();
    let mut lines = form.raw.lines().peekable();
    while let Some(line) = lines.next() {
        if let Some(key) = client_spec_key(line) {
            let known = CLIENT_SPEC_FIELDS.contains(&key);
            if known {
                while lines
                    .peek()
                    .is_some_and(|next| next.starts_with('\t') || next.starts_with("    "))
                {
                    lines.next();
                }
                if seen.insert(key.to_string()) {
                    emit_client_spec_field(key, form, &mut out);
                }
            } else {
                out.push(line.to_string());
                while lines
                    .peek()
                    .is_some_and(|next| next.starts_with('\t') || next.starts_with("    "))
                {
                    if let Some(next) = lines.next() {
                        out.push(next.to_string());
                    }
                }
            }
        } else {
            out.push(line.to_string());
        }
    }
    for key in CLIENT_SPEC_FIELDS {
        if !seen.contains(key) {
            emit_client_spec_field(key, form, &mut out);
        }
    }
    let mut text = out.join("\n");
    if !text.ends_with('\n') {
        text.push('\n');
    }
    text
}

impl ClientSpecForm {
    fn validate(&mut self, is_new: bool, existing: &[String]) {
        self.errors.clear();
        let name = self.client.trim();
        let root = self.root.trim();
        if name.is_empty() {
            self.errors.push("Client name is required.".to_string());
        } else if !name
            .chars()
            .all(|value| value.is_ascii_alphanumeric() || "._-@".contains(value))
        {
            self.errors.push(
                "Client name may only contain letters, digits, '.', '_', '-' and '@'."
                    .to_string(),
            );
        }
        if is_new && existing.iter().any(|entry| entry.eq_ignore_ascii_case(name)) {
            self.errors.push(format!(
                "A workspace named '{name}' already exists. Open it to edit instead."
            ));
        }
        if self.owner.trim().is_empty() {
            self.errors.push("Owner is required.".to_string());
        }
        if root.is_empty() {
            self.errors.push("Workspace root is required.".to_string());
        } else if !root.starts_with('/') && !root.contains(':') {
            self.errors
                .push("Workspace root should be an absolute path.".to_string());
        }
        for (index, alt) in self.alt_roots.lines().map(str::trim).enumerate() {
            if alt.is_empty() {
                continue;
            }
            if !alt.starts_with('/') && !alt.contains(':') {
                self.errors.push(format!(
                    "Alt root {} should be an absolute path.",
                    index + 1
                ));
            }
        }
        if self.view.is_empty() && self.stream.trim().is_empty() {
            self.errors.push(
                "Add at least one depot/client mapping, or set a Stream.".to_string(),
            );
        }
        let mut depots: BTreeSet<String> = BTreeSet::new();
        for (index, line) in self.view.iter().enumerate() {
            let depot = line.depot.trim();
            let client = line.client.trim();
            let number = index + 1;
            if depot.is_empty() {
                self.errors
                    .push(format!("Mapping {number}: depot path is empty."));
            } else {
                if !depot.starts_with("//") {
                    self.errors.push(format!(
                        "Mapping {number}: depot path must start with //."
                    ));
                }
                if depot.contains(char::is_whitespace) {
                    self.errors
                        .push(format!("Mapping {number}: depot path contains whitespace."));
                }
                let key = depot.trim_end_matches('/').to_string();
                if !depots.insert(key) {
                    self.errors.push(format!(
                        "Mapping {number}: duplicate depot path '{depot}'."
                    ));
                }
            }
            if client.is_empty() {
                self.errors
                    .push(format!("Mapping {number}: client path is empty."));
            } else {
                if !client.starts_with("//") {
                    self.errors.push(format!(
                        "Mapping {number}: client path must start with //."
                    ));
                }
                if client.contains(char::is_whitespace) {
                    self.errors
                        .push(format!("Mapping {number}: client path contains whitespace."));
                }
            }
        }
    }

    fn has_custom_mappings(&self) -> bool {
        self.view.iter().any(|line| {
            !line.depot.trim().is_empty() || !line.client.trim().is_empty()
        })
    }

    /// Compare only fields the structured form exposes. Transient UI state
    /// (errors, notices, mapping-test input) is ignored.
    fn same_editable_fields(&self, other: &Self) -> bool {
        self.client.trim() == other.client.trim()
            && self.owner.trim() == other.owner.trim()
            && self.host.trim() == other.host.trim()
            && self.root.trim() == other.root.trim()
            && self.alt_roots.trim() == other.alt_roots.trim()
            && self.options.trim() == other.options.trim()
            && self.submit_options.trim() == other.submit_options.trim()
            && self.line_end.trim() == other.line_end.trim()
            && self.stream.trim() == other.stream.trim()
            && self.stream_at_change.trim() == other.stream_at_change.trim()
            && self.server_id.trim() == other.server_id.trim()
            && self.type_field.trim() == other.type_field.trim()
            && self.description.trim() == other.description.trim()
            && self.view == other.view
    }

    fn needs_stream_confirmation(&self) -> bool {
        !self.stream.trim().is_empty() && self.has_custom_mappings()
    }
}

fn view_pattern_captures(pattern: &str, path: &str) -> Option<Vec<String>> {
    fn walk(pattern: &[&str], path: &[&str]) -> Option<Vec<String>> {
        let Some(first) = pattern.first() else {
            return if path.is_empty() { Some(Vec::new()) } else { None };
        };
        if *first == "..." {
            for take in 0..=path.len() {
                if let Some(mut rest) = walk(&pattern[1..], &path[take..]) {
                    let mut captures = vec![path[..take].join("/")];
                    captures.append(&mut rest);
                    return Some(captures);
                }
            }
            return None;
        }
        let next = path.first()?;
        if *first == "*" {
            let mut rest = walk(&pattern[1..], &path[1..])?;
            let mut captures = vec![(*next).to_string()];
            captures.append(&mut rest);
            return Some(captures);
        }
        if first == next {
            walk(&pattern[1..], &path[1..])
        } else {
            None
        }
    }
    let pattern: Vec<&str> = pattern.trim().split('/').collect();
    let path: Vec<&str> = path.trim().split('/').collect();
    walk(&pattern, &path)
}

fn substitute_view_captures(pattern: &str, captures: &[String]) -> String {
    let mut captures = captures.iter();
    let mut result = String::new();
    for (index, part) in pattern.split('/').enumerate() {
        if index > 0 {
            result.push('/');
        }
        if part == "*" || part == "..." {
            if let Some(capture) = captures.next() {
                result.push_str(capture);
            }
        } else {
            result.push_str(part);
        }
    }
    result
}

/// Resolve a depot path through the edited view entirely client-side. The core
/// has no non-mutating "test this unsaved view" command; this mirrors the
/// include/exclude matching used by the server before a save.
fn resolve_client_view(view: &[ClientViewLine], sample: &str) -> Result<String, String> {
    let sample = sample.trim();
    if !sample.starts_with("//") {
        return Err("Enter a depot path starting with //, for example //depot/main/file.txt.".to_string());
    }
    let mut best: Option<(usize, &ClientViewLine, Vec<String>)> = None;
    for line in view.iter().filter(|line| !line.exclude) {
        let depot = line.depot.trim();
        if depot.is_empty() {
            continue;
        }
        if let Some(captures) = view_pattern_captures(depot, sample) {
            // Most specific literal prefix wins, matching Perforce's view order.
            let score = depot.find('*').unwrap_or(depot.len());
            if best.as_ref().map(|(current, _, _)| score > *current).unwrap_or(true) {
                best = Some((score, line, captures));
            }
        }
    }
    let Some((_, line, captures)) = best else {
        return Err(format!("{sample} is not mapped by any include line."));
    };
    for excluded in view.iter().filter(|line| line.exclude) {
        let depot = excluded.depot.trim();
        if !depot.is_empty() && view_pattern_captures(depot, sample).is_some() {
            return Err(format!(
                "{sample} is mapped by {} but excluded by -{depot}.",
                line.depot.trim()
            ));
        }
    }
    Ok(substitute_view_captures(line.client.trim(), &captures))
}

fn client_path_to_local(root: &str, client_path: &str) -> String {
    let root = root.trim().trim_end_matches('/');
    let relative = client_path
        .trim()
        .strip_prefix("//")
        .and_then(|rest| rest.split_once('/').map(|(_, tail)| tail))
        .unwrap_or("");
    if root.is_empty() {
        return client_path.trim().to_string();
    }
    if relative.is_empty() {
        root.to_string()
    } else {
        format!("{root}/{relative}")
    }
}

fn collapsed_section(
    ui: &mut egui::Ui,
    id: &str,
    label: &str,
    open: &mut bool,
    contents: impl FnOnce(&mut egui::Ui),
) {
    let id = ui.make_persistent_id(id);
    let state =
        egui::collapsing_header::CollapsingState::load_with_default_open(ui.ctx(), id, *open);
    let was_open = state.is_open();
    let (header_response, _, _) = state
        .show_header(ui, |ui| {
            ui.label(RichText::new(label).strong().color(TEXT));
        })
        .body(contents);
    if header_response.clicked() {
        *open = !was_open;
    }
}

fn parse_change_spec(raw: &str) -> ChangeSpec {
    let change = spec_value(raw, "Change").unwrap_or_default();
    let number = change.parse::<u32>().ok();
    let description = spec_value(raw, "Description").unwrap_or_default();
    ChangeSpec {
        raw: raw.to_string(),
        number,
        date: spec_value(raw, "Date").unwrap_or_default(),
        client: spec_value(raw, "Client").unwrap_or_default(),
        user: spec_value(raw, "User").unwrap_or_default(),
        status: spec_value(raw, "Status").unwrap_or_default(),
        description,
    }
}

/// Parse the server's "Change N created..." response so the editor can switch
/// from `Change: new` to the concrete number.
fn parse_created_change(line: &str) -> Option<u32> {
    let rest = line.trim().strip_prefix("Change ")?;
    let (number, rest) = rest.split_once(' ')?;
    if !rest.starts_with("created") {
        return None;
    }
    number.parse::<u32>().ok()
}

/// Parse one `fstat` field line (the client prints `... key value`).
fn parse_fstat_field(line: &str) -> Option<(String, String)> {
    let rest = line.trim().strip_prefix("... ")?;
    let (key, value) = rest.split_once(' ').unwrap_or((rest, ""));
    Some((key.trim().to_string(), value.trim().to_string()))
}

/// Parse a `fixes -c` line: `JOB fixed by change N on ...`.
fn parse_fixed_job(line: &str) -> Option<String> {
    let (job, rest) = line.trim().split_once(" fixed by change ")?;
    if job.is_empty() || rest.is_empty() {
        return None;
    }
    Some(job.to_string())
}

fn parse_workspace_entry(line: &str) -> Option<WorkspaceEntry> {
    let mut parts = line.split_whitespace();
    if parts.next()? != "Client" {
        return None;
    }
    let name = parts.next()?.to_string();
    let accessed = parts.next().unwrap_or("").to_string();
    let root = if parts.next() == Some("root") {
        parts.next().unwrap_or("").to_string()
    } else {
        String::new()
    };
    Some(WorkspaceEntry {
        name,
        accessed,
        root,
        ..Default::default()
    })
}

fn parse_stream_entry(line: &str) -> Option<StreamEntry> {
    let trimmed = line.trim();
    if !trimmed.starts_with("//") && !trimmed.starts_with("Stream ") {
        return None;
    }
    let mut parts = trimmed.split_whitespace();
    let first = parts.next()?;
    let name = if first == "Stream" {
        parts.next()?.to_string()
    } else {
        first.to_string()
    };
    let rest: Vec<&str> = parts.collect();
    let root = rest
        .iter()
        .find(|value| value.starts_with("//"))
        .copied()
        .unwrap_or("")
        .to_string();
    Some(StreamEntry {
        name,
        root,
        parent: rest.get(1).copied().unwrap_or("").to_string(),
        kind: rest.get(2).copied().unwrap_or("").to_string(),
        description: rest.join(" "),
    })
}

// ---------------------------------------------------------------------------
// Diff parsing and client-side whitespace normalisation (P0-4)
// ---------------------------------------------------------------------------

fn basename(path: &str) -> &str {
    path.rsplit(|ch| ch == '/' || ch == '\\')
        .next()
        .unwrap_or(path)
}

/// Characters rejected in the rename dialog. The server accepts a broad path
/// syntax, but these are invalid on at least one supported platform and would
/// make the workspace copy unreliable.
fn invalid_path_component(value: &str) -> bool {
    value.chars().any(|character| {
        character.is_control()
            || matches!(character, '<' | '>' | ':' | '"' | '|' | '?' | '*' | '\\')
    }) || value.ends_with(' ')
        || value.ends_with('.')
}

/// Split a p4 filetype such as `text+x+l` into its base and modifier set.
fn split_filetype(raw: &str) -> (String, BTreeSet<String>) {
    let mut parts = raw.split('+');
    let base = parts.next().unwrap_or("").trim().to_string();
    let mut modifiers = BTreeSet::new();
    for modifier in parts {
        let modifier = modifier.trim();
        if !modifier.is_empty() {
            modifiers.insert(modifier.to_string());
        }
    }
    (base, modifiers)
}

/// Render the picker state back into a p4 filetype. Known modifiers use the
/// canonical order; any unknown modifier found on the file is preserved.
fn render_filetype(base: &str, modifiers: &BTreeSet<String>) -> String {
    let mut value = base.trim().to_string();
    for (modifier, _) in FILETYPE_MODIFIERS {
        if modifiers.contains(modifier) {
            value.push('+');
            value.push_str(modifier);
        }
    }
    for modifier in modifiers {
        if !FILETYPE_MODIFIERS
            .iter()
            .any(|(known, _)| known == modifier)
        {
            value.push('+');
            value.push_str(modifier);
        }
    }
    value
}

/// Copy the workspace file for a move. The old file is intentionally kept:
/// the core reads the move/delete source during submit, and the finish path
/// removes it only after a successful submit.
fn copy_workspace_file(from: &str, to: &str, overwrite: bool) -> Result<(), String> {
    if from == to {
        return Ok(());
    }
    let from_path = std::path::Path::new(from);
    let to_path = std::path::Path::new(to);
    if !from_path.is_file() {
        if to_path.is_file() {
            return Ok(());
        }
        return Err(format!("source file not found: {from}"));
    }
    if to_path.exists() {
        if !overwrite {
            return Err(format!("destination already exists: {to}"));
        }
        std::fs::remove_file(to_path)
            .map_err(|error| format!("remove existing destination {to}: {error}"))?;
    }
    if let Some(parent) = to_path.parent() {
        std::fs::create_dir_all(parent)
            .map_err(|error| format!("create directory {}: {error}", parent.display()))?;
    }
    std::fs::copy(from_path, to_path)
        .map(|_| ())
        .map_err(|error| format!("copy {from} to {to}: {error}"))
}

/// Format a Unix timestamp from fstat. The server stores whole seconds; dates
/// are rendered in UTC so the dialog does not depend on a timezone crate.
fn format_unix_timestamp(value: &str) -> String {
    let value = value.trim();
    if value.is_empty() {
        return "not available".to_string();
    }
    let Ok(seconds) = value.parse::<i64>() else {
        return value.to_string();
    };
    let days = seconds.div_euclid(86_400);
    let time = seconds.rem_euclid(86_400);
    let (year, month, day) = civil_from_days(days);
    format!(
        "{day:02}/{month:02}/{year:04} {:02}:{:02}:{:02} UTC",
        time / 3600,
        (time % 3600) / 60,
        time % 60
    )
}

/// Howard Hinnant's civil-from-days conversion (days since 1970-01-01).
fn civil_from_days(days: i64) -> (i64, u32, u32) {
    let days = days + 719_468;
    let era = (if days >= 0 { days } else { days - 146_096 }) / 146_097;
    let day_of_era = days - era * 146_097;
    let year_of_era =
        (day_of_era - day_of_era / 1_460 + day_of_era / 36_524 - day_of_era / 146_096)
            / 365;
    let mut year = year_of_era + era * 400;
    let day_of_year = day_of_era - (365 * year_of_era + year_of_era / 4 - year_of_era / 100);
    let month_prime = (5 * day_of_year + 2) / 153;
    let day = day_of_year - (153 * month_prime + 2) / 5 + 1;
    let month = month_prime + if month_prime < 10 { 3 } else { -9 };
    if month <= 2 {
        year += 1;
    }
    (year, month as u32, day as u32)
}

fn floor_char_boundary(text: &str, max: usize) -> usize {
    let mut index = max.min(text.len());
    while index > 0 && !text.is_char_boundary(index) {
        index -= 1;
    }
    index
}

/// Parse the first `#N` in a cell such as `#5/5` or
/// `//depot/file #5/5 <text>`.
fn parse_revision_token(text: &str) -> Option<u32> {
    let (_, rest) = text.split_once('#')?;
    let digits: String = rest.chars().take_while(|ch| ch.is_ascii_digit()).collect();
    if digits.is_empty() {
        None
    } else {
        digits.parse().ok()
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum DiffParseMode {
    None,
    Unified,
    Normal,
}

fn parse_diff_range(text: &str) -> Option<(u32, u32)> {
    let text = text.trim();
    if text.is_empty() {
        return None;
    }
    let mut parts = text.split(',');
    let start = parts.next()?.parse::<u32>().ok()?;
    let count = match parts.next() {
        Some(value) => value.parse::<u32>().ok()?,
        None => 1,
    };
    if parts.next().is_some() {
        return None;
    }
    Some((start, count))
}

fn parse_unified_hunk_header(line: &str) -> Option<(u32, u32, u32, u32)> {
    let body = line.strip_prefix("@@ -")?;
    let (left, right) = body.split_once(" +")?;
    let right = right.split(" @@").next()?;
    let (old_start, old_count) = parse_diff_range(left)?;
    let (new_start, new_count) = parse_diff_range(right)?;
    Some((old_start, old_count, new_start, new_count))
}

fn parse_normal_hunk_header(line: &str) -> Option<(u32, u32, char, u32, u32)> {
    let op_index = line
        .char_indices()
        .find(|(_, ch)| matches!(ch, 'a' | 'c' | 'd'))?
        .0;
    let op = line[op_index..].chars().next()?;
    let left = &line[..op_index];
    let right = &line[op_index + op.len_utf8()..];
    let range_text = |value: &str| {
        !value.is_empty()
            && value
                .chars()
                .all(|ch| ch.is_ascii_digit() || ch == ',')
    };
    if !range_text(left) || !range_text(right) {
        return None;
    }
    let (old_start, old_count) = parse_diff_range(left)?;
    let (new_start, new_count) = parse_diff_range(right)?;
    Some((old_start, old_count, op, new_start, new_count))
}

/// Parse both the client's normal (`12c13` / `<` / `>`) output and unified
/// (`@@ -a,b +c,d @@`) output. The returned rows are the unfiltered model; the
/// whitespace filter is applied by `build_diff_view`.
fn parse_diff_text(raw: &str) -> DiffParse {
    let mut parsed = DiffParse::default();
    let binary_header = raw.lines().any(|line| {
        let line = line.trim_start();
        line.starts_with("Binary files") && line.contains("differ")
    });
    let replacement_count = raw
        .chars()
        .take(16_384)
        .filter(|ch| *ch == '\u{FFFD}')
        .count();
    if raw.contains('\0') || binary_header || replacement_count > 16 {
        parsed.binary = true;
        parsed.note = Some(
            "Binary or non-UTF-8 file: a text diff is not available. Use an external tool to inspect it."
                .to_string(),
        );
        return parsed;
    }

    let text = if raw.len() > DIFF_MAX_BYTES {
        parsed.truncated = true;
        &raw[..floor_char_boundary(raw, DIFF_MAX_BYTES)]
    } else {
        raw
    };
    let mut lines: Vec<&str> = Vec::new();
    let body = text.strip_suffix('\n').unwrap_or(text);
    for line in body.split('\n') {
        if lines.len() >= DIFF_MAX_LINES {
            parsed.truncated = true;
            break;
        }
        lines.push(line);
    }
    if parsed.truncated {
        parsed.note = Some(format!(
            "Output truncated at {} lines / {} MiB; only the first part is shown.",
            DIFF_MAX_LINES,
            DIFF_MAX_BYTES / (1024 * 1024)
        ));
    }

    let mut mode = DiffParseMode::None;
    let mut old_line = 0u32;
    let mut new_line = 0u32;
    let mut old_remaining = 0u32;
    let mut new_remaining = 0u32;

    for raw_line in lines {
        let line = raw_line.strip_suffix('\r').unwrap_or(raw_line);

        // Unified hunk content. Header-looking content lines are unambiguous
        // while the hunk's line counters still have room.
        if mode == DiffParseMode::Unified && (old_remaining > 0 || new_remaining > 0) {
            if line.starts_with('\\') {
                continue;
            }
            if let Some(rest) = raw_line.strip_prefix(' ') {
                parsed.rows.push(DiffRow {
                    kind: DiffLineKind::Context,
                    left_no: Some(old_line),
                    right_no: Some(new_line),
                    text: rest.to_string(),
                });
                old_line = old_line.saturating_add(1);
                new_line = new_line.saturating_add(1);
                old_remaining = old_remaining.saturating_sub(1);
                new_remaining = new_remaining.saturating_sub(1);
                if old_remaining == 0 && new_remaining == 0 {
                    mode = DiffParseMode::None;
                }
                continue;
            }
            if let Some(rest) = raw_line.strip_prefix('+') {
                parsed.rows.push(DiffRow {
                    kind: DiffLineKind::Add,
                    left_no: None,
                    right_no: Some(new_line),
                    text: rest.to_string(),
                });
                new_line = new_line.saturating_add(1);
                new_remaining = new_remaining.saturating_sub(1);
                if old_remaining == 0 && new_remaining == 0 {
                    mode = DiffParseMode::None;
                }
                continue;
            }
            if let Some(rest) = raw_line.strip_prefix('-') {
                parsed.rows.push(DiffRow {
                    kind: DiffLineKind::Remove,
                    left_no: Some(old_line),
                    right_no: None,
                    text: rest.to_string(),
                });
                old_line = old_line.saturating_add(1);
                old_remaining = old_remaining.saturating_sub(1);
                if old_remaining == 0 && new_remaining == 0 {
                    mode = DiffParseMode::None;
                }
                continue;
            }
            mode = DiffParseMode::None;
            old_remaining = 0;
            new_remaining = 0;
        }

        if line.starts_with("@@") {
            if let Some((old_start, old_count, new_start, new_count)) =
                parse_unified_hunk_header(line)
            {
                parsed.rows.push(DiffRow {
                    kind: DiffLineKind::Hunk,
                    left_no: None,
                    right_no: None,
                    text: line.to_string(),
                });
                old_line = old_start;
                new_line = new_start;
                old_remaining = old_count;
                new_remaining = new_count;
                mode = if old_count == 0 && new_count == 0 {
                    DiffParseMode::None
                } else {
                    DiffParseMode::Unified
                };
            }
            continue;
        }

        if line.starts_with("==== ")
            || line.starts_with("--- ")
            || line.starts_with("+++ ")
        {
            continue;
        }

        if let Some((old_start, _old_count, _op, new_start, _new_count)) =
            parse_normal_hunk_header(line)
        {
            parsed.rows.push(DiffRow {
                kind: DiffLineKind::Hunk,
                left_no: None,
                right_no: None,
                text: line.to_string(),
            });
            old_line = old_start;
            new_line = new_start;
            old_remaining = 0;
            new_remaining = 0;
            mode = DiffParseMode::Normal;
            continue;
        }

        if mode == DiffParseMode::Normal {
            if line == "---" {
                continue;
            }
            if let Some(rest) = raw_line.strip_prefix("< ") {
                parsed.rows.push(DiffRow {
                    kind: DiffLineKind::Remove,
                    left_no: Some(old_line),
                    right_no: None,
                    text: rest.to_string(),
                });
                old_line = old_line.saturating_add(1);
                continue;
            }
            if let Some(rest) = raw_line.strip_prefix("> ") {
                parsed.rows.push(DiffRow {
                    kind: DiffLineKind::Add,
                    left_no: None,
                    right_no: Some(new_line),
                    text: rest.to_string(),
                });
                new_line = new_line.saturating_add(1);
                continue;
            }
            if line.trim().is_empty() {
                continue;
            }
            mode = DiffParseMode::None;
        }
    }

    parsed
}

fn normalize_diff_line(text: &str, mode: DiffWhitespace) -> String {
    match mode {
        DiffWhitespace::ShowAll => text.to_string(),
        DiffWhitespace::IgnoreLineEndings => text
            .trim_end_matches(|ch| ch == '\r' || ch == '\n')
            .to_string(),
        DiffWhitespace::IgnoreWhitespaceChanges => {
            let mut out = String::new();
            let mut pending_space = false;
            for ch in text.trim().chars() {
                if ch.is_whitespace() {
                    pending_space = true;
                } else {
                    if pending_space && !out.is_empty() {
                        out.push(' ');
                    }
                    pending_space = false;
                    out.push(ch);
                }
            }
            out
        }
        DiffWhitespace::IgnoreWhitespace => text
            .chars()
            .filter(|ch| !ch.is_whitespace())
            .collect(),
    }
}

fn filter_diff_section(section: &[DiffRow], mode: DiffWhitespace) -> Vec<DiffRow> {
    if mode == DiffWhitespace::ShowAll {
        return section.to_vec();
    }
    let mut out = Vec::new();
    let mut index = 0;
    while index < section.len() {
        match section[index].kind {
            DiffLineKind::Context | DiffLineKind::Hunk => {
                out.push(section[index].clone());
                index += 1;
            }
            DiffLineKind::Add | DiffLineKind::Remove => {
                let start = index;
                let mut removes = Vec::new();
                let mut adds = Vec::new();
                while index < section.len()
                    && section[index].kind == DiffLineKind::Remove
                {
                    removes.push(section[index].clone());
                    index += 1;
                }
                while index < section.len() && section[index].kind == DiffLineKind::Add {
                    adds.push(section[index].clone());
                    index += 1;
                }
                let whitespace_only = !removes.is_empty()
                    && removes.len() == adds.len()
                    && removes.iter().zip(&adds).all(|(remove, add)| {
                        normalize_diff_line(&remove.text, mode)
                            == normalize_diff_line(&add.text, mode)
                    });
                if whitespace_only {
                    for (remove, add) in removes.iter().zip(&adds) {
                        out.push(DiffRow {
                            kind: DiffLineKind::Context,
                            left_no: remove.left_no,
                            right_no: add.right_no,
                            text: add.text.clone(),
                        });
                    }
                } else {
                    out.extend_from_slice(&section[start..index]);
                }
            }
        }
    }
    out
}

fn build_diff_view(
    raw: &[DiffRow],
    mode: DiffWhitespace,
) -> (Vec<DiffRow>, Vec<DiffChunk>, usize, usize) {
    let mut rows = Vec::new();
    let mut index = 0;
    while index < raw.len() {
        let is_header = raw[index].kind == DiffLineKind::Hunk;
        let end = raw[index + 1..]
            .iter()
            .position(|row| row.kind == DiffLineKind::Hunk)
            .map(|offset| index + 1 + offset)
            .unwrap_or(raw.len());
        let section = &raw[index..end];
        let filtered = filter_diff_section(section, mode);
        let has_change = filtered
            .iter()
            .any(|row| matches!(row.kind, DiffLineKind::Add | DiffLineKind::Remove));
        // Drop a hunk that became empty after whitespace filtering, but keep
        // unheaded leading content even if it contains no explicit marker.
        if has_change || (!is_header && !filtered.is_empty()) {
            rows.extend(filtered);
        }
        index = end;
    }

    let mut chunks = Vec::new();
    let mut added = 0usize;
    let mut removed = 0usize;
    let mut start = 0;
    while start < rows.len() {
        let end = rows[start + 1..]
            .iter()
            .position(|row| row.kind == DiffLineKind::Hunk)
            .map(|offset| start + 1 + offset)
            .unwrap_or(rows.len());
        let section_added = rows[start..end]
            .iter()
            .filter(|row| row.kind == DiffLineKind::Add)
            .count();
        let section_removed = rows[start..end]
            .iter()
            .filter(|row| row.kind == DiffLineKind::Remove)
            .count();
        if section_added + section_removed > 0 {
            added += section_added;
            removed += section_removed;
            let label = if rows[start].kind == DiffLineKind::Hunk {
                rows[start].text.clone()
            } else {
                format!("Change {}", chunks.len() + 1)
            };
            chunks.push(DiffChunk {
                start,
                label,
                added: section_added,
                removed: section_removed,
            });
        }
        start = end;
    }
    (rows, chunks, added, removed)
}

fn diff_display_text(row: &DiffRow) -> &str {
    let text = row.text.trim_end_matches('\r');
    // Extremely long single lines (minified assets) are clipped before text
    // layout so one row cannot stall the frame.
    if text.len() > 4096 {
        &text[..floor_char_boundary(text, 4096)]
    } else {
        text
    }
}


// ---------------------------------------------------------------------------
// Menus
// ---------------------------------------------------------------------------

#[derive(Clone)]
enum MenuNode {
    Item {
        label: String,
        shortcut: &'static str,
        enabled: bool,
        checked: bool,
        icon: Option<&'static str>,
        action: Action,
        reason: Option<String>,
    },
    Submenu {
        label: String,
        enabled: bool,
        children: Vec<MenuNode>,
        width: Option<f32>,
    },
    Separator,
}

fn item(label: impl Into<String>, action: Action) -> MenuNode {
    MenuNode::Item {
        label: label.into(),
        shortcut: "",
        enabled: true,
        checked: false,
        icon: None,
        action,
        reason: None,
    }
}

fn item_sc(label: impl Into<String>, shortcut: &'static str, action: Action) -> MenuNode {
    MenuNode::Item {
        label: label.into(),
        shortcut,
        enabled: true,
        checked: false,
        icon: None,
        action,
        reason: None,
    }
}

fn item_sc_state(
    label: impl Into<String>,
    shortcut: &'static str,
    enabled: bool,
    action: Action,
) -> MenuNode {
    MenuNode::Item {
        label: label.into(),
        shortcut,
        enabled,
        checked: false,
        icon: None,
        action,
        reason: None,
    }
}

fn item_sc_reason(
    label: impl Into<String>,
    shortcut: &'static str,
    action: Action,
    reason: Option<String>,
) -> MenuNode {
    MenuNode::Item {
        label: label.into(),
        shortcut,
        enabled: reason.is_none(),
        checked: false,
        icon: None,
        action,
        reason,
    }
}

fn item_icon(label: impl Into<String>, icon: &'static str, action: Action) -> MenuNode {
    MenuNode::Item {
        label: label.into(),
        shortcut: "",
        enabled: true,
        checked: false,
        icon: Some(icon),
        action,
        reason: None,
    }
}

fn item_icon_state(
    label: impl Into<String>,
    icon: &'static str,
    enabled: bool,
    action: Action,
) -> MenuNode {
    MenuNode::Item {
        label: label.into(),
        shortcut: "",
        enabled,
        checked: false,
        icon: Some(icon),
        action,
        reason: None,
    }
}

fn item_disabled(label: impl Into<String>, shortcut: &'static str) -> MenuNode {
    MenuNode::Item {
        label: label.into(),
        shortcut,
        enabled: false,
        checked: false,
        icon: None,
        action: Action::Noop,
        reason: None,
    }
}

fn item_check(label: impl Into<String>, checked: bool, action: Action) -> MenuNode {
    MenuNode::Item {
        label: label.into(),
        shortcut: "",
        enabled: true,
        checked,
        icon: None,
        action,
        reason: None,
    }
}

fn submenu(label: impl Into<String>, children: Vec<MenuNode>) -> MenuNode {
    MenuNode::Submenu {
        label: label.into(),
        enabled: true,
        children,
        width: None,
    }
}

fn submenu_w(label: impl Into<String>, width: f32, children: Vec<MenuNode>) -> MenuNode {
    MenuNode::Submenu {
        label: label.into(),
        enabled: true,
        children,
        width: Some(width),
    }
}

fn submenu_disabled(label: impl Into<String>) -> MenuNode {
    MenuNode::Submenu {
        label: label.into(),
        enabled: false,
        children: Vec::new(),
        width: None,
    }
}

fn submenu_disabled_with(
    label: impl Into<String>,
    width: f32,
    children: Vec<MenuNode>,
) -> MenuNode {
    MenuNode::Submenu {
        label: label.into(),
        enabled: false,
        children,
        width: Some(width),
    }
}

fn separator() -> MenuNode {
    MenuNode::Separator
}

fn node_height(node: &MenuNode) -> f32 {
    match node {
        MenuNode::Separator => 1.0,
        _ => 27.0,
    }
}

fn menu_height(entries: &[MenuNode]) -> f32 {
    14.0 + entries.iter().map(node_height).sum::<f32>()
}

fn menu_width(ctx: &egui::Context, entries: &[MenuNode]) -> f32 {
    let mut widest = 0.0f32;
    for entry in entries {
        match entry {
            MenuNode::Item {
                label, shortcut, ..
            } => {
                let mut width = text_width(ctx, label, 13.0);
                if !shortcut.is_empty() {
                    width += text_width(ctx, shortcut, 13.0) + 40.0;
                }
                widest = widest.max(width);
            }
            MenuNode::Submenu { label, .. } => {
                widest = widest.max(text_width(ctx, label, 13.0) + 24.0);
            }
            MenuNode::Separator => {}
        }
    }
    (widest + 32.0 + 40.0).max(170.0)
}

fn text_width(ctx: &egui::Context, text: &str, size: f32) -> f32 {
    if text.is_empty() {
        return 0.0;
    }
    ctx.fonts(|fonts| {
        fonts
            .layout_no_wrap(
                text.to_owned(),
                FontId::proportional(size),
                Color32::WHITE,
            )
            .size()
            .x
    })
}

fn truncate_text(ctx: &egui::Context, text: &str, size: f32, max_width: f32) -> String {
    if text_width(ctx, text, size) <= max_width {
        return text.to_string();
    }
    let ellipsis = "…";
    let ellipsis_width = text_width(ctx, ellipsis, size);
    let mut result = String::new();
    for ch in text.chars() {
        let mut candidate = result.clone();
        candidate.push(ch);
        if text_width(ctx, &candidate, size) + ellipsis_width > max_width {
            break;
        }
        result = candidate;
    }
    result.push_str(ellipsis);
    result
}

/// Paints one popup (recursively for submenus). Returns the selected action and
/// pushes every popup rectangle into `popup_rects` for click-outside handling.
fn paint_menu_popup(
    ctx: &egui::Context,
    key: &str,
    entries: &[MenuNode],
    pos: Pos2,
    width_override: Option<f32>,
    submenu: &mut Vec<usize>,
    depth: usize,
    popup_rects: &mut Vec<Rect>,
) -> Option<Action> {
    let width = width_override.unwrap_or_else(|| menu_width(ctx, entries));
    let height = menu_height(entries);
    let mut action = None;
    let mut rect = Rect::ZERO;
    let mut hovered_child = None;

    egui::Area::new(Id::new(("fc-popup", key, depth)))
        .order(egui::Order::Foreground)
        .fixed_pos(pos)
        .constrain(true)
        .show(ctx, |ui| {
            let (r, _) = ui.allocate_exact_size(Vec2::new(width, height), Sense::hover());
            rect = r;
            let painter = ui.painter();
            painter.rect_filled(r, 0.0, BG_POPUP);
            painter.rect_stroke(r, 0.0, Stroke::new(1.0_f32, HAIRLINE_DARK));

            let mut y = r.top() + 7.0;
            for (index, node) in entries.iter().enumerate() {
                match node {
                    MenuNode::Separator => {
                        painter.line_segment(
                            [
                                Pos2::new(r.left() + 7.0, y + 0.5),
                                Pos2::new(r.right() - 7.0, y + 0.5),
                            ],
                            Stroke::new(1.0_f32, BG_RAISED),
                        );
                        y += 1.0;
                    }
                    MenuNode::Item {
                        label,
                        shortcut,
                        enabled,
                        checked,
                        icon,
                        action: node_action,
                        reason,
                    } => {
                        let row = Rect::from_min_size(
                            Pos2::new(r.left() + 1.0, y),
                            Vec2::new(width - 2.0, 27.0),
                        );
                        let mut response = ui.interact(
                            row,
                            ui.make_persistent_id(("popup-item", key, depth, index)),
                            Sense::click(),
                        );
                        if !*enabled {
                            if let Some(reason) = reason {
                                response = response.on_hover_text(reason.as_str());
                            }
                        }
                        if response.hovered() && *enabled {
                            painter.rect_filled(
                                row.shrink2(Vec2::new(2.0, 1.0)),
                                0.0,
                                HOVER,
                            );
                        }
                        if *checked {
                            painter.text(
                                Pos2::new(row.left() + 16.0, row.center().y),
                                Align2::CENTER_CENTER,
                                "✓",
                                FontId::proportional(13.0),
                                if *enabled { TEXT } else { TEXT_DISABLED },
                            );
                        } else if let Some(icon_name) = icon {
                            let icon_rect = Rect::from_center_size(
                                Pos2::new(row.left() + 16.0, row.center().y),
                                Vec2::splat(16.0),
                            );
                            icon_image(icon_name, 16.0)
                                .tint(if *enabled {
                                    Color32::WHITE
                                } else {
                                    Color32::from_white_alpha(110)
                                })
                                .paint_at(ui, icon_rect);
                        }
                        let color = if *enabled { TEXT } else { TEXT_DISABLED };
                        let label_rect = Rect::from_min_max(
                            Pos2::new(row.left() + 32.0, row.top()),
                            Pos2::new(row.right() - 24.0, row.bottom()),
                        );
                        let label = truncate_text(ctx, label, 13.0, label_rect.width());
                        painter.text(
                            Pos2::new(label_rect.left(), row.center().y),
                            Align2::LEFT_CENTER,
                            label,
                            FontId::proportional(13.0),
                            color,
                        );
                        if !shortcut.is_empty() {
                            painter.text(
                                Pos2::new(row.right() - 24.0, row.center().y),
                                Align2::RIGHT_CENTER,
                                *shortcut,
                                FontId::proportional(13.0),
                                if *enabled { TEXT_DIM } else { TEXT_DISABLED },
                            );
                        }
                        if response.clicked() && *enabled {
                            action = Some(*node_action);
                        }
                        y += 27.0;
                    }
                    MenuNode::Submenu {
                        label,
                        enabled,
                        children,
                        width: _,
                    } => {
                        let row = Rect::from_min_size(
                            Pos2::new(r.left() + 1.0, y),
                            Vec2::new(width - 2.0, 27.0),
                        );
                        let response = ui.interact(
                            row,
                            ui.make_persistent_id(("popup-submenu", key, depth, index)),
                            Sense::click(),
                        );
                        if response.hovered() && *enabled {
                            painter.rect_filled(
                                row.shrink2(Vec2::new(2.0, 1.0)),
                                0.0,
                                HOVER,
                            );
                            if !children.is_empty() {
                                hovered_child = Some(index);
                            }
                        }
                        painter.text(
                            Pos2::new(row.left() + 16.0, row.center().y),
                            Align2::LEFT_CENTER,
                            truncate_text(ctx, label, 13.0, width - 60.0),
                            FontId::proportional(13.0),
                            if *enabled { TEXT } else { TEXT_DISABLED },
                        );
                        let arrow_color = if *enabled { TEXT_DIM } else { TEXT_DISABLED };
                        let arrow = [
                            Pos2::new(row.right() - 17.0, row.center().y - 4.0),
                            Pos2::new(row.right() - 12.0, row.center().y),
                            Pos2::new(row.right() - 17.0, row.center().y + 4.0),
                        ];
                        painter.add(egui::Shape::convex_polygon(
                            arrow.to_vec(),
                            arrow_color,
                            Stroke::NONE,
                        ));
                        y += 27.0;
                    }
                }
            }
        });

    popup_rects.push(rect);
    if let Some(index) = hovered_child {
        submenu.truncate(depth);
        submenu.push(index);
    }
    if let Some(&index) = submenu.get(depth) {
        if let Some(MenuNode::Submenu { children, width, .. }) = entries.get(index) {
            if !children.is_empty() {
                let child_width = *width;
                let mut child_top = rect.top() + 7.0;
                for node in &entries[..index] {
                    child_top += node_height(node);
                }
                let child_pos = Pos2::new(rect.right() - 2.0, child_top - 7.0);
                if let Some(child_action) = paint_menu_popup(
                    ctx,
                    key,
                    children,
                    child_pos,
                    child_width,
                    submenu,
                    depth + 1,
                    popup_rects,
                ) {
                    action = Some(child_action);
                }
            }
        }
    }
    action
}

// ---------------------------------------------------------------------------
// Table / tree data
// ---------------------------------------------------------------------------

#[derive(Clone)]
struct Cell {
    text: String,
    color: Color32,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum RowToggle {
    None,
    Change(u32),
    HistoryRoot,
}

#[derive(Clone)]
struct TableRow {
    cells: Vec<Cell>,
    icon: Option<&'static str>,
    depth: usize,
    expandable: bool,
    expanded: bool,
    span_all: bool,
    toggle: RowToggle,
    change: Option<u32>,
    status: Option<FileStatus>,
    stale: bool,
    path: Option<String>,
}

impl TableRow {
    fn new(cells: Vec<Cell>, icon: Option<&'static str>) -> Self {
        Self {
            cells,
            icon,
            depth: 0,
            expandable: false,
            expanded: false,
            span_all: false,
            toggle: RowToggle::None,
            change: None,
            status: None,
            stale: false,
            path: None,
        }
    }

    fn tree(
        mut self,
        depth: usize,
        expanded: bool,
        toggle: RowToggle,
        change: Option<u32>,
    ) -> Self {
        self.depth = depth;
        self.expandable = true;
        self.expanded = expanded;
        self.toggle = toggle;
        self.change = change;
        self
    }

    fn indent(mut self, depth: usize, change: Option<u32>) -> Self {
        self.depth = depth;
        self.change = change;
        self
    }

    fn span_all(mut self) -> Self {
        self.span_all = true;
        self
    }

    fn with_change(mut self, change: u32) -> Self {
        self.change = Some(change);
        self
    }

    fn with_status(mut self, status: FileStatus, stale: bool) -> Self {
        self.status = Some(status);
        self.stale = stale;
        self
    }

    fn with_path(mut self, path: impl Into<String>) -> Self {
        self.path = Some(path.into());
        self
    }
}

fn empty_items_row(columns: usize) -> Vec<TableRow> {
    let mut cells = vec![cell_colored("No Items Available", TEXT_DIM)];
    for _ in 1..columns.max(1) {
        cells.push(cell(""));
    }
    vec![TableRow::new(cells, None)]
}

/// Builds a full-schema cell vector in canonical column order. Callers pass
/// only the columns they can fill; every other column renders empty. This is
/// what keeps cells aligned after columns are hidden or moved.
fn cells_for(columns: &[Column], values: &[(&str, Cell)]) -> Vec<Cell> {
    columns
        .iter()
        .map(|column| {
            values
                .iter()
                .find(|(id, _)| *id == column.id)
                .map(|(_, cell)| cell.clone())
                .unwrap_or_else(|| cell(""))
        })
        .collect()
}

fn cell(text: impl Into<String>) -> Cell {
    Cell {
        text: text.into(),
        color: TEXT_SOFT,
    }
}

fn cell_colored(text: impl Into<String>, color: Color32) -> Cell {
    Cell {
        text: text.into(),
        color,
    }
}

fn file_status_label(status: FileStatus) -> &'static str {
    match status {
        FileStatus::Untracked => "untracked",
        FileStatus::Current => "current",
        FileStatus::NotLatest => "not latest",
        FileStatus::CheckedOut => "checked out",
        FileStatus::MarkedAdd => "add",
        FileStatus::MarkedDelete => "delete",
    }
}

#[derive(Clone)]
struct TreeNode {
    id: String,
    name: String,
    suffix: String,
    icon: &'static str,
    workspace_path: String,
    depot_path: String,
    is_file: bool,
    status: Option<FileStatus>,
    stale: bool,
    children: Vec<TreeNode>,
}

#[derive(Clone)]
struct TreeSelection {
    id: String,
    name: String,
    workspace_path: String,
    depot_path: String,
    is_file: bool,
}

#[derive(Clone)]
struct FilterRow {
    field: usize,
    op: usize,
    value: String,
}

#[derive(Clone)]
struct FilterState {
    expanded: bool,
    rows: Vec<FilterRow>,
    show_shelved: bool,
    show_stream_check: bool,
    stream_contains: bool,
    workspace_only: bool,
    match_case: bool,
    show_deleted: bool,
    whitespace: usize,
    context_lines: usize,
}

impl FilterState {
    fn new(tab: MainTab) -> Self {
        let rows = match tab {
            MainTab::Pending => vec![
                FilterRow {
                    field: 0,
                    op: 0,
                    value: String::new(),
                },
                FilterRow {
                    field: 1,
                    op: 0,
                    value: String::new(),
                },
            ],
            MainTab::Workspaces | MainTab::Branches | MainTab::Labels => vec![FilterRow {
                field: 0,
                op: 0,
                value: String::new(),
            }],
            MainTab::Submitted => vec![
                FilterRow {
                    field: 0,
                    op: 0,
                    value: String::new(),
                },
                FilterRow {
                    field: 1,
                    op: 0,
                    value: String::new(),
                },
            ],
            MainTab::Streams => vec![FilterRow {
                field: 0,
                op: 0,
                value: String::new(),
            }],
            MainTab::Files
            | MainTab::History
            | MainTab::Jobs
            | MainTab::StreamGraph => Vec::new(),
        };
        Self {
            expanded: true,
            rows,
            show_shelved: false,
            show_stream_check: false,
            stream_contains: true,
            workspace_only: false,
            match_case: false,
            show_deleted: false,
            whitespace: 1,
            context_lines: 1,
        }
    }

    /// Boolean filter options packed into one value so a new option is an
    /// additive bit rather than another settings key.
    fn flags(&self) -> u32 {
        (self.show_shelved as u32)
            | ((self.show_stream_check as u32) << 1)
            | ((self.stream_contains as u32) << 2)
            | ((self.workspace_only as u32) << 3)
            | ((self.match_case as u32) << 4)
            | ((self.show_deleted as u32) << 5)
    }

    fn set_flags(&mut self, flags: u32) {
        self.show_shelved = flags & (1 << 0) != 0;
        self.show_stream_check = flags & (1 << 1) != 0;
        self.stream_contains = flags & (1 << 2) != 0;
        self.workspace_only = flags & (1 << 3) != 0;
        self.match_case = flags & (1 << 4) != 0;
        self.show_deleted = flags & (1 << 5) != 0;
    }
}

fn escape_filter_value(value: &str) -> String {
    let mut out = String::with_capacity(value.len());
    for ch in value.chars() {
        match ch {
            '\\' => out.push_str("\\\\"),
            '|' => out.push_str("\\|"),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            _ => out.push(ch),
        }
    }
    out
}

fn unescape_filter_value(value: &str) -> String {
    let mut out = String::with_capacity(value.len());
    let mut chars = value.chars();
    while let Some(ch) = chars.next() {
        if ch != '\\' {
            out.push(ch);
            continue;
        }
        match chars.next() {
            Some('n') => out.push('\n'),
            Some('r') => out.push('\r'),
            Some(other) => out.push(other),
            None => out.push('\\'),
        }
    }
    out
}

/// Splits filter rows on unescaped `|`, preserving `\|` for the value
/// unescaper. Plain `str::split` would break values containing the delimiter.
fn split_filter_rows(text: &str) -> Vec<String> {
    let mut rows = Vec::new();
    let mut current = String::new();
    let mut chars = text.chars();
    while let Some(ch) = chars.next() {
        if ch == '\\' {
            current.push(ch);
            if let Some(next) = chars.next() {
                current.push(next);
            }
        } else if ch == '|' {
            rows.push(std::mem::take(&mut current));
        } else {
            current.push(ch);
        }
    }
    rows.push(current);
    rows
}

/// `expanded;flags;whitespace;context;field:op:value|...`
fn encode_filter_state(state: &FilterState) -> String {
    let rows = state
        .rows
        .iter()
        .map(|row| format!("{}:{}:{}", row.field, row.op, escape_filter_value(&row.value)))
        .collect::<Vec<_>>()
        .join("|");
    format!(
        "{};{};{};{};{}",
        state.expanded as u8,
        state.flags(),
        state.whitespace,
        state.context_lines,
        rows
    )
}

fn decode_filter_state(text: &str) -> Option<FilterState> {
    let mut parts = text.splitn(5, ';');
    let expanded = parse_bool(parts.next()?)?;
    let flags = parts.next()?.trim().parse::<u32>().ok()?;
    let whitespace = parts.next()?.trim().parse::<usize>().ok()?;
    let context_lines = parts.next()?.trim().parse::<usize>().ok()?;
    let rows_text = parts.next()?;
    let mut rows = Vec::new();
    if !rows_text.is_empty() {
        for row in split_filter_rows(rows_text) {
            if row.is_empty() {
                continue;
            }
            let mut fields = row.splitn(3, ':');
            let field = fields.next()?.trim().parse::<usize>().ok()?;
            let op = fields.next()?.trim().parse::<usize>().ok()?;
            let value = unescape_filter_value(fields.next()?);
            rows.push(FilterRow { field, op, value });
        }
    }
    let mut state = FilterState::new(MainTab::Files);
    state.expanded = expanded;
    state.rows = rows;
    state.set_flags(flags);
    state.whitespace = whitespace;
    state.context_lines = context_lines;
    Some(state)
}

// ---------------------------------------------------------------------------
// App
// ---------------------------------------------------------------------------

struct App {
    server: String,
    user: String,
    client: String,
    cwd: String,
    password: String,
    insecure: bool,

    files: Vec<FileEntry>,
    pending: Vec<FileEntry>,
    pending_changes: Vec<ChangeEntry>,
    have: BTreeMap<String, u32>,
    /// Depot -> workspace path from the `have` reply, used to write an accepted
    /// resolve source back to the local file.
    have_local: BTreeMap<String, String>,
    changes: Vec<ChangeEntry>,
    workspaces: Vec<WorkspaceEntry>,
    streams: Vec<StreamEntry>,

    selected_row: [Option<usize>; 10],
    selected_rows: [BTreeSet<usize>; 10],
    selection_anchor: [Option<usize>; 10],
    selected_change: Option<u32>,
    selected_change_row: Option<usize>,
    pending_reselect: Option<u32>,
    selected_tree: Option<TreeSelection>,

    active_tab: MainTab,
    open_tabs: Vec<MainTab>,
    left_tab: LeftTab,
    detail_tab: usize,
    details_expanded: [bool; 10],

    address: String,
    log_filter: String,
    file_view_list: bool,
    stream_view_tree: bool,
    workspace_choice: String,
    depot_type: usize,
    expanded_changes: BTreeSet<u32>,
    history_root_expanded: bool,
    dashboard_open: bool,
    bottom_tab: BottomTab,
    jobs_keyword: String,
    jobs_paths: String,
    stream_graph_checked: bool,

    filters: [FilterState; 10],
    expanded: BTreeSet<String>,
    column_state: [Vec<ColumnState>; 10],
    history_file_state: Vec<ColumnState>,
    sort_col: [usize; 10],
    sort_asc: [bool; 10],
    history_file_sort_col: usize,
    history_file_sort_asc: bool,
    column_chooser: Option<ColumnChooser>,

    workspace_editor: Option<WorkspaceEditor>,
    workspace_geometry: Option<Rect>,
    workspace_sections: WorkspaceSections,
    diff: DiffWindow,
    resolve: ResolveWindow,

    submit: Option<SubmitState>,
    submit_stage: SubmitStage,
    submit_after_save: bool,
    submit_errors: Vec<String>,
    submit_fstat_buf: BTreeMap<String, String>,
    /// Output from the running move/filetype/properties command; the dialogs
    /// keep these errors visible instead of closing on failure.
    file_op_errors: Vec<String>,
    fstat_buf: BTreeMap<String, String>,
    fstat_records: Vec<BTreeMap<String, String>>,
    /// Set after a rename so the pending chain finishes with a Files refresh.
    refresh_workspace_after_file_op: bool,
    /// Source workspace files for move/delete pairs. A rename keeps the old
    /// file until submit because this core reads the source during submit;
    /// the entry is deleted only after a successful submit that included it.
    move_source_locals: BTreeMap<String, String>,
    pending_editor: Option<PendingEditor>,
    pending_move: Option<PendingMove>,
    rename_dialog: Option<RenameDialog>,
    filetype_dialog: Option<FiletypeDialog>,
    properties_dialog: Option<PropertiesDialog>,
    /// One-shot target supplied by a context-menu action so a stale tree/table
    /// selection cannot redirect a menu command to another file.
    action_target: Option<FileTarget>,
    shelves: BTreeMap<u32, ShelfInfo>,
    shelf_scan: BTreeSet<u32>,
    shelf_errors: Vec<String>,
    shelf_stage: ShelfStage,
    shelve: Option<ShelveDialog>,
    unshelve: Option<UnshelveDialog>,
    delete_shelf_confirm: Option<DeleteShelfConfirm>,
    refresh_workspace_after_shelf: bool,
    refresh_workspace_after_resolve: bool,
    shelve_geometry: Option<Rect>,
    unshelve_geometry: Option<Rect>,
    rename_geometry: Option<Rect>,
    filetype_geometry: Option<Rect>,
    properties_geometry: Option<Rect>,
    shelve_revert_after: bool,
    unshelve_delete_after: bool,
    confirm_delete_change: Option<u32>,
    deferred_editor_spec: Option<u32>,
    editor_reload_jobs: Option<u32>,
    created_change: Option<u32>,
    deleting_change: Option<u32>,
    confirm_delete: Option<String>,
    add_open: bool,
    add_path: String,
    connection_open: bool,
    preferences_open: bool,
    search_open: bool,
    search_text: String,
    reconcile_open: bool,
    reconcile_preview: bool,
    about_open: bool,
    log_filter_open: bool,
    preferences_page: usize,
    pref_launch: u8,
    pref_ip_tickets: bool,
    pref_logoff_close: bool,
    pref_no_expand: bool,
    pref_auto_updates: bool,
    pref_usage_data: bool,
    pref_autoreconnect: bool,
    pref_reconnect_secs: String,
    pref_dates: usize,
    pref_time: usize,
    pref_icon_mode: u8,
    pref_icon_scale: f32,
    pref_scheme: usize,
    pref_language: usize,
    pref_encoding: bool,
    pref_encoding_value: usize,
    pref_merge_encoding: bool,
    pref_show_fixed_fonts: bool,
    pref_show_item_count: bool,
    new_workspace_open: bool,
    nw_name: String,
    nw_root: String,
    nw_switch: bool,
    unloaded_open: bool,

    show_toolbar: bool,
    show_address: bool,
    show_left: bool,
    show_details: bool,
    show_tabs: bool,
    show_log: bool,
    left_width: f32,
    bottom_height: f32,
    window_size: Vec2,
    ui_dirty: bool,
    ui_dirty_since: std::time::Instant,
    exit_requested: bool,
    started: bool,
    startup_tab: Option<MainTab>,
    configured: bool,
    workspace_check: bool,
    live_data: bool,
    connected: bool,
    tear_off: bool,

    open_menu: Option<usize>,
    menu_submenu: Vec<usize>,
    menu_title_rects: Vec<Rect>,
    context: Option<CtxMenu>,
    nav_popup: Option<NavPopup>,
    workspace_combo_open: bool,
    address_combo_open: bool,
    add_tab_open: bool,
    view_mode_open: bool,
    activity_open: bool,
    last_title: String,
    workspace_combo_rect: Rect,
    address_field_rect: Rect,
    add_tab_rect: Rect,
    view_mode_rect: Rect,

    log: Vec<LogLine>,
    busy: Option<Job>,
    rx: Option<Receiver<UiEvent>>,
    status: String,
    activity: VecDeque<ActivityEntry>,
    activity_seq: u64,
    active_activity: Option<u64>,
    queued: VecDeque<QueuedCommand>,
    in_finish: bool,
    errors: ErrorState,
    refresh_interval_secs: u64,
    next_refresh: Instant,
    last_refresh: Option<Instant>,
    ctx: egui::Context,
}

#[derive(Clone)]
struct CtxMenu {
    pos: Pos2,
    kind: CtxKind,
    target: String,
    name: String,
    workspace_path: String,
    depot_path: String,
    tracked: bool,
    paths: Vec<String>,
    change: Option<u32>,
    submenu: Vec<usize>,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum CtxKind {
    TreeFolder,
    TreeFile,
    FileRow,
    PendingRow,
    PendingFile,
    StreamRow,
    WorkspaceRow,
    Tab,
    RevisionCell,
    LogTab,
    TableHeader,
    LogArea,
}

#[derive(Clone)]
struct NavPopup {
    pos: Pos2,
    entries: Vec<MenuNode>,
}

/// A stay-open column chooser opened from a table header. The schema is locked
/// to the set that was active when the menu opened (History has two).
#[derive(Clone, Copy)]
struct ColumnChooser {
    tab: MainTab,
    history_file: bool,
    pos: Pos2,
}

impl App {
    fn new(ctx: egui::Context) -> Self {
        install_fonts(&ctx);
        configure_style(&ctx);
        egui_extras::install_image_loaders(&ctx);
        let settings = load_settings();
        // UI-only keys must not make an unconfigured install look connected.
        let configured = settings.keys().any(|key| !key.starts_with("ui."));
        let setting = |key: &str, default: String| settings.get(key).cloned().unwrap_or(default);
        let (saved_window_w, saved_window_h) = saved_window_size(&settings);
        let refresh_interval_secs = settings
            .get("ui.refresh.interval")
            .and_then(|value| value.trim().parse::<u64>().ok())
            .filter(|value| *value <= MAX_REFRESH_SECS)
            .unwrap_or(DEFAULT_REFRESH_SECS);
        let filters: [FilterState; 10] = std::array::from_fn(|index| {
            FilterState::new(MainTab::ALL_TABS[index])
        });
        let ui_version_ok =
            settings.get("ui.version").map(String::as_str) == Some(UI_VERSION);
        let mut column_state: [Vec<ColumnState>; 10] = Default::default();
        for tab in MainTab::ALL_TABS {
            let columns = tab.columns();
            column_state[tab.index()] = if ui_version_ok {
                load_column_state(
                    &settings,
                    &format!("ui.view.{}", tab.persist_key()),
                    &columns,
                )
            } else {
                default_column_state(&columns)
            };
        }
        let history_file_state = if ui_version_ok {
            load_column_state(&settings, "ui.view.historyfile", &history_file_columns())
        } else {
            default_column_state(&history_file_columns())
        };
        let mut expanded = BTreeSet::new();
        expanded.insert("depot:".to_string());
        expanded.insert("ws:".to_string());
        let initial = initial_tab();
        let dashboard_requested = std::env::var("FORCECRAFT_GUI_TAB")
            .map(|value| value.eq_ignore_ascii_case("dashboard"))
            .unwrap_or(false);
        let mut open_tabs = MainTab::ALL.to_vec();
        if !open_tabs.contains(&initial) {
            open_tabs.push(initial);
        }
        let mut app = Self {
            server: setting(
                "server",
                std::env::var("P4PORT").unwrap_or_else(|_| "localhost:1666".to_string()),
            ),
            user: setting(
                "user",
                std::env::var("P4USER").unwrap_or_else(|_| {
                    std::env::var("USER")
                        .or_else(|_| std::env::var("USERNAME"))
                        .unwrap_or_else(|_| "user".to_string())
                }),
            ),
            client: setting(
                "client",
                std::env::var("P4CLIENT").unwrap_or_else(|_| "workspace".to_string()),
            ),
            cwd: setting(
                "cwd",
                std::env::current_dir()
                    .map(|p| p.display().to_string())
                    .unwrap_or_else(|_| ".".to_string()),
            ),
            password: std::env::var("P4PASSWD").unwrap_or_default(),
            insecure: settings
                .get("insecure")
                .map(|value| value == "1" || value.eq_ignore_ascii_case("true"))
                .unwrap_or(false),
            files: Vec::new(),
            pending: Vec::new(),
            pending_changes: Vec::new(),
            have: BTreeMap::new(),
            have_local: BTreeMap::new(),
            changes: Vec::new(),
            workspaces: Vec::new(),
            streams: Vec::new(),
            selected_row: [None; 10],
            selected_rows: std::array::from_fn(|_| BTreeSet::new()),
            selection_anchor: [None; 10],
            selected_change: None,
            selected_change_row: None,
            pending_reselect: None,
            selected_tree: None,
            active_tab: initial,
            open_tabs,
            left_tab: if std::env::var("FORCECRAFT_GUI_LEFT")
                .map(|value| value.eq_ignore_ascii_case("workspace"))
                .unwrap_or(false)
            {
                LeftTab::Workspace
            } else {
                LeftTab::Depot
            },
            detail_tab: 0,
            details_expanded: [false; 10],
            address: String::new(),
            log_filter: String::new(),
            file_view_list: true,
            stream_view_tree: true,
            workspace_choice: String::new(),
            depot_type: 0,
            expanded_changes: BTreeSet::new(),
            history_root_expanded: true,
            dashboard_open: dashboard_requested,
            bottom_tab: if dashboard_requested {
                BottomTab::Dashboard
            } else {
                BottomTab::Log
            },
            jobs_keyword: String::new(),
            jobs_paths: String::new(),
            stream_graph_checked: true,
            filters,
            expanded,
            column_state,
            history_file_state,
            sort_col: [0; 10],
            sort_asc: [
                true, true, false, true, false, true, true, true, true, true,
            ],
            history_file_sort_col: 0,
            history_file_sort_asc: true,
            column_chooser: None,
            workspace_editor: None,
            workspace_geometry: None,
            workspace_sections: WorkspaceSections::default(),
            diff: DiffWindow::default(),
            resolve: ResolveWindow::default(),
            submit: None,
            submit_stage: SubmitStage::Idle,
            submit_after_save: false,
            submit_errors: Vec::new(),
            submit_fstat_buf: BTreeMap::new(),
            file_op_errors: Vec::new(),
            fstat_buf: BTreeMap::new(),
            fstat_records: Vec::new(),
            refresh_workspace_after_file_op: false,
            move_source_locals: BTreeMap::new(),
            pending_editor: None,
            pending_move: None,
            rename_dialog: None,
            filetype_dialog: None,
            properties_dialog: None,
            action_target: None,
            shelves: BTreeMap::new(),
            shelf_scan: BTreeSet::new(),
            shelf_errors: Vec::new(),
            shelf_stage: ShelfStage::Idle,
            shelve: None,
            unshelve: None,
            delete_shelf_confirm: None,
            refresh_workspace_after_shelf: false,
            refresh_workspace_after_resolve: false,
            shelve_geometry: None,
            unshelve_geometry: None,
            rename_geometry: None,
            filetype_geometry: None,
            properties_geometry: None,
            shelve_revert_after: false,
            unshelve_delete_after: false,
            confirm_delete_change: None,
            deferred_editor_spec: None,
            editor_reload_jobs: None,
            created_change: None,
            deleting_change: None,
            confirm_delete: None,
            add_open: false,
            add_path: String::new(),
            connection_open: !configured,
            preferences_open: false,
            search_open: false,
            search_text: String::new(),
            reconcile_open: false,
            reconcile_preview: false,
            about_open: false,
            log_filter_open: false,
            preferences_page: 0,
            pref_launch: 2,
            pref_ip_tickets: false,
            pref_logoff_close: false,
            pref_no_expand: false,
            pref_auto_updates: true,
            pref_usage_data: false,
            pref_autoreconnect: true,
            pref_reconnect_secs: "30".to_string(),
            pref_dates: 0,
            pref_time: 0,
            pref_icon_mode: 0,
            pref_icon_scale: 0.5,
            pref_scheme: 1,
            pref_language: 0,
            pref_encoding: false,
            pref_encoding_value: 0,
            pref_merge_encoding: false,
            pref_show_fixed_fonts: true,
            pref_show_item_count: true,
            new_workspace_open: false,
            nw_name: String::new(),
            nw_root: String::new(),
            nw_switch: true,
            unloaded_open: false,
            show_toolbar: true,
            show_address: true,
            show_left: true,
            show_details: true,
            show_tabs: true,
            show_log: true,
            left_width: 789.0,
            bottom_height: 273.0,
            window_size: Vec2::new(saved_window_w, saved_window_h),
            ui_dirty: false,
            ui_dirty_since: std::time::Instant::now(),
            exit_requested: false,
            started: false,
            startup_tab: None,
            configured,
            workspace_check: false,
            live_data: true,
            connected: false,
            tear_off: true,
            open_menu: None,
            menu_submenu: Vec::new(),
            menu_title_rects: Vec::new(),
            context: None,
            nav_popup: None,
            workspace_combo_open: false,
            address_combo_open: false,
            add_tab_open: false,
            view_mode_open: false,
            activity_open: false,
            last_title: String::new(),
            workspace_combo_rect: Rect::NOTHING,
            address_field_rect: Rect::NOTHING,
            add_tab_rect: Rect::NOTHING,
            view_mode_rect: Rect::NOTHING,
            log: Vec::new(),
            busy: None,
            rx: None,
            status: "Ready".to_string(),
            activity: VecDeque::new(),
            activity_seq: 0,
            active_activity: None,
            queued: VecDeque::new(),
            in_finish: false,
            errors: ErrorState::default(),
            refresh_interval_secs,
            next_refresh: Instant::now() + Duration::from_secs(refresh_interval_secs),
            last_refresh: None,
            ctx,
        };
        // Load saved layout/tabs/per-view state before the first frame. Missing
        // or malformed values are ignored, leaving the defaults above intact.
        app.restore_ui_state(&settings);
        app
    }

    fn demo_mode(&self) -> bool {
        false
    }

    fn demo_user(&self) -> &str {
        &self.user
    }

    fn demo_workspace(&self) -> &str {
        &self.client
    }

    fn config(&self, input_spec: Option<String>) -> Result<Config, String> {
        let addr = net::ServerAddr::parse(&self.server)?;
        Ok(Config {
            addr,
            user: self.user.trim().to_string(),
            client: self.client.trim().to_string(),
            cwd: self.cwd.clone(),
            host: net::hostname(),
            insecure: self.insecure,
            password: if self.password.is_empty() {
                None
            } else {
                Some(self.password.clone())
            },
            input_spec,
            verbose: false,
            tickets: net::tickets_path(),
            trust: net::trust_path(),
        })
    }

    fn persist_settings(&mut self) {
        // Merge into the existing store so keys written by other features are
        // not lost when one part of the UI saves.
        let mut values = load_settings();
        values.insert("server".to_string(), self.server.clone());
        values.insert("user".to_string(), self.user.clone());
        values.insert("client".to_string(), self.client.clone());
        values.insert("cwd".to_string(), self.cwd.clone());
        values.insert(
            "insecure".to_string(),
            if self.insecure { "1" } else { "0" }.to_string(),
        );
        match save_settings(&values) {
            Ok(()) => self.status = "Settings saved".to_string(),
            Err(error) => self.push(format!("fcc: {error}"), true),
        }
    }

    /// Applies the saved UI snapshot (see the encoding note near
    /// `load_settings`). Every lookup is optional and every parse is fallible;
    /// a corrupt value simply leaves the in-memory default in place.
    fn restore_ui_state(&mut self, settings: &std::collections::HashMap<String, String>) {
        if settings.get("ui.version").map(String::as_str) != Some(UI_VERSION) {
            return;
        }

        // Open tabs in saved order. Unknown/duplicate keys are dropped. If the
        // whole list is unusable, keep the default tab set.
        if let Some(raw) = settings.get("ui.tabs") {
            let mut tabs = Vec::new();
            for part in raw.split(',') {
                if let Some(tab) = MainTab::from_persist_key(part) {
                    if !tabs.contains(&tab) {
                        tabs.push(tab);
                    }
                }
            }
            if !tabs.is_empty() {
                self.open_tabs = tabs;
            }
        }
        // The current tab must be one of the restored tabs.
        let saved_current = settings
            .get("ui.current_tab")
            .and_then(|value| MainTab::from_persist_key(value));
        match saved_current {
            Some(tab) if self.open_tabs.contains(&tab) => self.active_tab = tab,
            _ => {
                if !self.open_tabs.contains(&self.active_tab) {
                    if let Some(first) = self.open_tabs.first().copied() {
                        self.active_tab = first;
                    }
                }
            }
        }

        // Window/splitter geometry. Details is an expand/collapse pane rather
        // than a splitter in this model, so only its expanded flag is restored.
        if let Some(width) = settings
            .get("ui.left_width")
            .and_then(|value| value.parse::<f32>().ok())
            .filter(|value| value.is_finite())
        {
            self.left_width = width.clamp(300.0, 1400.0);
        }
        if let Some(height) = settings
            .get("ui.bottom_height")
            .and_then(|value| value.parse::<f32>().ok())
            .filter(|value| value.is_finite())
        {
            self.bottom_height = height.clamp(120.0, 620.0);
        }

        // Error-window geometry. The interval itself is loaded before `Self`
        // exists (it also seeds the first timer), so only the window rectangle
        // is restored here. Each field falls back independently.
        let error_x = parse_setting_f32(settings, "ui.error.x", -10000.0, 10000.0)
            .unwrap_or(ERROR_DEFAULT_POS.0);
        let error_y = parse_setting_f32(settings, "ui.error.y", -10000.0, 10000.0)
            .unwrap_or(ERROR_DEFAULT_POS.1);
        let error_w = parse_setting_f32(settings, "ui.error.w", 480.0, 5000.0)
            .unwrap_or(ERROR_DEFAULT_SIZE.0);
        let error_h = parse_setting_f32(settings, "ui.error.h", 280.0, 4000.0)
            .unwrap_or(ERROR_DEFAULT_SIZE.1);
        self.errors.geometry = Some(Rect::from_min_size(
            Pos2::new(error_x, error_y),
            Vec2::new(error_w, error_h),
        ));

        // Diff window geometry, splitter and mode. Each key falls back
        // independently so one malformed value cannot discard the rest.
        let diff_x = parse_setting_f32(settings, "ui.diff.x", -10000.0, 10000.0)
            .unwrap_or(DIFF_DEFAULT_POS.0);
        let diff_y = parse_setting_f32(settings, "ui.diff.y", -10000.0, 10000.0)
            .unwrap_or(DIFF_DEFAULT_POS.1);
        let diff_w = parse_setting_f32(settings, "ui.diff.w", 480.0, 5000.0)
            .unwrap_or(DIFF_DEFAULT_SIZE.0);
        let diff_h = parse_setting_f32(settings, "ui.diff.h", 280.0, 4000.0)
            .unwrap_or(DIFF_DEFAULT_SIZE.1);
        self.diff.geometry = Some(Rect::from_min_size(
            Pos2::new(diff_x, diff_y),
            Vec2::new(diff_w, diff_h),
        ));
        if let Some(mode) = settings
            .get("ui.diff.whitespace")
            .and_then(|value| DiffWhitespace::from_key(value))
        {
            self.diff.whitespace = mode;
        }
        if let Some(combined) = settings.get("ui.diff.combined").and_then(|value| parse_bool(value)) {
            self.diff.combined = combined;
        }
        if let Some(split) = parse_setting_f32(settings, "ui.diff.split", 0.2, 0.8) {
            self.diff.split = split;
        }
        if let Some(chunks) = settings.get("ui.diff.chunks").and_then(|value| parse_bool(value)) {
            self.diff.show_chunks = chunks;
        }

        // Resolve window geometry, splitters, page and saved auto strategy.
        // Each key is independent so a malformed value keeps the defaults.
        let resolve_x = parse_setting_f32(settings, "ui.resolve.x", -10000.0, 10000.0)
            .unwrap_or(RESOLVE_DEFAULT_POS.0);
        let resolve_y = parse_setting_f32(settings, "ui.resolve.y", -10000.0, 10000.0)
            .unwrap_or(RESOLVE_DEFAULT_POS.1);
        let resolve_w = parse_setting_f32(settings, "ui.resolve.w", 760.0, 5000.0)
            .unwrap_or(RESOLVE_DEFAULT_SIZE.0);
        let resolve_h = parse_setting_f32(settings, "ui.resolve.h", 480.0, 4000.0)
            .unwrap_or(RESOLVE_DEFAULT_SIZE.1);
        self.resolve.geometry = Some(Rect::from_min_size(
            Pos2::new(resolve_x, resolve_y),
            Vec2::new(resolve_w, resolve_h),
        ));
        if let Some(split) = parse_setting_f32(settings, "ui.resolve.split", 0.18, 0.55) {
            self.resolve.split = split;
        }
        if let Some(split) = parse_setting_f32(settings, "ui.resolve.diff_split", 0.2, 0.8) {
            self.resolve.diff_split = split;
        }
        if let Some(page) = settings
            .get("ui.resolve.page")
            .and_then(|value| ResolvePage::from_key(value))
        {
            self.resolve.page = page;
        }
        if let Some(combined) = settings
            .get("ui.resolve.combined")
            .and_then(|value| parse_bool(value))
        {
            self.resolve.diff_combined = combined;
        }
        if let Some(mode) = settings
            .get("ui.resolve.whitespace")
            .and_then(|value| DiffWhitespace::from_key(value))
        {
            self.resolve.diff_whitespace = mode;
        }
        let save_default = settings
            .get("ui.resolve.save_default")
            .and_then(|value| parse_bool(value))
            .unwrap_or(false);
        self.resolve.save_default = save_default;
        if save_default {
            if let Some(strategy) = settings
                .get("ui.resolve.pref")
                .and_then(|value| ResolveStrategy::from_key(value))
            {
                self.resolve.strategy = strategy;
            }
        }

        let shelve_x = parse_setting_f32(settings, "ui.shelve.x", -10000.0, 10000.0)
            .unwrap_or(SHELVE_DEFAULT_POS.0);
        let shelve_y = parse_setting_f32(settings, "ui.shelve.y", -10000.0, 10000.0)
            .unwrap_or(SHELVE_DEFAULT_POS.1);
        let shelve_w = parse_setting_f32(settings, "ui.shelve.w", 480.0, 5000.0)
            .unwrap_or(SHELVE_DEFAULT_SIZE.0);
        let shelve_h = parse_setting_f32(settings, "ui.shelve.h", 320.0, 4000.0)
            .unwrap_or(SHELVE_DEFAULT_SIZE.1);
        self.shelve_geometry = Some(Rect::from_min_size(
            Pos2::new(shelve_x, shelve_y),
            Vec2::new(shelve_w, shelve_h),
        ));
        if let Some(value) = settings
            .get("ui.shelve.revert_after")
            .and_then(|value| parse_bool(value))
        {
            self.shelve_revert_after = value;
        }
        let unshelve_x = parse_setting_f32(settings, "ui.unshelve.x", -10000.0, 10000.0)
            .unwrap_or(UNSHELVE_DEFAULT_POS.0);
        let unshelve_y = parse_setting_f32(settings, "ui.unshelve.y", -10000.0, 10000.0)
            .unwrap_or(UNSHELVE_DEFAULT_POS.1);
        let unshelve_w = parse_setting_f32(settings, "ui.unshelve.w", 480.0, 5000.0)
            .unwrap_or(UNSHELVE_DEFAULT_SIZE.0);
        let unshelve_h = parse_setting_f32(settings, "ui.unshelve.h", 320.0, 4000.0)
            .unwrap_or(UNSHELVE_DEFAULT_SIZE.1);
        self.unshelve_geometry = Some(Rect::from_min_size(
            Pos2::new(unshelve_x, unshelve_y),
            Vec2::new(unshelve_w, unshelve_h),
        ));
        if let Some(value) = settings
            .get("ui.unshelve.delete_after")
            .and_then(|value| parse_bool(value))
        {
            self.unshelve_delete_after = value;
        }

        // Rename/filetype/properties geometry (P0-8). These dialogs hold no
        // persisted options: values come from the selected file each time.
        let rename_x = parse_setting_f32(settings, "ui.rename.x", -10000.0, 10000.0)
            .unwrap_or(RENAME_DEFAULT_POS.0);
        let rename_y = parse_setting_f32(settings, "ui.rename.y", -10000.0, 10000.0)
            .unwrap_or(RENAME_DEFAULT_POS.1);
        let rename_w = parse_setting_f32(settings, "ui.rename.w", 420.0, 5000.0)
            .unwrap_or(RENAME_DEFAULT_SIZE.0);
        let rename_h = parse_setting_f32(settings, "ui.rename.h", 220.0, 4000.0)
            .unwrap_or(RENAME_DEFAULT_SIZE.1);
        self.rename_geometry = Some(Rect::from_min_size(
            Pos2::new(rename_x, rename_y),
            Vec2::new(rename_w, rename_h),
        ));
        let filetype_x = parse_setting_f32(settings, "ui.filetype.x", -10000.0, 10000.0)
            .unwrap_or(FILETYPE_DEFAULT_POS.0);
        let filetype_y = parse_setting_f32(settings, "ui.filetype.y", -10000.0, 10000.0)
            .unwrap_or(FILETYPE_DEFAULT_POS.1);
        let filetype_w = parse_setting_f32(settings, "ui.filetype.w", 400.0, 5000.0)
            .unwrap_or(FILETYPE_DEFAULT_SIZE.0);
        let filetype_h = parse_setting_f32(settings, "ui.filetype.h", 280.0, 4000.0)
            .unwrap_or(FILETYPE_DEFAULT_SIZE.1);
        self.filetype_geometry = Some(Rect::from_min_size(
            Pos2::new(filetype_x, filetype_y),
            Vec2::new(filetype_w, filetype_h),
        ));
        let properties_x = parse_setting_f32(settings, "ui.properties.x", -10000.0, 10000.0)
            .unwrap_or(PROPERTIES_DEFAULT_POS.0);
        let properties_y = parse_setting_f32(settings, "ui.properties.y", -10000.0, 10000.0)
            .unwrap_or(PROPERTIES_DEFAULT_POS.1);
        let properties_w = parse_setting_f32(settings, "ui.properties.w", 420.0, 5000.0)
            .unwrap_or(PROPERTIES_DEFAULT_SIZE.0);
        let properties_h = parse_setting_f32(settings, "ui.properties.h", 300.0, 4000.0)
            .unwrap_or(PROPERTIES_DEFAULT_SIZE.1);
        self.properties_geometry = Some(Rect::from_min_size(
            Pos2::new(properties_x, properties_y),
            Vec2::new(properties_w, properties_h),
        ));

        // Workspace editor geometry and expansion. Malformed values fall back
        // to the defaults declared on `WorkspaceSections`.
        let workspace_x = parse_setting_f32(settings, "ui.workspace.x", -10000.0, 10000.0)
            .unwrap_or(WORKSPACE_DEFAULT_POS.0);
        let workspace_y = parse_setting_f32(settings, "ui.workspace.y", -10000.0, 10000.0)
            .unwrap_or(WORKSPACE_DEFAULT_POS.1);
        let workspace_w = parse_setting_f32(settings, "ui.workspace.w", 520.0, 5000.0)
            .unwrap_or(WORKSPACE_DEFAULT_SIZE.0);
        let workspace_h = parse_setting_f32(settings, "ui.workspace.h", 360.0, 4000.0)
            .unwrap_or(WORKSPACE_DEFAULT_SIZE.1);
        self.workspace_geometry = Some(Rect::from_min_size(
            Pos2::new(workspace_x, workspace_y),
            Vec2::new(workspace_w, workspace_h),
        ));
        if let Some(value) = settings
            .get("ui.workspace.details")
            .and_then(|value| parse_bool(value))
        {
            self.workspace_sections.details = value;
        }
        if let Some(value) = settings
            .get("ui.workspace.mapping")
            .and_then(|value| parse_bool(value))
        {
            self.workspace_sections.mapping = value;
        }
        if let Some(value) = settings
            .get("ui.workspace.options")
            .and_then(|value| parse_bool(value))
        {
            self.workspace_sections.options = value;
        }
        if let Some(value) = settings
            .get("ui.workspace.advanced")
            .and_then(|value| parse_bool(value))
        {
            self.workspace_sections.advanced = value;
        }

        for tab in MainTab::ALL_TABS {
            let prefix = format!("ui.view.{}", tab.persist_key());
            // Column state was reconciled in `App::new` before the table can
            // be drawn. Legacy positional widths are migrated there.
            let columns = tab.columns();
            if let Some(raw) = settings.get(&format!("{prefix}.sort")) {
                if let Some((key, ascending)) = parse_sort_state(raw) {
                    if let Some(column) = resolve_sort_key(&key, &columns) {
                        self.sort_col[tab.index()] = column;
                        self.sort_asc[tab.index()] = ascending;
                    }
                }
            }
            if let Some(raw) = settings.get(&format!("{prefix}.details")) {
                if let Some(expanded) = parse_bool(raw) {
                    self.details_expanded[tab.index()] = expanded;
                }
            }
            if let Some(raw) = settings.get(&format!("{prefix}.filter")) {
                if let Some(mut state) = decode_filter_state(raw) {
                    // Clamp saved indices to the current field/operator
                    // vocabulary so an older/newer list cannot index out of
                    // bounds.
                    let field_count = fields_for(tab).len().max(1);
                    let op_count = operators_for(tab).len().max(1);
                    for row in &mut state.rows {
                        row.field = row.field.min(field_count - 1);
                        row.op = row.op.min(op_count - 1);
                    }
                    self.filters[tab.index()] = state;
                }
            }
        }
        // History's per-file column set has its own order/widths and sort. The
        // old per-folder key is a fallback when the file-specific key has not
        // been written yet, matching the previous shared-sort behaviour.
        let history_file_columns = history_file_columns();
        if let Some(raw) = settings
            .get("ui.view.historyfile.sort")
            .or_else(|| settings.get("ui.view.history.sort"))
        {
            if let Some((key, ascending)) = parse_sort_state(raw) {
                if let Some(column) = resolve_sort_key(&key, &history_file_columns) {
                    self.history_file_sort_col = column;
                    self.history_file_sort_asc = ascending;
                }
            }
        }
    }

    fn mark_ui_dirty(&mut self) {
        self.ui_dirty = true;
        self.ui_dirty_since = std::time::Instant::now();
    }

    /// Debounced save: meaningful changes only mark dirty, and `update` writes
    /// once the user has been idle for ~350 ms (or immediately on exit). This
    /// keeps splitter/filter drags from writing the file on every frame.
    fn flush_ui_state(&mut self, force: bool) {
        if !self.ui_dirty {
            return;
        }
        if !force && self.ui_dirty_since.elapsed() < std::time::Duration::from_millis(350) {
            return;
        }
        self.ui_dirty = false;
        self.persist_ui_state();
    }

    /// Writes the versioned UI snapshot, merged into the existing settings map
    /// so unrelated/unknown keys survive. Stays quiet on success because it can
    /// run often while the user resizes or types in a filter.
    fn persist_ui_state(&mut self) {
        let mut values = load_settings();
        values.insert("ui.version".to_string(), UI_VERSION.to_string());
        values.insert(
            "ui.tabs".to_string(),
            self.open_tabs
                .iter()
                .map(|tab| tab.persist_key())
                .collect::<Vec<_>>()
                .join(","),
        );
        // During the initial load `active_tab` is temporarily forced to Files;
        // `startup_tab` holds the tab the user actually wants. Only use it if
        // the user has not closed that tab in the meantime.
        let current_tab = match self.startup_tab {
            Some(tab) if self.open_tabs.contains(&tab) => tab,
            _ => self.active_tab,
        };
        values.insert(
            "ui.current_tab".to_string(),
            current_tab.persist_key().to_string(),
        );
        values.insert(
            "ui.window_w".to_string(),
            format!("{:.0}", self.window_size.x.max(1.0)),
        );
        values.insert(
            "ui.window_h".to_string(),
            format!("{:.0}", self.window_size.y.max(1.0)),
        );
        values.insert("ui.left_width".to_string(), format!("{:.1}", self.left_width));
        values.insert(
            "ui.bottom_height".to_string(),
            format!("{:.1}", self.bottom_height),
        );
        values.insert(
            "ui.refresh.interval".to_string(),
            self.refresh_interval_secs.min(MAX_REFRESH_SECS).to_string(),
        );
        let error_rect = self.errors.geometry.unwrap_or_else(|| {
            Rect::from_min_size(
                Pos2::new(ERROR_DEFAULT_POS.0, ERROR_DEFAULT_POS.1),
                Vec2::new(ERROR_DEFAULT_SIZE.0, ERROR_DEFAULT_SIZE.1),
            )
        });
        values.insert("ui.error.x".to_string(), format!("{:.1}", error_rect.min.x));
        values.insert("ui.error.y".to_string(), format!("{:.1}", error_rect.min.y));
        values.insert(
            "ui.error.w".to_string(),
            format!("{:.1}", error_rect.width().max(1.0)),
        );
        values.insert(
            "ui.error.h".to_string(),
            format!("{:.1}", error_rect.height().max(1.0)),
        );
        let diff_rect = self.diff.geometry.unwrap_or_else(|| {
            Rect::from_min_size(
                Pos2::new(DIFF_DEFAULT_POS.0, DIFF_DEFAULT_POS.1),
                Vec2::new(DIFF_DEFAULT_SIZE.0, DIFF_DEFAULT_SIZE.1),
            )
        });
        values.insert("ui.diff.x".to_string(), format!("{:.1}", diff_rect.min.x));
        values.insert("ui.diff.y".to_string(), format!("{:.1}", diff_rect.min.y));
        values.insert(
            "ui.diff.w".to_string(),
            format!("{:.1}", diff_rect.width().max(1.0)),
        );
        values.insert(
            "ui.diff.h".to_string(),
            format!("{:.1}", diff_rect.height().max(1.0)),
        );
        values.insert(
            "ui.diff.split".to_string(),
            format!("{:.3}", self.diff.split.clamp(0.2, 0.8)),
        );
        values.insert(
            "ui.diff.combined".to_string(),
            (self.diff.combined as u8).to_string(),
        );
        values.insert(
            "ui.diff.whitespace".to_string(),
            self.diff.whitespace.key().to_string(),
        );
        values.insert(
            "ui.diff.chunks".to_string(),
            (self.diff.show_chunks as u8).to_string(),
        );
        let resolve_rect = self.resolve.geometry.unwrap_or_else(|| {
            Rect::from_min_size(
                Pos2::new(RESOLVE_DEFAULT_POS.0, RESOLVE_DEFAULT_POS.1),
                Vec2::new(RESOLVE_DEFAULT_SIZE.0, RESOLVE_DEFAULT_SIZE.1),
            )
        });
        values.insert("ui.resolve.x".to_string(), format!("{:.1}", resolve_rect.min.x));
        values.insert("ui.resolve.y".to_string(), format!("{:.1}", resolve_rect.min.y));
        values.insert(
            "ui.resolve.w".to_string(),
            format!("{:.1}", resolve_rect.width().max(1.0)),
        );
        values.insert(
            "ui.resolve.h".to_string(),
            format!("{:.1}", resolve_rect.height().max(1.0)),
        );
        values.insert(
            "ui.resolve.split".to_string(),
            format!("{:.3}", self.resolve.split.clamp(0.18, 0.55)),
        );
        values.insert(
            "ui.resolve.diff_split".to_string(),
            format!("{:.3}", self.resolve.diff_split.clamp(0.2, 0.8)),
        );
        values.insert(
            "ui.resolve.page".to_string(),
            self.resolve.page.key().to_string(),
        );
        values.insert(
            "ui.resolve.combined".to_string(),
            (self.resolve.diff_combined as u8).to_string(),
        );
        values.insert(
            "ui.resolve.whitespace".to_string(),
            self.resolve.diff_whitespace.key().to_string(),
        );
        if self.resolve.save_default {
            values.insert(
                "ui.resolve.pref".to_string(),
                self.resolve.strategy.key().to_string(),
            );
        } else {
            values.remove("ui.resolve.pref");
        }
        values.insert(
            "ui.resolve.save_default".to_string(),
            (self.resolve.save_default as u8).to_string(),
        );
        let shelve_rect = self.shelve_geometry.unwrap_or_else(|| {
            Rect::from_min_size(
                Pos2::new(SHELVE_DEFAULT_POS.0, SHELVE_DEFAULT_POS.1),
                Vec2::new(SHELVE_DEFAULT_SIZE.0, SHELVE_DEFAULT_SIZE.1),
            )
        });
        values.insert("ui.shelve.x".to_string(), format!("{:.1}", shelve_rect.min.x));
        values.insert("ui.shelve.y".to_string(), format!("{:.1}", shelve_rect.min.y));
        values.insert(
            "ui.shelve.w".to_string(),
            format!("{:.1}", shelve_rect.width().max(1.0)),
        );
        values.insert(
            "ui.shelve.h".to_string(),
            format!("{:.1}", shelve_rect.height().max(1.0)),
        );
        values.insert(
            "ui.shelve.revert_after".to_string(),
            (self.shelve_revert_after as u8).to_string(),
        );
        let unshelve_rect = self.unshelve_geometry.unwrap_or_else(|| {
            Rect::from_min_size(
                Pos2::new(UNSHELVE_DEFAULT_POS.0, UNSHELVE_DEFAULT_POS.1),
                Vec2::new(UNSHELVE_DEFAULT_SIZE.0, UNSHELVE_DEFAULT_SIZE.1),
            )
        });
        values.insert(
            "ui.unshelve.x".to_string(),
            format!("{:.1}", unshelve_rect.min.x),
        );
        values.insert(
            "ui.unshelve.y".to_string(),
            format!("{:.1}", unshelve_rect.min.y),
        );
        values.insert(
            "ui.unshelve.w".to_string(),
            format!("{:.1}", unshelve_rect.width().max(1.0)),
        );
        values.insert(
            "ui.unshelve.h".to_string(),
            format!("{:.1}", unshelve_rect.height().max(1.0)),
        );
        values.insert(
            "ui.unshelve.delete_after".to_string(),
            (self.unshelve_delete_after as u8).to_string(),
        );
        let rename_rect = self.rename_geometry.unwrap_or_else(|| {
            Rect::from_min_size(
                Pos2::new(RENAME_DEFAULT_POS.0, RENAME_DEFAULT_POS.1),
                Vec2::new(RENAME_DEFAULT_SIZE.0, RENAME_DEFAULT_SIZE.1),
            )
        });
        values.insert("ui.rename.x".to_string(), format!("{:.1}", rename_rect.min.x));
        values.insert("ui.rename.y".to_string(), format!("{:.1}", rename_rect.min.y));
        values.insert(
            "ui.rename.w".to_string(),
            format!("{:.1}", rename_rect.width().max(1.0)),
        );
        values.insert(
            "ui.rename.h".to_string(),
            format!("{:.1}", rename_rect.height().max(1.0)),
        );
        let filetype_rect = self.filetype_geometry.unwrap_or_else(|| {
            Rect::from_min_size(
                Pos2::new(FILETYPE_DEFAULT_POS.0, FILETYPE_DEFAULT_POS.1),
                Vec2::new(FILETYPE_DEFAULT_SIZE.0, FILETYPE_DEFAULT_SIZE.1),
            )
        });
        values.insert(
            "ui.filetype.x".to_string(),
            format!("{:.1}", filetype_rect.min.x),
        );
        values.insert(
            "ui.filetype.y".to_string(),
            format!("{:.1}", filetype_rect.min.y),
        );
        values.insert(
            "ui.filetype.w".to_string(),
            format!("{:.1}", filetype_rect.width().max(1.0)),
        );
        values.insert(
            "ui.filetype.h".to_string(),
            format!("{:.1}", filetype_rect.height().max(1.0)),
        );
        let properties_rect = self.properties_geometry.unwrap_or_else(|| {
            Rect::from_min_size(
                Pos2::new(PROPERTIES_DEFAULT_POS.0, PROPERTIES_DEFAULT_POS.1),
                Vec2::new(PROPERTIES_DEFAULT_SIZE.0, PROPERTIES_DEFAULT_SIZE.1),
            )
        });
        values.insert(
            "ui.properties.x".to_string(),
            format!("{:.1}", properties_rect.min.x),
        );
        values.insert(
            "ui.properties.y".to_string(),
            format!("{:.1}", properties_rect.min.y),
        );
        values.insert(
            "ui.properties.w".to_string(),
            format!("{:.1}", properties_rect.width().max(1.0)),
        );
        values.insert(
            "ui.properties.h".to_string(),
            format!("{:.1}", properties_rect.height().max(1.0)),
        );
        let workspace_rect = self.workspace_geometry.unwrap_or_else(|| {
            Rect::from_min_size(
                Pos2::new(WORKSPACE_DEFAULT_POS.0, WORKSPACE_DEFAULT_POS.1),
                Vec2::new(WORKSPACE_DEFAULT_SIZE.0, WORKSPACE_DEFAULT_SIZE.1),
            )
        });
        values.insert(
            "ui.workspace.x".to_string(),
            format!("{:.1}", workspace_rect.min.x),
        );
        values.insert(
            "ui.workspace.y".to_string(),
            format!("{:.1}", workspace_rect.min.y),
        );
        values.insert(
            "ui.workspace.w".to_string(),
            format!("{:.1}", workspace_rect.width().max(1.0)),
        );
        values.insert(
            "ui.workspace.h".to_string(),
            format!("{:.1}", workspace_rect.height().max(1.0)),
        );
        values.insert(
            "ui.workspace.details".to_string(),
            (self.workspace_sections.details as u8).to_string(),
        );
        values.insert(
            "ui.workspace.mapping".to_string(),
            (self.workspace_sections.mapping as u8).to_string(),
        );
        values.insert(
            "ui.workspace.options".to_string(),
            (self.workspace_sections.options as u8).to_string(),
        );
        values.insert(
            "ui.workspace.advanced".to_string(),
            (self.workspace_sections.advanced as u8).to_string(),
        );
        for tab in MainTab::ALL_TABS {
            let prefix = format!("ui.view.{}", tab.persist_key());
            values.insert(
                format!("{prefix}.columns"),
                format_column_state(&self.column_state[tab.index()]),
            );
            let columns = tab.columns();
            values.insert(
                format!("{prefix}.sort"),
                format_sort_state(
                    &columns,
                    self.sort_col[tab.index()],
                    self.sort_asc[tab.index()],
                ),
            );
            values.insert(
                format!("{prefix}.details"),
                (self.details_expanded[tab.index()] as u8).to_string(),
            );
            values.insert(
                format!("{prefix}.filter"),
                encode_filter_state(&self.filters[tab.index()]),
            );
        }
        let history_file_columns = history_file_columns();
        values.insert(
            "ui.view.historyfile.columns".to_string(),
            format_column_state(&self.history_file_state),
        );
        values.insert(
            "ui.view.historyfile.sort".to_string(),
            format_sort_state(
                &history_file_columns,
                self.history_file_sort_col,
                self.history_file_sort_asc,
            ),
        );
        if let Err(error) = save_settings(&values) {
            self.push(format!("fcc: {error}"), true);
        }
    }

    fn start(&mut self, job: Job, func: &str, args: Vec<String>) {
        self.start_with(job, func, args, None);
    }

    /// Queue a user command behind the current single worker. Commands issued
    /// by `poll`'s finish chain are not queued (that would duplicate refresh
    /// chains); they keep the original drop-if-busy behaviour.
    fn enqueue_command(&mut self, command: QueuedCommand) {
        if command.batch.is_none() && is_refresh_job(command.job) {
            // A refresh supersedes an earlier queued refresh: only the newest
            // target/path matters.
            self.queued
                .retain(|queued| !(queued.batch.is_none() && is_refresh_job(queued.job)));
        }
        let duplicate = self.queued.iter().any(|queued| {
            queued.job == command.job
                && queued.func == command.func
                && queued.args == command.args
                && queued.input_spec == command.input_spec
                && queued.client == command.client
                && queued.cwd == command.cwd
                && queued.batch == command.batch
        });
        if duplicate {
            return;
        }
        if self.queued.len() >= COMMAND_QUEUE_LIMIT {
            self.queued.pop_front();
            self.push(
                "fcc: command queue is full; dropped the oldest queued command".to_string(),
                true,
            );
        }
        self.queued.push_back(command);
    }

    /// Starts queued user commands in order while the single worker is idle.
    fn pump_queue(&mut self) {
        while self.busy.is_none() {
            let Some(command) = self.queued.pop_front() else {
                break;
            };
            match command.batch {
                Some(arg_sets) => self.start_batch(command.job, &command.func, arg_sets),
                None => self.start_with_client_cwd(
                    command.job,
                    &command.func,
                    command.args,
                    command.input_spec,
                    command.client,
                    command.cwd,
                ),
            }
        }
    }

    fn start_with(
        &mut self,
        job: Job,
        func: &str,
        args: Vec<String>,
        input_spec: Option<String>,
    ) {
        self.start_with_client(job, func, args, input_spec, None);
    }

    fn start_with_client(
        &mut self,
        job: Job,
        func: &str,
        args: Vec<String>,
        input_spec: Option<String>,
        client: Option<String>,
    ) {
        self.start_with_client_cwd(job, func, args, input_spec, client, None);
    }

    fn start_with_client_cwd(
        &mut self,
        job: Job,
        func: &str,
        args: Vec<String>,
        input_spec: Option<String>,
        client: Option<String>,
        cwd: Option<String>,
    ) {
        if self.busy.is_some() {
            if !self.in_finish {
                self.enqueue_command(QueuedCommand {
                    job,
                    func: func.to_string(),
                    args,
                    input_spec,
                    client,
                    cwd,
                    batch: None,
                });
            }
            return;
        }
        let command = if func.is_empty() {
            format!("fcc {job:?}")
        } else {
            command_text(func, &args)
        };
        let mut cfg = match self.config(input_spec) {
            Ok(cfg) => cfg,
            Err(error) => {
                self.push(format!("fcc: {error}"), true);
                self.record_error(&format!("fcc: {error}"), &command, false);
                return;
            }
        };
        if let Some(client) = client {
            cfg.client = client;
        }
        if let Some(cwd) = cwd {
            cfg.cwd = cwd;
        }
        let func = func.to_string();
        let (tx, rx) = channel();
        self.rx = Some(rx);
        self.busy = Some(job);
        self.begin_activity(command);
        if job == Job::Trust {
            let ctx = self.ctx.clone();
            std::thread::spawn(move || {
                let tx_events = tx.clone();
                let mut ui = ChannelUi { tx: tx_events };
                let error = match trust_server(&cfg) {
                    Ok(message) => {
                        ui.line(&message, false);
                        false
                    }
                    Err(message) => {
                        ui.line(&format!("fcc: {message}"), true);
                        true
                    }
                };
                let _ = tx.send(UiEvent::Finished { job, error });
                ctx.request_repaint();
            });
            return;
        }
        self.status = match job {
            Job::Info => "Reading server info…",
            Job::Files => "Listing files…",
            Job::Opened => "Listing pending changelists…",
            Job::Have => "Reading have list…",
            Job::Changes => "Listing changelists…",
            Job::Sync => "Synchronizing…",
            Job::Login => "Logging in…",
            Job::Logout => "Logging out…",
            Job::Diff => "Comparing file…",
            Job::Trust => "Pinning server certificate…",
            Job::GetClientSpec => "Loading client spec…",
            Job::SaveClientSpec => "Saving client spec…",
            Job::Edit => "Opening file for edit…",
            Job::Revert => "Reverting file…",
            Job::Submit => "Submitting…",
            Job::RevertAll => "Reverting opened files…",
            Job::Clients => "Listing workspaces…",
            Job::Streams => "Listing streams…",
            Job::Add => "Marking for add…",
            Job::Delete => "Marking for delete…",
            Job::Lock => "Locking file…",
            Job::Unlock => "Unlocking file…",
            Job::ReconcilePreview => "Previewing reconcile…",
            Job::Reconcile => "Reconciling…",
            Job::PendingChanges => "Listing pending changelists…",
            Job::DescribeChange => "Loading changelist…",
            Job::SaveChange => "Saving changelist…",
            Job::DeleteChange => "Deleting changelist…",
            Job::Reopen => "Moving files between changelists…",
            Job::Move => "Renaming/moving the file…",
            Job::ReopenType => "Changing the filetype…",
            Job::FstatProps => "Reading file properties…",
            Job::Fix => "Updating changelist jobs…",
            Job::Fixes => "Listing changelist jobs…",
            Job::SubmitCheck => "Checking submit validation…",
            Job::SubmitJobs => "Loading changelist jobs…",
            Job::Shelves => "Listing shelved changelists…",
            Job::Shelve => "Shelving files…",
            Job::Unshelve => "Unshelving files…",
            Job::DeleteShelf => "Deleting shelved files…",
            Job::ResolvePreview => "Listing unresolved files…",
            Job::ResolveApply => "Resolving files…",
            Job::ResolveDiff => "Loading resolve diff…",
            Job::ResolvePrintSource => "Loading source revision…",
        }
        .to_string();
        match job {
            Job::Files => {
                self.files.clear();
            }
            Job::Opened => {
                if self.pending_reselect.is_none() {
                    self.pending_reselect = self.selected_change;
                }
                self.pending.clear();
                self.selected_change = None;
            }
            Job::Have => {
                self.have.clear();
                self.have_local.clear();
            }
            Job::Changes => {
                self.changes.clear();
                self.selected_change_row = None;
            }
            Job::PendingChanges => {
                self.pending_changes.clear();
            }
            Job::SaveChange => {
                self.created_change = None;
            }
            Job::Fixes => {
                if let Some(editor) = self.pending_editor.as_mut() {
                    editor.jobs.clear();
                    editor.selected_job = None;
                }
            }
            Job::Clients => {
                self.workspaces.clear();
            }
            Job::Streams => {
                self.streams.clear();
            }
            Job::GetClientSpec => {
                if let Some(editor) = self.workspace_editor.as_mut() {
                    editor.loading = true;
                    editor.load_error = None;
                }
            }
            Job::Shelves => self.shelf_scan.clear(),
            Job::FstatProps => {
                self.fstat_buf.clear();
                self.fstat_records.clear();
            }
            _ => {}
        }
        let ctx = self.ctx.clone();
        std::thread::spawn(move || {
            let tx_events = tx.clone();
            let mut ui = ChannelUi { tx: tx_events };
            let outcome = Session::open(&cfg, &mut ui)
                .and_then(|session| session.run(func.as_str(), &args));
            let error = match outcome {
                Ok(outcome) => {
                    if let Some(spec) = outcome.spec {
                        ui.text(spec.as_bytes());
                    }
                    outcome.error
                }
                Err(message) => {
                    ui.line(&format!("fcc: {message}"), true);
                    true
                }
            };
            let _ = tx.send(UiEvent::Finished { job, error });
            ctx.request_repaint();
        });
    }

    /// Run one command per argument set in order. Commands such as `reopen`
    /// and `fix` accept a single target, so moving several files needs a
    /// sequence; running it in one worker keeps the busy flag meaningful and
    /// lets the caller refresh once at the end.
    fn start_batch(&mut self, job: Job, func: &str, arg_sets: Vec<Vec<String>>) {
        if arg_sets.is_empty() {
            self.status = "No files selected".to_string();
            return;
        }
        if self.busy.is_some() {
            if !self.in_finish {
                self.enqueue_command(QueuedCommand {
                    job,
                    func: func.to_string(),
                    args: Vec::new(),
                    input_spec: None,
                    client: None,
                    cwd: None,
                    batch: Some(arg_sets),
                });
            }
            return;
        }
        let command = match arg_sets.first() {
            Some(args) if arg_sets.len() == 1 => command_text(func, args),
            Some(args) => format!(
                "{}  (+{} command(s))",
                command_text(func, args),
                arg_sets.len().saturating_sub(1)
            ),
            None => command_text(func, &[]),
        };
        let cfg = match self.config(None) {
            Ok(cfg) => cfg,
            Err(error) => {
                self.push(format!("fcc: {error}"), true);
                self.record_error(&format!("fcc: {error}"), &command, false);
                return;
            }
        };
        let func = func.to_string();
        let (tx, rx) = channel();
        self.rx = Some(rx);
        self.busy = Some(job);
        self.begin_activity(command);
        self.status = match job {
            Job::Reopen => "Moving files between changelists…",
            Job::Fix => "Updating changelist jobs…",
            Job::SubmitCheck => "Checking submit validation…",
            _ => "Running command…",
        }
        .to_string();
        let ctx = self.ctx.clone();
        std::thread::spawn(move || {
            let mut error = false;
            for args in arg_sets {
                let tx_events = tx.clone();
                let mut ui = ChannelUi { tx: tx_events };
                let outcome = Session::open(&cfg, &mut ui)
                    .and_then(|session| session.run(func.as_str(), &args));
                match outcome {
                    Ok(outcome) => {
                        if let Some(spec) = outcome.spec {
                            ui.text(spec.as_bytes());
                        }
                        if outcome.error {
                            error = true;
                        }
                    }
                    Err(message) => {
                        ui.line(&format!("fcc: {message}"), true);
                        error = true;
                    }
                }
            }
            let _ = tx.send(UiEvent::Finished { job, error });
            ctx.request_repaint();
        });
    }

    fn push(&mut self, text: String, error: bool) {
        self.log.push(LogLine { text, error });
        if self.log.len() > 5000 {
            self.log.drain(..1000);
        }
    }

    // -----------------------------------------------------------------------
    // Activity + error bookkeeping (P0-10)
    // -----------------------------------------------------------------------

    fn begin_activity(&mut self, command: String) {
        let id = self.activity_seq;
        self.activity_seq = self.activity_seq.wrapping_add(1);
        if self.activity.len() >= ACTIVITY_LIMIT {
            self.activity.pop_front();
        }
        self.activity.push_back(ActivityEntry {
            id,
            command,
            started: Instant::now(),
            finished: None,
            state: ActivityState::Running,
            items: 0,
            warnings: 0,
            errors: 0,
            last_output: String::new(),
        });
        self.active_activity = Some(id);
    }

    fn note_activity_line(&mut self, text: &str, severity: LogSeverity) {
        let Some(id) = self.active_activity else {
            return;
        };
        let Some(entry) = self.activity.iter_mut().find(|entry| entry.id == id) else {
            return;
        };
        if !text.trim().is_empty() {
            entry.items = entry.items.saturating_add(1);
            entry.last_output = text.chars().take(240).collect();
        }
        match severity {
            LogSeverity::Info => {}
            LogSeverity::Warning => entry.warnings = entry.warnings.saturating_add(1),
            LogSeverity::Error => entry.errors = entry.errors.saturating_add(1),
        }
    }

    fn active_activity_command(&self, job: Job) -> String {
        self.active_activity
            .and_then(|id| self.activity.iter().find(|entry| entry.id == id))
            .map(|entry| entry.command.clone())
            .unwrap_or_else(|| format!("{job:?}"))
    }

    fn active_activity_errors(&self) -> usize {
        self.active_activity
            .and_then(|id| self.activity.iter().find(|entry| entry.id == id))
            .map(|entry| entry.errors)
            .unwrap_or(0)
    }

    fn activity_item_count(&self, job: Job) -> Option<usize> {
        match job {
            Job::Files => Some(self.files.len()),
            Job::Opened => Some(self.pending.len()),
            Job::Have => Some(self.have.len()),
            Job::Changes => Some(self.changes.len()),
            Job::PendingChanges => Some(self.pending_changes.len()),
            Job::Clients => Some(self.workspaces.len()),
            Job::Streams => Some(self.streams.len()),
            Job::Shelves => Some(self.shelf_scan.len()),
            Job::Fixes => self
                .pending_editor
                .as_ref()
                .map(|editor| editor.jobs.len()),
            Job::SubmitJobs => self.submit.as_ref().map(|submit| submit.jobs.len()),
            _ => None,
        }
    }

    fn finish_activity(&mut self, job: Job, error: bool) {
        let items = self.activity_item_count(job);
        let Some(id) = self.active_activity.take() else {
            return;
        };
        if let Some(entry) = self.activity.iter_mut().find(|entry| entry.id == id) {
            entry.finished = Some(Instant::now());
            entry.state = if error {
                ActivityState::Error
            } else {
                ActivityState::Ok
            };
            if let Some(items) = items {
                entry.items = items;
            }
        }
    }

    fn record_error(&mut self, message: &str, command: &str, warning: bool) {
        if message.trim().is_empty() {
            return;
        }
        let now = Instant::now();
        let at_end = self.errors.entries.is_empty()
            || self.errors.selected + 1 >= self.errors.entries.len();
        if let Some(entry) = self.errors.entries.iter_mut().find(|entry| {
            entry.message == message && entry.command == command && entry.warning == warning
        }) {
            entry.count = entry.count.saturating_add(1);
            entry.at = now;
            if !self.errors.open {
                self.errors.unread = self.errors.unread.saturating_add(1);
            }
            return;
        }

        self.errors.entries.push(ErrorEntry {
            message: message.to_string(),
            command: command.to_string(),
            at: now,
            warning,
            count: 1,
        });
        if self.errors.entries.len() > ERROR_LIMIT {
            let excess = self.errors.entries.len() - ERROR_LIMIT;
            self.errors.entries.drain(..excess);
            self.errors.selected = self.errors.selected.saturating_sub(excess);
        }
        if self.errors.open {
            if at_end {
                self.errors.selected = self.errors.entries.len().saturating_sub(1);
            }
        } else {
            self.errors.unread = self.errors.unread.saturating_add(1).min(ERROR_LIMIT);
        }
    }

    fn open_error_window(&mut self) {
        self.errors.open = true;
        self.errors.unread = 0;
        if !self.errors.entries.is_empty() {
            self.errors.selected = self.errors.entries.len() - 1;
        }
    }

    fn reset_refresh_timer(&mut self) {
        let secs = self.refresh_interval_secs.min(MAX_REFRESH_SECS);
        self.next_refresh = Instant::now() + Duration::from_secs(secs);
    }

    fn manual_refresh(&mut self) {
        self.reset_refresh_timer();
        self.refresh_active();
    }

    fn auto_refresh_paused(&self) -> bool {
        self.modal_open() || self.diff.open
    }

    /// Runs one coalesced active-view refresh when the timer expires. A busy
    /// worker, an open dialog or a disconnected client simply defers the next
    /// attempt by a full interval instead of building a refresh backlog.
    fn maybe_auto_refresh(&mut self) {
        if self.refresh_interval_secs == 0 {
            return;
        }
        let now = Instant::now();
        if now < self.next_refresh {
            return;
        }
        self.next_refresh = now + Duration::from_secs(self.refresh_interval_secs.min(MAX_REFRESH_SECS));
        if !self.connected
            || self.busy.is_some()
            || self.rx.is_some()
            || self.auto_refresh_paused()
        {
            return;
        }
        self.refresh_active();
    }

    fn poll(&mut self) {
        let mut finished = None;
        let mut events = Vec::new();
        if let Some(rx) = &self.rx {
            while let Ok(event) = rx.try_recv() {
                events.push(event);
            }
        }
        for event in events {
            match event {
                UiEvent::Line { text, error } => {
                    let severity = classify_line_severity(&text, error);
                    if severity != LogSeverity::Info {
                        let command = match self.busy {
                            Some(job) => self.active_activity_command(job),
                            None => "fcc".to_string(),
                        };
                        self.record_error(
                            &text,
                            &command,
                            severity == LogSeverity::Warning,
                        );
                    }
                    self.note_activity_line(&text, severity);
                    if error && self.submit_stage != SubmitStage::Idle && self.submit.is_some() {
                        self.submit_errors.push(text.clone());
                    }
                    if error && self.shelf_stage != ShelfStage::Idle {
                        self.shelf_errors.push(text.clone());
                    }
                    if error
                        && (matches!(
                            self.busy,
                            Some(Job::Move) | Some(Job::ReopenType) | Some(Job::FstatProps)
                        ) || (self.busy == Some(Job::Edit)
                            && self
                                .rename_dialog
                                .as_ref()
                                .is_some_and(|dialog| dialog.awaiting_checkout)))
                    {
                        self.file_op_errors.push(text.clone());
                    }
                    match self.busy {
                        Some(Job::ResolvePreview) | Some(Job::ResolveApply) => {
                            self.append_resolve_capture(&text);
                        }
                        Some(Job::ResolveDiff) => {
                            self.append_resolve_diff_line(&text);
                        }
                        _ => {}
                    }
                    match self.busy {
                        Some(Job::Files) => {
                            if let Some(entry) = parse_file_entry(&text) {
                                self.files.push(entry);
                            }
                        }
                        Some(Job::Opened) => {
                            if let Some(entry) = parse_file_entry(&text) {
                                if self.pending_reselect.is_none()
                                    && self.selected_change.is_none()
                                    && entry.change > 0
                                {
                                    self.selected_change = Some(entry.change);
                                }
                                self.pending.push(entry);
                            }
                        }
                        Some(Job::Have) => {
                            if let Some((depot, rev, local)) = parse_have_entry_full(&text) {
                                if !local.is_empty() {
                                    self.have_local.insert(depot.clone(), local);
                                }
                                self.have.insert(depot, rev);
                            }
                        }
                        Some(Job::Changes) => {
                            if let Some(entry) = parse_change_entry(&text) {
                                self.changes.push(entry);
                            }
                        }
                        Some(Job::PendingChanges) => {
                            if let Some(entry) = parse_change_entry(&text) {
                                if entry.number > 0 {
                                    self.pending_changes.push(entry);
                                }
                            }
                        }
                        Some(Job::Fixes) => {
                            if let Some(job) = parse_fixed_job(&text) {
                                if let Some(editor) = self.pending_editor.as_mut() {
                                    if !editor.jobs.contains(&job) {
                                        editor.jobs.push(job);
                                    }
                                }
                            }
                        }
                        Some(Job::SubmitJobs) => {
                            if let Some(job) = parse_fixed_job(&text) {
                                if let Some(submit) = self.submit.as_mut() {
                                    if !submit.jobs.contains(&job) {
                                        submit.jobs.push(job.clone());
                                        submit.original_jobs.insert(job);
                                    }
                                }
                            }
                        }
                        Some(Job::Shelves) => {
                            if let Some(entry) = parse_change_entry(&text) {
                                self.shelf_scan.insert(entry.number);
                                let pending_files: Vec<String> = self
                                    .pending
                                    .iter()
                                    .filter(|file| file.change == entry.number)
                                    .map(|file| file.depot.clone())
                                    .collect();
                                let shelf = self.shelves.entry(entry.number).or_default();
                                shelf.change = entry.number;
                                if !entry.user.is_empty() {
                                    shelf.user = entry.user;
                                }
                                if !entry.client.is_empty() {
                                    shelf.client = entry.client;
                                }
                                if !entry.description.is_empty() {
                                    shelf.description = entry.description;
                                }
                                if shelf.files.is_empty() {
                                    shelf.files = pending_files;
                                }
                            }
                        }
                        Some(Job::Shelve) => {
                            if let Some(depot) = parse_shelved_action_line(&text) {
                                let change = self.shelve.as_ref().map(|dialog| dialog.target);
                                if let Some(change) = change {
                                    let shelf = self.shelves.entry(change).or_default();
                                    shelf.change = change;
                                    if !shelf.files.contains(&depot) {
                                        shelf.files.push(depot);
                                    }
                                }
                            }
                        }
                        Some(Job::SubmitCheck) => {
                            if text.trim().is_empty() {
                                self.flush_submit_fstat();
                            } else if let Some((key, value)) = parse_fstat_field(&text) {
                                if key == "depotFile" {
                                    self.flush_submit_fstat();
                                }
                                self.submit_fstat_buf.insert(key, value);
                            }
                        }
                        Some(Job::FstatProps) => {
                            if text.trim().is_empty() {
                                self.flush_fstat_record();
                            } else if let Some((key, value)) = parse_fstat_field(&text) {
                                self.fstat_buf.insert(key, value);
                            }
                        }
                        Some(Job::SaveChange) => {
                            if let Some(number) = parse_created_change(&text) {
                                self.created_change = Some(number);
                            }
                        }
                        Some(Job::Clients) => {
                            if let Some(mut entry) = parse_workspace_entry(&text) {
                                if entry.owner.is_empty() {
                                    entry.owner = self.user.clone();
                                }
                                if entry.host.is_empty() {
                                    entry.host = net::hostname();
                                }
                                self.workspaces.push(entry);
                            }
                        }
                        Some(Job::Streams) => {
                            if let Some(entry) = parse_stream_entry(&text) {
                                self.streams.push(entry);
                            }
                        }
                        _ => {}
                    }
                    if self.busy == Some(Job::Diff) && !error {
                        self.append_diff_line(&text);
                    }
                    self.push(text, error);
                }
                UiEvent::Text(data) => {
                    if self.busy == Some(Job::GetClientSpec) {
                        let text = String::from_utf8_lossy(&data).into_owned();
                        if let Some(editor) = self.workspace_editor.as_mut() {
                            if text.trim().is_empty() {
                                editor.load_error =
                                    Some("The server returned an empty client spec.".to_string());
                                editor.loading = false;
                            } else {
                                editor.original_raw = text.clone();
                                editor.form = parse_client_spec(&text);
                                editor.loading = false;
                                editor.load_error = None;
                            }
                        }
                    } else if self.busy == Some(Job::DescribeChange) {
                        let text = String::from_utf8_lossy(&data).into_owned();
                        if let Some(editor) = self.pending_editor.as_mut() {
                            if editor.spec.is_none() {
                                editor.spec = Some(ChangeSpec::default());
                            }
                            if let Some(spec) = editor.spec.as_mut() {
                                spec.raw.push_str(&text);
                            }
                        }
                    } else if self.busy == Some(Job::Diff) {
                        let text = String::from_utf8_lossy(&data).into_owned();
                        self.append_diff_capture(&text);
                        if text.len() <= 64 * 1024 {
                            self.push(text, false);
                        } else {
                            self.push(
                                format!(
                                    "fcc: diff output ({} lines) captured; see the Diff window",
                                    text.lines().count().max(1)
                                ),
                                false,
                            );
                        }
                    } else if self.busy == Some(Job::ResolveDiff) {
                        let text = String::from_utf8_lossy(&data).into_owned();
                        self.append_resolve_diff_capture(&text);
                        if text.len() <= 64 * 1024 {
                            self.push(text, false);
                        } else {
                            self.push(
                                format!(
                                    "fcc: resolve diff output ({} lines) captured; see the Resolve window",
                                    text.lines().count().max(1)
                                ),
                                false,
                            );
                        }
                    } else if self.busy == Some(Job::ResolvePrintSource) {
                        if !self.resolve.source_oversize {
                            let text = String::from_utf8_lossy(&data).into_owned();
                            let room = DIFF_MAX_BYTES
                                .saturating_sub(self.resolve.source_capture.len());
                            if text.len() > room {
                                self.resolve.source_oversize = true;
                                self.resolve.error = Some(format!(
                                    "The source revision is larger than {} MiB; the in-app \
                                     resolve view will not load it.",
                                    DIFF_MAX_BYTES / (1024 * 1024)
                                ));
                                self.resolve.source_capture.clear();
                            } else {
                                self.resolve.source_capture.push_str(&text);
                            }
                        }
                    } else {
                        self.push(String::from_utf8_lossy(&data).into_owned(), false);
                    }
                }
                UiEvent::Finished { job, error } => finished = Some((job, error)),
            }
        }
        if let Some((job, error)) = finished {
            if error && self.active_activity_errors() == 0 {
                let command = self.active_activity_command(job);
                self.record_error(&format!("{job:?} failed"), &command, false);
            }
            self.finish_activity(job, error);
            self.busy = None;
            self.rx = None;
            self.in_finish = true;
            let mut submit_handled = false;
            let mut shelf_handled = false;
            let mut rename_handled = false;
            if error {
                self.status = format!("{job:?} failed");
            } else {
                self.status = format!("{job:?} complete");
                self.connected = true;
                if is_refresh_job(job) {
                    self.last_refresh = Some(Instant::now());
                    self.reset_refresh_timer();
                }
                if matches!(
                    job,
                    Job::Files
                        | Job::Opened
                        | Job::Changes
                        | Job::Clients
                        | Job::Streams
                        | Job::PendingChanges
                        | Job::Shelves
                ) {
                    self.live_data = true;
                }
            }
            if job == Job::Edit
                && self
                    .rename_dialog
                    .as_ref()
                    .is_some_and(|dialog| dialog.awaiting_checkout)
            {
                self.finish_rename_checkout(error);
                rename_handled = true;
            }
            if job == Job::SaveChange && self.shelf_stage == ShelfStage::Saving {
                self.finish_shelve_save(error);
                shelf_handled = true;
            }
            if job == Job::Shelve && self.shelf_stage == ShelfStage::Shelving {
                self.finish_shelve(error);
                shelf_handled = true;
            }
            if job == Job::Revert && self.shelf_stage == ShelfStage::Reverting {
                self.finish_shelve_revert(error);
                shelf_handled = true;
            }
            if job == Job::Unshelve && self.shelf_stage == ShelfStage::Unshelving {
                self.finish_unshelve(error);
                shelf_handled = true;
            }
            if job == Job::DeleteShelf && self.shelf_stage == ShelfStage::DeletingShelf {
                self.finish_delete_shelf(error);
                shelf_handled = true;
            }
            if job == Job::SubmitCheck {
                self.flush_submit_fstat();
                self.finish_submit_check(error);
                submit_handled = true;
            }
            if job == Job::SubmitJobs {
                self.finish_submit_jobs_load(error);
                submit_handled = true;
            }
            if job == Job::SaveChange && self.submit_stage == SubmitStage::Saving {
                self.finish_submit_save(error);
                submit_handled = true;
            }
            if job == Job::Fix && self.submit_stage == SubmitStage::Fixing {
                self.finish_submit_job_sync(error);
                submit_handled = true;
            }
            if job == Job::Submit && self.submit_stage == SubmitStage::Submitting {
                self.finish_submit_command(error);
                submit_handled = true;
            }
            if job == Job::Clients && self.workspace_check {
                self.workspace_check = false;
                if self.workspaces.iter().any(|workspace| workspace.name == self.client) {
                    self.refresh_active();
                } else {
                    self.active_tab = MainTab::Files;
                    self.new_workspace_open = true;
                    self.nw_name = self.client.clone();
                    self.status = format!(
                        "Workspace '{}' does not exist on this server; create it first.",
                        self.client
                    );
                }
            }
            if job == Job::Files {
                if let Some(tab) = self.startup_tab.take() {
                    self.active_tab = tab;
                    self.refresh_active();
                } else if self.pending.is_empty() {
                    self.start(Job::Opened, "user-opened", vec![]);
                }
            }
            if job == Job::Opened && !error && self.busy.is_none() {
                let args = self.pending_change_args();
                self.start(Job::PendingChanges, "user-changes", args);
            }
            if job == Job::PendingChanges && !error {
                // Leave an unresolved reselect for the shelf fetch: a
                // shelf-only change appears in `changes -s shelved`, not in
                // the pending list.
                if let Some(change) = self.pending_reselect {
                    if self.pending_changes.iter().any(|entry| entry.number == change)
                        || self.pending.iter().any(|file| file.change == change)
                    {
                        self.selected_change = Some(change);
                        self.pending_reselect = None;
                    }
                }
                if let Some(number) = self.editor_reload_jobs.take() {
                    if self.pending_editor.as_ref().map(|editor| editor.target) == Some(number) {
                        self.start(Job::Fixes, "user-fixes", vec!["-c".into(), number.to_string()]);
                    }
                }
                if self.busy.is_none() {
                    self.start(Job::Shelves, "user-changes", self.shelf_change_args());
                }
            }
            if job == Job::Shelves {
                if !error {
                    let seen = std::mem::take(&mut self.shelf_scan);
                    self.shelves.retain(|number, _| seen.contains(number));
                    if let Some(change) = self.pending_reselect {
                        if self.shelves.contains_key(&change) {
                            self.selected_change = Some(change);
                            self.pending_reselect = None;
                        }
                    }
                }
                if self.refresh_workspace_after_shelf && self.busy.is_none() {
                    self.refresh_workspace_after_shelf = false;
                    let address = if self.address.trim().starts_with("//") {
                        self.address.trim().to_string()
                    } else {
                        self.depot_target()
                    };
                    self.start(Job::Files, "user-files", vec![address]);
                }
            }
            if matches!(
                job,
                Job::Files | Job::Opened | Job::Changes | Job::PendingChanges | Job::Shelves
            ) && self.have.is_empty()
                && self.busy.is_none()
            {
                self.start(Job::Have, "user-have", vec![]);
            }
            if job == Job::DescribeChange {
                self.finish_describe_change(error);
            }
            if job == Job::Diff {
                self.finish_diff(error);
            }
            if job == Job::Move {
                self.finish_move(error);
            }
            if job == Job::ReopenType {
                self.finish_reopen_type(error);
            }
            if job == Job::FstatProps {
                self.flush_fstat_record();
                self.finish_fstat_props(error);
            }
            if job == Job::ResolvePreview {
                self.finish_resolve_preview(error);
            }
            if job == Job::ResolveApply {
                self.finish_resolve_apply(error);
            }
            if job == Job::ResolveDiff {
                self.finish_resolve_diff(error);
            }
            if job == Job::ResolvePrintSource {
                self.finish_resolve_print_source(error);
            }
            if job == Job::SaveChange && !error && !submit_handled && !shelf_handled {
                let created = self.created_change.take();
                if let Some(editor) = self.pending_editor.as_mut() {
                    if let Some(number) = created {
                        editor.target = number;
                        editor.create = false;
                        if let Some(spec) = editor.spec.as_mut() {
                            spec.number = Some(number);
                            spec.status = "pending".to_string();
                        }
                    }
                }
                let select = created.or_else(|| self.pending_editor.as_ref().map(|e| e.target));
                self.refresh_pending(select);
            }
            if job == Job::DeleteChange {
                let deleted = self.deleting_change.take();
                if !error {
                    let close_editor = deleted.is_some()
                        && self.pending_editor.as_ref().map(|editor| editor.target) == deleted;
                    if close_editor {
                        self.pending_editor = None;
                    }
                    self.refresh_pending(None);
                }
            }
            if job == Job::Reopen && !error {
                let select = self.pending_editor.as_ref().map(|editor| editor.target);
                self.refresh_pending(select);
            }
            if job == Job::Fix && !error && !submit_handled {
                let number = self
                    .pending_editor
                    .as_ref()
                    .map(|editor| editor.target)
                    .filter(|number| *number > 0);
                if let Some(number) = number {
                    self.editor_reload_jobs = Some(number);
                }
                self.refresh_pending(number.or(self.selected_change));
            }
            if job == Job::GetClientSpec {
                if let Some(editor) = self.workspace_editor.as_mut() {
                    editor.loading = false;
                    if error {
                        editor.load_error = Some(
                            "Could not load the workspace spec. The server error is shown in the Log."
                                .to_string(),
                        );
                    }
                }
            }
            if job == Job::SaveClientSpec {
                if !error {
                    if let Some(editor) = self.workspace_editor.take() {
                        let name = editor.form.client.trim().to_string();
                        let root = editor.form.root.trim().to_string();
                        let switch = editor.switch_after;
                        let current = name == self.client;
                        if switch || current {
                            self.client = name.clone();
                            self.workspace_choice = name.clone();
                            self.cwd = root;
                            self.address = "//...".to_string();
                            self.configured = true;
                        }
                        if switch {
                            self.active_tab = MainTab::Files;
                        }
                        self.persist_settings();
                        if switch || current || self.active_tab == MainTab::Workspaces {
                            self.refresh_active();
                        }
                        self.push(format!("Workspace '{name}' saved."), false);
                    } else {
                        self.persist_settings();
                        self.active_tab = MainTab::Files;
                        self.refresh_active();
                    }
                } else if let Some(editor) = self.workspace_editor.as_mut() {
                    editor.saving = false;
                    editor.form.notice = Some(
                        "Save failed. The server error is shown in the Log; the editor keeps your changes."
                            .to_string(),
                    );
                }
            }
            if matches!(job, Job::Add | Job::Delete | Job::Edit | Job::Revert | Job::Submit)
                && !error
                && !shelf_handled
                && !rename_handled
            {
                self.active_tab = MainTab::Pending;
                self.refresh_active();
            }
            if self.busy.is_none() {
                if let Some(number) = self.deferred_editor_spec.take() {
                    self.start_describe_change(number);
                }
            }
            // Resolve changes both the pending changelist and workspace bytes.
            // Refresh Files after the pending/shelf chain has drained.
            if self.refresh_workspace_after_resolve && self.busy.is_none() {
                self.refresh_workspace_after_resolve = false;
                let address = if self.address.trim().starts_with("//") {
                    self.address.trim().to_string()
                } else {
                    self.depot_target()
                };
                self.start(Job::Files, "user-files", vec![address]);
            }
            if self.refresh_workspace_after_file_op && self.busy.is_none() {
                self.refresh_workspace_after_file_op = false;
                let address = if self.address.trim().starts_with("//") {
                    self.address.trim().to_string()
                } else {
                    self.depot_target()
                };
                self.start(Job::Files, "user-files", vec![address]);
            }
            self.in_finish = false;
            self.pump_queue();
        }
    }

    fn refresh_active(&mut self) {
        if !self.address.trim().starts_with("//") {
            self.address = self.depot_target();
        }
        let address = self.address.trim().to_string();
        match self.active_tab {
            MainTab::Files => self.start(Job::Files, "user-files", vec![address]),
            MainTab::Pending => self.start(Job::Opened, "user-opened", vec![]),
            MainTab::History | MainTab::Submitted => {
                self.start(Job::Changes, "user-changes", vec![])
            }
            MainTab::Workspaces => self.start(Job::Clients, "user-clients", vec![]),
            MainTab::Streams => self.start(Job::Streams, "user-streams", vec![]),
            MainTab::Branches
            | MainTab::Labels
            | MainTab::Jobs
            | MainTab::StreamGraph => {}
        }
    }

    fn begin_initial_load(&mut self) {
        self.startup_tab = if self.active_tab != MainTab::Files {
            Some(self.active_tab)
        } else {
            None
        };
        self.workspace_check = true;
        self.active_tab = MainTab::Files;
        self.start(Job::Clients, "user-clients", vec![]);
    }

    fn pending_change_args(&self) -> Vec<String> {
        vec![
            "-s".to_string(),
            "pending".to_string(),
            "-u".to_string(),
            self.user.clone(),
            "-c".to_string(),
            self.client.clone(),
        ]
    }

    fn shelf_change_args(&self) -> Vec<String> {
        vec![
            "-s".to_string(),
            "shelved".to_string(),
            "-u".to_string(),
            self.user.clone(),
            "-c".to_string(),
            self.client.clone(),
        ]
    }

    /// Refresh the Pending view and restore the given changelist selection once
    /// the refreshed model (including empty numbered changelists) has loaded.
    fn refresh_pending(&mut self, select: Option<u32>) {
        self.pending_reselect = select;
        if self.busy.is_none() {
            self.start(Job::Opened, "user-opened", vec![]);
        }
    }

    fn open_pending_editor(&mut self, target: Option<u32>) {
        match target {
            Some(number) => {
                self.pending_editor = Some(PendingEditor {
                    target: number,
                    create: false,
                    loading: true,
                    error: None,
                    ..PendingEditor::default()
                });
                self.start_describe_change(number);
            }
            None => {
                let client = self.client.clone();
                let user = self.user.clone();
                self.pending_editor = Some(PendingEditor {
                    target: 0,
                    create: true,
                    loading: false,
                    spec: Some(ChangeSpec {
                        raw: String::new(),
                        number: None,
                        date: String::new(),
                        client,
                        user,
                        status: "new".to_string(),
                        description: String::new(),
                    }),
                    ..PendingEditor::default()
                });
            }
        }
    }

    fn start_describe_change(&mut self, number: u32) {
        if self.busy.is_some() {
            self.deferred_editor_spec = Some(number);
            return;
        }
        if let Some(editor) = self.pending_editor.as_mut() {
            editor.loading = true;
            editor.error = None;
            editor.spec = Some(ChangeSpec::default());
        }
        let args = if number == 0 {
            vec!["-o".to_string()]
        } else {
            vec!["-o".to_string(), number.to_string()]
        };
        self.start(Job::DescribeChange, "user-change", args);
    }

    fn finish_describe_change(&mut self, error: bool) {
        let client = self.client.clone();
        let user = self.user.clone();
        let (target, need_jobs) = {
            let Some(editor) = self.pending_editor.as_mut() else {
                return;
            };
            editor.loading = false;
            if error {
                editor.error =
                    Some("The server did not return a change specification.".to_string());
                return;
            }
            let raw = editor
                .spec
                .as_ref()
                .map(|spec| spec.raw.clone())
                .unwrap_or_default();
            let mut spec = parse_change_spec(&raw);
            if spec.client.is_empty() {
                spec.client = client;
            }
            if spec.user.is_empty() {
                spec.user = user;
            }
            let description = if spec.description.trim() == "<enter description here>" {
                String::new()
            } else {
                spec.description.clone()
            };
            editor.description = description;
            editor.spec = Some(spec);
            (editor.target, editor.jobs.is_empty())
        };
        if target > 0 && need_jobs {
            self.start(Job::Fixes, "user-fixes", vec!["-c".into(), target.to_string()]);
        }
    }

    fn pending_change_numbers(&self) -> Vec<u32> {
        let mut numbers = BTreeSet::new();
        for entry in &self.pending_changes {
            if entry.number > 0 {
                numbers.insert(entry.number);
            }
        }
        for file in &self.pending {
            if file.change > 0 {
                numbers.insert(file.change);
            }
        }
        numbers.extend(self.shelves.keys().copied().filter(|number| *number > 0));
        numbers.into_iter().collect()
    }

    /// Changelists offered by the Shelve dialog. The default changelist is
    /// always offered; choosing it first creates a numbered changelist.
    fn shelve_target_numbers(&self) -> Vec<u32> {
        let mut numbers: BTreeSet<u32> =
            self.pending.iter().map(|file| file.change).collect();
        numbers.insert(0);
        numbers.into_iter().collect()
    }

    fn shelf_file_count(&self, change: u32) -> Option<usize> {
        self.shelves.get(&change).map(|shelf| shelf.files.len())
    }

    fn shelf_has_files(&self, change: u32) -> bool {
        self.shelves.contains_key(&change)
    }

    fn shelf_files(&self, change: u32) -> Vec<String> {
        if let Some(shelf) = self.shelves.get(&change) {
            if !shelf.files.is_empty() {
                return shelf.files.clone();
            }
        }
        self.pending
            .iter()
            .filter(|file| file.change == change)
            .map(|file| file.depot.clone())
            .collect()
    }

    fn selected_shelf_change(&self) -> Option<u32> {
        let row_change = self
            .selected_row[self.active_tab.index()]
            .and_then(|index| self.visible_rows(self.active_tab).into_iter().nth(index))
            .and_then(|row| row.change);
        let selected = row_change.or(self.selected_change);
        if let Some(change) = selected {
            if self.shelves.contains_key(&change) {
                return Some(change);
            }
        }
        if self.shelves.len() == 1 {
            return self.shelves.keys().copied().next();
        }
        None
    }

    fn shelve_paths_in_pending(&self, paths: &[String]) -> Vec<FileEntry> {
        let mut seen = BTreeSet::new();
        paths
            .iter()
            .filter(|path| seen.insert((*path).clone()))
            .filter_map(|path| self.pending.iter().find(|file| file.depot == *path).cloned())
            .collect()
    }

    fn shelve_reason_for_paths(&self, paths: &[String]) -> Option<String> {
        if self.busy.is_some() || self.shelf_stage != ShelfStage::Idle {
            return Some("Another operation is running.".to_string());
        }
        if paths.is_empty() {
            if self.pending.is_empty() {
                return Some("No open files are available to shelve.".to_string());
            }
            return None;
        }
        let entries = self.shelve_paths_in_pending(paths);
        if entries.is_empty() {
            return Some("Selected file(s) are not open in a pending changelist.".to_string());
        }
        let changes: BTreeSet<u32> = entries.iter().map(|file| file.change).collect();
        if changes.len() > 1 {
            return Some(
                "Selected files span more than one changelist; shelve one changelist at a time."
                    .to_string(),
            );
        }
        None
    }

    fn shelve_reason(&self) -> Option<String> {
        if self.busy.is_some() || self.shelf_stage != ShelfStage::Idle {
            return Some("Another operation is running.".to_string());
        }
        let paths = self.selection_paths(self.active_tab);
        let reason = self.shelve_reason_for_paths(&paths);
        if reason.is_some() && self.active_tab == MainTab::Pending {
            if let Some(change) = self.selected_change {
                if self.pending.iter().any(|file| file.change == change) {
                    return None;
                }
            }
        }
        reason
    }

    fn unshelve_reason(&self) -> Option<String> {
        if self.busy.is_some() || self.shelf_stage != ShelfStage::Idle {
            return Some("Another operation is running.".to_string());
        }
        if self.shelves.is_empty() {
            return Some("No shelved changelists are loaded; refresh Pending first.".to_string());
        }
        None
    }

    fn delete_shelved_reason(&self) -> Option<String> {
        if self.busy.is_some() || self.shelf_stage != ShelfStage::Idle {
            return Some("Another operation is running.".to_string());
        }
        if self.selected_shelf_change().is_none() {
            if self.shelves.is_empty() {
                return Some("No shelved changelists are loaded; refresh Pending first.".to_string());
            }
            return Some("Select a changelist with shelved files first.".to_string());
        }
        None
    }

    fn pending_change_file_count(&self, number: u32) -> usize {
        self.pending.iter().filter(|file| file.change == number).count()
    }

    fn pending_change_owned(&self, number: u32) -> bool {
        if let Some(entry) = self.pending_changes.iter().find(|entry| entry.number == number) {
            return entry.user == self.user;
        }
        self.shelves
            .get(&number)
            .map(|shelf| shelf.user.is_empty() || shelf.user == self.user)
            .unwrap_or(false)
    }

    fn can_delete_pending_change(&self, number: u32) -> bool {
        number > 0
            && self.busy.is_none()
            && self.pending_change_file_count(number) == 0
            && self.pending_change_owned(number)
    }

    fn open_move_dialog(&mut self, paths: Vec<String>, source: u32, target: Option<u32>) {
        if paths.is_empty() {
            self.status = "Select at least one open file".to_string();
            return;
        }
        let target = target
            .map(|number| number.to_string())
            .or_else(|| {
                self.pending_change_numbers()
                    .into_iter()
                    .find(|number| *number != source)
                    .map(|number| number.to_string())
            })
            .unwrap_or_else(|| "0".to_string());
        self.pending_move = Some(PendingMove {
            paths,
            source,
            target,
        });
    }

    fn apply_pending_move(&mut self, paths: Vec<String>, target: u32) {
        if paths.is_empty() {
            self.status = "Select at least one open file".to_string();
            return;
        }
        let arg_sets: Vec<Vec<String>> = paths
            .into_iter()
            .map(|path| vec!["-c".to_string(), target.to_string(), path])
            .collect();
        // The server parses `-c` as a number; default is changelist 0.
        self.start_batch(Job::Reopen, "user-reopen", arg_sets);
    }

    fn open_delete_change_dialog(&mut self, number: u32) {
        if number == 0 {
            self.status = "The default changelist cannot be deleted".to_string();
        } else if self.pending_change_file_count(number) > 0 {
            self.status = format!(
                "Change {number} still has {} open file(s); move them before deleting it",
                self.pending_change_file_count(number)
            );
        } else if !self.pending_change_owned(number) {
            self.status = format!("Change {number} is not owned by this user/workspace");
        } else {
            self.confirm_delete_change = Some(number);
        }
    }

    fn save_pending_editor(&mut self) {
        let client = self.client.clone();
        let user = self.user.clone();
        let text = {
            let Some(editor) = self.pending_editor.as_ref() else {
                return;
            };
            let change = if editor.target == 0 {
                "new".to_string()
            } else {
                editor.target.to_string()
            };
            let spec = editor.spec.clone().unwrap_or_default();
            let description = editor.description.clone();
            let mut text = format!(
                "Change:\t{change}\n\nDate:\t{}\n\nClient:\t{}\n\nUser:\t{}\n\nStatus:\t{}\n\nDescription:\n",
                spec.date,
                if spec.client.is_empty() {
                    &client
                } else {
                    &spec.client
                },
                if spec.user.is_empty() {
                    &user
                } else {
                    &spec.user
                },
                if spec.status.is_empty() {
                    if editor.target == 0 { "new" } else { "pending" }
                } else {
                    spec.status.as_str()
                }
            );
            for line in description.lines() {
                text.push('\t');
                text.push_str(line);
                text.push('\n');
            }
            if description.is_empty() {
                text.push_str("\t\n");
            }
            text
        };
        self.start_with(
            Job::SaveChange,
            "user-change",
            vec!["-i".to_string()],
            Some(text),
        );
    }

    /// Build the submit working copy from the current selection and the Pending
    /// model, then start the non-mutating `fstat` validation pass.
    fn open_submit_dialog(&mut self) {
        let selected_paths = self.selection_paths(self.active_tab);
        let selected_pending: Vec<FileEntry> = selected_paths
            .iter()
            .filter_map(|path| self.pending.iter().find(|file| file.depot == *path).cloned())
            .collect();
        // A selected changelist row has no file path of its own; fall back to
        // every file in that changelist instead of the address bar fallback.
        let selected_paths = if self.active_tab == MainTab::Pending && selected_pending.is_empty() {
            Vec::new()
        } else {
            selected_paths
        };
        let path_changes: BTreeSet<u32> = selected_pending.iter().map(|file| file.change).collect();
        let target = if path_changes.len() == 1 {
            path_changes.iter().next().copied().unwrap_or(0)
        } else if let Some(change) = self.selected_change {
            if path_changes.is_empty() || path_changes.contains(&change) {
                change
            } else {
                path_changes.iter().next().copied().unwrap_or(0)
            }
        } else {
            path_changes.iter().next().copied().unwrap_or(0)
        };

        let mut files = Vec::new();
        let mut seen = BTreeSet::new();
        if !selected_paths.is_empty() {
            for path in &selected_paths {
                if !seen.insert(path.clone()) {
                    continue;
                }
                let entry = self.pending.iter().find(|file| file.depot == *path);
                files.push(SubmitFileState {
                    depot: path.clone(),
                    rev: entry.map_or(0, |file| file.rev),
                    action: entry.map(|file| file.action.clone()).unwrap_or_default(),
                    change: entry.map_or(target, |file| file.change),
                    included: true,
                    checked: false,
                    head_rev: None,
                    have_rev: None,
                    action_owner: None,
                });
            }
        } else {
            for entry in self.pending.iter().filter(|file| file.change == target) {
                if !seen.insert(entry.depot.clone()) {
                    continue;
                }
                files.push(SubmitFileState {
                    depot: entry.depot.clone(),
                    rev: entry.rev,
                    action: entry.action.clone(),
                    change: entry.change,
                    included: true,
                    checked: false,
                    head_rev: None,
                    have_rev: None,
                    action_owner: None,
                });
            }
        }

        let (meta_user, meta_description, _, meta_client) = self.pending_change_meta(target);
        let description = if meta_description.trim() == "<enter description here>" {
            String::new()
        } else {
            meta_description
        };
        let error = if path_changes.len() > 1 {
            Some(format!(
                "Selected files span {} changelists. Submit one changelist at a time.",
                path_changes.len()
            ))
        } else {
            None
        };
        let target_numbered = target > 0;
        self.submit = Some(SubmitState {
            change: target,
            client: if meta_client.is_empty() {
                self.client.clone()
            } else {
                meta_client
            },
            user: if meta_user.is_empty() {
                self.user.clone()
            } else {
                meta_user
            },
            description,
            files,
            jobs: Vec::new(),
            original_jobs: BTreeSet::new(),
            removed_jobs: BTreeSet::new(),
            job_input: String::new(),
            unchanged: SubmitUnchanged::Submit,
            keep_open: false,
            checking: false,
            loading_jobs: target_numbered,
            jobs_unavailable: false,
            error,
            last_submitted: None,
        });
        self.submit_stage = SubmitStage::Idle;
        self.submit_errors.clear();
        self.submit_fstat_buf.clear();

        let has_files = self.submit.as_ref().is_some_and(|state| !state.files.is_empty());
        if self.busy.is_some() {
            if let Some(state) = self.submit.as_mut() {
                state.checking = false;
                state.loading_jobs = false;
                state.jobs_unavailable = target_numbered;
            }
        } else if has_files {
            self.start_submit_check();
        } else if target_numbered {
            self.start_submit_jobs();
        }
    }

    fn start_submit_check(&mut self) {
        let Some(paths) = self
            .submit
            .as_ref()
            .map(|state| state.files.iter().map(|file| file.depot.clone()).collect::<Vec<_>>())
        else {
            return;
        };
        if paths.is_empty() {
            if let Some(state) = self.submit.as_mut() {
                state.checking = false;
            }
            return;
        }
        if self.busy.is_some() {
            if let Some(state) = self.submit.as_mut() {
                state.checking = false;
            }
            return;
        }
        if let Some(state) = self.submit.as_mut() {
            state.checking = true;
        }
        self.submit_fstat_buf.clear();
        let arg_sets = paths.into_iter().map(|path| vec![path]).collect();
        self.start_batch(Job::SubmitCheck, "user-fstat", arg_sets);
        if self.busy.is_none() {
            if let Some(state) = self.submit.as_mut() {
                state.checking = false;
                state.loading_jobs = false;
                state.jobs_unavailable = true;
            }
        }
    }

    fn start_submit_jobs(&mut self) {
        let Some(number) = self
            .submit
            .as_ref()
            .map(|state| state.change)
            .filter(|number| *number > 0)
        else {
            if let Some(state) = self.submit.as_mut() {
                state.loading_jobs = false;
            }
            return;
        };
        if self.busy.is_some() {
            if let Some(state) = self.submit.as_mut() {
                state.loading_jobs = false;
                state.jobs_unavailable = true;
            }
            return;
        }
        if let Some(state) = self.submit.as_mut() {
            state.loading_jobs = true;
            state.jobs_unavailable = false;
        }
        self.start(
            Job::SubmitJobs,
            "user-fixes",
            vec!["-c".to_string(), number.to_string()],
        );
        if self.busy.is_none() {
            if let Some(state) = self.submit.as_mut() {
                state.loading_jobs = false;
                state.jobs_unavailable = true;
            }
        }
    }

    fn flush_submit_fstat(&mut self) {
        if self.submit_fstat_buf.is_empty() {
            return;
        }
        let fields = std::mem::take(&mut self.submit_fstat_buf);
        let Some(depot) = fields.get("depotFile").cloned() else {
            return;
        };
        if let Some(state) = self.submit.as_mut() {
            if let Some(file) = state.files.iter_mut().find(|file| file.depot == depot) {
                file.checked = true;
                file.head_rev = fields.get("headRev").and_then(|value| value.parse::<u32>().ok());
                file.have_rev = fields.get("haveRev").and_then(|value| value.parse::<u32>().ok());
                file.action_owner = fields.get("actionOwner").cloned();
            }
        }
    }

    fn submit_sync_state(&self, file: &SubmitFileState) -> Option<bool> {
        let action = file.action.to_ascii_lowercase();
        // Adds/branches have no previous revision to sync, and deletes do not
        // submit content.
        if action.contains("add") || action.contains("branch") || action.contains("delete") {
            return Some(false);
        }
        let head = file.head_rev.or_else(|| {
            self.files
                .iter()
                .find(|entry| entry.depot == file.depot)
                .map(|entry| entry.rev)
        });
        // The fstat haveRev field is only a presence marker in this client
        // core, so the have list is the authoritative synced revision.
        let have = self.have.get(&file.depot).copied();
        if file.checked && head.is_none() {
            return Some(false);
        }
        match (head, have) {
            (Some(head), Some(have)) => Some(have < head),
            (Some(_), None) if !self.have.is_empty() => Some(true),
            _ => None,
        }
    }

    fn submit_validation(&self, state: &SubmitState) -> SubmitValidation {
        let mut validation = SubmitValidation::default();
        validation.total = state.files.len();
        validation.included = state.files.iter().filter(|file| file.included).count();
        if state.description.trim().is_empty() {
            validation
                .blockers
                .push("Description is empty; a description is required before submit.".to_string());
        }
        if validation.included == 0 {
            validation
                .blockers
                .push("No files are included; select at least one file.".to_string());
        }
        let changes: BTreeSet<u32> = state
            .files
            .iter()
            .filter(|file| file.included)
            .map(|file| file.change)
            .collect();
        if changes.len() > 1 {
            validation.blockers.push(format!(
                "Included files belong to {} changelists ({}); submit one changelist at a time.",
                changes.len(),
                changes
                    .iter()
                    .map(u32::to_string)
                    .collect::<Vec<_>>()
                    .join(", ")
            ));
        }
        for job in &state.jobs {
            if job.split_whitespace().count() != 1 {
                validation
                    .blockers
                    .push(format!("Job name '{job}' is not well-formed."));
            }
        }
        for file in state.files.iter().filter(|file| file.included) {
            if file.action.is_empty() {
                validation.blockers.push(format!(
                    "{} is not opened in this changelist and cannot be submitted.",
                    file.depot
                ));
                continue;
            }
            let action = file.action.to_ascii_lowercase();
            if action.contains("delete") {
                validation.warnings.push(format!(
                    "{} is marked for delete and will be removed from the depot.",
                    file.depot
                ));
            }
            if action.contains("move") {
                validation.warnings.push(format!(
                    "{} is moved/renamed; verify both source and destination.",
                    file.depot
                ));
            }
            if let Some(owner) = file.action_owner.as_ref() {
                if !owner.is_empty() && owner != &state.user {
                    validation.warnings.push(format!(
                        "{} is opened by {owner}.",
                        file.depot
                    ));
                }
            }
            match self.submit_sync_state(file) {
                Some(stale) => {
                    validation.sync_known += 1;
                    if stale {
                        validation.sync_stale += 1;
                    }
                }
                None => validation.sync_unknown += 1,
            }
        }
        if validation.sync_stale > 0 {
            validation.blockers.push(format!(
                "{} included file(s) are not at head; sync before submit.",
                validation.sync_stale
            ));
        }
        if state.checking {
            validation
                .notes
                .push("Files at head: checking with fstat…".to_string());
        } else if validation.sync_unknown > 0 {
            validation.notes.push(format!(
                "Files at head: {} file(s) not checked (no head/have revision reported).",
                validation.sync_unknown
            ));
        } else if validation.sync_known > 0 {
            validation.notes.push(format!(
                "Files at head: {} file(s) checked.",
                validation.sync_known
            ));
        }
        validation.notes.push(
            "Pending resolve: not checked automatically — this client core has no resolve-state \
             query; use Actions > Resolving > Resolve… before submitting."
                .to_string(),
        );
        validation.notes.push(
            "Locked by others: not checked — this client core does not expose other users' locks."
                .to_string(),
        );
        if state.loading_jobs {
            validation.notes.push("Jobs: loading existing fixes…".to_string());
        } else if state.jobs_unavailable {
            validation.notes.push(
                "Jobs: existing fixes could not be loaded; only jobs edited here will be applied."
                    .to_string(),
            );
        }
        validation
    }

    /// Build the change spec used by Save and by the pre-submit description
    /// save. Only included files are listed.
    fn build_submit_spec(&self, state: &SubmitState, change: &str) -> String {
        let mut text = format!(
            "Change:\t{change}\n\nDate:\t\n\nClient:\t{}\n\nUser:\t{}\n\nStatus:\tpending\n\nDescription:\n",
            state.client, state.user
        );
        if state.description.is_empty() {
            text.push_str("\t\n");
        } else {
            for line in state.description.lines() {
                text.push('\t');
                text.push_str(line);
                text.push('\n');
            }
        }
        text.push_str("\nFiles:\n");
        for file in state.files.iter().filter(|file| file.included) {
            text.push('\t');
            text.push_str(&file.depot);
            if file.rev > 0 {
                text.push('\t');
                text.push('#');
                text.push_str(&file.rev.to_string());
            }
            text.push('\n');
        }
        text
    }

    fn take_submit_errors(&mut self, fallback: &str) -> String {
        let errors = std::mem::take(&mut self.submit_errors);
        if errors.is_empty() {
            fallback.to_string()
        } else {
            errors.join("\n")
        }
    }

    fn start_submit_save(&mut self, then_submit: bool) {
        if self.busy.is_some() {
            if let Some(state) = self.submit.as_mut() {
                state.error = Some("Another operation is still running.".to_string());
            }
            return;
        }
        let Some(state) = self.submit.as_ref() else {
            return;
        };
        let change = if state.change == 0 {
            "new".to_string()
        } else {
            state.change.to_string()
        };
        let spec = self.build_submit_spec(state, &change);
        self.submit_after_save = then_submit;
        self.submit_errors.clear();
        if let Some(state) = self.submit.as_mut() {
            state.error = None;
        }
        self.submit_stage = SubmitStage::Saving;
        self.start_with(
            Job::SaveChange,
            "user-change",
            vec!["-i".to_string()],
            Some(spec),
        );
        if self.busy.is_none() {
            self.submit_stage = SubmitStage::Idle;
            if let Some(state) = self.submit.as_mut() {
                state.error = Some("Could not start the changelist save.".to_string());
            }
        }
    }

    fn start_submit_job_sync(&mut self) {
        let Some(state) = self.submit.as_ref() else {
            return;
        };
        let change = state.change;
        let mut actions: Vec<(bool, String)> = Vec::new();
        for job in &state.removed_jobs {
            actions.push((false, job.clone()));
        }
        for job in &state.jobs {
            if !state.original_jobs.contains(job) {
                actions.push((true, job.clone()));
            }
        }
        if actions.is_empty() {
            self.start_submit_command();
            return;
        }
        if change == 0 {
            if let Some(state) = self.submit.as_mut() {
                state.error = Some(
                    "A numbered changelist is required before jobs can be attached.".to_string(),
                );
            }
            self.submit_stage = SubmitStage::Idle;
            return;
        }
        if self.busy.is_some() {
            if let Some(state) = self.submit.as_mut() {
                state.error = Some("Another operation is still running.".to_string());
            }
            self.submit_stage = SubmitStage::Idle;
            return;
        }
        let arg_sets = actions
            .into_iter()
            .map(|(add, job)| {
                if add {
                    vec!["-c".to_string(), change.to_string(), job]
                } else {
                    vec![
                        "-d".to_string(),
                        "-c".to_string(),
                        change.to_string(),
                        job,
                    ]
                }
            })
            .collect();
        self.submit_errors.clear();
        if let Some(state) = self.submit.as_mut() {
            state.error = None;
        }
        self.submit_stage = SubmitStage::Fixing;
        self.start_batch(Job::Fix, "user-fix", arg_sets);
        if self.busy.is_none() {
            self.submit_stage = SubmitStage::Idle;
            if let Some(state) = self.submit.as_mut() {
                state.error = Some("Could not start the job update.".to_string());
            }
        }
    }

    fn start_submit_command(&mut self) {
        let Some(state) = self.submit.as_ref() else {
            return;
        };
        let change = state.change;
        if change == 0 {
            if let Some(state) = self.submit.as_mut() {
                state.error = Some(
                    "The changelist must be saved before the files can be submitted.".to_string(),
                );
            }
            self.submit_stage = SubmitStage::Idle;
            return;
        }
        let paths: Vec<String> = state
            .files
            .iter()
            .filter(|file| file.included)
            .map(|file| file.depot.clone())
            .collect();
        if paths.is_empty() {
            if let Some(state) = self.submit.as_mut() {
                state.error = Some("Select at least one file to submit.".to_string());
            }
            self.submit_stage = SubmitStage::Idle;
            return;
        }
        let mut args = vec!["-c".to_string(), change.to_string()];
        if state.unchanged.reopen() {
            args.push("-r".to_string());
        }
        args.push("-d".to_string());
        args.push(state.description.trim().to_string());
        args.extend(paths);
        if self.busy.is_some() {
            if let Some(state) = self.submit.as_mut() {
                state.error = Some("Another operation is still running.".to_string());
            }
            self.submit_stage = SubmitStage::Idle;
            return;
        }
        self.submit_errors.clear();
        if let Some(state) = self.submit.as_mut() {
            state.error = None;
        }
        self.submit_stage = SubmitStage::Submitting;
        self.start(Job::Submit, "user-submit", args);
        if self.busy.is_none() {
            self.submit_stage = SubmitStage::Idle;
            if let Some(state) = self.submit.as_mut() {
                state.error = Some("Could not start the submit.".to_string());
            }
        }
    }

    fn finish_submit_check(&mut self, _error: bool) {
        if let Some(state) = self.submit.as_mut() {
            state.checking = false;
        }
        if self.submit.as_ref().is_some_and(|state| state.loading_jobs)
            && self.busy.is_none()
        {
            self.start_submit_jobs();
        }
    }

    fn finish_submit_jobs_load(&mut self, error: bool) {
        if let Some(state) = self.submit.as_mut() {
            state.loading_jobs = false;
            if error {
                state.jobs_unavailable = true;
            }
        }
    }

    fn finish_submit_save(&mut self, error: bool) {
        if error {
            let message = self.take_submit_errors("The server rejected the changelist update.");
            self.submit_stage = SubmitStage::Idle;
            if let Some(state) = self.submit.as_mut() {
                state.error = Some(message);
            }
            return;
        }
        let created = self.created_change.take();
        if let Some(state) = self.submit.as_mut() {
            if let Some(number) = created {
                state.change = number;
                for file in &mut state.files {
                    if file.change == 0 {
                        file.change = number;
                    }
                }
            }
        }
        let then_submit = self.submit_after_save;
        self.submit_stage = SubmitStage::Idle;
        let change = self.submit.as_ref().map(|state| state.change).unwrap_or(0);
        if change == 0 {
            let message = self.take_submit_errors("The server did not return a changelist number.");
            if let Some(state) = self.submit.as_mut() {
                state.error = Some(message);
            }
            return;
        }
        self.submit_errors.clear();
        if then_submit {
            self.start_submit_job_sync();
        } else {
            self.status = format!("Description saved for changelist {change}");
            if let Some(state) = self.submit.as_mut() {
                state.error = None;
            }
            self.refresh_pending(Some(change));
        }
    }

    fn finish_submit_job_sync(&mut self, error: bool) {
        if error {
            let message = self.take_submit_errors("The server rejected the job update.");
            self.submit_stage = SubmitStage::Idle;
            if let Some(state) = self.submit.as_mut() {
                state.error = Some(message);
                // A retry must not try to remove a fix that already went away.
                state.removed_jobs.clear();
            }
            return;
        }
        if let Some(state) = self.submit.as_mut() {
            state.original_jobs = state.jobs.iter().cloned().collect();
            state.removed_jobs.clear();
            state.error = None;
        }
        self.submit_stage = SubmitStage::Idle;
        self.start_submit_command();
    }

    fn finish_submit_command(&mut self, error: bool) {
        if error {
            let message = self.take_submit_errors("The server rejected the submit.");
            self.submit_stage = SubmitStage::Idle;
            if let Some(state) = self.submit.as_mut() {
                state.error = Some(message);
            }
            return;
        }
        let (keep_open, change) = self
            .submit
            .as_ref()
            .map(|state| (state.keep_open, state.change))
            .unwrap_or((false, 0));
        // Renames keep the old workspace file until the submit that includes
        // the move/delete pair succeeds (the core reads the source during
        // submit). Remove only the sources this submit actually consumed.
        let renamed_sources: Vec<String> = self
            .submit
            .as_ref()
            .map(|state| {
                state
                    .files
                    .iter()
                    .filter(|file| file.included && file.action == "move/delete")
                    .map(|file| file.depot.clone())
                    .collect()
            })
            .unwrap_or_default();
        let had_renamed_sources = !renamed_sources.is_empty();
        self.submit_stage = SubmitStage::Idle;
        self.submit_errors.clear();
        for depot in renamed_sources {
            if let Some(local) = self.move_source_locals.remove(&depot) {
                if std::path::Path::new(&local).is_file() {
                    if let Err(error) = std::fs::remove_file(&local) {
                        self.push(
                            format!(
                                "fcc: submitted the rename but could not remove the old workspace file {local}: {error}"
                            ),
                            true,
                        );
                    }
                }
            }
        }
        if had_renamed_sources {
            self.refresh_workspace_after_file_op = true;
        }
        if let Some(state) = self.submit.as_mut() {
            state.error = None;
            state.last_submitted = Some(change);
        }
        if keep_open {
            self.status = format!("Change {change} submitted; submit window left open.");
        } else {
            self.submit = None;
            self.submit_fstat_buf.clear();
        }
    }

    fn delete_pending_change(&mut self, number: u32) {
        if !self.can_delete_pending_change(number) {
            self.open_delete_change_dialog(number);
            return;
        }
        self.deleting_change = Some(number);
        self.start(Job::DeleteChange, "user-change", vec!["-d".into(), number.to_string()]);
    }

    fn refresh_after_shelf(&mut self, select: Option<u32>) {
        self.refresh_workspace_after_shelf = true;
        self.refresh_pending(select);
    }

    fn open_shelve_dialog(&mut self, paths: Vec<String>, requested: Option<u32>) {
        let entries = self.shelve_paths_in_pending(&paths);
        let path_changes: BTreeSet<u32> = entries.iter().map(|file| file.change).collect();
        let target = if path_changes.len() == 1 {
            path_changes.iter().next().copied().unwrap_or(0)
        } else if let Some(change) = requested {
            change
        } else if let Some(change) = self.selected_change {
            change
        } else {
            self.pending.first().map(|file| file.change).unwrap_or(0)
        };
        let target = if self.pending.iter().any(|file| file.change == target) {
            target
        } else {
            self.pending
                .first()
                .map(|file| file.change)
                .unwrap_or(target)
        };
        let all: BTreeSet<String> = self
            .pending
            .iter()
            .filter(|file| file.change == target)
            .map(|file| file.depot.clone())
            .collect();
        if all.is_empty() {
            self.status = format!(
                "Change {} has no open files to shelve",
                if target == 0 {
                    "default".to_string()
                } else {
                    target.to_string()
                }
            );
            return;
        }
        let mut included = all.clone();
        if !entries.is_empty() {
            let chosen: BTreeSet<String> = entries
                .iter()
                .filter(|file| file.change == target)
                .map(|file| file.depot.clone())
                .collect();
            if !chosen.is_empty() {
                included = chosen;
            }
        }
        self.shelve = Some(ShelveDialog {
            target,
            included,
            revert_after: self.shelve_revert_after,
            overwrite: true,
            completed: false,
            error: None,
        });
    }

    fn build_shelve_spec(&self, paths: &[String]) -> String {
        let mut text = format!(
            "Change:\tnew\n\nDate:\t\n\nClient:\t{}\n\nUser:\t{}\n\nStatus:\tnew\n\nDescription:\n",
            self.client, self.user
        );
        text.push_str("\tShelved files\n\nFiles:\n");
        for path in paths {
            text.push('\t');
            text.push_str(path);
            text.push('\n');
        }
        text
    }

    fn apply_shelve(&mut self) {
        let Some(dialog) = self.shelve.as_ref() else {
            return;
        };
        if dialog.completed {
            return;
        }
        let target = dialog.target;
        let all: BTreeSet<String> = self
            .pending
            .iter()
            .filter(|file| file.change == target)
            .map(|file| file.depot.clone())
            .collect();
        if all.is_empty() {
            if let Some(dialog) = self.shelve.as_mut() {
                dialog.error = Some("No open files remain in this changelist.".to_string());
            }
            return;
        }
        if dialog.included != all {
            if let Some(dialog) = self.shelve.as_mut() {
                dialog.error = Some(
                    "The client core shelves every open file in a changelist. Include all files or move the others first."
                        .to_string(),
                );
            }
            return;
        }
        if self.shelves.contains_key(&target) && !dialog.overwrite {
            if let Some(dialog) = self.shelve.as_mut() {
                dialog.error = Some(
                    "An existing shelf can only be replaced; the client core has no keep-existing option."
                        .to_string(),
                );
            }
            return;
        }
        let paths: Vec<String> = all.iter().cloned().collect();
        let revert_after = dialog.revert_after;
        self.shelve_revert_after = revert_after;
        if target == 0 {
            let spec = self.build_shelve_spec(&paths);
            self.shelf_errors.clear();
            self.shelf_stage = ShelfStage::Saving;
            self.start_with(
                Job::SaveChange,
                "user-change",
                vec!["-i".to_string()],
                Some(spec),
            );
            if self.busy.is_none() {
                self.shelf_stage = ShelfStage::Idle;
                if let Some(dialog) = self.shelve.as_mut() {
                    dialog.error =
                        Some("Could not start the changelist save.".to_string());
                }
            }
        } else {
            self.start_shelve_command(target);
        }
    }

    fn start_shelve_command(&mut self, change: u32) {
        if self.busy.is_some() {
            if let Some(dialog) = self.shelve.as_mut() {
                dialog.error = Some("Another operation is still running.".to_string());
            }
            return;
        }
        self.shelf_errors.clear();
        if let Some(shelf) = self.shelves.get_mut(&change) {
            // A successful shelve replaces the shelf; collect the new file
            // report rather than appending it to the previous contents.
            shelf.files.clear();
        }
        self.shelf_stage = ShelfStage::Shelving;
        self.start(
            Job::Shelve,
            "user-shelve",
            vec!["-c".to_string(), change.to_string()],
        );
        if self.busy.is_none() {
            self.shelf_stage = ShelfStage::Idle;
            if let Some(dialog) = self.shelve.as_mut() {
                dialog.error = Some("Could not start the shelve.".to_string());
            }
        }
    }

    fn take_shelf_errors(&mut self, fallback: &str) -> String {
        let errors = std::mem::take(&mut self.shelf_errors);
        if errors.is_empty() {
            fallback.to_string()
        } else {
            errors.join("\n")
        }
    }

    fn finish_shelve_save(&mut self, error: bool) {
        self.shelf_stage = ShelfStage::Idle;
        if error {
            let message = self.take_shelf_errors("The server rejected the new changelist.");
            if let Some(dialog) = self.shelve.as_mut() {
                dialog.error = Some(message);
            }
            return;
        }
        let created = self.created_change.take();
        let Some(number) = created else {
            if let Some(dialog) = self.shelve.as_mut() {
                dialog.error = Some("The server did not return a changelist number.".to_string());
            }
            return;
        };
        if let Some(dialog) = self.shelve.as_mut() {
            dialog.target = number;
            dialog.error = None;
        }
        // The server moved every default-changelist file into the new change.
        // Keep the working copy aligned so a failed shelve can be retried.
        for file in &mut self.pending {
            if file.change == 0 {
                file.change = number;
            }
        }
        self.start_shelve_command(number);
    }

    fn finish_shelve(&mut self, error: bool) {
        self.shelf_stage = ShelfStage::Idle;
        if error {
            let message = self.take_shelf_errors("The server rejected the shelve.");
            if let Some(dialog) = self.shelve.as_mut() {
                dialog.error = Some(message);
            }
            return;
        }
        let (target, revert_after, included) = match self.shelve.as_ref() {
            Some(dialog) => (dialog.target, dialog.revert_after, dialog.included.clone()),
            None => return,
        };
        let paths: Vec<String> = if included.is_empty() {
            self.shelf_files(target)
        } else {
            included.into_iter().collect()
        };
        if let Some(shelf) = self.shelves.get_mut(&target) {
            shelf.change = target;
            if shelf.files.is_empty() {
                shelf.files = paths.clone();
            }
        } else {
            let mut shelf = ShelfInfo::default();
            shelf.change = target;
            shelf.files = paths.clone();
            self.shelves.insert(target, shelf);
        }
        self.shelf_errors.clear();
        if revert_after && !paths.is_empty() {
            self.shelf_stage = ShelfStage::Reverting;
            self.start(Job::Revert, "user-revert", paths);
            if self.busy.is_none() {
                self.shelf_stage = ShelfStage::Idle;
                if let Some(dialog) = self.shelve.as_mut() {
                    dialog.completed = true;
                    dialog.error = Some(format!(
                        "Shelf created for change {target}, but the revert could not be started."
                    ));
                }
                self.refresh_after_shelf(Some(target));
            }
            return;
        }
        self.shelve = None;
        self.status = format!("Shelved files in change {target}");
        self.refresh_after_shelf(Some(target));
    }

    fn finish_shelve_revert(&mut self, error: bool) {
        self.shelf_stage = ShelfStage::Idle;
        let target = self.shelve.as_ref().map(|dialog| dialog.target).unwrap_or(0);
        if error {
            let message = self.take_shelf_errors("The server rejected the revert.");
            if let Some(dialog) = self.shelve.as_mut() {
                dialog.completed = true;
                dialog.error = Some(format!(
                    "Shelf created for change {target}, but the revert failed:\n{message}"
                ));
            }
            self.refresh_after_shelf(Some(target));
            return;
        }
        self.shelf_errors.clear();
        self.shelve = None;
        self.status = format!("Shelved change {target} and reverted the included files");
        self.refresh_after_shelf(Some(target));
    }

    fn open_unshelve_dialog(&mut self, source: Option<u32>) {
        let source = source
            .filter(|change| self.shelves.contains_key(change))
            .or_else(|| self.selected_shelf_change())
            .or_else(|| self.shelves.keys().copied().next());
        let Some(source) = source else {
            self.status =
                "No shelved changelists are loaded; refresh Pending first".to_string();
            return;
        };
        let files = self.shelf_files(source);
        let included: BTreeSet<String> = files.iter().cloned().collect();
        self.unshelve = Some(UnshelveDialog {
            source,
            target: 0,
            included,
            delete_after: self.unshelve_delete_after,
            completed: false,
            error: None,
        });
    }

    fn apply_unshelve(&mut self) {
        let Some(dialog) = self.unshelve.as_ref() else {
            return;
        };
        if dialog.completed {
            return;
        }
        if !self.shelves.contains_key(&dialog.source) {
            if let Some(dialog) = self.unshelve.as_mut() {
                dialog.error =
                    Some("The shelf is no longer loaded; refresh Pending and retry.".to_string());
            }
            return;
        }
        let files = self.shelf_files(dialog.source);
        let all: BTreeSet<String> = files.iter().cloned().collect();
        if !all.is_empty() && dialog.included != all {
            if let Some(dialog) = self.unshelve.as_mut() {
                dialog.error = Some(
                    "The client core unshelves every file in a shelf. Include all files or split the shelf first."
                        .to_string(),
                );
            }
            return;
        }
        let source = dialog.source;
        let target = dialog.target;
        let delete_after = dialog.delete_after;
        self.unshelve_delete_after = delete_after;
        if self.busy.is_some() {
            if let Some(dialog) = self.unshelve.as_mut() {
                dialog.error = Some("Another operation is still running.".to_string());
            }
            return;
        }
        self.shelf_errors.clear();
        self.shelf_stage = ShelfStage::Unshelving;
        self.start(
            Job::Unshelve,
            "user-unshelve",
            vec![
                "-s".to_string(),
                source.to_string(),
                "-c".to_string(),
                target.to_string(),
            ],
        );
        if self.busy.is_none() {
            self.shelf_stage = ShelfStage::Idle;
            if let Some(dialog) = self.unshelve.as_mut() {
                dialog.error = Some("Could not start the unshelve.".to_string());
            }
        }
    }

    fn finish_unshelve(&mut self, error: bool) {
        self.shelf_stage = ShelfStage::Idle;
        if error {
            let message = self.take_shelf_errors("The server rejected the unshelve.");
            if let Some(dialog) = self.unshelve.as_mut() {
                dialog.error = Some(message);
            }
            return;
        }
        let (source, target, delete_after) = match self.unshelve.as_ref() {
            Some(dialog) => (dialog.source, dialog.target, dialog.delete_after),
            None => return,
        };
        self.shelf_errors.clear();
        if delete_after {
            self.delete_shelf_confirm = None;
            if self.start_delete_shelf(source) {
                if let Some(dialog) = self.unshelve.as_mut() {
                    dialog.error = None;
                }
                return;
            }
            if let Some(dialog) = self.unshelve.as_mut() {
                dialog.completed = true;
                dialog.error = Some(format!(
                    "Unshelved change {source}, but the shelf could not be deleted."
                ));
            }
            self.refresh_after_shelf(Some(target));
            return;
        }
        self.unshelve = None;
        self.status = format!("Unshelved change {source} into changelist {target}");
        self.refresh_after_shelf(Some(target));
    }

    fn open_delete_shelf_dialog(&mut self, change: Option<u32>) {
        let change = change
            .filter(|change| self.shelves.contains_key(change))
            .or_else(|| self.selected_shelf_change());
        let Some(change) = change else {
            self.status = "Select a changelist with shelved files first".to_string();
            return;
        };
        self.delete_shelf_confirm = Some(DeleteShelfConfirm {
            change,
            error: None,
        });
    }

    fn start_delete_shelf(&mut self, change: u32) -> bool {
        if self.busy.is_some() {
            return false;
        }
        self.shelf_errors.clear();
        self.shelf_stage = ShelfStage::DeletingShelf;
        self.start(
            Job::DeleteShelf,
            "user-shelve",
            vec!["-c".to_string(), change.to_string(), "-d".to_string()],
        );
        if self.busy.is_none() {
            self.shelf_stage = ShelfStage::Idle;
            return false;
        }
        true
    }

    fn finish_delete_shelf(&mut self, error: bool) {
        self.shelf_stage = ShelfStage::Idle;
        let change = self
            .unshelve
            .as_ref()
            .map(|dialog| dialog.source)
            .or_else(|| self.delete_shelf_confirm.as_ref().map(|confirm| confirm.change));
        let Some(change) = change else {
            return;
        };
        if error {
            let message = self.take_shelf_errors("The server rejected the shelf deletion.");
            if self.unshelve.is_some() {
                if let Some(dialog) = self.unshelve.as_mut() {
                    dialog.completed = true;
                    dialog.error = Some(format!(
                        "Unshelved change {change}, but deleting the shelf failed:\n{message}"
                    ));
                }
            } else if let Some(confirm) = self.delete_shelf_confirm.as_mut() {
                confirm.error = Some(message);
            }
            return;
        }
        self.shelf_errors.clear();
        self.shelves.remove(&change);
        if self.unshelve.is_some() {
            let target = self
                .unshelve
                .as_ref()
                .map(|dialog| dialog.target)
                .unwrap_or(change);
            self.unshelve = None;
            self.status = format!("Unshelved change {change} and deleted the shelf");
            self.refresh_after_shelf(Some(target));
        } else if self.delete_shelf_confirm.is_some() {
            self.delete_shelf_confirm = None;
            self.status = format!("Deleted the shelved files in change {change}");
            self.refresh_pending(Some(change));
        }
    }

    fn depot_target(&self) -> String {
        if let Some(selection) = &self.selected_tree {
            if !selection.depot_path.is_empty() {
                return selection.depot_path.clone();
            }
        }
        "//...".to_string()
    }

    fn select_tab(&mut self, tab: MainTab) {
        let added = !self.open_tabs.contains(&tab);
        let changed = added || self.active_tab != tab;
        if added {
            self.open_tabs.push(tab);
        }
        self.active_tab = tab;
        self.detail_tab = 0;
        if changed {
            self.mark_ui_dirty();
        }
        if added {
            // Persist the open set as soon as a view is restored from "+" so
            // reopening survives a relaunch even without an idle frame.
            self.flush_ui_state(true);
        }
        if self.demo_mode()
            && tab != MainTab::Files
            && self.selected_row[tab.index()].is_none()
        {
            self.selected_row[tab.index()] = Some(0);
        }
        if self.configured {
            self.refresh_active();
        }
    }

    /// Closes a view without dropping its per-view state (filters, columns,
    /// sort, details). The arrays are keyed by stable view index, so reopening
    /// the view later restores exactly what the user left behind.
    fn close_tab(&mut self, tab: MainTab) {
        let Some(index) = self
            .open_tabs
            .iter()
            .position(|candidate| *candidate == tab)
        else {
            return;
        };
        self.open_tabs.remove(index);
        if self.open_tabs.is_empty() {
            // Never leave the window without an active view: fall back to the
            // reference default view.
            self.open_tabs.push(MainTab::Files);
            self.active_tab = MainTab::Files;
        } else if self.active_tab == tab {
            // Prefer the neighbour on the left, then the tab that slid into
            // the closed slot when the last tab was closed.
            let neighbour = index.saturating_sub(1).min(self.open_tabs.len() - 1);
            self.active_tab = self.open_tabs[neighbour];
            self.detail_tab = 0;
        }
        self.mark_ui_dirty();
        // The reference writes the tab set on change; do the same so a close
        // survives an abrupt exit instead of waiting for the debounce.
        self.flush_ui_state(true);
    }

    fn has_selection(&self) -> bool {
        self.selected_tree.is_some() || self.selected_row[self.active_tab.index()].is_some()
    }

    fn selected_tree_is_file(&self) -> bool {
        self.selected_tree
            .as_ref()
            .map(|selection| selection.is_file)
            .unwrap_or(false)
    }

    fn history_is_file(&self) -> bool {
        self.selected_tree_is_file()
            || self.selected_row[MainTab::Files.index()].is_some()
    }

    fn history_file_path(&self) -> String {
        if let Some(selection) = &self.selected_tree {
            if selection.is_file {
                return selection.workspace_path.clone();
            }
        }
        if let Some(index) = self.selected_row[MainTab::Files.index()] {
            let rows = self.table_rows(MainTab::Files);
            if let Some(row) = rows.get(index) {
                if let Some(name) = row.cells.first() {
                    return format!(
                        "{}/{}",
                        self.address.trim_end_matches('/'),
                        name.text
                    );
                }
            }
        }
        self.address.clone()
    }

    fn history_depot_path(&self) -> String {
        if let Some(selection) = &self.selected_tree {
            if selection.is_file {
                return selection.depot_path.clone();
            }
        }
        self.history_file_path()
    }

    fn active_row(&self) -> Option<usize> {
        self.selected_row[self.active_tab.index()]
    }

    fn selection_path(&self) -> String {
        if let Some(selection) = &self.selected_tree {
            let path = if self.left_tab == LeftTab::Depot {
                &selection.depot_path
            } else {
                &selection.workspace_path
            };
            return path.trim_end_matches('/').to_string();
        }
        if let Some(row) = self.active_row() {
            let rows = self.table_rows(self.active_tab);
            if let Some(entry) = rows.get(row) {
                if let Some(first) = entry.cells.first() {
                    return match self.active_tab {
                        MainTab::Files => format!(
                            "{}{}",
                            self.address.trim_end_matches('/'),
                            format!("/{}", first.text)
                        ),
                        MainTab::Streams => format!(
                            "{}{}",
                            self.address.trim_end_matches('/'),
                            format!("/{}", first.text)
                        ),
                        _ => self.address.trim_end_matches('/').to_string(),
                    };
                }
            }
        }
        String::new()
    }

    fn target_path(&self) -> Option<String> {
        let path = self.selection_path();
        if path.is_empty() {
            None
        } else {
            Some(path)
        }
    }

    /// Rows exactly as `draw_table` renders them for this tab, so selection
    /// indices and the paths used by bulk actions stay in sync.
    fn visible_rows(&self, tab: MainTab) -> Vec<TableRow> {
        if tab == MainTab::History && self.history_is_file() {
            self.history_file_rows()
        } else if tab == MainTab::Pending {
            self.pending_rows()
        } else {
            self.sorted_rows(tab)
        }
    }

    /// Drop indices that no longer exist after a filter, refresh or tab switch.
    /// A valid anchor is preserved so Shift-selection keeps its origin.
    fn prune_selection(&mut self, tab: MainTab, row_count: usize) {
        let index = tab.index();
        if row_count == 0 {
            // Keep the selection while a refresh is in flight; the next
            // populated row set prunes it against the new bounds.
            if self.busy.is_none() {
                self.selected_rows[index].clear();
                self.selected_row[index] = None;
                self.selection_anchor[index] = None;
            }
            return;
        }
        let last = row_count - 1;
        self.selected_rows[index].retain(|selected| *selected <= last);
        if !self.selected_row[index].is_some_and(|row| row <= last) {
            self.selected_row[index] = self.selected_rows[index].iter().next().copied();
        }
        if !self.selection_anchor[index].is_some_and(|row| row <= last) {
            self.selection_anchor[index] = self.selected_row[index];
        }
    }

    fn select_single(&mut self, tab: MainTab, index: usize) {
        let slot = tab.index();
        self.selected_rows[slot].clear();
        self.selected_rows[slot].insert(index);
        self.selected_row[slot] = Some(index);
        self.selection_anchor[slot] = Some(index);
    }

    fn toggle_row(&mut self, tab: MainTab, index: usize) {
        let slot = tab.index();
        let removed = self.selected_rows[slot].remove(&index);
        if !removed {
            self.selected_rows[slot].insert(index);
        }
        self.selected_row[slot] = if removed && self.selected_rows[slot].is_empty() {
            None
        } else {
            Some(index)
        };
        if self.selection_anchor[slot].is_none() {
            self.selection_anchor[slot] = Some(index);
        }
    }

    fn extend_selection_to(&mut self, tab: MainTab, index: usize) {
        let slot = tab.index();
        let anchor = self.selection_anchor[slot]
            .or(self.selected_row[slot])
            .unwrap_or(index);
        let (first, last) = if anchor <= index {
            (anchor, index)
        } else {
            (index, anchor)
        };
        self.selected_rows[slot].clear();
        for row in first..=last {
            self.selected_rows[slot].insert(row);
        }
        self.selected_row[slot] = Some(index);
        self.selection_anchor[slot] = Some(anchor);
    }

    fn select_all_visible(&mut self, tab: MainTab, row_count: usize) {
        if row_count == 0 {
            return;
        }
        let slot = tab.index();
        self.selected_rows[slot] = (0..row_count).collect();
        self.selected_row[slot] = Some(0);
        self.selection_anchor[slot] = Some(0);
    }

    fn clear_selection(&mut self, tab: MainTab) {
        let slot = tab.index();
        self.selected_rows[slot].clear();
        self.selected_row[slot] = None;
        self.selection_anchor[slot] = None;
    }

    /// Paths represented by the current multi-selection, falling back to the
    /// single lead row and then to the legacy selection path.
    fn selection_paths(&self, tab: MainTab) -> Vec<String> {
        let rows = self.visible_rows(tab);
        let mut paths = Vec::new();
        for index in self.selected_rows[tab.index()].iter().copied() {
            if let Some(path) = rows.get(index).and_then(|row| row.path.as_ref()) {
                if !path.is_empty() && !paths.contains(path) {
                    paths.push(path.clone());
                }
            }
        }
        if paths.is_empty() {
            if let Some(index) = self.selected_row[tab.index()] {
                if let Some(path) = rows.get(index).and_then(|row| row.path.as_ref()) {
                    if !path.is_empty() {
                        paths.push(path.clone());
                    }
                }
            }
        }
        if paths.is_empty() && tab == self.active_tab {
            if let Some(path) = self.target_path() {
                if !path.is_empty() {
                    paths.push(path);
                }
            }
        }
        paths
    }

    // -----------------------------------------------------------------------
    // Rename/move, filetype and properties (P0-8)
    // -----------------------------------------------------------------------

    /// Resolve a raw depot or workspace path into the file identity used by
    /// the P0-8 commands. Missing local mappings stay empty so callers can
    /// explain why the command is unavailable instead of guessing a path.
    fn file_target_for_raw(&self, raw: &str) -> FileTarget {
        let raw = raw.trim();
        let (depot, local) = if raw.starts_with("//") {
            (
                raw.to_string(),
                self.local_path_for_depot(raw).unwrap_or_default(),
            )
        } else {
            (
                self.depot_path_for_local(raw).unwrap_or_default(),
                raw.to_string(),
            )
        };
        let tracked = !depot.is_empty()
            && (self.files.iter().any(|file| file.depot == depot)
                || self.pending.iter().any(|file| file.depot == depot));
        let open_entry = self.pending.iter().find(|file| file.depot == depot);
        let current_type = open_entry
            .map(|file| file.kind.clone())
            .or_else(|| {
                self.files
                    .iter()
                    .find(|file| file.depot == depot)
                    .map(|file| file.kind.clone())
            })
            .unwrap_or_default();
        let label_raw = if !depot.is_empty() {
            depot.as_str()
        } else {
            raw
        };
        let label = basename(label_raw).to_string();
        FileTarget {
            depot,
            local,
            tracked,
            open: open_entry.is_some(),
            open_change: open_entry.map(|file| file.change).unwrap_or(0),
            open_action: open_entry
                .map(|file| file.action.clone())
                .unwrap_or_default(),
            current_type,
            label,
        }
    }

    /// Mapping-aware local path for a depot path. The have list carries the
    /// real mapping (including stream views); the //depot fallback covers a
    /// file that has not been synced yet.
    fn local_path_for_depot(&self, depot: &str) -> Option<String> {
        if depot.is_empty() {
            return None;
        }
        if !depot.starts_with("//") {
            return Some(depot.to_string());
        }
        if let Some(local) = self.have_local.get(depot) {
            return Some(local.clone());
        }
        depot
            .strip_prefix("//depot/")
            .map(|rest| format!("{}/{}", self.cwd.trim_end_matches('/'), rest))
    }

    /// Best-effort depot path for a local workspace path. The have list is
    /// authoritative; the //depot prefix is the default-mapping fallback.
    fn depot_path_for_local(&self, local: &str) -> Option<String> {
        if local.starts_with("//") {
            return Some(local.to_string());
        }
        if let Some((depot, _)) = self
            .have_local
            .iter()
            .find(|(_, have_local)| have_local.as_str() == local)
        {
            return Some(depot.clone());
        }
        let root = self.cwd.trim_end_matches('/');
        let prefix = format!("{root}/");
        local
            .strip_prefix(&prefix)
            .map(|rest| format!("//depot/{rest}"))
    }

    fn selected_file_target(&self) -> Result<FileTarget, String> {
        if self.busy.is_some() {
            return Err("Another operation is running; wait for it to finish.".to_string());
        }
        let tab = self.active_tab;
        let file_context = matches!(tab, MainTab::Files | MainTab::Pending);
        if file_context && self.selected_row[tab.index()].is_some() {
            if self.selected_rows[tab.index()].len() > 1 {
                return Err(
                    "Select exactly one file; multi-file rename/move/filetype is not supported."
                        .to_string(),
                );
            }
            let rows = self.visible_rows(tab);
            if let Some(path) = self.selected_row[tab.index()]
                .and_then(|index| rows.get(index))
                .and_then(|row| row.path.clone())
                .filter(|path| !path.is_empty())
            {
                return Ok(self.file_target_for_raw(&path));
            }
            return Err("Select an open file, not a changelist.".to_string());
        }
        if let Some(selection) = &self.selected_tree {
            if selection.is_file {
                let raw = if !selection.depot_path.is_empty() {
                    selection.depot_path.clone()
                } else {
                    selection.workspace_path.clone()
                };
                if !raw.is_empty() {
                    return Ok(self.file_target_for_raw(&raw));
                }
            } else {
                return Err("Select a single file, not a folder.".to_string());
            }
        }
        Err("Select a file first.".to_string())
    }

    fn file_target_from_menu(&self, menu: &CtxMenu) -> FileTarget {
        let raw = if !menu.depot_path.is_empty() && menu.depot_path.starts_with("//") {
            menu.depot_path.clone()
        } else if !menu.workspace_path.is_empty() {
            menu.workspace_path.clone()
        } else {
            menu.target.clone()
        };
        self.file_target_for_raw(&raw)
    }

    fn rename_reason_for(&self, target: &FileTarget) -> Option<String> {
        if self.busy.is_some() {
            return Some("Another operation is running; wait for it to finish.".to_string());
        }
        if target.depot.is_empty() {
            Some(
                "Select a depot file; the destination must be inside this workspace mapping."
                    .to_string(),
            )
        } else if !target.tracked {
            Some("Only files tracked in the depot can be renamed or moved.".to_string())
        } else if !self.files.iter().any(|file| file.depot == target.depot) {
            Some(
                "The source must already exist in the depot; pending adds/moves cannot be renamed again."
                    .to_string(),
            )
        } else if target.local.is_empty() {
            Some(
                "The workspace path for this file could not be resolved; sync it first."
                    .to_string(),
            )
        } else if target.open_change > 0 {
            Some(format!(
                "This file is open in changelist {}. Move it to the default changelist before renaming.",
                target.open_change
            ))
        } else if target.open && target.open_action != "edit" {
            Some(format!(
                "This file is open for '{}'; revert or reopen it for edit before renaming.",
                target.open_action
            ))
        } else {
            None
        }
    }

    fn rename_reason(&self) -> Option<String> {
        match self.selected_file_target() {
            Err(reason) => Some(reason),
            Ok(target) => self.rename_reason_for(&target),
        }
    }

    fn filetype_reason_for(&self, target: &FileTarget) -> Option<String> {
        if self.busy.is_some() {
            return Some("Another operation is running; wait for it to finish.".to_string());
        }
        if target.depot.is_empty() {
            Some("Select a depot file tracked in this workspace.".to_string())
        } else if !target.open {
            Some("Only open files can change filetype; check the file out first.".to_string())
        } else if target.local.is_empty() {
            Some(
                "The workspace path for this file could not be resolved; sync it first."
                    .to_string(),
            )
        } else {
            None
        }
    }

    fn change_filetype_reason(&self) -> Option<String> {
        match self.selected_file_target() {
            Err(reason) => Some(reason),
            Ok(target) => self.filetype_reason_for(&target),
        }
    }

    fn properties_reason_for(&self, target: &FileTarget) -> Option<String> {
        if self.busy.is_some() {
            return Some("Another operation is running; wait for it to finish.".to_string());
        }
        if target.depot.is_empty() && target.local.is_empty() {
            Some("Select a file first.".to_string())
        } else {
            None
        }
    }

    fn properties_reason(&self) -> Option<String> {
        match self.selected_file_target() {
            Err(reason) => Some(reason),
            Ok(target) => self.properties_reason_for(&target),
        }
    }

    fn rename_context_reason(&self, menu: &CtxMenu) -> Option<String> {
        match menu.kind {
            CtxKind::TreeFolder => Some(
                "Folder rename/move is not supported; select a single tracked file.".to_string(),
            ),
            CtxKind::PendingRow => {
                Some("Select an open file, not a changelist.".to_string())
            }
            CtxKind::FileRow | CtxKind::PendingFile if menu.paths.len() > 1 => Some(
                "Select exactly one file; multi-file rename/move is not supported.".to_string(),
            ),
            CtxKind::TreeFile | CtxKind::FileRow | CtxKind::PendingFile => {
                self.rename_reason_for(&self.file_target_from_menu(menu))
            }
            _ => self.rename_reason(),
        }
    }

    fn filetype_context_reason(&self, menu: &CtxMenu) -> Option<String> {
        match menu.kind {
            CtxKind::TreeFolder => Some(
                "Folder filetype changes are not supported; select a single open file."
                    .to_string(),
            ),
            CtxKind::PendingRow => {
                Some("Select an open file, not a changelist.".to_string())
            }
            CtxKind::FileRow | CtxKind::PendingFile if menu.paths.len() > 1 => Some(
                "Select exactly one file; multi-file filetype changes are not supported."
                    .to_string(),
            ),
            CtxKind::TreeFile | CtxKind::FileRow | CtxKind::PendingFile => {
                self.filetype_reason_for(&self.file_target_from_menu(menu))
            }
            _ => self.change_filetype_reason(),
        }
    }

    fn properties_context_reason(&self, menu: &CtxMenu) -> Option<String> {
        match menu.kind {
            CtxKind::TreeFolder | CtxKind::PendingRow => {
                Some("Select a single file.".to_string())
            }
            CtxKind::FileRow | CtxKind::PendingFile if menu.paths.len() > 1 => {
                Some("Select exactly one file.".to_string())
            }
            CtxKind::TreeFile | CtxKind::FileRow | CtxKind::PendingFile => {
                self.properties_reason_for(&self.file_target_from_menu(menu))
            }
            _ => self.properties_reason(),
        }
    }

    fn open_rename_dialog(&mut self) {
        let target = match self.action_target.take() {
            Some(target) => target,
            None => match self.selected_file_target() {
                Ok(target) => target,
                Err(reason) => {
                    self.status = reason;
                    return;
                }
            },
        };
        if self.busy.is_some() {
            self.status = "Another operation is running; wait for it to finish.".to_string();
            return;
        }
        if let Some(reason) = self.rename_reason_for(&target) {
            self.status = reason;
            return;
        }
        let location = target
            .depot
            .rsplit_once('/')
            .map(|(parent, _)| parent.to_string())
            .unwrap_or_default();
        self.rename_dialog = Some(RenameDialog {
            from_depot: target.depot,
            from_local: target.local,
            new_name: target.label,
            new_location: location,
            to_depot: String::new(),
            to_local: String::new(),
            confirm_overwrite: false,
            submitting: false,
            awaiting_checkout: false,
            checked_out: false,
            error: None,
        });
    }

    fn rename_validation(&self, dialog: &RenameDialog) -> RenamePreview {
        let name = dialog.new_name.trim();
        let location = dialog.new_location.trim().trim_end_matches('/');
        let mut preview = RenamePreview::default();
        if dialog.from_depot.is_empty() {
            preview.error = Some("No source file is selected.".to_string());
            return preview;
        }
        if name.is_empty() {
            preview.error = Some("Enter a new file name.".to_string());
            return preview;
        }
        if name.contains('/') || name.contains('\\') {
            preview.error = Some(
                "The new name must be a file name; use the location field for directories."
                    .to_string(),
            );
            return preview;
        }
        if invalid_path_component(location) || invalid_path_component(name) {
            preview.error =
                Some("The name or location contains an illegal character.".to_string());
            return preview;
        }
        if location.is_empty()
            || location == "//"
            || !location.starts_with("//")
            || location[2..].contains("//")
            || location
                .split('/')
                .any(|part| part == "." || part == "..")
        {
            preview.error =
                Some("The location must be a normalized depot path starting with //.".to_string());
            return preview;
        }
        preview.to_depot = format!("{location}/{name}");
        if preview.to_depot == dialog.from_depot {
            preview.error = Some("The new path is the same as the current path.".to_string());
            return preview;
        }
        preview.to_local = self
            .local_path_for_depot(&preview.to_depot)
            .unwrap_or_default();
        if preview.to_local.is_empty() {
            // A rename within the same depot directory can reuse the source
            // workspace directory even when the view mapping is not in the
            // have list (for example a stream workspace).
            let same_directory = dialog
                .from_depot
                .rsplit_once('/')
                .map(|(parent, _)| parent)
                == Some(location);
            if same_directory {
                if let Some(parent) = std::path::Path::new(&dialog.from_local).parent() {
                    preview.to_local = parent.join(name).display().to_string();
                }
            }
        }
        if preview.to_local.is_empty() {
            preview.error = Some(
                "The destination is outside this workspace mapping; rename within the same directory or choose a path under //depot/."
                    .to_string(),
            );
            return preview;
        }
        preview.destination_exists = self
            .files
            .iter()
            .any(|file| file.depot == preview.to_depot)
            || self
                .pending
                .iter()
                .any(|file| file.depot == preview.to_depot)
            || std::path::Path::new(&preview.to_local).exists();
        if let Some(file) = self
            .pending
            .iter()
            .find(|file| file.depot == dialog.from_depot)
        {
            if file.change > 0 {
                preview.error = Some(format!(
                    "This file is open in changelist {}. The client core always puts the moved file in the default changelist; move it to the default changelist before renaming.",
                    file.change
                ));
                return preview;
            }
            if file.action != "edit" {
                preview.error = Some(format!(
                    "This file is open for '{}'; revert or reopen it for edit before renaming.",
                    file.action
                ));
                return preview;
            }
        }
        if !std::path::Path::new(&dialog.from_local).is_file() {
            preview.error = Some(format!(
                "The source workspace file is missing: {}. Sync it before renaming.",
                dialog.from_local
            ));
        } else if preview.destination_exists && !dialog.confirm_overwrite {
            preview.error = Some(format!(
                "The destination already exists: {}. Enable overwrite to replace it.",
                preview.to_depot
            ));
        }
        preview
    }

    fn apply_rename(&mut self, mut dialog: RenameDialog) {
        if self.busy.is_some() {
            dialog.error = Some("Another operation is running; wait for it to finish.".to_string());
            self.rename_dialog = Some(dialog);
            return;
        }
        let preview = self.rename_validation(&dialog);
        if let Some(error) = preview.error {
            dialog.error = Some(error);
            self.rename_dialog = Some(dialog);
            return;
        }
        // `user-move` only converts an existing open into move/delete; for an
        // unopened source, check it out first and chain the move on success.
        if !dialog.checked_out
            && !self
                .pending
                .iter()
                .any(|file| file.depot == dialog.from_depot)
        {
            dialog.awaiting_checkout = true;
            dialog.submitting = true;
            dialog.error = None;
            self.file_op_errors.clear();
            self.start(Job::Edit, "user-edit", vec![dialog.from_depot.clone()]);
            if self.busy.is_none() {
                dialog.awaiting_checkout = false;
                dialog.submitting = false;
                dialog.error = Some(self.take_file_op_errors(
                    "The checkout required before the move could not be started; see the Log.",
                ));
            }
            self.rename_dialog = Some(dialog);
            return;
        }
        dialog.to_depot = preview.to_depot;
        dialog.to_local = preview.to_local;
        dialog.submitting = true;
        dialog.error = None;
        self.file_op_errors.clear();
        self.start(
            Job::Move,
            "user-move",
            vec![dialog.from_depot.clone(), dialog.to_depot.clone()],
        );
        if self.busy.is_none() {
            dialog.submitting = false;
            dialog.error = Some(self.take_file_op_errors(
                "The move command could not be started; see the Log.",
            ));
        }
        self.rename_dialog = Some(dialog);
    }

    /// First step of a rename for a tracked-but-unopened file: check it out,
    /// then re-enter `apply_rename` so `user-move` sees an open source.
    fn finish_rename_checkout(&mut self, error: bool) {
        let Some(mut dialog) = self.rename_dialog.take() else {
            self.file_op_errors.clear();
            return;
        };
        dialog.awaiting_checkout = false;
        if error {
            dialog.submitting = false;
            dialog.error = Some(self.take_file_op_errors(
                "The checkout required before the move failed; the source was not changed.",
            ));
            self.rename_dialog = Some(dialog);
            self.refresh_pending(None);
            return;
        }
        dialog.checked_out = true;
        self.apply_rename(dialog);
    }

    fn finish_move(&mut self, error: bool) {
        let Some(mut dialog) = self.rename_dialog.take() else {
            self.file_op_errors.clear();
            return;
        };
        dialog.submitting = false;
        if error {
            dialog.error = Some(self.take_file_op_errors(
                "The move failed; the server message is shown in the Log.",
            ));
            self.rename_dialog = Some(dialog);
            self.refresh_pending(None);
            self.refresh_workspace_after_file_op = true;
            return;
        }
        let from = dialog.from_local.clone();
        let to = dialog.to_local.clone();
        match copy_workspace_file(&from, &to, dialog.confirm_overwrite) {
            Ok(()) => {
                if from != to {
                    self.move_source_locals
                        .insert(dialog.from_depot.clone(), from.clone());
                    self.status = format!(
                        "Moved {from} to {to}. The old workspace file stays until this change is submitted."
                    );
                } else {
                    self.status = format!("Moved {}", dialog.from_depot);
                }
                if let Some((parent, _)) = dialog.to_depot.rsplit_once('/') {
                    self.address = parent.to_string();
                }
                self.rename_dialog = None;
                self.active_tab = MainTab::Pending;
                self.refresh_pending(None);
                self.refresh_workspace_after_file_op = true;
            }
            Err(error) => {
                dialog.error = Some(format!(
                    "The depot move succeeded, but the workspace copy could not be written: {error}. Copy {from} to {to} before submitting, or correct the path and try again."
                ));
                self.rename_dialog = Some(dialog);
                self.refresh_pending(None);
                self.refresh_workspace_after_file_op = true;
            }
        }
    }

    fn open_filetype_dialog(&mut self) {
        let target = match self.action_target.take() {
            Some(target) => target,
            None => match self.selected_file_target() {
                Ok(target) => target,
                Err(reason) => {
                    self.status = reason;
                    return;
                }
            },
        };
        if self.busy.is_some() {
            self.status = "Another operation is running; wait for it to finish.".to_string();
            return;
        }
        if let Some(reason) = self.filetype_reason_for(&target) {
            self.status = reason;
            return;
        }
        let current = if target.current_type.trim().is_empty() {
            "text".to_string()
        } else {
            target.current_type.trim().to_string()
        };
        let (base, modifiers) = split_filetype(&current);
        self.filetype_dialog = Some(FiletypeDialog {
            depot: target.depot,
            local: target.local,
            label: target.label,
            current_type: current,
            base: if base.is_empty() {
                "text".to_string()
            } else {
                base
            },
            modifiers,
            error: None,
            submitting: false,
        });
    }

    fn filetype_validation(&self, dialog: &FiletypeDialog) -> (String, Option<String>) {
        let new_type = render_filetype(&dialog.base, &dialog.modifiers);
        if dialog.base.trim().is_empty() {
            return (
                new_type,
                Some("Choose a base filetype (text or binary).".to_string()),
            );
        }
        if dialog.base.contains('+') || dialog.base.chars().any(char::is_whitespace) {
            return (
                new_type,
                Some("The base filetype must not contain spaces or '+'.".to_string()),
            );
        }
        if !self
            .pending
            .iter()
            .any(|file| file.depot == dialog.depot)
        {
            return (
                new_type,
                Some(
                    "The file is no longer open; refresh Pending and check it out again."
                        .to_string(),
                ),
            );
        }
        let (current_base, current_modifiers) = split_filetype(&dialog.current_type);
        if new_type == render_filetype(&current_base, &current_modifiers) {
            return (
                new_type,
                Some("The new filetype is the same as the current filetype.".to_string()),
            );
        }
        (new_type, None)
    }

    fn apply_filetype(&mut self, mut dialog: FiletypeDialog) {
        if self.busy.is_some() {
            dialog.error = Some("Another operation is running; wait for it to finish.".to_string());
            self.filetype_dialog = Some(dialog);
            return;
        }
        let (new_type, error) = self.filetype_validation(&dialog);
        if let Some(error) = error {
            dialog.error = Some(error);
            self.filetype_dialog = Some(dialog);
            return;
        }
        dialog.submitting = true;
        dialog.error = None;
        self.file_op_errors.clear();
        // The core resolves `reopen` targets as cwd + basename, so run it with
        // the file's own directory while passing the full depot path. This
        // keeps nested workspace files working without changing the stored
        // workspace root.
        let cwd = std::path::Path::new(&dialog.local)
            .parent()
            .filter(|parent| !parent.as_os_str().is_empty() && parent.is_dir())
            .map(|parent| {
                if parent.is_absolute() {
                    parent.to_path_buf()
                } else {
                    std::env::current_dir()
                        .map(|current| current.join(parent))
                        .unwrap_or_else(|_| parent.to_path_buf())
                }
            })
            .map(|parent| parent.display().to_string());
        self.start_with_client_cwd(
            Job::ReopenType,
            "user-reopen",
            vec!["-t".to_string(), new_type, dialog.depot.clone()],
            None,
            None,
            cwd,
        );
        if self.busy.is_none() {
            dialog.submitting = false;
            dialog.error = Some(self.take_file_op_errors(
                "The filetype command could not be started; see the Log.",
            ));
        }
        self.filetype_dialog = Some(dialog);
    }

    fn finish_reopen_type(&mut self, error: bool) {
        let Some(mut dialog) = self.filetype_dialog.take() else {
            self.file_op_errors.clear();
            return;
        };
        dialog.submitting = false;
        if error {
            dialog.error = Some(self.take_file_op_errors(
                "The filetype change failed; the server message is shown in the Log.",
            ));
            self.filetype_dialog = Some(dialog);
        } else {
            let new_type = render_filetype(&dialog.base, &dialog.modifiers);
            self.status = format!("Changed filetype of {} to {new_type}", dialog.label);
        }
        self.refresh_pending(None);
    }

    fn open_properties_dialog(&mut self) {
        let target = match self.action_target.take() {
            Some(target) => target,
            None => match self.selected_file_target() {
                Ok(target) => target,
                Err(reason) => {
                    self.status = reason;
                    return;
                }
            },
        };
        if self.busy.is_some() {
            self.status = "Another operation is running; wait for it to finish.".to_string();
            return;
        }
        if let Some(reason) = self.properties_reason_for(&target) {
            self.status = reason;
            return;
        }
        let mut dialog = PropertiesDialog {
            depot: target.depot.clone(),
            label: target.label.clone(),
            rows: Vec::new(),
            loading: false,
            error: None,
            note: None,
        };
        if target.depot.is_empty() || !target.tracked {
            dialog.rows = self.local_property_rows(&target);
            dialog.note = Some(
                "This file is not tracked in the depot; only local workspace properties are shown."
                    .to_string(),
            );
            self.properties_dialog = Some(dialog);
            return;
        }
        if !self
            .files
            .iter()
            .any(|file| file.depot == target.depot)
        {
            dialog.rows = self.local_property_rows(&target);
            dialog.note = Some(
                "This file has no depot revision yet (open add/move); fstat returns a record only after submit."
                    .to_string(),
            );
            self.properties_dialog = Some(dialog);
            return;
        }
        if !target.depot.starts_with("//depot/") {
            dialog.rows = self.local_property_rows(&target);
            dialog.note = Some(
                "The client core's fstat accepts only //depot paths; local workspace properties are shown."
                    .to_string(),
            );
            self.properties_dialog = Some(dialog);
            return;
        }
        dialog.loading = true;
        self.fstat_buf.clear();
        self.fstat_records.clear();
        self.file_op_errors.clear();
        self.properties_dialog = Some(dialog);
        self.start(Job::FstatProps, "user-fstat", vec![target.depot]);
        if self.busy.is_none() {
            let error = self.take_file_op_errors(
                "The fstat command could not be started; see the Log.",
            );
            if let Some(dialog) = self.properties_dialog.as_mut() {
                dialog.loading = false;
                dialog.error = Some(error);
            }
        }
    }

    fn flush_fstat_record(&mut self) {
        if self.fstat_buf.is_empty() {
            return;
        }
        let fields = std::mem::take(&mut self.fstat_buf);
        self.fstat_records.push(fields);
    }

    fn finish_fstat_props(&mut self, error: bool) {
        self.flush_fstat_record();
        let Some(mut dialog) = self.properties_dialog.take() else {
            self.file_op_errors.clear();
            return;
        };
        dialog.loading = false;
        if error {
            dialog.error = Some(self.take_file_op_errors(
                "The file properties could not be read; the server message is shown in the Log.",
            ));
            self.properties_dialog = Some(dialog);
            return;
        }
        let record = self
            .fstat_records
            .iter()
            .find(|fields| fields.get("depotFile") == Some(&dialog.depot))
            .or_else(|| self.fstat_records.first())
            .cloned();
        if let Some(fields) = record {
            dialog.rows = self.property_rows(&fields);
            dialog.note = Some(
                "Read-only values from fstat plus local workspace metadata.".to_string(),
            );
            dialog.error = None;
        } else {
            dialog.error =
                Some("The server returned no fstat record for this file.".to_string());
        }
        self.properties_dialog = Some(dialog);
    }

    fn take_file_op_errors(&mut self, fallback: &str) -> String {
        let mut errors = std::mem::take(&mut self.file_op_errors);
        if errors.is_empty() {
            errors.push(fallback.to_string());
        }
        errors.join("\n")
    }

    fn local_property_rows(&self, target: &FileTarget) -> Vec<(String, String)> {
        let mut rows = Vec::new();
        let mut add = |label: &str, value: String| {
            rows.push((
                label.to_string(),
                if value.trim().is_empty() {
                    "not available".to_string()
                } else {
                    value
                },
            ));
        };
        add(
            "Depot path",
            if target.depot.is_empty() {
                "not tracked in the depot".to_string()
            } else {
                target.depot.clone()
            },
        );
        add("Local path", target.local.clone());
        add(
            "Opened",
            if target.open {
                "yes".to_string()
            } else {
                "no".to_string()
            },
        );
        let pending_entry = self
            .pending
            .iter()
            .find(|file| !target.depot.is_empty() && file.depot == target.depot);
        add(
            "Opened action",
            pending_entry
                .map(|file| file.action.clone())
                .unwrap_or_else(|| "not opened".to_string()),
        );
        add(
            "Changelist",
            pending_entry
                .map(|file| {
                    if file.change == 0 {
                        "default".to_string()
                    } else {
                        file.change.to_string()
                    }
                })
                .unwrap_or_else(|| "not opened".to_string()),
        );
        add(
            "Filetype (pending)",
            pending_entry
                .map(|file| file.kind.clone())
                .unwrap_or_else(|| "not available".to_string()),
        );
        add(
            "Locked",
            pending_entry
                .map(|file| if file.locked { "yes" } else { "no" })
                .unwrap_or("not opened")
                .to_string(),
        );
        let metadata = std::fs::metadata(&target.local).ok();
        add(
            "Size",
            metadata
                .as_ref()
                .map(|metadata| format!("{} bytes", metadata.len()))
                .unwrap_or_else(|| "not available (workspace file missing)".to_string()),
        );
        add(
            "Local modified",
            metadata
                .as_ref()
                .and_then(|metadata| metadata.modified().ok())
                .and_then(|modified| {
                    modified
                        .duration_since(std::time::UNIX_EPOCH)
                        .ok()
                        .map(|duration| format_unix_timestamp(&duration.as_secs().to_string()))
                })
                .unwrap_or_else(|| "not available".to_string()),
        );
        rows
    }

    fn property_rows(&self, fields: &BTreeMap<String, String>) -> Vec<(String, String)> {
        let get = |key: &str| fields.get(key).cloned().unwrap_or_default();
        let depot = get("depotFile");
        let client = get("clientFile");
        let local = if !client.is_empty() {
            client.clone()
        } else {
            self.local_path_for_depot(&depot).unwrap_or_default()
        };
        let mut rows = Vec::new();
        let mut add = |label: &str, value: String| {
            rows.push((
                label.to_string(),
                if value.trim().is_empty() {
                    "not available".to_string()
                } else {
                    value
                },
            ));
        };
        add("Depot path", depot.clone());
        add("Client path", client);
        add("Local path", local.clone());
        add("Mapped", get("isMapped"));
        let head_rev = get("headRev");
        add(
            "Head revision",
            if head_rev.is_empty() {
                head_rev
            } else {
                format!("#{head_rev}")
            },
        );
        let have_rev = get("haveRev");
        add(
            "Have revision",
            if have_rev.is_empty() {
                "not in workspace (no have revision)".to_string()
            } else {
                format!("#{have_rev}")
            },
        );
        add("Head action", get("headAction"));
        add("Head change", get("headChange"));
        let filetype = {
            let opened_type = get("type");
            if opened_type.is_empty() {
                get("headType")
            } else {
                opened_type
            }
        };
        add("Filetype", filetype);
        add(
            "Opened action",
            if get("action").is_empty() {
                "not opened".to_string()
            } else {
                get("action")
            },
        );
        add(
            "Changelist",
            if get("change").is_empty() {
                "not opened".to_string()
            } else {
                get("change")
            },
        );
        add("Action owner", get("actionOwner"));
        add("Work revision", get("workRev"));
        add(
            "Locked",
            match self.pending.iter().find(|file| file.depot == depot) {
                Some(file) => {
                    if file.locked {
                        "yes".to_string()
                    } else {
                        "no".to_string()
                    }
                }
                None => "not reported by fstat (not open on this client)".to_string(),
            },
        );
        add(
            "Head time",
            format_unix_timestamp(&get("headTime")),
        );
        add(
            "Head modified",
            format_unix_timestamp(&get("headModTime")),
        );
        let metadata = std::fs::metadata(&local).ok();
        add(
            "Size (depot)",
            "not reported by fstat (use `fcc sizes`)".to_string(),
        );
        add(
            "Size (workspace)",
            metadata
                .as_ref()
                .map(|metadata| format!("{} bytes", metadata.len()))
                .unwrap_or_else(|| "not available (workspace file missing)".to_string()),
        );
        add(
            "Local modified",
            metadata
                .as_ref()
                .and_then(|metadata| metadata.modified().ok())
                .and_then(|modified| {
                    modified
                        .duration_since(std::time::UNIX_EPOCH)
                        .ok()
                        .map(|duration| format_unix_timestamp(&duration.as_secs().to_string()))
                })
                .unwrap_or_else(|| "not available".to_string()),
        );
        add(
            "Digest",
            "not reported by fstat (use `fcc verify` or the archive)".to_string(),
        );
        for (key, value) in fields {
            if let Some(name) = key
                .strip_prefix("openattr-")
                .or_else(|| key.strip_prefix("attr-"))
            {
                add(&format!("Attribute {name}"), value.clone());
            }
        }
        rows
    }

    fn start_selected_paths(&mut self, job: Job, func: &str, leading: &[&str]) {
        let mut args: Vec<String> = leading.iter().map(|value| value.to_string()).collect();
        let paths = self.selection_paths(self.active_tab);
        if paths.is_empty() {
            self.status = "No files selected".to_string();
            return;
        }
        args.extend(paths);
        self.start(job, func, args);
    }

    // -----------------------------------------------------------------------
    // Integrated diff viewer (P0-4)
    // -----------------------------------------------------------------------

    fn diff_target(&self) -> Option<DiffTarget> {
        let mut path = self
            .selected_tree
            .as_ref()
            .filter(|selection| selection.is_file)
            .map(|selection| selection.depot_path.clone())
            .unwrap_or_default();
        if path.is_empty() {
            path = self
                .selection_paths(self.active_tab)
                .into_iter()
                .next()
                .unwrap_or_default();
        }
        if path.is_empty() {
            return None;
        }
        self.diff_target_for_path(path)
    }

    fn diff_target_for_path(&self, path: String) -> Option<DiffTarget> {
        if path.is_empty() {
            return None;
        }
        let depot = if path.starts_with("//") {
            path
        } else {
            self.files
                .iter()
                .map(|entry| entry.depot.as_str())
                .chain(self.pending.iter().map(|entry| entry.depot.as_str()))
                .find(|candidate| {
                    let candidate = *candidate;
                    candidate.ends_with(&path)
                        || basename(candidate) == basename(&path)
                })
                .map(str::to_string)
                .unwrap_or_else(|| path.clone())
        };
        let head = self
            .files
            .iter()
            .find(|entry| entry.depot == depot)
            .map(|entry| entry.rev);
        let have = self.have.get(&depot).copied();
        let selected = self.selected_revision_for(&depot).or(head);
        Some(DiffTarget {
            depot,
            head,
            have,
            selected,
        })
    }

    fn selected_revision_for(&self, depot: &str) -> Option<u32> {
        let tab = self.active_tab;
        let index = self.selected_row[tab.index()]?;
        let rows = self.visible_rows(tab);
        let row = rows.get(index)?;
        if row.path.as_deref().is_some_and(|path| path != depot) {
            return None;
        }
        row.cells
            .iter()
            .find_map(|cell| parse_revision_token(&cell.text))
    }

    fn open_diff_for_selection(&mut self, left: DiffSide, right: DiffSide) {
        let Some(target) = self.diff_target() else {
            self.status = "Select a file to diff".to_string();
            return;
        };
        self.open_diff_target(target, left, right);
    }

    fn open_diff_for_path(&mut self, path: &str, left: DiffSide, right: DiffSide) {
        let Some(target) = self.diff_target_for_path(path.to_string()) else {
            self.status = "Select a file to diff".to_string();
            return;
        };
        self.open_diff_target(target, left, right);
    }

    fn open_diff_target(&mut self, target: DiffTarget, left: DiffSide, right: DiffSide) {
        self.diff.open = true;
        self.diff.depot = target.depot;
        self.diff.head = target.head;
        self.diff.have = target.have;
        self.diff.selected = target.selected;
        self.diff.left = left;
        self.diff.right = right;
        self.diff.error = None;
        self.diff.note = None;
        self.diff.binary = false;
        self.diff.truncated = false;
        self.diff.raw_rows.clear();
        self.diff.rows.clear();
        self.diff.chunks.clear();
        self.diff.added = 0;
        self.diff.removed = 0;
        self.diff.chunk = 0;
        self.diff.jump.clear();
        self.diff.pending_reload = false;
        self.diff.capture.clear();
        self.diff.capture_truncated = false;
        self.start_diff();
    }

    fn reload_diff(&mut self) {
        if self.diff.depot.is_empty() {
            return;
        }
        self.diff.error = None;
        self.start_diff();
    }

    fn start_diff(&mut self) {
        if self.busy.is_some() {
            self.diff.loading = false;
            self.diff.error = Some("Another operation is running; try again when it finishes.".to_string());
            self.diff.raw_rows.clear();
            self.diff.rows.clear();
            self.diff.chunks.clear();
            self.diff.added = 0;
            self.diff.removed = 0;
            return;
        }
        let command = match self.diff_command() {
            Ok(command) => command,
            Err(reason) => {
                self.diff.loading = false;
                self.diff.error = Some(reason);
                self.diff.raw_rows.clear();
                self.diff.rows.clear();
                self.diff.chunks.clear();
                self.diff.added = 0;
                self.diff.removed = 0;
                self.diff.binary = false;
                self.diff.truncated = false;
                self.diff.note = None;
                return;
            }
        };
        self.diff.capture.clear();
        self.diff.capture_truncated = false;
        self.diff.raw_rows.clear();
        self.diff.rows.clear();
        self.diff.chunks.clear();
        self.diff.added = 0;
        self.diff.removed = 0;
        self.diff.binary = false;
        self.diff.truncated = false;
        self.diff.note = None;
        self.diff.error = None;
        self.diff.chunk = 0;
        self.diff.scroll_to = Some(0);
        self.diff.loading = true;
        let left = self.diff_side_label(self.diff.left);
        let right = self.diff_side_label(self.diff.right);
        self.push(
            format!(
                "fcc: {} {} [{} vs {}]",
                command.func,
                command.args.join(" "),
                left,
                right
            ),
            false,
        );
        self.start(Job::Diff, command.func, command.args);
        if self.busy != Some(Job::Diff) {
            self.diff.loading = false;
            self.diff.error = Some("Could not start the diff command; see the Log pane.".to_string());
        }
    }

    fn diff_command(&self) -> Result<DiffCommand, String> {
        if self.diff.depot.is_empty() {
            return Err("No file selected for diff.".to_string());
        }
        if self.diff.left == DiffSide::Workspace {
            return Err(
                "The workspace can only be the right side; user-diff compares head with the local file."
                    .to_string(),
            );
        }
        if self.diff.right == DiffSide::Workspace {
            if self.diff.left != DiffSide::Head {
                return Err(format!(
                    "Workspace comparison is only available against Head Revision; user-diff always uses head ({} is not supported).",
                    self.diff.left.label()
                ));
            }
            return Ok(DiffCommand {
                func: "user-diff",
                args: vec!["-du".to_string(), self.diff.depot.clone()],
            });
        }
        let left = self.side_revision(self.diff.left)?;
        let right = self.side_revision(self.diff.right)?;
        if left == right {
            return Err(format!(
                "Both sides are revision #{left}; choose two different revisions."
            ));
        }
        Ok(DiffCommand {
            func: "user-diff2",
            args: vec![
                format!("{}#{left}", self.diff.depot),
                format!("{}#{right}", self.diff.depot),
            ],
        })
    }

    fn side_revision(&self, side: DiffSide) -> Result<u32, String> {
        match side {
            DiffSide::Workspace => Err("Workspace is not a depot revision.".to_string()),
            DiffSide::Have => self
                .diff
                .have
                .ok_or_else(|| "The have revision is unknown for this file.".to_string()),
            DiffSide::Head => self
                .diff
                .head
                .ok_or_else(|| "The head revision is unknown for this file.".to_string()),
            DiffSide::Previous => {
                let head = self
                    .diff
                    .head
                    .ok_or_else(|| "The head revision is unknown for this file.".to_string())?;
                if head <= 1 {
                    Err("This file has no previous revision.".to_string())
                } else {
                    Ok(head - 1)
                }
            }
            DiffSide::Selected => self
                .diff
                .selected
                .ok_or_else(|| "No selected revision is known for this file.".to_string()),
        }
    }

    fn diff_side_available(&self, side: DiffSide, is_left: bool) -> Result<(), String> {
        if is_left {
            if side == DiffSide::Workspace {
                return Err(
                    "The workspace can only be the right side of a diff.".to_string(),
                );
            }
            if self.diff.right == DiffSide::Workspace {
                if side != DiffSide::Head {
                    return Err(
                        "Workspace comparison is only available against Head Revision (user-diff)."
                            .to_string(),
                    );
                }
                return Ok(());
            }
            let revision = self.side_revision(side)?;
            if let Ok(right) = self.side_revision(self.diff.right) {
                if right == revision {
                    return Err(format!("Same revision as the right side (#{right})."));
                }
            }
            return Ok(());
        }
        if side == DiffSide::Workspace {
            if self.diff.left != DiffSide::Head {
                return Err(
                    "user-diff compares the workspace with head; choose Head Revision on the left."
                        .to_string(),
                );
            }
            return Ok(());
        }
        let revision = self.side_revision(side)?;
        if let Ok(left) = self.side_revision(self.diff.left) {
            if left == revision {
                return Err(format!("Same revision as the left side (#{left})."));
            }
        }
        Ok(())
    }

    fn diff_side_label(&self, side: DiffSide) -> String {
        match self.side_revision(side) {
            Ok(revision) => format!("{} #{revision}", side.label()),
            Err(_) => side.label().to_string(),
        }
    }

    fn diff_side_combo(&mut self, ui: &mut egui::Ui, is_left: bool) -> Option<DiffSide> {
        let current = if is_left {
            self.diff.left
        } else {
            self.diff.right
        };
        let mut chosen = current;
        let mut entries = Vec::new();
        for side in DiffSide::ALL {
            entries.push((
                side,
                self.diff_side_label(side),
                self.diff_side_available(side, is_left),
            ));
        }
        egui::ComboBox::from_id_salt(if is_left { "diff-left-side" } else { "diff-right-side" })
            .selected_text(self.diff_side_label(current))
            .width(188.0)
            .show_ui(ui, |ui| {
                for (side, label, availability) in entries {
                    match availability {
                        Ok(()) => {
                            if ui.selectable_label(current == side, label).clicked() {
                                chosen = side;
                            }
                        }
                        Err(reason) => {
                            ui.add_enabled(
                                false,
                                egui::SelectableLabel::new(current == side, label),
                            )
                            .on_disabled_hover_text(reason);
                        }
                    }
                }
            });
        if chosen != current {
            Some(chosen)
        } else {
            None
        }
    }

    fn append_diff_capture(&mut self, text: &str) {
        if self.diff.capture_truncated {
            return;
        }
        let room = DIFF_MAX_BYTES.saturating_sub(self.diff.capture.len());
        if room == 0 {
            self.diff.capture_truncated = true;
            return;
        }
        if text.len() > room {
            let cut = floor_char_boundary(text, room);
            self.diff.capture.push_str(&text[..cut]);
            self.diff.capture_truncated = true;
        } else {
            self.diff.capture.push_str(text);
        }
    }

    fn append_diff_line(&mut self, text: &str) {
        let mut line = String::with_capacity(text.len() + 1);
        line.push_str(text);
        line.push('\n');
        self.append_diff_capture(&line);
    }

    fn finish_diff(&mut self, error: bool) {
        self.diff.loading = false;
        if self.diff.capture.trim().is_empty() {
            self.diff.error = Some(if error {
                "The diff command failed; see the Log pane.".to_string()
            } else {
                "No differences.".to_string()
            });
            return;
        }
        let parsed = parse_diff_text(&self.diff.capture);
        self.diff.raw_rows = parsed.rows;
        self.diff.binary = parsed.binary;
        self.diff.truncated = parsed.truncated || self.diff.capture_truncated;
        self.diff.note = parsed.note;
        if error {
            self.diff.error =
                Some("The diff command reported an error; see the Log pane.".to_string());
        }
        self.rebuild_diff_view();
        if self.diff.rows.is_empty()
            && !self.diff.binary
            && self.diff.error.is_none()
            && self.diff.note.is_none()
        {
            self.diff.note = Some("No differences.".to_string());
        }
    }

    fn rebuild_diff_view(&mut self) {
        let (rows, chunks, added, removed) =
            build_diff_view(&self.diff.raw_rows, self.diff.whitespace);
        self.diff.rows = rows;
        self.diff.chunks = chunks;
        self.diff.added = added;
        self.diff.removed = removed;
        if self.diff.chunks.is_empty() {
            self.diff.chunk = 0;
            self.diff.scroll_to = Some(0);
        } else {
            self.diff.chunk = self.diff.chunk.min(self.diff.chunks.len() - 1);
            self.diff.scroll_to = Some(self.diff.chunks[self.diff.chunk].start);
        }
    }

    fn jump_to_diff_chunk(&mut self, index: usize) {
        if self.diff.chunks.is_empty() {
            return;
        }
        let index = index.min(self.diff.chunks.len() - 1);
        self.diff.chunk = index;
        self.diff.scroll_to = Some(self.diff.chunks[index].start);
    }

    // -----------------------------------------------------------------------
    // Resolve workflow (P0-6)
    // -----------------------------------------------------------------------

    fn resolve_reason(&self) -> Option<String> {
        if self.busy.is_some() {
            return Some("Another operation is running; wait for it to finish.".to_string());
        }
        let selected = self.selection_paths(self.active_tab);
        if !selected.is_empty() || !self.resolve_candidate_paths().is_empty() {
            None
        } else {
            Some(
                "No unresolved files are known. This client core has no resolve-state \
                 query; merge or integrate a file first."
                    .to_string(),
            )
        }
    }

    fn re_resolve_reason(&self) -> Option<String> {
        if self.busy.is_some() {
            Some("Another operation is running; wait for it to finish.".to_string())
        } else {
            None
        }
    }

    fn resolve_context_reason(&self, paths: &[String]) -> Option<String> {
        if self.busy.is_some() {
            Some("Another operation is running; wait for it to finish.".to_string())
        } else if paths.is_empty() {
            Some("Select a file or folder to resolve.".to_string())
        } else {
            None
        }
    }

    /// Files whose pending action normally needs a resolve. The core does not
    /// expose a resolve-state query, so this is the only local evidence.
    fn resolve_candidate_paths(&self) -> Vec<String> {
        let mut paths = Vec::new();
        for file in &self.pending {
            if resolve_candidate_action(&file.action) && !paths.contains(&file.depot) {
                paths.push(file.depot.clone());
            }
        }
        paths
    }

    fn resolve_local_for(&self, depot: &str) -> String {
        if !depot.starts_with("//") {
            return depot.to_string();
        }
        if let Some(local) = self.have_local.get(depot) {
            return local.clone();
        }
        let name = basename(depot);
        std::path::Path::new(&self.cwd)
            .join(name)
            .display()
            .to_string()
    }

    fn resolve_candidate_records(&self) -> Vec<ResolveRecord> {
        let mut paths = self.resolve.requested_paths.clone();
        if paths.is_empty() {
            paths = self.resolve_candidate_paths();
        }
        let mut records = Vec::new();
        for path in paths {
            let action = self
                .pending
                .iter()
                .find(|file| file.depot == path)
                .map(|file| file.action.clone())
                .unwrap_or_default();
            let reason = if action.is_empty() {
                "Selected path; the client core returned no resolve record.".to_string()
            } else {
                format!(
                    "Pending action '{action}'; the client core returned no resolve record."
                )
            };
            records.push(ResolveRecord {
                local: self.resolve_local_for(&path),
                depot: path,
                action,
                reason,
                synthetic: true,
                selected: true,
                ..ResolveRecord::default()
            });
        }
        records
    }

    /// Single entry point for every Resolve / Re-resolve entry point.
    fn open_resolve_dialog(&mut self, paths: Vec<String>, automatic: bool, re_resolve: bool) {
        if let Some(reason) = self.re_resolve_reason() {
            self.status = reason;
            return;
        }
        let mut requested = Vec::new();
        for path in paths {
            let path = path.trim().to_string();
            if !path.is_empty() && !requested.contains(&path) {
                requested.push(path);
            }
        }
        self.resolve.open = true;
        self.resolve.page = if automatic {
            ResolvePage::Auto
        } else {
            ResolvePage::Interactive
        };
        self.resolve.requested_paths = requested;
        self.resolve.preview_note = None;
        self.resolve.core_unsupported = false;
        self.resolve.error = None;
        self.resolve.confirm = None;
        self.resolve.previewing = false;
        self.resolve.applying = false;
        self.resolve.diff_target = None;
        self.resolve.source_target = None;
        self.resolve.pending_accept = None;
        self.resolve.apply_strategy = None;
        self.resolve.apply_accept = None;
        self.resolve.capture.clear();
        self.resolve.capture_truncated = false;
        self.resolve.diff_capture.clear();
        self.resolve.diff_capture_truncated = false;
        self.resolve.source_capture.clear();
        self.resolve.source_oversize = false;
        if re_resolve {
            self.resolve.preview_is_resolved = true;
            self.resolve.records = self
                .resolve
                .resolved
                .iter()
                .cloned()
                .map(|mut record| {
                    record.resolved = true;
                    record.merged_loaded = false;
                    record.merged_dirty = false;
                    record.diff_rows.clear();
                    record.diff_chunks.clear();
                    record.diff_note = None;
                    record.diff_error = None;
                    record
                })
                .collect();
            self.resolve.selected = if self.resolve.records.is_empty() {
                None
            } else {
                Some(0)
            };
            let known = self.resolve.records.len();
            self.resolve.preview_note = Some(if known == 0 {
                "No resolved files are tracked in this session; querying the client core…"
                    .to_string()
            } else {
                format!(
                    "Showing {known} resolved file(s) from this session; querying the client core…"
                )
            });
        } else {
            self.resolve.preview_is_resolved = false;
            self.resolve.records.clear();
            self.resolve.selected = None;
        }
        self.mark_ui_dirty();
        self.start_resolve_preview(re_resolve);
    }

    fn start_resolve_preview(&mut self, resolved: bool) {
        if self.busy.is_some() {
            self.resolve.previewing = false;
            self.resolve.error =
                Some("Another operation is running; try again when it finishes.".to_string());
            return;
        }
        let mut args = Vec::new();
        if !resolved {
            args.push("-n".to_string());
        }
        args.extend(self.resolve.requested_paths.iter().cloned());
        self.resolve.previewing = true;
        self.resolve.preview_is_resolved = resolved;
        self.resolve.capture.clear();
        self.resolve.capture_truncated = false;
        self.resolve.error = None;
        let func = if resolved {
            "user-resolved"
        } else {
            "user-resolve"
        };
        self.push(format!("fcc: {func} {}", args.join(" ")), false);
        self.start(Job::ResolvePreview, func, args);
        if self.busy != Some(Job::ResolvePreview) {
            self.resolve.previewing = false;
            self.resolve.error = Some(
                "Could not start the resolve preview; see the Log pane.".to_string(),
            );
        }
    }

    fn finish_resolve_preview(&mut self, error: bool) {
        self.resolve.previewing = false;
        let mut parsed: Vec<ResolveRecord> = Vec::new();
        for line in self.resolve.capture.lines() {
            let Some(mut record) = parse_resolve_record_line(line) else {
                continue;
            };
            record.local = self.resolve_local_for(&record.depot);
            if let Some(existing) = parsed
                .iter_mut()
                .find(|existing| existing.depot == record.depot)
            {
                if existing.action.is_empty() {
                    existing.action = record.action;
                }
                if existing.source.is_empty() {
                    existing.source = record.source;
                }
                if existing.reason.is_empty() {
                    existing.reason = record.reason;
                }
            } else {
                parsed.push(record);
            }
        }
        if self.resolve.preview_is_resolved {
            if !parsed.is_empty() {
                for record in &mut parsed {
                    record.resolved = true;
                    record.resolved_by = "reported".to_string();
                }
                self.resolve.preview_note = Some(format!(
                    "{} resolved file(s) reported by the client core.",
                    parsed.len()
                ));
                self.resolve.resolved = parsed.clone();
                self.resolve.records = parsed;
                self.resolve.core_unsupported = false;
            } else if !self.resolve.resolved.is_empty() {
                let count = self.resolve.resolved.len();
                self.resolve.records = self
                    .resolve
                    .resolved
                    .iter()
                    .cloned()
                    .map(|mut record| {
                        record.resolved = true;
                        record.merged_loaded = false;
                        record.merged_dirty = false;
                        record.diff_rows.clear();
                        record.diff_chunks.clear();
                        record.diff_note = None;
                        record.diff_error = None;
                        record
                    })
                    .collect();
                self.resolve.preview_note = Some(format!(
                    "The client core returned no resolve records; showing {count} resolved file(s) tracked in this session."
                ));
                self.resolve.core_unsupported = true;
            } else {
                self.resolve.records.clear();
                self.resolve.preview_note = Some(
                    "No resolved files were returned. This client core does not expose a \
                     resolve-record query (user-resolved is a stub), so the resolved list is \
                     limited to this session."
                        .to_string(),
                );
                self.resolve.core_unsupported = true;
            }
        } else if !parsed.is_empty() {
            self.resolve.preview_note = Some(format!(
                "{} unresolved file(s) reported by the client core.",
                parsed.len()
            ));
            self.resolve.records = parsed;
            self.resolve.core_unsupported = false;
        } else {
            let mut candidates = self.resolve.requested_paths.clone();
            if candidates.is_empty() {
                candidates = self.resolve_candidate_paths();
            }
            if !candidates.is_empty() {
                self.resolve.requested_paths = candidates;
                self.resolve.records = self.resolve_candidate_records();
                let count = self.resolve.records.len();
                self.resolve.preview_note = Some(format!(
                    "The client core returned no resolve records; listing {count} candidate file(s) \
                     from the pending changelist. user-resolve is a stub in this server, so \
                     per-file resolve state cannot be read back."
                ));
                self.resolve.core_unsupported = true;
            } else {
                self.resolve.records.clear();
                self.resolve.preview_note = Some(
                    "No unresolved files were reported. This client core does not expose a \
                     resolve-state query, so it cannot distinguish 'no conflicts' from \
                     'not implemented'."
                        .to_string(),
                );
                self.resolve.core_unsupported = true;
            }
        }
        self.resolve.selected = if self.resolve.records.is_empty() {
            None
        } else {
            Some(0)
        };
        if error && self.resolve.error.is_none() {
            self.resolve.error = Some(
                "The resolve preview command reported an error; see the Log pane.".to_string(),
            );
        }
        if self.resolve.page == ResolvePage::Interactive {
            if let Some(depot) = self
                .resolve
                .selected
                .and_then(|index| self.resolve.records.get(index))
                .map(|record| record.depot.clone())
            {
                self.start_resolve_diff(&depot);
            }
        }
    }

    fn start_resolve_diff(&mut self, depot: &str) {
        let Some(index) = self
            .resolve
            .records
            .iter()
            .position(|record| record.depot == depot)
        else {
            return;
        };
        if self.busy.is_some() {
            if let Some(record) = self.resolve.records.get_mut(index) {
                record.diff_loading = false;
                record.diff_error = Some(
                    "Another operation is running; reload this record when it finishes."
                        .to_string(),
                );
            }
            return;
        }
        self.resolve.diff_target = Some(depot.to_string());
        self.resolve.diff_capture.clear();
        self.resolve.diff_capture_truncated = false;
        if let Some(record) = self.resolve.records.get_mut(index) {
            record.diff_loading = true;
            record.diff_error = None;
            record.diff_note = None;
            record.diff_raw.clear();
            record.diff_rows.clear();
            record.diff_chunks.clear();
            record.diff_added = 0;
            record.diff_removed = 0;
            record.diff_binary = false;
            record.diff_truncated = false;
            record.diff_chunk = 0;
            record.diff_scroll = Some(0);
        }
        let args = vec!["-du".to_string(), depot.to_string()];
        self.push(format!("fcc: user-diff {}", args.join(" ")), false);
        self.start(Job::ResolveDiff, "user-diff", args);
        if self.busy != Some(Job::ResolveDiff) {
            if let Some(record) = self.resolve.records.get_mut(index) {
                record.diff_loading = false;
                record.diff_error =
                    Some("Could not start the resolve diff; see the Log pane.".to_string());
            }
        }
    }

    fn append_resolve_capture(&mut self, text: &str) {
        if self.resolve.capture_truncated {
            return;
        }
        let room = DIFF_MAX_BYTES.saturating_sub(self.resolve.capture.len());
        if room == 0 {
            self.resolve.capture_truncated = true;
            return;
        }
        let mut line = String::with_capacity(text.len() + 1);
        line.push_str(text);
        line.push('\n');
        if line.len() > room {
            let cut = floor_char_boundary(&line, room);
            self.resolve.capture.push_str(&line[..cut]);
            self.resolve.capture_truncated = true;
        } else {
            self.resolve.capture.push_str(&line);
        }
    }

    fn append_resolve_diff_capture(&mut self, text: &str) {
        if self.resolve.diff_capture_truncated {
            return;
        }
        let room = DIFF_MAX_BYTES.saturating_sub(self.resolve.diff_capture.len());
        if room == 0 {
            self.resolve.diff_capture_truncated = true;
            return;
        }
        if text.len() > room {
            let cut = floor_char_boundary(text, room);
            self.resolve.diff_capture.push_str(&text[..cut]);
            self.resolve.diff_capture_truncated = true;
        } else {
            self.resolve.diff_capture.push_str(text);
        }
    }

    fn append_resolve_diff_line(&mut self, text: &str) {
        let mut line = String::with_capacity(text.len() + 1);
        line.push_str(text);
        line.push('\n');
        self.append_resolve_diff_capture(&line);
    }

    fn finish_resolve_diff(&mut self, error: bool) {
        let Some(depot) = self.resolve.diff_target.take() else {
            return;
        };
        let Some(index) = self
            .resolve
            .records
            .iter()
            .position(|record| record.depot == depot)
        else {
            return;
        };
        let parsed = parse_diff_text(&self.resolve.diff_capture);
        let whitespace = self.resolve.diff_whitespace;
        let (rows, chunks, added, removed) = build_diff_view(&parsed.rows, whitespace);
        let truncated = parsed.truncated || self.resolve.diff_capture_truncated;
        if let Some(record) = self.resolve.records.get_mut(index) {
            record.diff_loading = false;
            record.diff_raw = parsed.rows;
            record.diff_rows = rows;
            record.diff_chunks = chunks;
            record.diff_added = added;
            record.diff_removed = removed;
            record.diff_binary = parsed.binary;
            record.diff_truncated = truncated;
            record.diff_note = parsed.note;
            record.diff_error = if error {
                Some("The diff command reported an error; see the Log pane.".to_string())
            } else {
                None
            };
            if record.diff_rows.is_empty()
                && !record.diff_binary
                && record.diff_error.is_none()
                && record.diff_note.is_none()
            {
                record.diff_note = Some("No differences.".to_string());
            }
            if record.diff_chunks.is_empty() {
                record.diff_chunk = 0;
                record.diff_scroll = Some(0);
            } else {
                record.diff_chunk = 0;
                record.diff_scroll = Some(record.diff_chunks[0].start);
            }
        }
    }

    fn ensure_resolve_local(&self, window: &mut ResolveWindow) {
        let Some(index) = window.selected else {
            return;
        };
        let Some(record) = window.records.get_mut(index) else {
            return;
        };
        if record.merged_loaded || record.merged_dirty {
            return;
        }
        record.merged_loaded = true;
        let local = if record.local.is_empty() {
            self.resolve_local_for(&record.depot)
        } else {
            record.local.clone()
        };
        record.local = local.clone();
        let path = std::path::Path::new(&local);
        let metadata = match std::fs::metadata(path) {
            Ok(metadata) => metadata,
            Err(error) => {
                record.merged_note = Some(format!(
                    "Workspace file not read ({error}); target/merged actions use the current \
                     local content if it exists."
                ));
                return;
            }
        };
        if !metadata.is_file() {
            record.merged_note =
                Some("The workspace path is not a regular file; merged editing is disabled."
                    .to_string());
            return;
        }
        if metadata.len() > RESOLVE_MAX_EDIT_BYTES {
            record.merged_binary = true;
            record.merged_note = Some(format!(
                "Workspace file is {} bytes; the in-app merged editor is limited to {} bytes.",
                metadata.len(),
                RESOLVE_MAX_EDIT_BYTES
            ));
            return;
        }
        match std::fs::read(path) {
            Ok(bytes) => match String::from_utf8(bytes) {
                Ok(text) => {
                    record.merged = text;
                    record.merged_note = None;
                }
                Err(_) => {
                    record.merged_binary = true;
                    record.merged_note =
                        Some("Workspace file is not valid UTF-8; merged editing is disabled."
                            .to_string());
                }
            },
            Err(error) => {
                record.merged_note = Some(format!("Read workspace file: {error}"));
            }
        }
    }

    fn write_resolve_source(&mut self, depot: &str, content: &str) -> Result<(), String> {
        let local = self
            .resolve
            .records
            .iter()
            .find(|record| record.depot == depot)
            .map(|record| {
                if record.local.is_empty() {
                    self.resolve_local_for(&record.depot)
                } else {
                    record.local.clone()
                }
            })
            .unwrap_or_else(|| self.resolve_local_for(depot));
        if local.is_empty() {
            return Err("No workspace path is known for this file.".to_string());
        }
        std::fs::write(&local, content)
            .map_err(|error| format!("Write {local}: {error}"))?;
        if let Some(record) = self
            .resolve
            .records
            .iter_mut()
            .find(|record| record.depot == depot)
        {
            record.merged = content.to_string();
            record.merged_dirty = false;
            record.merged_loaded = true;
            record.merged_binary = false;
            record.merged_note = None;
        }
        Ok(())
    }

    fn start_resolve_print_source(&mut self, depot: &str) {
        if self.busy.is_some() {
            self.resolve.applying = false;
            self.resolve.error =
                Some("Another operation is running; try again when it finishes.".to_string());
            return;
        }
        let target = self
            .resolve
            .records
            .iter()
            .find(|record| record.depot == depot)
            .map(|record| {
                if record.source.starts_with("//") {
                    record.source.clone()
                } else {
                    record.depot.clone()
                }
            })
            .unwrap_or_else(|| depot.to_string());
        self.resolve.source_target = Some(depot.to_string());
        self.resolve.source_capture.clear();
        self.resolve.source_oversize = false;
        self.resolve.error = None;
        let args = vec!["-q".to_string(), target.clone()];
        self.push(format!("fcc: user-print {}", args.join(" ")), false);
        self.start(Job::ResolvePrintSource, "user-print", args);
        if self.busy != Some(Job::ResolvePrintSource) {
            self.resolve.applying = false;
            self.resolve.pending_accept = None;
            self.resolve.error =
                Some("Could not start the source revision fetch; see the Log pane.".to_string());
        }
    }

    fn finish_resolve_print_source(&mut self, error: bool) {
        let Some(depot) = self.resolve.source_target.take() else {
            return;
        };
        let text = std::mem::take(&mut self.resolve.source_capture);
        let oversize = self.resolve.source_oversize;
        self.resolve.source_oversize = false;
        if error || oversize {
            self.resolve.error = Some(if oversize {
                format!(
                    "The source revision is larger than {} MiB; the in-app resolve view will \
                     not load it.",
                    DIFF_MAX_BYTES / (1024 * 1024)
                )
            } else {
                "The source revision content was not returned; see the Log pane for the server \
                 error."
                    .to_string()
            });
            self.resolve.pending_accept = None;
            self.resolve.applying = false;
            if let Some(record) = self
                .resolve
                .records
                .iter_mut()
                .find(|record| record.depot == depot)
            {
                record.result = Some(if oversize {
                    "Source revision is too large for the in-app resolve view.".to_string()
                } else {
                    "Source revision fetch failed.".to_string()
                });
            }
            return;
        }
        if text.contains('\0') {
            self.resolve.error = Some(
                "The source revision is binary; the text resolve view will not write it."
                    .to_string(),
            );
            self.resolve.pending_accept = None;
            self.resolve.applying = false;
            if let Some(record) = self
                .resolve
                .records
                .iter_mut()
                .find(|record| record.depot == depot)
            {
                record.diff_binary = true;
                record.result = Some("Source revision is binary.".to_string());
            }
            return;
        }
        if let Some(record) = self
            .resolve
            .records
            .iter_mut()
            .find(|record| record.depot == depot)
        {
            record.source_content = Some(text.clone());
        }
        let pending = self.resolve.pending_accept.take();
        if let Some((path, ResolveAccept::Source)) = pending {
            if path.as_str() == depot {
                match self.write_resolve_source(&path, &text) {
                    Ok(()) => self.start_resolve_accept_command(&path, ResolveAccept::Source),
                    Err(error) => {
                        self.resolve.applying = false;
                        self.resolve.error = Some(error);
                    }
                }
            }
        }
    }

    fn apply_resolve_auto(&mut self) {
        if self.busy.is_some() {
            self.resolve.error =
                Some("Another operation is running; try again when it finishes.".to_string());
            return;
        }
        if self.resolve.save_default {
            self.mark_ui_dirty();
        }
        let strategy = self.resolve.strategy;
        let paths: Vec<String> = self
            .resolve
            .records
            .iter()
            .filter(|record| record.selected && !record.resolved)
            .map(|record| record.depot.clone())
            .collect();
        if paths.is_empty() {
            self.resolve.error = Some("Select at least one unresolved file.".to_string());
            return;
        }
        if paths.len() > RESOLVE_AUTO_LIMIT {
            self.resolve.error = Some(format!(
                "{} files exceed the auto-resolve limit of {}; use the Interactive page.",
                paths.len(),
                RESOLVE_AUTO_LIMIT
            ));
            return;
        }
        // Write merged buffers for the strategies that consume them. Accept
        // yours/theirs deliberately leave the workspace target as it is.
        if matches!(strategy, ResolveStrategy::Safe | ResolveStrategy::Merge) {
            for path in &paths {
                let pending_write = self
                    .resolve
                    .records
                    .iter()
                    .find(|record| record.depot == *path && record.merged_dirty)
                    .map(|record| (record.merged.clone(), record.merged_binary));
                if let Some((merged, binary)) = pending_write {
                    if binary {
                        self.resolve.error = Some(format!(
                            "{path} is binary or too large for the in-app merged editor."
                        ));
                        return;
                    }
                    if let Err(error) = self.write_resolve_source(path, &merged) {
                        self.resolve.error = Some(error);
                        return;
                    }
                }
            }
        }
        self.resolve.apply_strategy = Some(strategy);
        self.resolve.apply_accept = None;
        self.resolve.apply_paths = paths.clone();
        self.resolve.applying = true;
        self.resolve.capture.clear();
        self.resolve.capture_truncated = false;
        self.resolve.error = None;
        let mut args = vec![strategy.flag().to_string()];
        args.extend(paths);
        self.push(format!("fcc: user-resolve {}", args.join(" ")), false);
        self.start(Job::ResolveApply, "user-resolve", args);
        if self.busy != Some(Job::ResolveApply) {
            self.resolve.applying = false;
            self.resolve.error =
                Some("Could not start the resolve command; see the Log pane.".to_string());
        }
    }

    fn start_resolve_accept_command(&mut self, depot: &str, side: ResolveAccept) {
        if self.busy.is_some() {
            self.resolve.applying = false;
            self.resolve.error =
                Some("Another operation is running; try again when it finishes.".to_string());
            return;
        }
        self.resolve.apply_accept = Some((depot.to_string(), side));
        self.resolve.apply_strategy = None;
        self.resolve.apply_paths = vec![depot.to_string()];
        self.resolve.applying = true;
        self.resolve.capture.clear();
        self.resolve.capture_truncated = false;
        self.resolve.error = None;
        let args = vec![side.flag().to_string(), depot.to_string()];
        self.push(format!("fcc: user-resolve {}", args.join(" ")), false);
        self.start(Job::ResolveApply, "user-resolve", args);
        if self.busy != Some(Job::ResolveApply) {
            self.resolve.applying = false;
            self.resolve.error =
                Some("Could not start the resolve command; see the Log pane.".to_string());
        }
    }

    fn apply_resolve_accept(&mut self, depot: &str, side: ResolveAccept) {
        if self.busy.is_some() {
            self.resolve.error =
                Some("Another operation is running; try again when it finishes.".to_string());
            return;
        }
        let Some(record) = self
            .resolve
            .records
            .iter()
            .find(|record| record.depot == depot)
            .cloned()
        else {
            self.resolve.error = Some("The selected resolve record is no longer present.".to_string());
            return;
        };
        match side {
            ResolveAccept::Source => {
                if record.merged_binary || record.diff_binary {
                    self.resolve.error = Some(
                        "Binary content cannot be written by the text resolve view.".to_string(),
                    );
                    return;
                }
                let content = record.source_content.clone();
                match content {
                    Some(text) => match self.write_resolve_source(depot, &text) {
                        Ok(()) => self.start_resolve_accept_command(depot, side),
                        Err(error) => {
                            self.resolve.applying = false;
                            self.resolve.error = Some(error);
                        }
                    },
                    None => {
                        self.resolve.pending_accept = Some((depot.to_string(), side));
                        self.start_resolve_print_source(depot);
                    }
                }
            }
            ResolveAccept::Merged => {
                if record.merged_binary {
                    self.resolve.applying = false;
                    self.resolve.error = Some(
                        "The workspace file is binary or too large for the in-app merged editor."
                            .to_string(),
                    );
                    return;
                }
                if record.merged_dirty {
                    if let Err(error) = self.write_resolve_source(depot, &record.merged) {
                        self.resolve.applying = false;
                        self.resolve.error = Some(error);
                        return;
                    }
                    if let Some(record) = self
                        .resolve
                        .records
                        .iter_mut()
                        .find(|record| record.depot == depot)
                    {
                        record.merged_dirty = false;
                    }
                }
                self.start_resolve_accept_command(depot, side);
            }
            ResolveAccept::Target => self.start_resolve_accept_command(depot, side),
        }
    }

    fn finish_resolve_apply(&mut self, error: bool) {
        self.resolve.applying = false;
        let targets = std::mem::take(&mut self.resolve.apply_paths);
        let strategy = self.resolve.apply_strategy.take();
        let accept = self.resolve.apply_accept.take();
        let mut results = Vec::new();
        for line in self.resolve.capture.lines() {
            if let Some(pair) = parse_resolve_result_line(line) {
                results.push(pair);
            }
        }
        if error {
            self.resolve.error = Some(
                "The resolve command reported an error; see the Log pane for the server output."
                    .to_string(),
            );
            for path in &targets {
                if let Some(record) = self
                    .resolve
                    .records
                    .iter_mut()
                    .find(|record| record.depot == *path)
                {
                    record.result = Some("Resolve command failed.".to_string());
                }
            }
            self.status = "Resolve failed".to_string();
            return;
        }
        let label = accept
            .as_ref()
            .map(|(_, side)| side.label().to_string())
            .or_else(|| strategy.map(|strategy| strategy.short().to_string()))
            .unwrap_or_else(|| "resolve".to_string());
        let fallback = if self.resolve.core_unsupported {
            "Resolve command sent; the client core does not report per-file resolve state."
                .to_string()
        } else {
            "Resolve command completed.".to_string()
        };
        let mut resolved_count = 0;
        for path in &targets {
            let matched = results
                .iter()
                .find(|(depot, _)| {
                    depot.as_str() == path.as_str()
                        || path.starts_with(&format!("{depot}#"))
                        || depot.as_str() == path.split('#').next().unwrap_or(path.as_str())
                })
                .map(|(_, text)| text.clone())
                .unwrap_or_else(|| fallback.clone());
            if let Some(record) = self
                .resolve
                .records
                .iter_mut()
                .find(|record| record.depot == *path)
            {
                record.resolved = true;
                record.selected = false;
                record.resolved_by = label.clone();
                record.result = Some(matched);
                resolved_count += 1;
            }
        }
        for path in &targets {
            let found = self
                .resolve
                .records
                .iter()
                .find(|record| record.depot == *path)
                .cloned();
            if let Some(record) = found {
                self.resolve.resolved.retain(|done| done.depot != record.depot);
                self.resolve.resolved.push(record);
            }
        }
        if resolved_count == 0 {
            self.resolve.error = Some(
                "The resolve command completed but no requested file matched the current list."
                    .to_string(),
            );
        } else {
            self.status = format!("Resolved {resolved_count} file(s)");
        }
        self.refresh_pending(None);
        self.refresh_workspace_after_resolve = true;
        if self.resolve.page == ResolvePage::Interactive {
            if let Some(index) = self
                .resolve
                .records
                .iter()
                .position(|record| !record.resolved)
            {
                self.resolve.selected = Some(index);
            }
        }
    }

    fn resolve_re_add_risk(&self, window: &ResolveWindow, paths: &[String]) -> bool {
        paths.iter().any(|path| {
            let pending_action = self
                .pending
                .iter()
                .find(|file| file.depot == *path)
                .map(|file| file.action.as_str())
                .unwrap_or("");
            let record_action = window
                .records
                .iter()
                .find(|record| record.depot == *path)
                .map(|record| record.action.as_str())
                .unwrap_or("");
            let action = format!("{pending_action} {record_action}").to_ascii_lowercase();
            action.contains("add")
                || action.contains("branch")
                || action.contains("move/add")
                || action.contains("import")
        })
    }

    fn open_table_row(&mut self, index: usize, rows: &[TableRow]) {
        let Some(row) = rows.get(index) else {
            return;
        };
        if self.active_tab == MainTab::Workspaces {
            let name = row.path.clone().unwrap_or_default();
            if !name.is_empty() {
                self.open_workspace_editor(Some(name), false);
                return;
            }
        }
        if let Some(path) = row.path.clone() {
            self.open_external(&path);
        } else if row.expandable {
            match row.toggle {
                RowToggle::Change(change) => {
                    if !self.expanded_changes.remove(&change) {
                        self.expanded_changes.insert(change);
                    }
                }
                RowToggle::HistoryRoot => {
                    self.history_root_expanded = !self.history_root_expanded;
                }
                RowToggle::None => {}
            }
        } else {
            self.status = "No file selected to open".to_string();
        }
    }

    /// Keyboard navigation for the focused data table. Returns the row that
    /// should be scrolled into view, if any.
    fn handle_table_keyboard(
        &mut self,
        ctx: &egui::Context,
        tab: MainTab,
        rows: &[TableRow],
        page: usize,
    ) -> Option<usize> {
        if ctx.input(|input| input.key_pressed(egui::Key::F2)) {
            self.handle_action(Action::RenameMove);
            return None;
        }
        if rows.is_empty() {
            return None;
        }
        // Focus is checked by the caller (the table body id), so text fields
        // and dialogs keep their own keys even though egui reports keyboard
        // "wants" for any focused widget.
        let (shift, ctrl) = ctx.input(|input| {
            (
                input.modifiers.shift,
                input.modifiers.ctrl || input.modifiers.command,
            )
        });
        let pressed = |key: egui::Key| ctx.input(|input| input.key_pressed(key));
        if pressed(egui::Key::Escape) {
            self.clear_selection(tab);
            return None;
        }
        if ctrl && pressed(egui::Key::A) {
            self.select_all_visible(tab, rows.len());
            let lead = self.selected_row[tab.index()];
            if let Some(index) = lead {
                if let Some(row) = rows.get(index) {
                    self.on_row_selected(tab, index, row);
                }
            }
            return lead;
        }
        let len = rows.len();
        let lead_opt = self.selected_row[tab.index()].or(self.selection_anchor[tab.index()]);
        let lead = lead_opt.unwrap_or(0).min(len - 1);
        let mut target = lead;
        let mut navigate = false;
        if pressed(egui::Key::ArrowDown) {
            target = match lead_opt {
                Some(current) => (current + 1).min(len - 1),
                None => 0,
            };
            navigate = true;
        } else if pressed(egui::Key::ArrowUp) {
            target = match lead_opt {
                Some(current) => current.saturating_sub(1),
                None => len - 1,
            };
            navigate = true;
        } else if pressed(egui::Key::Home) {
            target = 0;
            navigate = true;
        } else if pressed(egui::Key::End) {
            target = len - 1;
            navigate = true;
        } else if pressed(egui::Key::PageDown) {
            target = (lead + page).min(len - 1);
            navigate = true;
        } else if pressed(egui::Key::PageUp) {
            target = lead.saturating_sub(page);
            navigate = true;
        }
        if navigate {
            if let Some(row) = rows.get(target) {
                self.on_row_selected(tab, target, row);
            }
            if shift {
                self.extend_selection_to(tab, target);
            } else if ctrl {
                // Move the anchor/lead without discarding the selected set.
                self.selection_anchor[tab.index()] = Some(target);
                if self.selected_rows[tab.index()].is_empty() {
                    self.selected_rows[tab.index()].insert(target);
                }
            } else {
                self.select_single(tab, target);
            }
            return Some(target);
        }
        if pressed(egui::Key::Enter) {
            self.open_table_row(lead, rows);
        } else if pressed(egui::Key::Space) {
            self.toggle_row(tab, lead);
        }
        None
    }

    /// True while a menu, popup or dialog owns the keyboard. Table shortcuts
    /// must not run behind another surface.
    fn modal_open(&self) -> bool {
        self.open_menu.is_some()
            || self.context.is_some()
            || self.nav_popup.is_some()
            || self.column_chooser.is_some()
            || self.workspace_combo_open
            || self.address_combo_open
            || self.add_tab_open
            || self.view_mode_open
            || self.activity_open
            || self.connection_open
            || self.preferences_open
            || self.search_open
            || self.submit.is_some()
            || self.pending_editor.is_some()
            || self.pending_move.is_some()
            || self.rename_dialog.is_some()
            || self.filetype_dialog.is_some()
            || self.properties_dialog.is_some()
            || self.shelve.is_some()
            || self.unshelve.is_some()
            || self.delete_shelf_confirm.is_some()
            || self.resolve.open
            || self.resolve.confirm.is_some()
            || self.confirm_delete_change.is_some()
            || self.confirm_delete.is_some()
            || self.add_open
            || self.reconcile_open
            || self.workspace_editor.is_some()
            || self.about_open
            || self.log_filter_open
            || self.new_workspace_open
            || self.unloaded_open
            || self.errors.open
    }

    fn handle_action(&mut self, action: Action) {
        match action {
            Action::Noop => {}
            Action::Exit => {
                // Clean shutdown: write the latest UI snapshot immediately.
                self.mark_ui_dirty();
                self.flush_ui_state(true);
                self.exit_requested = true;
            }
            Action::OpenConnection => self.connection_open = true,
            Action::Preferences => self.preferences_open = true,
            Action::Search | Action::FindFile => self.search_open = true,
            Action::About => self.about_open = true,
            Action::Info => self.start(Job::Info, "user-info", vec![]),
            Action::Refresh => self.manual_refresh(),
            Action::RefreshAll => self.manual_refresh(),
            Action::SelectTab(tab) => self.select_tab(tab),
            Action::SelectLeft(tab) => {
                self.left_tab = tab;
                if let Some(selection) = &self.selected_tree {
                    self.address = if tab == LeftTab::Depot {
                        selection.depot_path.clone()
                    } else {
                        selection.workspace_path.clone()
                    };
                }
            }
            Action::CloseTab(tab) => self.close_tab(tab),
            Action::AddTab(tab) => self.select_tab(tab),
            Action::CloseLog => {
                self.show_log = false;
                if self.dashboard_open {
                    self.bottom_tab = BottomTab::Dashboard;
                }
            }
            Action::ToggleLog => {
                self.show_log = !self.show_log;
                if self.show_log {
                    self.bottom_tab = BottomTab::Log;
                } else if self.dashboard_open {
                    self.bottom_tab = BottomTab::Dashboard;
                }
            }
            Action::ToggleToolbar => self.show_toolbar = !self.show_toolbar,
            Action::ToggleAddress => self.show_address = !self.show_address,
            Action::ToggleLeft => self.show_left = !self.show_left,
            Action::ToggleDetailsPane => self.show_details = !self.show_details,
            Action::ToggleTabs => self.show_tabs = !self.show_tabs,
            Action::ToggleTearOff => self.tear_off = !self.tear_off,
            Action::ToggleShowShelved => {
                self.filters[MainTab::Pending.index()].show_shelved =
                    !self.filters[MainTab::Pending.index()].show_shelved;
                self.mark_ui_dirty();
            }
            Action::ToggleShowStreamCheck => {
                let index = self.active_tab.index();
                self.filters[index].show_stream_check = !self.filters[index].show_stream_check;
                self.mark_ui_dirty();
            }
            Action::ToggleWorkspaceOnly => {
                self.filters[MainTab::Workspaces.index()].workspace_only =
                    !self.filters[MainTab::Workspaces.index()].workspace_only;
                self.mark_ui_dirty();
            }
            Action::ToggleMatchCase => {
                let index = self.active_tab.index();
                self.filters[index].match_case = !self.filters[index].match_case;
                self.mark_ui_dirty();
            }
            Action::ToggleShowDeletedStreams => {
                self.filters[MainTab::Streams.index()].show_deleted =
                    !self.filters[MainTab::Streams.index()].show_deleted;
                self.mark_ui_dirty();
            }
            Action::FileViewList => self.file_view_list = true,
            Action::StreamViewList => self.stream_view_tree = false,
            Action::StreamViewTree => self.stream_view_tree = true,
            Action::ClearFilter => {
                let index = self.active_tab.index();
                for row in &mut self.filters[index].rows {
                    row.value.clear();
                }
                self.mark_ui_dirty();
            }
            Action::RefreshFilter => self.refresh_active(),
            Action::ClearLog => self.log.clear(),
            Action::CopyLog => {
                let text = self
                    .log
                    .iter()
                    .map(|line| line.text.as_str())
                    .collect::<Vec<_>>()
                    .join("\n");
                self.ctx.copy_text(text);
            }
            Action::LogFilterDialog => self.log_filter_open = true,
            Action::WorkspaceChoice(index) => {
                if let Some(workspace) = self.workspaces.get(index) {
                    self.workspace_choice = workspace.name.clone();
                    self.client = workspace.name.clone();
                    self.persist_settings();
                    self.refresh_active();
                }
            }
            Action::DepotType(index) => self.depot_type = index.min(5),
            Action::ShowDashboard => {
                self.dashboard_open = true;
                self.bottom_tab = BottomTab::Dashboard;
            }
            Action::ErrorWindow => self.open_error_window(),
            Action::GetLatest => {
                self.start_selected_paths(Job::Sync, "user-sync", &["-f"]);
            }
            Action::SubmitDialog => self.open_submit_dialog(),
            Action::RenameMove => self.open_rename_dialog(),
            Action::ChangeFiletype => self.open_filetype_dialog(),
            Action::FileProperties => self.open_properties_dialog(),
            Action::ShelveFiles => {
                let paths = self.selection_paths(self.active_tab);
                self.open_shelve_dialog(paths, None);
            }
            Action::Unshelve => self.open_unshelve_dialog(None),
            Action::DeleteShelved => self.open_delete_shelf_dialog(None),
            Action::MakeShelfGlobal => {
                self.status =
                    "Global shelf promotion is not supported by the client core".to_string();
            }
            Action::ResolveDialog => {
                let paths = self.selection_paths(self.active_tab);
                self.open_resolve_dialog(paths, true, false);
            }
            Action::ReResolveDialog => {
                self.open_resolve_dialog(Vec::new(), false, true);
            }
            Action::NewChange => self.open_pending_editor(None),
            Action::CtxOpen
            | Action::CtxMarkAdd
            | Action::CtxMarkDelete
            | Action::CtxCheckout
            | Action::CtxDeleteLocal
            | Action::CtxRevertSelected
            | Action::CtxRevertUnchangedSelected
            | Action::PendingMoveFiles
            | Action::PendingRemoveFiles
            | Action::PendingDeleteChange => {}
            Action::ShowIn(tab) => {
                if let Some(selection) = self.selected_tree.clone() {
                    let target = if tab == LeftTab::Depot {
                        selection.depot_path
                    } else {
                        selection.workspace_path
                    };
                    self.show_in_tree(tab, &target);
                }
            }
            Action::ShowInBrowser => {
                if let Some(selection) = self.selected_tree.clone() {
                    self.open_file_browser(&selection.workspace_path);
                }
            }
            Action::NewWorkspace => {
                self.open_workspace_editor(None, true);
            }
            Action::ShowUnloadedStreams => self.unloaded_open = true,
            Action::Checkout => {
                self.start_selected_paths(Job::Edit, "user-edit", &[]);
            }
            Action::Add => {
                self.add_open = true;
                self.add_path = self
                    .selected_tree
                    .as_ref()
                    .filter(|selection| selection.is_file)
                    .map(|selection| selection.workspace_path.clone())
                    .unwrap_or_default();
            }
            Action::Delete => {
                self.start_selected_paths(Job::Delete, "user-delete", &[]);
            }
            Action::DeleteStreamSpec => {
                if let Some(name) = self.selected_stream_name() {
                    self.start(
                        Job::Delete,
                        "user-stream",
                        vec!["-d".to_string(), name],
                    );
                } else {
                    self.status = "Select a stream to delete".to_string();
                }
            }
            Action::EditPendingChange => {
                let change = self.selected_change.or_else(|| {
                    self.selected_row[MainTab::Pending.index()]
                        .and_then(|index| self.table_rows(MainTab::Pending).into_iter().nth(index))
                        .and_then(|row| row.change)
                });
                if let Some(change) = change {
                    self.open_pending_editor(Some(change));
                } else {
                    self.status = "Select a pending changelist first".to_string();
                }
            }
            Action::Revert => {
                self.start_selected_paths(Job::Revert, "user-revert", &[]);
            }
            Action::Diff => {
                self.open_diff_for_selection(DiffSide::Head, DiffSide::Workspace);
            }
            Action::DiffPrevious => {
                self.open_diff_for_selection(DiffSide::Previous, DiffSide::Head);
            }
            Action::Lock => {
                self.start_selected_paths(Job::Lock, "user-lock", &[]);
            }
            Action::Unlock => {
                self.start_selected_paths(Job::Unlock, "user-unlock", &[]);
            }
            Action::ReconcileDialog => self.reconcile_open = true,
            Action::RevertAll => self.start(Job::RevertAll, "user-revert", vec!["-a".into()]),
            Action::Logout => self.start(Job::Logout, "user-logout", vec![]),
            Action::EditClientSpec => {
                self.open_workspace_editor(None, false);
            }
            // Workspace-row context menus supply the target name, so this
            // action is handled in `apply_context_action`.
            Action::EditWorkspace => {}
        }
    }

    // -----------------------------------------------------------------------
    // Menu definitions
    // -----------------------------------------------------------------------

    fn menu_defs(&self) -> Vec<(&'static str, Vec<MenuNode>)> {
        let dynamic_edit = self
            .selected_stream_name()
            .map(|name| format!("Edit Stream '{name}'"))
            .unwrap_or_else(|| "Edit".to_string());
        let dynamic_delete = self
            .selected_stream_name()
            .map(|name| format!("Delete Stream '{name}'…"))
            .unwrap_or_else(|| "Delete…".to_string());
        let stream_name = self.selected_stream_name().unwrap_or_default();
        let refresh_name = self
            .selected_tree
            .as_ref()
            .map(|selection| selection.name.clone())
            .unwrap_or_else(|| "configuration".to_string());
        let shelve_reason = self.shelve_reason();
        let unshelve_reason = self.unshelve_reason();
        let delete_shelved_reason = self.delete_shelved_reason();
        let resolve_reason = self.resolve_reason();
        let re_resolve_reason = self.re_resolve_reason();
        let rename_reason = self.rename_reason();
        let filetype_reason = self.change_filetype_reason();
        let properties_reason = self.properties_reason();

        let file = vec![
            submenu_w(
                "New",
                190.0,
                vec![
                    item("Folder...", Action::Noop),
                    separator(),
                    item_icon("Pending Changelist...", "pending", Action::NewChange),
                    item_icon("Branch Mapping...", "branch", Action::Noop),
                    item_icon("Label...", "label", Action::Noop),
                    item_icon("Job...", "job", Action::Noop),
                    item_icon("Stream...", "streams", Action::Noop),
                ],
            ),
            item_disabled("Open", ""),
            submenu_disabled("Open With"),
            separator(),
            submenu_w(
                "Show In",
                180.0,
                vec![
                    item("Depot", Action::ShowIn(LeftTab::Depot)),
                    item("Workspace", Action::ShowIn(LeftTab::Workspace)),
                    item("File Browser", Action::ShowInBrowser),
                ],
            ),
            item_disabled("Export to...", ""),
            item("Open Terminal Window Here", Action::Noop),
            separator(),
            item_disabled("Print Preview...", ""),
            item_disabled("Print...", "Ctrl+P"),
            separator(),
            item_icon_state("Cancel Operation", "cancel", false, Action::Noop),
            item("Exit", Action::Exit),
        ];
        let edit = vec![
            item_disabled("Undo", "Ctrl+Z"),
            item_disabled("Redo", "Ctrl+Y"),
            separator(),
            item("Cut", Action::Noop),
            item("Copy", Action::Noop),
            item("Paste", Action::Noop),
            separator(),
            item("Select All", Action::Noop),
            separator(),
            item_disabled("Create from Template...", ""),
            MenuNode::Item {
                label: dynamic_edit,
                shortcut: "",
                enabled: self.selected_stream_name().is_some(),
                checked: false,
                icon: None,
                action: Action::Noop,
                reason: None,
            },
            MenuNode::Item {
                label: dynamic_delete,
                shortcut: "",
                enabled: self.selected_stream_name().is_some(),
                checked: false,
                icon: None,
                action: if self.selected_stream_name().is_some() {
                    Action::DeleteStreamSpec
                } else {
                    Action::Delete
                },
                reason: None,
            },
            separator(),
            item("Preferences...", Action::Preferences),
        ];
        let search = vec![
            item_sc("Find...", "Ctrl+F", Action::Search),
            item_sc("Find File...", "Ctrl+Shift+F", Action::FindFile),
            item_sc("Find in Streams...", "Ctrl+Shift+X", Action::Noop),
            item_sc("Go To...", "Ctrl+G", Action::Noop),
            separator(),
            submenu_w(
                "Filter Depot",
                369.0,
                vec![
                    item("Show Deleted Depot Files", Action::Noop),
                    item_check("Hide Deleted Depot Files", true, Action::Noop),
                    separator(),
                    item("Tree Restricted to Workspace View", Action::Noop),
                    submenu_w(
                        format!(
                            "Tree Restricted to Depot Type ({})",
                            DEPOT_TYPES[self.depot_type.min(DEPOT_TYPES.len() - 1)]
                        ),
                        159.0,
                        DEPOT_TYPES
                            .iter()
                            .enumerate()
                            .map(|(index, label)| {
                                item_check(
                                    *label,
                                    index == self.depot_type,
                                    Action::DepotType(index),
                                )
                            })
                            .collect(),
                    ),
                    submenu_w(
                        "Tree Restricted to Stream Type",
                        133.0,
                        vec![
                            item_check("No Filter", true, Action::Noop),
                            item("All Types", Action::Noop),
                            item("Mainline", Action::Noop),
                            item("Development", Action::Noop),
                            item("Dev Sparse", Action::Noop),
                            item("Release", Action::Noop),
                            item("Rel Sparse", Action::Noop),
                            item("Task", Action::Noop),
                        ],
                    ),
                    separator(),
                    item_check("No Bookmark Folder Filter", true, Action::Noop),
                ],
            ),
            submenu_w(
                "Filter Workspace",
                230.0,
                vec![
                    item_check("Show Files Not in Depot", true, Action::Noop),
                    item("Hide Files Not in Depot", Action::Noop),
                    item("Show Only Files Not in Depot", Action::Noop),
                    separator(),
                    item_check("Show Hidden Files", true, Action::Noop),
                    item("Do Not Show Hidden Files", Action::Noop),
                    separator(),
                    item("Entire Computer", Action::Noop),
                    item_check("Workspace Root", true, Action::Noop),
                ],
            ),
            item_disabled("Save Filter...", ""),
            item("Manage Filters...", Action::Noop),
            item_disabled("Clear Filter", ""),
            item_disabled("Refresh Filter", ""),
            separator(),
            submenu("File Searches", Vec::new()),
            submenu("Pending Changelist Filters", Vec::new()),
            submenu("Submitted Changelist Filters", Vec::new()),
            submenu("Branch Mapping Filters", Vec::new()),
            submenu("Label Filters", Vec::new()),
            submenu("Workspace Filters", Vec::new()),
            submenu("Job Filters", Vec::new()),
            submenu("Stream Filters", Vec::new()),
            submenu("Stream Graph Filters", Vec::new()),
        ];
        let sort_by = if self.active_tab == MainTab::StreamGraph {
            vec![
                item_check("Stream", true, Action::Noop),
                separator(),
                item_check("Ascending Order", true, Action::Noop),
                item("Descending Order", Action::Noop),
            ]
        } else {
            let mut entries = Vec::new();
            let (sort_column, _) = self.sort_state(self.active_tab);
            for (index, column) in self.columns_for(self.active_tab).iter().enumerate() {
                entries.push(item_check(
                    column.title,
                    sort_column == index,
                    Action::Noop,
                ));
            }
            entries
        };
        let sort_menu = if self.active_tab == MainTab::StreamGraph {
            submenu_w("Sort By", 200.0, sort_by)
        } else {
            submenu_disabled_with("Sort By", 200.0, sort_by)
        };
        let view = vec![
            item_sc("Depot Tree", "Ctrl+9", Action::SelectLeft(LeftTab::Depot)),
            item_sc(
                "Workspace Tree",
                "Ctrl+0",
                Action::SelectLeft(LeftTab::Workspace),
            ),
            separator(),
            item_sc(
                MainTab::Files.label(),
                tab_shortcut(MainTab::Files),
                Action::SelectTab(MainTab::Files),
            ),
            item_sc(
                MainTab::History.label(),
                tab_shortcut(MainTab::History),
                Action::SelectTab(MainTab::History),
            ),
            item_sc(
                MainTab::Pending.label(),
                tab_shortcut(MainTab::Pending),
                Action::SelectTab(MainTab::Pending),
            ),
            item_sc(
                MainTab::Submitted.label(),
                tab_shortcut(MainTab::Submitted),
                Action::SelectTab(MainTab::Submitted),
            ),
            item_sc(
                MainTab::Branches.label(),
                tab_shortcut(MainTab::Branches),
                Action::SelectTab(MainTab::Branches),
            ),
            item_sc(
                MainTab::Labels.label(),
                tab_shortcut(MainTab::Labels),
                Action::SelectTab(MainTab::Labels),
            ),
            item_sc(
                MainTab::Workspaces.label(),
                tab_shortcut(MainTab::Workspaces),
                Action::SelectTab(MainTab::Workspaces),
            ),
            item_sc(
                MainTab::Jobs.label(),
                tab_shortcut(MainTab::Jobs),
                Action::SelectTab(MainTab::Jobs),
            ),
            item_sc(
                MainTab::Streams.label(),
                tab_shortcut(MainTab::Streams),
                Action::SelectTab(MainTab::Streams),
            ),
            item_sc(
                MainTab::StreamGraph.label(),
                tab_shortcut(MainTab::StreamGraph),
                Action::SelectTab(MainTab::StreamGraph),
            ),
            submenu(
                "Unloaded",
                vec![
                    item("Task Streams", Action::ShowUnloadedStreams),
                    item("Labels", Action::Noop),
                    item("Workspaces", Action::Noop),
                ],
            ),
            separator(),
            item("Dashboard", Action::ShowDashboard),
            item("Log", Action::ToggleLog),
            separator(),
            sort_menu,
            submenu_w(
                "Show Files As",
                233.0,
                vec![
                    item_check("List", self.file_view_list, Action::FileViewList),
                    item("Large Thumbnail (160x160)", Action::Noop),
                    item("Medium Thumbnail (120x120)", Action::Noop),
                    item("Small Thumbnail (80x80)", Action::Noop),
                ],
            ),
            submenu_w(
                "Show Streams As",
                120.0,
                vec![
                    item_check("List", !self.stream_view_tree, Action::StreamViewList),
                    item_check("Tree", self.stream_view_tree, Action::StreamViewTree),
                ],
            ),
            submenu_w(
                "Show Stream Graph As",
                120.0,
                vec![
                    item_check("Picker", true, Action::Noop),
                    item("Filter", Action::Noop),
                ],
            ),
            submenu_w(
                "Show/Hide",
                238.0,
                vec![
                    item_check("Toolbar", self.show_toolbar, Action::ToggleToolbar),
                    item_check("Address Bar", self.show_address, Action::ToggleAddress),
                    item_check("Details Pane", self.show_details, Action::ToggleDetailsPane),
                    item_check("Tab Bars", self.show_tabs, Action::ToggleTabs),
                    item_check("Tooltips", true, Action::Noop),
                    item_check(
                        "Files in Workspace/Depot Tree",
                        self.show_left,
                        Action::ToggleLeft,
                    ),
                ],
            ),
            separator(),
            item_sc("Jump to Address Bar", "Alt+L", Action::Noop),
            item(
                format!("Refresh '{refresh_name}'"),
                Action::Refresh,
            ),
            item_sc("Refresh All", "F5", Action::RefreshAll),
        ];
        let actions = vec![
            item_sc(
                "Get Latest Revision",
                "Ctrl+Shift+G",
                Action::GetLatest,
            ),
            item("Get Revision...", Action::Noop),
            item_disabled("Remove from Workspace", ""),
            item_disabled("Delete Local File", ""),
            separator(),
            item_sc("Check Out...", "Ctrl+E", Action::Checkout),
            item_disabled("Check Out and Open...", ""),
            item_disabled("Mark for Add...", ""),
            item_disabled("Mark for Delete...", ""),
            separator(),
            item_sc("Submit...", "Ctrl+S", Action::SubmitDialog),
            item("Revert Unchanged Files", Action::RevertAll),
            item_sc("Revert Files", "Ctrl+R", Action::Revert),
            item_disabled("Move to Another Changelist...", ""),
            submenu_w(
                "Resolving",
                310.0,
                vec![
                    item_sc_reason(
                        "Resolve…",
                        "",
                        Action::ResolveDialog,
                        resolve_reason,
                    ),
                    item_sc_reason(
                        "Re-resolve Previously Resolved Files…",
                        "",
                        Action::ReResolveDialog,
                        re_resolve_reason,
                    ),
                ],
            ),
            item("Reconcile Offline Work...", Action::ReconcileDialog),
            submenu_w(
                "Shelving",
                285.0,
                vec![
                    item_sc_reason(
                        "Shelve Files...",
                        "",
                        Action::ShelveFiles,
                        shelve_reason,
                    ),
                    item_sc_reason(
                        "Unshelve...",
                        "",
                        Action::Unshelve,
                        unshelve_reason,
                    ),
                    item_sc_reason(
                        "Delete Shelved...",
                        "",
                        Action::DeleteShelved,
                        delete_shelved_reason,
                    ),
                    item_sc_reason(
                        "Make Shelf Global",
                        "",
                        Action::MakeShelfGlobal,
                        Some(
                            "Global/promoted shelves are not supported by this client core."
                                .to_string(),
                        ),
                    ),
                ],
            ),
            item_sc_reason(
                "Change Filetype...",
                "",
                Action::ChangeFiletype,
                filetype_reason.clone(),
            ),
            item_sc_reason(
                "File Properties...",
                "",
                Action::FileProperties,
                properties_reason.clone(),
            ),
            item_sc("Lock", "Ctrl+L", Action::Lock),
            item_sc("Unlock", "Ctrl+U", Action::Unlock),
            separator(),
            item(
                format!("Merge/Integrate Files to '{stream_name}'..."),
                Action::Noop,
            ),
            item(format!("Copy Files to '{stream_name}'..."), Action::Noop),
            item_disabled("Branch Files...", ""),
            separator(),
            item_sc_reason(
                "Rename/Move...",
                "F2",
                Action::RenameMove,
                rename_reason.clone(),
            ),
            item_disabled("Undo Changes...", ""),
            item("Clean...", Action::Noop),
            separator(),
            item("Tag with Label...", Action::Noop),
        ];
        let connection = vec![
            item_sc("Open Connection...", "Ctrl+O", Action::OpenConnection),
            submenu("Open Recent", Vec::new()),
            submenu(
                "Favorite Connections",
                vec![
                    item("Add Favorite Connection...", Action::Noop),
                    item("Manage Favorites...", Action::Noop),
                ],
            ),
            item("Set Up Connection...", Action::OpenConnection),
            item("Close Connection", Action::Noop),
            item("Log Off", Action::Logout),
            item_disabled("Reconnect", ""),
            item_disabled("Choose Character Encoding...", ""),
            separator(),
            item("Switch to Workspace...", Action::EditClientSpec),
            item("Edit Current Workspace...", Action::EditClientSpec),
            item("New Workspace...", Action::NewWorkspace),
            separator(),
            item("Edit Current User...", Action::Noop),
            item("Change Password...", Action::Noop),
        ];
        let tools = vec![
            item_sc("Administration", "Ctrl+Shift+A", Action::Noop),
            separator(),
            item_sc(
                "Diff Files Against...",
                "Ctrl+Shift+D",
                Action::Diff,
            ),
            separator(),
            item_sc("Revision Graph", "Ctrl+Shift+R", Action::Noop),
            item_disabled("Time-lapse View", "Ctrl+Shift+T"),
            separator(),
            submenu_w(
                "Bookmarks",
                186.0,
                vec![
                    item_icon("Add Bookmark...", "bookmark", Action::Noop),
                    item("Manage Bookmarks...", Action::Noop),
                ],
            ),
            submenu_w(
                "Manage Tools",
                159.0,
                vec![
                    item("Custom Tools...", Action::Noop),
                    item("HTML Windows...", Action::Noop),
                    item("HTML Tabs...", Action::Noop),
                    item("HTML Actions...", Action::Noop),
                ],
            ),
            item("SetEnvironment", Action::Noop),
        ];
        let window = vec![
            submenu_disabled("Dock Window"),
            item_disabled("Undock Tab", ""),
            item("Close Tab", Action::CloseTab(self.active_tab)),
            item("Errors...", Action::ErrorWindow),
            separator(),
            item_check("Tear Off", self.tear_off, Action::ToggleTearOff),
            separator(),
            item_check(self.connection_title(), true, Action::Noop),
        ];
        let help = vec![
            item_sc("ForceCraft Help", "F1", Action::Noop),
            item_sc("System Info", "Ctrl+I", Action::Info),
            item("What's New", Action::Noop),
            item("Show Message of the Day", Action::Noop),
            separator(),
            item("Check for Updates", Action::Noop),
            separator(),
            item("About ForceCraft", Action::About),
        ];
        vec![
            ("File", file),
            ("Edit", edit),
            ("Search", search),
            ("View", view),
            ("Actions", actions),
            ("Connection", connection),
            ("Tools", tools),
            ("Window", window),
            ("Help", help),
        ]
    }

    fn connection_title(&self) -> String {
        format!(
            "{},  {},  {} - ForceCraft",
            self.demo_workspace(),
            self.server,
            self.demo_user()
        )
    }

    fn window_title(&self) -> String {
        if self.connected || self.configured {
            self.connection_title()
        } else {
            "ForceCraft".to_string()
        }
    }

    fn selected_stream_name(&self) -> Option<String> {
        if self.active_tab != MainTab::Streams {
            return None;
        }
        let row = self.selected_row[MainTab::Streams.index()]?;
        let rows = self.table_rows(MainTab::Streams);
        rows.get(row)
            .and_then(|entry| entry.cells.first())
            .map(|cell| cell.text.clone())
    }

    // -----------------------------------------------------------------------
    // Menu bar + popups
    // -----------------------------------------------------------------------

    fn menu_bar(&mut self, ctx: &egui::Context) {
        let labels = [
            "File", "Edit", "Search", "View", "Actions", "Connection", "Tools", "Window", "Help",
        ];
        let mut rects = Vec::new();
        egui::TopBottomPanel::top("menu_bar")
            .exact_height(24.0)
            .frame(
                egui::Frame::none()
                    .fill(BG)
                    .inner_margin(egui::Margin::ZERO),
            )
            .show(ctx, |ui| {
                let top = ui.max_rect().top();
                let mut x = 6.0;
                for (index, label) in labels.iter().enumerate() {
                    let width = text_width(ctx, label, 13.0) + 10.0;
                    let rect = Rect::from_min_size(
                        Pos2::new(x, top),
                        Vec2::new(width, 24.0),
                    );
                    let response = ui.interact(
                        rect,
                        Id::new(("menu-title", index)),
                        Sense::click(),
                    );
                    if response.hovered() {
                        ui.painter().rect_filled(rect, 0.0, BG_ALT);
                    }
                    ui.painter().text(
                        rect.center(),
                        Align2::CENTER_CENTER,
                        *label,
                        FontId::proportional(13.0),
                        if self.open_menu == Some(index) {
                            TEXT
                        } else {
                            TEXT_SOFT
                        },
                    );
                    if response.clicked() {
                        if self.open_menu == Some(index) {
                            self.open_menu = None;
                            self.menu_submenu.clear();
                        } else {
                            self.open_menu = Some(index);
                            self.menu_submenu.clear();
                        }
                    } else if response.hovered()
                        && self.open_menu.is_some()
                        && self.open_menu != Some(index)
                    {
                        self.open_menu = Some(index);
                        self.menu_submenu.clear();
                    }
                    rects.push(rect);
                    x += width + 6.0;
                }
                ui.painter().rect_filled(
                    Rect::from_min_size(
                        Pos2::new(ui.max_rect().left(), ui.max_rect().bottom() - 1.0),
                        Vec2::new(ui.max_rect().width(), 1.0),
                    ),
                    0.0,
                    HAIRLINE,
                );
            });
        self.menu_title_rects = rects;
    }

    fn draw_main_menu(&mut self, ctx: &egui::Context) {
        let Some(index) = self.open_menu else {
            return;
        };
        if index >= self.menu_title_rects.len() {
            return;
        }
        let menus = self.menu_defs();
        let Some((_, entries)) = menus.get(index) else {
            return;
        };
        let pos = Pos2::new(self.menu_title_rects[index].left(), 24.0);
        let mut rects = Vec::new();
        let mut submenu = std::mem::take(&mut self.menu_submenu);
        let width = match index {
            0 => 275.0,
            1 => 258.0,
            2 => 324.0,
            3 => 276.0,
            4 => 318.0,
            5 => 269.0,
            6 => 300.0,
            7 => 276.0,
            _ => 244.0,
        };
        let action = paint_menu_popup(
            ctx,
            "main-menu",
            entries,
            pos,
            Some(width),
            &mut submenu,
            self.open_menu.unwrap_or(0),
            &mut rects,
        );
        self.menu_submenu = submenu;
        if let Some(action) = action {
            self.open_menu = None;
            self.menu_submenu.clear();
            self.handle_action(action);
            return;
        }
        let escape = ctx.input(|input| input.key_pressed(egui::Key::Escape));
        let pressed = ctx.input(|input| input.pointer.any_pressed());
        if escape {
            self.open_menu = None;
            self.menu_submenu.clear();
        } else if pressed {
            if let Some(position) = ctx.input(|input| input.pointer.interact_pos()) {
                let inside = rects.iter().any(|rect| rect.contains(position))
                    || self
                        .menu_title_rects
                        .iter()
                        .any(|rect| rect.contains(position));
                if !inside {
                    self.open_menu = None;
                    self.menu_submenu.clear();
                }
            }
        }
    }

    // -----------------------------------------------------------------------
    // Toolbar / address / status
    // -----------------------------------------------------------------------

    fn toolbar(&mut self, ctx: &egui::Context) {
        egui::TopBottomPanel::top("toolbar")
            .exact_height(66.0)
            .frame(
                egui::Frame::none()
                    .fill(BG)
                    .inner_margin(egui::Margin::ZERO),
            )
            .show(ctx, |ui| {
                let rect = ui.max_rect();
                let painter = ui.painter();
                painter.rect_filled(
                    Rect::from_min_size(
                        Pos2::new(rect.left(), rect.bottom() - 2.0),
                        Vec2::new(rect.width(), 2.0),
                    ),
                    0.0,
                    DIVIDER,
                );
                // Drag handle: 2 x 6 dots.
                for column in 0..2 {
                    for row in 0..6 {
                        let x = rect.left() + 7.0 + column as f32 * 3.0;
                        let y = rect.center().y - 7.5 + row as f32 * 3.0;
                        painter.rect_filled(
                            Rect::from_min_size(Pos2::new(x, y), Vec2::splat(2.0)),
                            0.0,
                            DIVIDER,
                        );
                    }
                }
                let busy = self.busy.is_some();
                let has = self.has_selection();
                let is_file = self.selected_tree_is_file()
                    || (self.active_tab == MainTab::Files
                        && self.selected_row[MainTab::Files.index()].is_some());
                let buttons: [(&str, &str, f32, &str, bool, Action); 11] = [
                    (
                        "Refresh",
                        "refresh",
                        62.0,
                        "Refresh all (F5)",
                        !busy,
                        Action::Refresh,
                    ),
                    (
                        "Get Latest",
                        "get_latest",
                        77.0,
                        "Get latest revision (Ctrl+Shift+G)",
                        !busy && has,
                        Action::GetLatest,
                    ),
                    (
                        "Submit",
                        "submit",
                        59.0,
                        "Submit (Ctrl+S)",
                        !busy,
                        Action::SubmitDialog,
                    ),
                    (
                        "Checkout",
                        "checkout",
                        71.0,
                        "Check out (Ctrl+E)",
                        !busy && has,
                        Action::Checkout,
                    ),
                    (
                        "Add",
                        "add",
                        38.0,
                        "Mark for add",
                        !busy && is_file,
                        Action::Add,
                    ),
                    (
                        "Delete",
                        "delete",
                        54.0,
                        "Mark for delete",
                        !busy && is_file,
                        Action::Delete,
                    ),
                    (
                        "Revert",
                        "revert",
                        55.0,
                        "Revert if unchanged",
                        !busy && has,
                        Action::Revert,
                    ),
                    (
                        "Diff",
                        "diff",
                        38.0,
                        "Diff Files Against (Ctrl+Shift+D)",
                        !busy && has,
                        Action::Diff,
                    ),
                    (
                        "Timelapse",
                        "timelapse",
                        77.0,
                        "Time-lapse view (Ctrl+Shift+T)",
                        !busy && is_file,
                        Action::Noop,
                    ),
                    (
                        "Revgraph",
                        "revgraph",
                        73.0,
                        "Revision graph (Ctrl+Shift+R)",
                        !busy && is_file,
                        Action::Noop,
                    ),
                    (
                        "Cancel",
                        "cancel",
                        55.0,
                        "Cancellation is not supported by the client core; wait for the command to finish",
                        false,
                        Action::Noop,
                    ),
                ];
                let mut x = rect.left() + 15.0;
                let y = rect.top() + 6.0;
                let mut clicks: Vec<Action> = Vec::new();
                for (index, (label, icon, width, tooltip, enabled, action)) in
                    buttons.iter().enumerate()
                {
                    if matches!(index, 3 | 7 | 10) {
                        let separator_rect = Rect::from_min_size(
                            Pos2::new(x, y),
                            Vec2::new(2.0, 54.0),
                        );
                        painter.rect_filled(separator_rect, 0.0, HAIRLINE_DARK);
                        x += 20.0;
                    }
                    let button_rect =
                        Rect::from_min_size(Pos2::new(x, y), Vec2::new(*width, 54.0));
                    let response = ui.interact(
                        button_rect,
                        Id::new(("toolbar-button", index)),
                        Sense::click(),
                    );
                    if response.hovered() && *enabled {
                        painter.rect_filled(
                            button_rect,
                            0.0,
                            if response.is_pointer_button_down_on() {
                                BG_PRESSED
                            } else {
                                HOVER
                            },
                        );
                    }
                    let tint = if *enabled {
                        Color32::WHITE
                    } else {
                        Color32::from_white_alpha(105)
                    };
                    let icon_rect = Rect::from_center_size(
                        Pos2::new(button_rect.center().x, button_rect.top() + 16.0),
                        Vec2::splat(20.0),
                    );
                    icon_image(icon, 20.0).tint(tint).paint_at(ui, icon_rect);
                    let color = if *enabled {
                        TEXT_SOFT
                    } else {
                        TEXT_DISABLED
                    };
                    painter.text(
                        Pos2::new(button_rect.center().x, button_rect.top() + 31.0),
                        Align2::CENTER_TOP,
                        *label,
                        FontId::proportional(12.0),
                        color,
                    );
                    let response = response.on_hover_text(*tooltip);
                    if response.clicked() && *enabled {
                        clicks.push(*action);
                    }
                    x += *width + 18.0;
                }
                for action in clicks {
                    self.handle_action(action);
                }
                let banner_h = 60.0_f32;
                let banner_w = banner_h * 1600.0 / 480.0;
                if rect.width() > banner_w + 760.0 {
                    let banner_rect = Rect::from_min_size(
                        Pos2::new(
                            rect.right() - banner_w - 18.0,
                            rect.center().y - banner_h / 2.0,
                        ),
                        Vec2::new(banner_w, banner_h),
                    );
                    banner_image(banner_w).paint_at(ui, banner_rect);
                }
            });
    }

    fn address_bar(&mut self, ctx: &egui::Context) {
        egui::TopBottomPanel::top("address_bar")
            .exact_height(39.0)
            .frame(
                egui::Frame::none()
                    .fill(BG)
                    .inner_margin(egui::Margin::ZERO),
            )
            .show(ctx, |ui| {
                let rect = ui.max_rect();
                let field_rect = Rect::from_min_size(
                    Pos2::new(rect.left() + 15.0, rect.top() + 6.0),
                    Vec2::new((rect.width() - 55.0).max(120.0), 27.0),
                );
                let folder_rect = Rect::from_min_size(
                    Pos2::new(rect.right() - 38.0, rect.top() + 7.0),
                    Vec2::new(32.0, 25.0),
                );
                let painter = ui.painter().clone();
                painter.rect_filled(field_rect, 0.0, BG_PRESSED);
                painter.rect_stroke(field_rect, 0.0, Stroke::new(1.0_f32, FIELD_BORDER));
                painter.line_segment(
                    [
                        Pos2::new(rect.left(), rect.bottom() - 0.5),
                        Pos2::new(rect.right(), rect.bottom() - 0.5),
                    ],
                    Stroke::new(1.0_f32, HAIRLINE),
                );
                self.address_field_rect = field_rect;
                let text_rect = field_rect.shrink2(Vec2::new(8.0, 2.0));
                let response = ui.put(
                    text_rect,
                    egui::TextEdit::singleline(&mut self.address)
                        .frame(false)
                        .font(FontId::proportional(13.0))
                        .margin(egui::Margin::ZERO)
                        .text_color(TEXT_SOFT),
                );
                if response.lost_focus()
                    && ui.input(|input| input.key_pressed(egui::Key::Enter))
                {
                    self.handle_action(Action::Refresh);
                }
                painter.add(egui::Shape::convex_polygon(
                    vec![
                        Pos2::new(field_rect.right() - 19.0, field_rect.center().y - 2.0),
                        Pos2::new(field_rect.right() - 9.0, field_rect.center().y - 2.0),
                        Pos2::new(field_rect.right() - 14.0, field_rect.center().y + 3.0),
                    ],
                    TEXT_DIM,
                    Stroke::NONE,
                ));
                let combo_response = ui.interact(
                    Rect::from_min_max(
                        Pos2::new(field_rect.right() - 24.0, field_rect.top()),
                        field_rect.right_bottom(),
                    ),
                    Id::new("address-dropdown"),
                    Sense::click(),
                );
                if combo_response.clicked() {
                    self.address_combo_open = !self.address_combo_open;
                }
                let folder_response = ui.interact(
                    folder_rect,
                    Id::new("address-folder"),
                    Sense::click(),
                );
                if folder_response.hovered() {
                    painter.rect_filled(folder_rect, 0.0, HOVER);
                }
                icon_image("folder_open", 18.0).paint_at(
                    ui,
                    Rect::from_center_size(folder_rect.center(), Vec2::splat(18.0)),
                );
                let folder_response = folder_response.on_hover_text("Select folder to view");
                if folder_response.clicked() {
                    self.address_combo_open = !self.address_combo_open;
                }
            });
    }

    fn status_bar(&mut self, ctx: &egui::Context) {
        egui::TopBottomPanel::bottom("status_bar")
            .exact_height(24.0)
            .frame(
                egui::Frame::none()
                    .fill(BG)
                    .inner_margin(egui::Margin::ZERO),
            )
            .show(ctx, |ui| {
                let rect = ui.max_rect();
                let painter = ui.painter().clone();
                let path = self.selection_path();
                painter.text(
                    Pos2::new(rect.left() + 10.0, rect.center().y),
                    Align2::LEFT_CENTER,
                    truncate_text(ctx, &path, 12.0, (rect.width() - 370.0).max(80.0)),
                    FontId::proportional(12.0),
                    TEXT_DIM,
                );

                // Last successful refresh, kept next to the activity/error
                // indicators so it is visible without opening a dialog.
                let refresh_text = match self.last_refresh {
                    Some(at) => format!("Refreshed {}", format_age(at)),
                    None => "Not refreshed yet".to_string(),
                };
                let refresh_text = if self.refresh_interval_secs == 0 {
                    format!("Auto-refresh off · {refresh_text}")
                } else {
                    refresh_text
                };
                painter.text(
                    Pos2::new(rect.right() - 112.0, rect.center().y),
                    Align2::RIGHT_CENTER,
                    truncate_text(ctx, &refresh_text, 11.0, 190.0),
                    FontId::proportional(11.0),
                    TEXT_MUTED,
                );

                let error_rect = Rect::from_min_size(
                    Pos2::new(rect.right() - 105.0, rect.top() + 2.5),
                    Vec2::new(30.0, 19.0),
                );
                let error_count = self.errors.entries.len();
                let unread = self.errors.unread;
                if error_count > 0 || unread > 0 {
                    let error = ui.interact(
                        error_rect,
                        Id::new("status-errors"),
                        Sense::click(),
                    );
                    if error.hovered() {
                        painter.rect_filled(error_rect, 1.0, HOVER);
                    }
                    let badge = Rect::from_center_size(
                        error_rect.center(),
                        Vec2::splat(15.0),
                    );
                    let fill = if unread > 0 { RED } else { BG_RAISED };
                    painter.circle_filled(badge.center(), 7.5, fill);
                    painter.circle_stroke(
                        badge.center(),
                        7.5,
                        Stroke::new(1.0_f32, HAIRLINE_DARK),
                    );
                    painter.text(
                        badge.center(),
                        Align2::CENTER_CENTER,
                        if unread > 0 {
                            unread.min(99).to_string()
                        } else {
                            "!".to_string()
                        },
                        FontId::proportional(10.0),
                        if unread > 0 { Color32::WHITE } else { TEXT_DIM },
                    );
                    let warnings = self
                        .errors
                        .entries
                        .iter()
                        .filter(|entry| entry.warning)
                        .count();
                    let error = error.on_hover_text(format!(
                        "Show errors ({} total, {} unread, {} warning(s))",
                        error_count, unread, warnings
                    ));
                    if error.clicked() {
                        self.open_error_window();
                    }
                }

                let activity_rect = Rect::from_min_size(
                    Pos2::new(rect.right() - 69.0, rect.top() + 2.5),
                    Vec2::new(34.0, 19.0),
                );
                let update_rect = Rect::from_min_size(
                    Pos2::new(rect.right() - 29.0, rect.top() + 2.5),
                    Vec2::new(28.0, 19.0),
                );
                let activity = ui.interact(
                    activity_rect,
                    Id::new("status-activity"),
                    Sense::click(),
                );
                if activity.hovered() {
                    painter.rect_filled(activity_rect, 1.0, HOVER);
                }
                icon_image("activity", 16.0).paint_at(
                    ui,
                    Rect::from_center_size(activity_rect.center(), Vec2::splat(16.0)),
                );
                if self.busy.is_some() || !self.queued.is_empty() {
                    let badge = Pos2::new(
                        activity_rect.right() - 3.0,
                        activity_rect.top() + 3.0,
                    );
                    painter.circle_filled(badge, 5.0, ACCENT);
                    let label = if self.busy.is_some() {
                        "·".to_string()
                    } else {
                        self.queued.len().min(9).to_string()
                    };
                    painter.text(
                        badge,
                        Align2::CENTER_CENTER,
                        label,
                        FontId::proportional(8.0),
                        Color32::WHITE,
                    );
                }
                let activity = activity.on_hover_text(format!(
                    "Toggles the activity display ({} running, {} queued)",
                    if self.busy.is_some() { 1 } else { 0 },
                    self.queued.len()
                ));
                if activity.clicked() {
                    self.activity_open = !self.activity_open;
                }
                let update = ui.interact(
                    update_rect,
                    Id::new("status-update"),
                    Sense::click(),
                );
                if update.hovered() {
                    painter.rect_filled(update_rect, 1.0, HOVER);
                }
                icon_image("update", 16.0).paint_at(
                    ui,
                    Rect::from_center_size(update_rect.center(), Vec2::splat(16.0)),
                );
                update.on_hover_text("There is a new version available for ForceCraft");
            });
    }

    // -----------------------------------------------------------------------
    // Navigation pane
    // -----------------------------------------------------------------------

    fn navigation_panel(&mut self, ctx: &egui::Context) {
        let left_width = self.left_width.clamp(300.0, 1400.0);
        egui::SidePanel::left("navigation")
            .exact_width(left_width + 8.0)
            .resizable(false)
            .frame(
                egui::Frame::none()
                    .fill(BG)
                    .inner_margin(egui::Margin::ZERO),
            )
            .show(ctx, |ui| {
                let rect = ui.max_rect();
                let content = Rect::from_min_max(
                    rect.min,
                    Pos2::new(rect.right() - 8.0, rect.bottom()),
                );
                self.draw_nav_tabs(ui, content);
                let combo_rect = Rect::from_min_size(
                    Pos2::new(content.left() + 5.0, content.top() + 42.0),
                    Vec2::new((content.width() - 10.0).max(100.0), 27.0),
                );
                self.draw_workspace_combo(ui, combo_rect);
                let tree_rect = Rect::from_min_max(
                    Pos2::new(content.left() + 5.0, content.top() + 69.0),
                    Pos2::new(content.right() - 5.0, content.bottom()),
                );
                self.draw_tree(ui, tree_rect);
                let splitter = Rect::from_min_max(
                    Pos2::new(content.right(), rect.top()),
                    Pos2::new(rect.right(), rect.bottom()),
                );
                ui.painter().rect_filled(splitter, 0.0, DIVIDER);
                let center = splitter.center();
                for index in 0..6 {
                    ui.painter().rect_filled(
                        Rect::from_center_size(
                            Pos2::new(center.x, center.y - 10.0 + index as f32 * 4.0),
                            Vec2::new(3.0, 2.0),
                        ),
                        0.0,
                        Color32::from_rgb(0x80, 0x80, 0x80),
                    );
                }
                let response =
                    ui.interact(splitter, Id::new("navigation-splitter"), Sense::drag());
                if response.dragged() {
                    let delta = ui.input(|input| input.pointer.delta().x);
                    self.left_width = (self.left_width + delta).clamp(300.0, 1400.0);
                    self.mark_ui_dirty();
                    ui.ctx().set_cursor_icon(CursorIcon::ResizeHorizontal);
                }
            });
    }

    fn draw_nav_tabs(&mut self, ui: &mut egui::Ui, rect: Rect) {
        let painter = ui.painter();
        let strip = Rect::from_min_size(rect.min, Vec2::new(rect.width(), 37.0));
        let depot_rect = Rect::from_min_size(strip.min, Vec2::new(87.0, 37.0));
        let workspace_rect =
            Rect::from_min_size(Pos2::new(strip.left() + 87.0, strip.top()), Vec2::new(118.0, 37.0));
        let depot = ui.interact(depot_rect, Id::new("nav-tab-depot"), Sense::click());
        let workspace =
            ui.interact(workspace_rect, Id::new("nav-tab-workspace"), Sense::click());
        if depot.clicked() {
            self.handle_action(Action::SelectLeft(LeftTab::Depot));
        }
        if workspace.clicked() {
            self.handle_action(Action::SelectLeft(LeftTab::Workspace));
        }
        for (active, tab_rect, icon, label) in [
            (self.left_tab == LeftTab::Depot, depot_rect, "depot_tab", "Depot"),
            (
                self.left_tab == LeftTab::Workspace,
                workspace_rect,
                "workspace_tab",
                "Workspace",
            ),
        ] {
            if active {
                painter.rect_filled(tab_rect, 0.0, BG_RAISED);
                painter.rect_filled(
                    Rect::from_min_size(
                        Pos2::new(tab_rect.left(), tab_rect.bottom() - 2.0),
                        Vec2::new(tab_rect.width(), 2.0),
                    ),
                    0.0,
                    ACCENT,
                );
            }
            icon_image(icon, 16.0).paint_at(
                ui,
                Rect::from_center_size(
                    Pos2::new(tab_rect.left() + 18.0, tab_rect.center().y),
                    Vec2::splat(16.0),
                ),
            );
            painter.text(
                Pos2::new(tab_rect.left() + 32.0, tab_rect.center().y - 1.0),
                Align2::LEFT_CENTER,
                label,
                FontId::proportional(13.0),
                if active { TEXT } else { TEXT_DIM },
            );
        }
        painter.line_segment(
            [
                Pos2::new(strip.left(), strip.bottom() - 0.5),
                Pos2::new(strip.right(), strip.bottom() - 0.5),
            ],
            Stroke::new(1.0_f32, HAIRLINE),
        );
        let sort_rect = Rect::from_min_size(
            Pos2::new(rect.right() - 67.0, rect.top() + 6.0),
            Vec2::new(32.0, 25.0),
        );
        let filter_rect = Rect::from_min_size(
            Pos2::new(rect.right() - 29.0, rect.top() + 7.0),
            Vec2::new(24.0, 23.0),
        );
        let sort = ui.interact(sort_rect, Id::new("nav-sort"), Sense::click());
        let filter = ui.interact(filter_rect, Id::new("nav-filter"), Sense::click());
        for (response, button, icon, tooltip) in [
            (&sort, sort_rect, "sort", "Change the sort order of files"),
            (&filter, filter_rect, "filter_funnel", "Filter workspace"),
        ] {
            if response.hovered() {
                painter.rect_filled(button, 2.0, HOVER);
            }
            icon_image(icon, 18.0).paint_at(
                ui,
                Rect::from_center_size(button.center(), Vec2::splat(18.0)),
            );
            response.clone().on_hover_text(tooltip);
        }
        if sort.clicked() {
            let entries = vec![
                item("Name", Action::Noop),
                item("Size", Action::Noop),
                item("Date Modified", Action::Noop),
                item("Filetype", Action::Noop),
            ];
            self.nav_popup = Some(NavPopup {
                pos: sort_rect.left_bottom(),
                entries,
            });
        }
        if filter.clicked() {
            let entries = vec![
                item_check("Show Files Not in Depot", true, Action::Noop),
                item("Hide Files Not in Depot", Action::Noop),
                item("Show Only Files Not in Depot", Action::Noop),
                separator(),
                item_check("Show Hidden Files", true, Action::Noop),
                item("Do Not Show Hidden Files", Action::Noop),
                separator(),
                item("Entire Computer", Action::Noop),
                item_check("Workspace Root", true, Action::Noop),
            ];
            self.nav_popup = Some(NavPopup {
                pos: filter_rect.left_bottom(),
                entries,
            });
        }
    }

    fn draw_workspace_combo(&mut self, ui: &mut egui::Ui, rect: Rect) {
        let painter = ui.painter();
        painter.rect_filled(rect, 0.0, BG_ALT);
        painter.rect_stroke(rect, 0.0, Stroke::new(1.0_f32, FIELD_BORDER));
        self.workspace_combo_rect = rect;
        let response = ui.interact(rect, Id::new("workspace-combo"), Sense::click());
        if response.hovered() {
            painter.rect_filled(rect, 0.0, HOVER);
        }
        icon_image("stream", 16.0).paint_at(
            ui,
            Rect::from_center_size(
                Pos2::new(rect.left() + 14.0, rect.center().y),
                Vec2::splat(16.0),
            ),
        );
        painter.text(
            Pos2::new(rect.left() + 26.0, rect.center().y),
            Align2::LEFT_CENTER,
            truncate_text(ctx(ui), &self.workspace_choice, 13.0, rect.width() - 60.0),
            FontId::proportional(13.0),
            TEXT_SOFT,
        );
        painter.add(egui::Shape::convex_polygon(
            vec![
                Pos2::new(rect.right() - 20.0, rect.center().y - 2.0),
                Pos2::new(rect.right() - 10.0, rect.center().y - 2.0),
                Pos2::new(rect.right() - 15.0, rect.center().y + 3.0),
            ],
            TEXT_DIM,
            Stroke::NONE,
        ));
        if response.clicked() {
            self.workspace_combo_open = !self.workspace_combo_open;
        }
    }

    fn draw_tree(&mut self, ui: &mut egui::Ui, rect: Rect) {
        let tree = match self.left_tab {
            LeftTab::Workspace => self.workspace_tree(),
            LeftTab::Depot => self.depot_tree(),
        };
        let mut rows: Vec<(usize, TreeNode)> = Vec::new();
        flatten_tree(&tree, 0, &self.expanded, &mut rows);
        let row_height = 23.0;
        let mut clicked = None;
        let mut toggled = None;
        let mut secondary = None;
        let mut open_external = None;
        let selected_id = self.selected_tree.as_ref().map(|selection| selection.id.clone());
        let expanded_set = self.expanded.clone();
        ui.allocate_new_ui(
            egui::UiBuilder::new()
                .max_rect(rect)
                .layout(Layout::top_down(Align::Min)),
            |ui| {
        ui.set_clip_rect(rect);
        egui::ScrollArea::vertical()
            .auto_shrink([false, false])
            .show(ui, |ui| {
                ui.set_width(rect.width());
                for (depth, node) in &rows {
                    let (row_rect, response) = ui.allocate_exact_size(
                        Vec2::new(rect.width(), row_height),
                        Sense::click(),
                    );
                    let response = response.interact(Sense::click());
                    let selected = selected_id.as_deref() == Some(node.id.as_str());
                    let painter = ui.painter();
                    if response.hovered() && !selected {
                        painter.rect_filled(row_rect, 0.0, HOVER);
                    }
                    if selected {
                        let fill = if response.has_focus() {
                            SELECTION
                        } else {
                            SELECTION_UNFOCUSED
                        };
                        painter.rect_filled(row_rect, 0.0, fill);
                    }
                    let indent = *depth as f32 * 20.0;
                    let base_x = row_rect.left() + 22.0 + indent;
                    let mut triangle_hit = None;
                    if !node.children.is_empty() {
                        let expanded = expanded_set.contains(&node.id);
                        let triangle_rect = Rect::from_center_size(
                            Pos2::new(base_x - 9.0, row_rect.center().y),
                            Vec2::splat(14.0),
                        );
                        triangle_hit = Some(triangle_rect);
                        let triangle = if expanded {
                            vec![
                                Pos2::new(triangle_rect.left() + 3.0, triangle_rect.center().y - 2.0),
                                Pos2::new(triangle_rect.right() - 3.0, triangle_rect.center().y - 2.0),
                                Pos2::new(triangle_rect.center().x, triangle_rect.center().y + 3.0),
                            ]
                        } else {
                            vec![
                                Pos2::new(triangle_rect.left() + 4.0, triangle_rect.center().y - 4.0),
                                Pos2::new(triangle_rect.left() + 4.0, triangle_rect.center().y + 4.0),
                                Pos2::new(triangle_rect.right() - 3.0, triangle_rect.center().y),
                            ]
                        };
                        painter.add(egui::Shape::convex_polygon(
                            triangle,
                            TEXT_DIM,
                            Stroke::NONE,
                        ));
                    }
                    let icon_center = Pos2::new(base_x + 8.0, row_rect.center().y);
                    icon_image(node.icon, 16.0).paint_at(
                        ui,
                        Rect::from_center_size(icon_center, Vec2::splat(16.0)),
                    );
                    paint_status_overlay(ui, icon_center, node.status, node.stale);
                    let name_color = if selected { TEXT } else { TEXT_SOFT };
                    let name_x = base_x + 20.0;
                    let suffix_width = if node.suffix.is_empty() {
                        0.0
                    } else {
                        text_width(ctx(ui), &node.suffix, 13.0) + 6.0
                    };
                    let name_avail =
                        (row_rect.right() - name_x - suffix_width - 8.0).max(40.0);
                    let name_text = truncate_text(ctx(ui), &node.name, 13.0, name_avail);
                    let name_drawn_width = text_width(ctx(ui), &name_text, 13.0);
                    painter.text(
                        Pos2::new(name_x, row_rect.center().y),
                        Align2::LEFT_CENTER,
                        &name_text,
                        FontId::proportional(13.0),
                        name_color,
                    );
                    if !node.suffix.is_empty() {
                        painter.text(
                            Pos2::new(name_x + name_drawn_width + 6.0, row_rect.center().y),
                            Align2::LEFT_CENTER,
                            &node.suffix,
                            FontId::proportional(13.0),
                            TEXT_MUTED,
                        );
                    }
                    if response.clicked() {
                        response.request_focus();
                        let triangle_clicked = triangle_hit
                            .zip(ui.input(|input| input.pointer.interact_pos()))
                            .map(|(rect, position)| rect.contains(position))
                            .unwrap_or(false);
                        if triangle_clicked {
                            toggled = Some(node.id.clone());
                        } else {
                            clicked = Some(node.clone());
                        }
                    }
                    if node.is_file && response.double_clicked() {
                        open_external = Some(node.clone());
                    }
                    if response.secondary_clicked() {
                        secondary = Some((node.clone(), row_rect));
                    }
                }
            });
            },
        );
        if let Some(id) = toggled {
            if !self.expanded.remove(&id) {
                self.expanded.insert(id);
            }
        }
        if let Some(node) = open_external {
            self.open_external(&node.workspace_path);
        }
        if let Some((node, row_rect)) = secondary {
            let pointer = ui.input(|input| input.pointer.interact_pos()).unwrap_or(row_rect.center());
            self.selected_tree = Some(tree_selection(&node));
            self.selected_row[MainTab::Files.index()] = None;
            self.context = Some(CtxMenu {
                pos: pointer,
                kind: if node.is_file {
                    CtxKind::TreeFile
                } else {
                    CtxKind::TreeFolder
                },
                target: if self.left_tab == LeftTab::Depot {
                    node.depot_path.clone()
                } else {
                    node.workspace_path.clone()
                },
                name: node.name.clone(),
                workspace_path: node.workspace_path.clone(),
                depot_path: node.depot_path.clone(),
                tracked: self.files.iter().any(|entry| {
                    entry.depot == node.depot_path
                        || (!node.is_file
                            && !node.depot_path.is_empty()
                            && entry
                                .depot
                                .starts_with(&format!("{}/", node.depot_path.trim_end_matches('/'))))
                }),
                paths: Vec::new(),
                change: None,
                submenu: Vec::new(),
            });
        }
        if let Some(node) = clicked {
            self.selected_tree = Some(tree_selection(&node));
            self.selected_row[MainTab::Files.index()] = None;
            self.address = if self.left_tab == LeftTab::Depot {
                node.depot_path.clone()
            } else {
                node.workspace_path.clone()
            };
            let split = self.address.rfind('/').map(|index| index + 1).unwrap_or(0);
            let folder = self.address[..split].to_string();
            if !folder.is_empty() {
                self.address = folder;
            }
        }
    }

    fn open_external(&mut self, path: &str) {
        if path.is_empty() || !std::path::Path::new(path).is_file() {
            self.status = format!("File is not available locally: {path}");
            return;
        }
        #[cfg(target_os = "windows")]
        let result = std::process::Command::new("cmd")
            .args(["/C", "start", "", path])
            .spawn();
        #[cfg(target_os = "macos")]
        let result = std::process::Command::new("open").arg(path).spawn();
        #[cfg(all(unix, not(target_os = "macos")))]
        let result = std::process::Command::new("xdg-open").arg(path).spawn();
        match result {
            Ok(_) => self.status = format!("Opened {path}"),
            Err(error) => self.status = format!("Could not open {path}: {error}"),
        }
    }

    fn workspace_tree(&self) -> TreeNode {
        if !self.demo_mode() {
            return build_live_tree(&self.files, &self.pending, &self.have, false, &self.cwd);
        }
        demo_workspace_tree()
    }

    fn depot_tree(&self) -> TreeNode {
        if !self.demo_mode() {
            return build_live_tree(&self.files, &self.pending, &self.have, true, &self.cwd);
        }
        demo_depot_tree()
    }

    // -----------------------------------------------------------------------
    // Right pane
    // -----------------------------------------------------------------------

    fn right_panel(&mut self, ctx: &egui::Context) {
        egui::CentralPanel::default()
            .frame(
                egui::Frame::none()
                    .fill(BG)
                    .inner_margin(egui::Margin::ZERO),
            )
            .show(ctx, |ui| {
                let rect = ui.max_rect();
                let strip_height = if self.show_tabs { 39.0 } else { 0.0 };
                let details_height = if self.show_details && self.active_tab != MainTab::StreamGraph {
                    let content_height = if self.active_tab == MainTab::Files {
                        242.0
                    } else {
                        175.0
                    };
                    if self.details_expanded[self.active_tab.index()] {
                        38.0 + content_height
                    } else {
                        38.0
                    }
                } else {
                    0.0
                };
                let strip_rect =
                    Rect::from_min_size(rect.min, Vec2::new(rect.width(), strip_height));
                if self.show_tabs {
                    self.draw_tab_strip(ui, strip_rect);
                }
                let details_rect = Rect::from_min_max(
                    Pos2::new(rect.left(), rect.bottom() - details_height),
                    rect.right_bottom(),
                );
                let content_rect = Rect::from_min_max(
                    Pos2::new(rect.left(), rect.top() + strip_height),
                    Pos2::new(rect.right(), rect.bottom() - details_height),
                );
                self.draw_active_view(ui, content_rect);
                if self.show_details && self.active_tab != MainTab::StreamGraph {
                    self.draw_details_strip(ui, details_rect);
                }
            });
    }

    fn draw_tab_strip(&mut self, ui: &mut egui::Ui, rect: Rect) {
        let painter = ui.painter();
        painter.rect_filled(rect, 0.0, BG);
        painter.line_segment(
            [
                Pos2::new(rect.left(), rect.bottom() - 0.5),
                Pos2::new(rect.right(), rect.bottom() - 0.5),
            ],
            Stroke::new(1.0_f32, HAIRLINE),
        );
        // The "+" stays reachable at all times. It is disabled (with a
        // tooltip) when every view is already open, matching the reference
        // menu that only lists views which are not currently open.
        let unopened: Vec<MainTab> = MainTab::ALL_TABS
            .iter()
            .copied()
            .filter(|tab| !self.open_tabs.contains(tab))
            .collect();
        let add_enabled = !unopened.is_empty();
        let add_rect = Rect::from_min_size(
            Pos2::new(rect.left(), rect.top() + 10.0),
            Vec2::new(24.0, 23.0),
        );
        let add_response = ui.interact(add_rect, Id::new("add-tab"), Sense::click());
        if add_enabled && add_response.hovered() {
            painter.rect_filled(add_rect, 2.0, HOVER);
        }
        painter.text(
            Pos2::new(add_rect.center().x - 2.0, add_rect.center().y),
            Align2::CENTER_CENTER,
            "+",
            FontId::proportional(14.0),
            if add_enabled { TEXT_SOFT } else { TEXT_DIM },
        );
        painter.add(egui::Shape::convex_polygon(
            vec![
                Pos2::new(add_rect.right() - 8.0, add_rect.center().y + 2.0),
                Pos2::new(add_rect.right() - 4.0, add_rect.center().y + 2.0),
                Pos2::new(add_rect.right() - 6.0, add_rect.center().y + 5.0),
            ],
            TEXT_DIM,
            Stroke::NONE,
        ));
        self.add_tab_rect = add_rect;
        if add_enabled {
            if add_response.clicked() {
                self.add_tab_open = !self.add_tab_open;
            }
            let _ = add_response.on_hover_text("Add a view");
        } else {
            self.add_tab_open = false;
            let _ = add_response.on_hover_text("All views are open");
        }
        let mut x = rect.left() + 26.0;
        let mut clicked_tab = None;
        let mut close_tab = None;
        let mut context_tab = None;
        let open_tabs = self.open_tabs.clone();
        for tab in open_tabs {
            let active = self.active_tab == tab;
            let tab_width = (tab.width() + if active { 28.0 } else { 0.0 })
                .max(26.0 + text_width(ctx(ui), tab.label(), 13.0));
            let tab_rect =
                Rect::from_min_size(Pos2::new(x, rect.top()), Vec2::new(tab_width, 39.0));
            let response = ui.interact(
                tab_rect,
                Id::new(("main-tab", tab.index())),
                Sense::click(),
            );
            if active {
                painter.rect_filled(tab_rect, 0.0, BG_RAISED);
                painter.rect_filled(
                    Rect::from_min_size(
                        Pos2::new(tab_rect.left(), tab_rect.bottom() - 2.0),
                        Vec2::new(tab_rect.width(), 2.0),
                    ),
                    0.0,
                    ACCENT,
                );
            }
            painter.line_segment(
                [
                    Pos2::new(tab_rect.right() - 0.5, tab_rect.top() + 6.0),
                    Pos2::new(tab_rect.right() - 0.5, tab_rect.bottom() - 6.0),
                ],
                Stroke::new(1.0_f32, HAIRLINE),
            );
            icon_image(tab.icon(), 16.0).paint_at(
                ui,
                Rect::from_center_size(
                    Pos2::new(tab_rect.left() + 18.0, tab_rect.center().y - 1.0),
                    Vec2::splat(16.0),
                ),
            );
            painter.text(
                Pos2::new(tab_rect.left() + 32.0, tab_rect.center().y - 1.0),
                Align2::LEFT_CENTER,
                tab.label(),
                FontId::proportional(13.0),
                if active { TEXT } else { TEXT_DIM },
            );
            if active {
                let close_rect = Rect::from_center_size(
                    Pos2::new(tab_rect.right() - 16.0, tab_rect.center().y - 1.0),
                    Vec2::splat(16.0),
                );
                painter.circle_filled(close_rect.center(), 7.0, DIVIDER);
                painter.text(
                    close_rect.center(),
                    Align2::CENTER_CENTER,
                    "×",
                    FontId::proportional(11.0),
                    TEXT_SOFT,
                );
                let close_response = ui.interact(
                    close_rect,
                    Id::new(("main-tab-close", tab.index())),
                    Sense::click(),
                );
                if close_response.clicked() {
                    close_tab = Some(tab);
                }
            }
            if response.clicked() {
                clicked_tab = Some(tab);
            }
            if response.secondary_clicked() {
                context_tab = Some((tab, tab_rect));
            }
            x += tab_width;
        }
        if rect.width() > 320.0 {
            let (icon, label) = if self.active_tab == MainTab::Streams {
                (
                    if self.stream_view_tree {
                        "view_tree"
                    } else {
                        "view_list"
                    },
                    if self.stream_view_tree { "Tree" } else { "List" },
                )
            } else if self.active_tab == MainTab::StreamGraph {
                ("streamgraph", "Picker")
            } else {
                ("view_list", "List")
            };
            let main_width = text_width(ctx(ui), label, 13.0) + 45.0;
            let total_width = main_width + 24.0;
            let control_rect = Rect::from_min_size(
                Pos2::new(rect.right() - total_width, rect.top() + 11.0),
                Vec2::new(total_width, 28.0),
            );
            let main_rect = Rect::from_min_max(
                control_rect.min,
                Pos2::new(control_rect.right() - 24.0, control_rect.bottom()),
            );
            let tear_rect = Rect::from_center_size(
                Pos2::new(
                    control_rect.right() - 12.0,
                    control_rect.center().y,
                ),
                Vec2::new(24.0, 23.0),
            );
            self.view_mode_rect = control_rect;
            painter.rect_filled(control_rect, 0.0, BG);
            painter.rect_stroke(control_rect, 0.0, Stroke::new(1.0_f32, FIELD_BORDER));
            painter.line_segment(
                [
                    Pos2::new(tear_rect.left() - 0.5, tear_rect.top() - 1.0),
                    Pos2::new(tear_rect.left() - 0.5, tear_rect.bottom() + 1.0),
                ],
                Stroke::new(1.0_f32, FIELD_BORDER),
            );
            let main_response =
                ui.interact(main_rect, Id::new("view-mode"), Sense::click());
            let tear_response =
                ui.interact(tear_rect, Id::new("view-tear"), Sense::click());
            if main_response.hovered() || tear_response.hovered() {
                painter.rect_filled(control_rect, 0.0, HOVER);
            }
            icon_image(icon, 16.0).paint_at(
                ui,
                Rect::from_center_size(
                    Pos2::new(main_rect.left() + 16.0, main_rect.center().y),
                    Vec2::splat(16.0),
                ),
            );
            painter.text(
                Pos2::new(main_rect.left() + 28.0, main_rect.center().y),
                Align2::LEFT_CENTER,
                label,
                FontId::proportional(13.0),
                TEXT_SOFT,
            );
            painter.add(egui::Shape::convex_polygon(
                vec![
                    Pos2::new(main_rect.right() - 18.0, main_rect.center().y - 2.0),
                    Pos2::new(main_rect.right() - 10.0, main_rect.center().y - 2.0),
                    Pos2::new(main_rect.right() - 14.0, main_rect.center().y + 3.0),
                ],
                TEXT_DIM,
                Stroke::NONE,
            ));
            icon_image("tearoff", 16.0).paint_at(
                ui,
                Rect::from_center_size(tear_rect.center(), Vec2::splat(16.0)),
            );
            let tooltip = match self.active_tab {
                MainTab::Files => "Show files in a list or as thumbnails",
                MainTab::Streams => "Show streams in list or tree",
                MainTab::StreamGraph => "Show stream graph with filter or query",
                _ => "Show items in a list",
            };
            let tear_tooltip = match self.active_tab {
                MainTab::Files => "Tear off this folder view",
                MainTab::History => "Tear off this revision history",
                MainTab::Streams => "Tear off this stream view",
                MainTab::StreamGraph => "Tear off this stream graph view",
                _ => "Tear off this view",
            };
            let main_response = main_response.on_hover_text(tooltip);
            tear_response.on_hover_text(tear_tooltip);
            if main_response.clicked() {
                self.view_mode_open = !self.view_mode_open;
            }
        }
        if let Some(tab) = clicked_tab {
            self.select_tab(tab);
        }
        if let Some(tab) = close_tab {
            self.handle_action(Action::CloseTab(tab));
        }
        if let Some((tab, tab_rect)) = context_tab {
            let pointer = ui
                .input(|input| input.pointer.interact_pos())
                .unwrap_or(tab_rect.center());
            self.context = Some(CtxMenu {
                pos: pointer,
                kind: CtxKind::Tab,
                target: tab.label().to_string(),
                name: tab.label().to_string(),
                workspace_path: String::new(),
                depot_path: String::new(),
                tracked: false,

                paths: Vec::new(),
                change: None,
                submenu: Vec::new(),
            });
        }
    }

    fn draw_active_view(&mut self, ui: &mut egui::Ui, rect: Rect) {
        let tab = self.active_tab;
        if tab == MainTab::StreamGraph {
            self.draw_stream_graph(ui, rect);
            return;
        }
        let mut top = rect.top();
        if tab == MainTab::History {
            let header = Rect::from_min_size(rect.min, Vec2::new(rect.width(), 26.0));
            let painter = ui.painter();
            painter.rect_filled(header, 0.0, BG);
            painter.rect_filled(
                Rect::from_min_size(header.min, Vec2::new(header.width(), 2.0)),
                0.0,
                HEADER_LINE_TOP,
            );
            let is_file = self.history_is_file();
            let path = if is_file {
                self.history_file_path().trim_end_matches('/').to_string()
            } else {
                self.address.trim_end_matches('/').to_string()
            };
            painter.text(
                Pos2::new(header.left() + 10.0, header.center().y),
                Align2::LEFT_CENTER,
                format!(
                    "History of {}: {}",
                    if is_file { "File" } else { "Folder" },
                    path
                ),
                FontId::proportional(13.0),
                TEXT_SOFT,
            );
            top += 26.0;
        }
        let filter_height = if matches!(
            tab,
            MainTab::Pending
                | MainTab::Workspaces
                | MainTab::Submitted
                | MainTab::Streams
        ) {
            150.0
        } else if matches!(tab, MainTab::Branches | MainTab::Labels | MainTab::Jobs) {
            161.0
        } else {
            0.0
        };
        let filter_rect =
            Rect::from_min_size(Pos2::new(rect.left(), top), Vec2::new(rect.width(), filter_height));
        if filter_height > 0.0 {
            self.draw_filter_bar(ui, tab, filter_rect);
        }
        let table_rect = Rect::from_min_max(
            Pos2::new(
                rect.left(),
                top + filter_height + if filter_height > 0.0 { 8.0 } else { 0.0 },
            ),
            rect.right_bottom(),
        );
        self.draw_table(ui, tab, table_rect);
    }

    fn draw_stream_graph(&mut self, ui: &mut egui::Ui, rect: Rect) {
        let painter = ui.painter().clone();
        let toolbar = Rect::from_min_size(rect.min, Vec2::new(rect.width(), 38.0));
        painter.rect_filled(toolbar, 0.0, BG);
        painter.line_segment(
            [
                Pos2::new(toolbar.left(), toolbar.bottom() - 0.5),
                Pos2::new(toolbar.right(), toolbar.bottom() - 0.5),
            ],
            Stroke::new(1.0_f32, HAIRLINE),
        );
        let start = (rect.right() - 887.0).max(rect.left());
        let y = toolbar.top() + 7.0;
        let label = |text: &str, xx: f32| {
            painter.text(
                Pos2::new(xx, toolbar.center().y - 1.0),
                Align2::LEFT_CENTER,
                text,
                FontId::proportional(13.0),
                TEXT_SOFT,
            );
        };
        label("Copy/Merge Hints:", start);
        self.draw_combo_box(
            ui,
            Rect::from_min_size(Pos2::new(start + 150.0, y), Vec2::new(127.0, 24.0)),
            "Files Only",
            Id::new("sg-hints"),
        );
        label("Label:", start + 320.0);
        self.draw_combo_box(
            ui,
            Rect::from_min_size(Pos2::new(start + 375.0, y), Vec2::new(100.0, 24.0)),
            "Name",
            Id::new("sg-label"),
        );
        label("Width:", start + 515.0);
        painter.text(
            Pos2::new(start + 566.0, toolbar.center().y - 1.0),
            Align2::LEFT_CENTER,
            "S",
            FontId::proportional(12.0),
            TEXT_DIM,
        );
        let slider = Rect::from_min_size(
            Pos2::new(start + 582.0, toolbar.center().y - 1.0),
            Vec2::new(62.0, 3.0),
        );
        painter.rect_filled(slider, 0.0, DIVIDER);
        painter.circle_filled(
            Pos2::new(slider.left() + 20.0, slider.center().y),
            4.0,
            TEXT_DIM,
        );
        painter.text(
            Pos2::new(slider.right() + 8.0, toolbar.center().y - 1.0),
            Align2::LEFT_CENTER,
            "L",
            FontId::proportional(12.0),
            TEXT_DIM,
        );
        icon_image("search", 16.0).paint_at(
            ui,
            Rect::from_center_size(
                Pos2::new(start + 698.0, toolbar.center().y),
                Vec2::splat(16.0),
            ),
        );
        let zoom = Rect::from_min_size(
            Pos2::new(start + 730.0, toolbar.center().y - 1.0),
            Vec2::new(52.0, 3.0),
        );
        painter.rect_filled(zoom, 0.0, DIVIDER);
        painter.circle_filled(
            Pos2::new(zoom.right() - 16.0, zoom.center().y),
            4.0,
            TEXT_DIM,
        );
        icon_image("settings", 16.0).paint_at(
            ui,
            Rect::from_center_size(
                Pos2::new(start + 836.0, toolbar.center().y),
                Vec2::splat(16.0),
            ),
        );

        let panel = Rect::from_min_max(
            Pos2::new(rect.left(), toolbar.bottom()),
            Pos2::new((rect.left() + 375.0).min(rect.right()), rect.bottom() - 24.0),
        );
        painter.rect_filled(panel, 0.0, BG);
        painter.line_segment(
            [
                Pos2::new(panel.right() - 0.5, panel.top()),
                Pos2::new(panel.right() - 0.5, panel.bottom()),
            ],
            Stroke::new(1.0_f32, HAIRLINE),
        );
        painter.text(
            Pos2::new(panel.left() + 10.0, panel.top() + 20.0),
            Align2::LEFT_CENTER,
            "Depot:",
            FontId::proportional(13.0),
            TEXT_DIM,
        );
        self.draw_combo_box(
            ui,
            Rect::from_min_size(Pos2::new(panel.left() + 48.0, panel.top() + 8.0), Vec2::new(160.0, 24.0)),
            "Project",
            Id::new("sg-depot"),
        );
        let depot_filter = Rect::from_min_size(Pos2::new(panel.left() + 212.0, panel.top() + 8.0), Vec2::new(22.0, 24.0));
        ui.interact(depot_filter, Id::new("sg-depot-filter"), Sense::click())
            .on_hover_text("Filter streams");
        icon_image("filter_funnel", 16.0).paint_at(
            ui,
            Rect::from_center_size(depot_filter.center(), Vec2::splat(16.0)),
        );
        painter.text(
            Pos2::new(panel.left() + 10.0, panel.top() + 55.0),
            Align2::LEFT_CENTER,
            "Mainline:",
            FontId::proportional(13.0),
            TEXT_DIM,
        );
        self.draw_combo_box(
            ui,
            Rect::from_min_size(Pos2::new(panel.left() + 10.0, panel.top() + 68.0), Vec2::new(panel.width() - 20.0, 24.0)),
            "",
            Id::new("sg-mainline"),
        );
        let stream_row = Rect::from_min_size(Pos2::new(panel.left() + 8.0, panel.top() + 98.0), Vec2::new(panel.width() - 16.0, 23.0));
        draw_disclosure(ui, Pos2::new(stream_row.left() + 12.0, stream_row.center().y), false, TEXT_DIM);
        let check_rect = Rect::from_center_size(Pos2::new(stream_row.left() + 36.0, stream_row.center().y), Vec2::splat(13.0));
        painter.rect_filled(check_rect, 0.0, BG_ALT);
        painter.rect_stroke(check_rect, 0.0, Stroke::new(1.0_f32, Color32::from_rgb(0x6A, 0x6B, 0x6D)));
        if self.stream_graph_checked {
            painter.text(
                check_rect.center(),
                Align2::CENTER_CENTER,
                "✓",
                FontId::proportional(11.0),
                TEXT_SOFT,
            );
        }
        let stream_response = ui.interact(stream_row, Id::new("sg-stream"), Sense::click());
        if stream_response.clicked() {
            self.stream_graph_checked = !self.stream_graph_checked;
        }
        icon_image("stream", 16.0).paint_at(
            ui,
            Rect::from_center_size(Pos2::new(stream_row.left() + 62.0, stream_row.center().y), Vec2::splat(16.0)),
        );
        painter.text(
            Pos2::new(stream_row.left() + 76.0, stream_row.center().y),
            Align2::LEFT_CENTER,
            "Project",
            FontId::proportional(13.0),
            TEXT_SOFT,
        );
        let apply = Rect::from_min_size(
            Pos2::new(panel.right() - 205.0, panel.bottom() - 36.0),
            Vec2::new(70.0, 24.0),
        );
        let apply_response = ui.interact(apply, Id::new("sg-apply"), Sense::click());
        paint_button(ui, apply, "Apply", true, apply_response.hovered());
        painter.text(
            Pos2::new(panel.left() + 2.0, rect.bottom() - 10.0),
            Align2::LEFT_CENTER,
            "//depot/main",
            FontId::proportional(13.0),
            TEXT_SOFT,
        );
        let canvas = Rect::from_min_max(
            Pos2::new(panel.right() + 1.0, toolbar.bottom()),
            rect.right_bottom(),
        );
        painter.rect_filled(canvas, 0.0, BG);
    }

    // -----------------------------------------------------------------------
    // Filter bars
    // -----------------------------------------------------------------------

    fn draw_filter_bar(&mut self, ui: &mut egui::Ui, tab: MainTab, rect: Rect) {
        let index = tab.index();
        let filter = self.filters[index].clone();
        let painter = ui.painter().clone();
        let header_y = rect.top() + 10.0;
        let header_height = 23.0;
        // disclosure triangle
        let triangle_rect = Rect::from_center_size(
            Pos2::new(rect.left() + 18.0, header_y + header_height / 2.0),
            Vec2::splat(17.0),
        );
        let triangle = if filter.expanded {
            vec![
                Pos2::new(triangle_rect.left() + 4.0, triangle_rect.center().y - 2.0),
                Pos2::new(triangle_rect.right() - 4.0, triangle_rect.center().y - 2.0),
                Pos2::new(triangle_rect.center().x, triangle_rect.center().y + 3.0),
            ]
        } else {
            vec![
                Pos2::new(triangle_rect.left() + 5.0, triangle_rect.center().y - 4.0),
                Pos2::new(triangle_rect.left() + 5.0, triangle_rect.center().y + 4.0),
                Pos2::new(triangle_rect.right() - 4.0, triangle_rect.center().y),
            ]
        };
        painter.add(egui::Shape::convex_polygon(
            triangle,
            TEXT_DIM,
            Stroke::NONE,
        ));
        let disclosure = ui.interact(
            triangle_rect,
            Id::new(("filter-disclosure", index)),
            Sense::click(),
        );
        if disclosure.clicked() {
            self.filters[index].expanded = !self.filters[index].expanded;
            self.mark_ui_dirty();
        }
        painter.text(
            Pos2::new(rect.left() + 33.0, header_y + header_height / 2.0),
            Align2::LEFT_CENTER,
            "Filter:",
            FontId::proportional(13.0),
            TEXT_DIM,
        );
        let summary = self.filter_summary(tab);
        let mut x = rect.left() + 76.0;
        for (text, color) in &summary {
            let width = text_width(ui.ctx(), text, 13.0);
            painter.text(
                Pos2::new(x, header_y + header_height / 2.0),
                Align2::LEFT_CENTER,
                text,
                FontId::proportional(13.0),
                *color,
            );
            x += width;
        }
        let count = self.filter_count(tab);
        let count_text = match count {
            Some(0) => "no matches".to_string(),
            Some(1) => "1 match".to_string(),
            Some(value) if value >= 100 => "100+ matches".to_string(),
            Some(value) => format!("{value} matches"),
            None => String::new(),
        };
        painter.text(
            Pos2::new(rect.right() - 120.0, header_y + header_height / 2.0),
            Align2::RIGHT_CENTER,
            count_text,
            FontId::proportional(13.0),
            TEXT_DIM,
        );
        let buttons = [
            ("filter_clear", "Clear filter"),
            ("filter_apply", "Apply saved filter"),
            ("filter_funnel", "Unloaded..."),
            ("filter_refresh", "Refresh filter"),
        ];
        let mut filter_action = None;
        for (slot, (icon, tooltip)) in buttons.iter().enumerate() {
            let button = Rect::from_min_size(
                Pos2::new(
                    rect.right() - 24.0 - (3 - slot) as f32 * 30.0,
                    header_y,
                ),
                Vec2::new(24.0, 23.0),
            );
            let enabled = slot != 2;
            let response = ui.interact(
                button,
                Id::new(("filter-button", index, slot)),
                if enabled { Sense::click() } else { Sense::hover() },
            );
            if response.hovered() && enabled {
                painter.rect_filled(button, 2.0, HOVER);
            }
            let tint = if enabled {
                Color32::WHITE
            } else {
                Color32::from_white_alpha(100)
            };
            icon_image(icon, 18.0)
                .tint(tint)
                .paint_at(ui, Rect::from_center_size(button.center(), Vec2::splat(18.0)));
            response.clone().on_hover_text(*tooltip);
            if response.clicked() && enabled {
                filter_action = Some(match slot {
                    0 => Action::ClearFilter,
                    1 => Action::Noop,
                    3 => Action::RefreshFilter,
                    _ => Action::Noop,
                });
            }
        }
        if let Some(action) = filter_action {
            self.handle_action(action);
        }
        if filter.expanded {
            let bottom = if matches!(
                tab,
                MainTab::Jobs | MainTab::Branches | MainTab::Labels
            ) {
                rect.top() + 161.0
            } else {
                rect.top() + 150.0
            };
            let area = Rect::from_min_max(
                Pos2::new(rect.left(), rect.top() + 35.0),
                Pos2::new(rect.right(), bottom),
            );
            if tab == MainTab::Jobs {
                self.draw_jobs_filter_fields(ui, area);
            } else {
                painter.rect_filled(area, 0.0, BG_FILTER);
                self.draw_condition_rows(ui, tab, index, area);
            }
        }
    }

    fn draw_jobs_filter_fields(&mut self, ui: &mut egui::Ui, area: Rect) {
        let label_color = TEXT_DIM;
        ui.painter().text(
            Pos2::new(area.left() + 20.0, area.top() + 10.0),
            Align2::LEFT_CENTER,
            "Keywords or search query:",
            FontId::proportional(13.0),
            label_color,
        );
        let keyword_rect = Rect::from_min_size(
            Pos2::new(area.left() + 20.0, area.top() + 22.0),
            Vec2::new((area.width() - 40.0).max(100.0), 25.0),
        );
        ui.painter().rect_filled(keyword_rect, 0.0, BG_PRESSED);
        ui.painter()
            .rect_stroke(keyword_rect, 0.0, Stroke::new(1.0_f32, FIELD_BORDER));
        ui.put(
            keyword_rect.shrink2(Vec2::new(6.0, 3.0)),
            egui::TextEdit::singleline(&mut self.jobs_keyword)
                .frame(false)
                .font(FontId::proportional(13.0))
                .margin(egui::Margin::ZERO)
                .text_color(TEXT),
        );
        ui.painter().text(
            Pos2::new(area.left() + 20.0, area.top() + 61.0),
            Align2::LEFT_CENTER,
            "Files match any of the following file paths:",
            FontId::proportional(13.0),
            label_color,
        );
        let paths_rect = Rect::from_min_size(
            Pos2::new(area.left() + 20.0, area.top() + 73.0),
            Vec2::new((area.width() - 110.0).max(100.0), 25.0),
        );
        ui.painter().rect_filled(paths_rect, 0.0, BG_PRESSED);
        ui.painter()
            .rect_stroke(paths_rect, 0.0, Stroke::new(1.0_f32, FIELD_BORDER));
        ui.put(
            paths_rect.shrink2(Vec2::new(6.0, 3.0)),
            egui::TextEdit::singleline(&mut self.jobs_paths)
                .frame(false)
                .font(FontId::proportional(13.0))
                .margin(egui::Margin::ZERO)
                .text_color(TEXT),
        );
        let minus = Rect::from_min_size(
            Pos2::new(area.right() - 63.0, area.top() + 73.0),
            Vec2::new(24.0, 25.0),
        );
        let plus = Rect::from_min_size(
            Pos2::new(area.right() - 33.0, area.top() + 73.0),
            Vec2::new(24.0, 25.0),
        );
        draw_square_button(ui, minus, "−", true, "Remove file path");
        draw_square_button(ui, plus, "+", true, "Add file path");
    }

    fn draw_condition_rows(
        &mut self,
        ui: &mut egui::Ui,
        tab: MainTab,
        index: usize,
        area: Rect,
    ) {
        let mut row_y = area.top() + 12.0;
        let rows = self.filters[index].rows.clone();
        let mut remove_row = None;
        let mut add_row = false;
        for (row_index, row) in rows.iter().enumerate() {
            let field_text = fields_for(tab)
                .get(row.field)
                .copied()
                .unwrap_or("");
            let field_width = (text_width(ui.ctx(), field_text, 13.0) + 34.0).max(59.0);
            let op_width = match tab {
                MainTab::Workspaces => 97.0,
                MainTab::Streams => 147.0,
                _ => 110.0,
            };
            let (remove_offset, add_offset) = if tab == MainTab::Pending {
                (77.0, 47.0)
            } else {
                (63.0, 33.0)
            };
            let field_rect = Rect::from_min_size(
                Pos2::new(area.left() + 20.0, row_y),
                Vec2::new(field_width, 25.0),
            );
            let op_rect = Rect::from_min_size(
                Pos2::new(field_rect.right() + 6.0, row_y),
                Vec2::new(op_width, 25.0),
            );
            let button_space = remove_offset + 7.0;
            let value_left = op_rect.right() + 6.0;
            let value_rect = Rect::from_min_size(
                Pos2::new(value_left, row_y),
                Vec2::new((area.right() - button_space - value_left).max(120.0), 25.0),
            );
            self.draw_combo_box(
                ui,
                field_rect,
                field_text,
                Id::new(("filter-field", index, row_index)),
            );
            let field_response = ui.interact(
                field_rect,
                Id::new(("filter-field-click", index, row_index)),
                Sense::click(),
            );
            if field_response.clicked() {
                let count = fields_for(tab).len().max(1);
                self.filters[index].rows[row_index].field =
                    (self.filters[index].rows[row_index].field + 1) % count;
                self.mark_ui_dirty();
                return;
            }
            field_response.on_hover_text("Click to change field");
            self.draw_combo_box(
                ui,
                op_rect,
                operators_for(tab)
                    .get(row.op)
                    .copied()
                    .unwrap_or(""),
                Id::new(("filter-op", index, row_index)),
            );
            let op_response = ui.interact(
                op_rect,
                Id::new(("filter-op-click", index, row_index)),
                Sense::click(),
            );
            if op_response.clicked() {
                let count = operators_for(tab).len().max(1);
                self.filters[index].rows[row_index].op =
                    (self.filters[index].rows[row_index].op + 1) % count;
                self.mark_ui_dirty();
                return;
            }
            op_response.on_hover_text("Click to change operator");
            let remove_rect = Rect::from_min_size(
                Pos2::new(area.right() - remove_offset, row_y),
                Vec2::new(24.0, 25.0),
            );
            let add_rect = Rect::from_min_size(
                Pos2::new(area.right() - add_offset, row_y),
                Vec2::new(24.0, 25.0),
            );
            let mut value = row.value.clone();
            ui.painter().rect_filled(value_rect, 0.0, FIELD_BG);
            ui.painter().rect_stroke(
                value_rect,
                0.0,
                Stroke::new(1.0_f32, FIELD_BORDER),
            );
            let placeholder = if tab == MainTab::Pending {
                match row.field {
                    0 => "Current User",
                    1 => "Current workspace",
                    _ => "",
                }
            } else if matches!(tab, MainTab::Branches | MainTab::Labels) && row.field == 0 {
                "Current User"
            } else {
                ""
            };
            let value_response = ui.put(
                value_rect.shrink2(Vec2::new(6.0, 3.0)),
                egui::TextEdit::singleline(&mut value)
                    .frame(false)
                    .font(FontId::proportional(13.0))
                    .margin(egui::Margin::ZERO)
                    .text_color(TEXT)
                    .hint_text(placeholder),
            );
            if value_response.changed() {
                self.filters[index].rows[row_index].value = value;
                self.mark_ui_dirty();
            }
            ui.painter().add(egui::Shape::convex_polygon(
                vec![
                    Pos2::new(value_rect.right() - 16.0, value_rect.center().y - 2.0),
                    Pos2::new(value_rect.right() - 8.0, value_rect.center().y - 2.0),
                    Pos2::new(value_rect.right() - 12.0, value_rect.center().y + 3.0),
                ],
                TEXT_DIM,
                Stroke::NONE,
            ));
            draw_square_button(ui, remove_rect, "−", true, "Remove condition");
            let remove_response = ui.interact(
                remove_rect,
                Id::new(("filter-remove", index, row_index)),
                Sense::click(),
            );
            if remove_response.clicked() && rows.len() > 1 {
                remove_row = Some(row_index);
            }
            draw_square_button(ui, add_rect, "+", true, "Add condition");
            let add_response = ui.interact(
                add_rect,
                Id::new(("filter-add", index, row_index)),
                Sense::click(),
            );
            if add_response.clicked() {
                add_row = true;
            }
            row_y += 33.0;
        }
        if let Some(row) = remove_row {
            self.filters[index].rows.remove(row);
            self.mark_ui_dirty();
        }
        if add_row {
            self.filters[index].rows.push(FilterRow {
                field: 0,
                op: 0,
                value: String::new(),
            });
            self.mark_ui_dirty();
        }
        let first_checkbox_y = area.top()
            + match tab {
                MainTab::Workspaces | MainTab::Branches | MainTab::Labels => 60.0,
                MainTab::Pending => 84.0,
                _ => 86.0,
            };
        match tab {
            MainTab::Pending => {
                let checked = self.filters[index].show_shelved;
                let rect = Rect::from_min_size(
                    Pos2::new(area.left() + 20.0, first_checkbox_y),
                    Vec2::new(360.0, 20.0),
                );
                if checkbox(ui, rect, checked, "Show only pending changelists with shelved files") {
                    self.handle_action(Action::ToggleShowShelved);
                }
                let second_y = first_checkbox_y + 23.0;
                self.draw_stream_checkbox(ui, tab, area.left() + 20.0, second_y);
            }
            MainTab::Workspaces => {
                let checked = self.filters[index].workspace_only;
                let rect = Rect::from_min_size(
                    Pos2::new(area.left() + 20.0, first_checkbox_y),
                    Vec2::new(420.0, 20.0),
                );
                if checkbox(
                    ui,
                    rect,
                    checked,
                    "Show only workspaces available for use on this computer",
                ) {
                    self.handle_action(Action::ToggleWorkspaceOnly);
                }
                let checked = self.filters[index].match_case;
                let rect = Rect::from_min_size(
                    Pos2::new(area.left() + 20.0, first_checkbox_y + 26.0),
                    Vec2::new(300.0, 20.0),
                );
                if checkbox(ui, rect, checked, "Match case when filtering by name") {
                    self.handle_action(Action::ToggleMatchCase);
                }
            }
            MainTab::Branches | MainTab::Labels => {
                let checked = self.filters[index].match_case;
                let rect = Rect::from_min_size(
                    Pos2::new(area.left() + 20.0, first_checkbox_y),
                    Vec2::new(300.0, 20.0),
                );
                if checkbox(ui, rect, checked, "Match case when filtering by name") {
                    self.handle_action(Action::ToggleMatchCase);
                }
            }
            MainTab::Submitted => {
                self.draw_stream_checkbox(ui, tab, area.left() + 20.0, first_checkbox_y);
            }
            MainTab::Streams => {
                let checked = self.filters[index].show_deleted;
                let rect = Rect::from_min_size(
                    Pos2::new(area.left() + 20.0, first_checkbox_y),
                    Vec2::new(240.0, 20.0),
                );
                if checkbox(ui, rect, checked, "Show deleted streams") {
                    self.handle_action(Action::ToggleShowDeletedStreams);
                }
            }
            _ => {}
        }
    }

    fn draw_stream_checkbox(&mut self, ui: &mut egui::Ui, tab: MainTab, x: f32, y: f32) {
        let index = tab.index();
        let checked = self.filters[index].show_stream_check;
        let box_rect = Rect::from_min_size(Pos2::new(x, y), Vec2::new(260.0, 20.0));
        if checkbox(ui, box_rect, checked, "Show only changelists that") {
            self.handle_action(Action::ToggleShowStreamCheck);
        }
        let combo_rect = Rect::from_min_size(Pos2::new(x + 168.0, y), Vec2::new(96.0, 20.0));
        let contains = self.filters[index].stream_contains;
        self.draw_combo_box(
            ui,
            combo_rect,
            if contains { "contain" } else { "do not contain" },
            Id::new(("stream-op", index)),
        );
        ui.painter().text(
            Pos2::new(combo_rect.right() + 6.0, y + 10.0),
            Align2::LEFT_CENTER,
            "a stream",
            FontId::proportional(13.0),
            TEXT_SOFT,
        );
        let response = ui.interact(combo_rect, Id::new(("stream-op-click", index)), Sense::click());
        if response.clicked() {
            self.filters[index].stream_contains = !contains;
            self.mark_ui_dirty();
        }
    }

    fn draw_combo_box(
        &mut self,
        ui: &mut egui::Ui,
        rect: Rect,
        text: &str,
        id: Id,
    ) {
        let painter = ui.painter();
        painter.rect_filled(rect, 0.0, BG_ALT);
        painter.rect_stroke(rect, 0.0, Stroke::new(1.0_f32, FIELD_BORDER));
        let response = ui.interact(rect, id, Sense::click());
        if response.hovered() {
            painter.rect_filled(rect, 0.0, HOVER);
        }
        painter.text(
            Pos2::new(rect.left() + 7.0, rect.center().y),
            Align2::LEFT_CENTER,
            truncate_text(ui.ctx(), text, 13.0, rect.width() - 24.0),
            FontId::proportional(13.0),
            TEXT_SOFT,
        );
        painter.add(egui::Shape::convex_polygon(
            vec![
                Pos2::new(rect.right() - 15.0, rect.center().y - 2.0),
                Pos2::new(rect.right() - 7.0, rect.center().y - 2.0),
                Pos2::new(rect.right() - 11.0, rect.center().y + 3.0),
            ],
            TEXT_DIM,
            Stroke::NONE,
        ));
    }

    fn filter_summary(&self, tab: MainTab) -> Vec<(String, Color32)> {
        if tab == MainTab::Jobs {
            return vec![("none applied".to_string(), TEXT_MUTED)];
        }
        let filter = &self.filters[tab.index()];
        let mut parts: Vec<(String, Color32)> = Vec::new();
        for (index, row) in filter.rows.iter().enumerate() {
            if index > 0 {
                parts.push((" and ".to_string(), TEXT_MUTED));
            }
            let field = fields_for(tab).get(row.field).copied().unwrap_or("");
            let op = operators_for(tab).get(row.op).copied().unwrap_or("");
            parts.push((format!("{field} {op} "), TEXT_MUTED));
            let value = if !row.value.is_empty() {
                row.value.clone()
            } else if tab == MainTab::Pending {
                match row.field {
                    0 => self.demo_user().to_string(),
                    1 => self.demo_workspace().to_string(),
                    _ => String::new(),
                }
            } else if matches!(tab, MainTab::Branches | MainTab::Labels) {
                self.demo_user().to_string()
            } else {
                String::new()
            };
            parts.push((format!("\"{value}\""), TEXT));
        }
        parts
    }

    fn filter_count(&self, tab: MainTab) -> Option<usize> {
        let index = tab.index();
        let filter = &self.filters[index];
        if filter.rows.iter().all(|row| row.value.is_empty()) {
            return match tab {
                MainTab::Pending => Some(
                    self.pending
                        .iter()
                        .map(|entry| entry.change)
                        .collect::<BTreeSet<_>>()
                        .len(),
                ),
                MainTab::Workspaces => Some(self.workspaces.len()),
                MainTab::Submitted => Some(self.changes.len()),
                MainTab::Streams => Some(self.streams.len()),
                MainTab::Branches | MainTab::Labels | MainTab::Jobs => Some(0),
                _ => None,
            };
        }
        let needle = filter.rows[0].value.to_lowercase();
        match tab {
            MainTab::Workspaces => Some(
                self.workspaces
                    .iter()
                    .filter(|workspace| workspace.name.to_lowercase().contains(&needle))
                    .count(),
            ),
            MainTab::Streams => Some(
                self.streams
                    .iter()
                    .filter(|stream| stream.name.to_lowercase().contains(&needle))
                    .count(),
            ),
            MainTab::Submitted => Some(self.changes.len()),
            MainTab::Pending => Some(
                self.pending
                    .iter()
                    .map(|entry| entry.change)
                    .collect::<BTreeSet<_>>()
                    .len(),
            ),
            MainTab::Branches | MainTab::Labels | MainTab::Jobs => Some(0),
            _ => None,
        }
    }

    // -----------------------------------------------------------------------
    // Tables
    // -----------------------------------------------------------------------

    fn draw_table(&mut self, ui: &mut egui::Ui, tab: MainTab, rect: Rect) {
        let columns = self.columns_for(tab);
        let visible = self.visible_columns(tab, &columns);
        let widths = self.column_widths(tab, &visible, rect.width());
        let header_height = 23.0;
        let header_rect =
            Rect::from_min_size(rect.min, Vec2::new(rect.width(), header_height));
        self.draw_table_header(ui, tab, &visible, header_rect, &widths);
        let body_rect = Rect::from_min_max(
            Pos2::new(rect.left(), rect.top() + header_height),
            rect.right_bottom(),
        );
        let file_history = tab == MainTab::History && self.history_is_file();
        let rows = self.visible_rows(tab);
        let row_height = if file_history { 21.0 } else { tab.row_height() };
        self.prune_selection(tab, rows.len());
        let table_focus_id = Id::new(("fc-table-body", tab.index()));
        let table_focused =
            !self.modal_open() && ui.memory(|memory| memory.has_focus(table_focus_id));
        let mut scroll_to = None;
        if table_focused {
            let page = ((body_rect.height() / row_height).floor() as usize).max(1);
            scroll_to = self.handle_table_keyboard(ui.ctx(), tab, &rows, page);
        }
        let selected_row = self.selected_row[tab.index()];
        let selected_set = self.selected_rows[tab.index()].clone();
        let mut clicked = None;
        let mut clicked_additive = false;
        let mut clicked_shift = false;
        let mut opened = None;
        let mut secondary = None;
        let mut toggled = None;
        let child = ui.allocate_new_ui(
            egui::UiBuilder::new().max_rect(body_rect).layout(Layout::top_down(Align::Min)),
            |ui| {
                ui.set_clip_rect(body_rect);
                ui.set_width(body_rect.width());
                // Register a stable id for the table body so row-click focus
                // survives egui's per-frame focus validation.
                let _ = ui.interact(body_rect, table_focus_id, Sense::hover());
                egui::ScrollArea::vertical()
                    .auto_shrink([false, false])
                    .show(ui, |ui| {
                        ui.set_width(body_rect.width());
                        for (index, row) in rows.iter().enumerate() {
                            let (row_rect, response) = ui.allocate_exact_size(
                                Vec2::new(body_rect.width(), row_height),
                                Sense::click(),
                            );
                            let response = response.interact(Sense::click());
                            if scroll_to == Some(index) {
                                response.scroll_to_me(Some(Align::Center));
                            }
                            if row.toggle == RowToggle::HistoryRoot {
                                ui.painter().rect_filled(row_rect, 0.0, BG_ALT);
                            }
                            let selected = (selected_set.contains(&index)
                                || (selected_set.is_empty() && selected_row == Some(index)))
                                && !(row.span_all && row.toggle == RowToggle::HistoryRoot);
                            if selected {
                                let fill = if table_focused || response.has_focus() {
                                    SELECTION
                                } else {
                                    SELECTION_UNFOCUSED
                                };
                                ui.painter().rect_filled(row_rect, 0.0, fill);
                            } else if response.hovered() {
                                ui.painter().rect_filled(row_rect, 0.0, HOVER);
                            }
                            if row.span_all {
                                let mut text_x =
                                    row_rect.left() + 8.0 + row.depth as f32 * 20.0;
                                if row.expandable {
                                    draw_disclosure(
                                        ui,
                                        Pos2::new(text_x + 3.0, row_rect.center().y),
                                        row.expanded,
                                        TEXT_DIM,
                                    );
                                    text_x += 16.0;
                                }
                                if let Some(icon) = row.icon {
                                    let center = Pos2::new(text_x + 8.0, row_rect.center().y);
                                    icon_image(icon, 16.0).paint_at(
                                        ui,
                                        Rect::from_center_size(center, Vec2::splat(16.0)),
                                    );
                                    paint_status_overlay(ui, center, row.status, row.stale);
                                    text_x += 22.0;
                                }
                                if let Some(cell) = row.cells.first() {
                                    ui.painter().with_clip_rect(row_rect).text(
                                        Pos2::new(text_x, row_rect.center().y),
                                        Align2::LEFT_CENTER,
                                        truncate_text(
                                            ui.ctx(),
                                            &cell.text,
                                            13.0,
                                            (row_rect.right() - text_x - 8.0).max(10.0),
                                        ),
                                        FontId::proportional(13.0),
                                        if selected { TEXT } else { cell.color },
                                    );
                                }
                            } else {
                                let mut x = row_rect.left();
                                for (visible_index, (column_index, _column)) in
                                    visible.iter().enumerate()
                                {
                                    let column_index = *column_index;
                                    let cell_rect = Rect::from_min_size(
                                        Pos2::new(x, row_rect.top()),
                                        Vec2::new(widths[visible_index], row_height),
                                    );
                                    if let Some(cell) = row.cells.get(column_index) {
                                        let indent = if visible_index == 0 {
                                            row.depth as f32 * 20.0
                                        } else {
                                            0.0
                                        };
                                        let mut text_x = cell_rect.left() + 8.0 + indent;
                                        if visible_index == 0 {
                                            if row.expandable {
                                                draw_disclosure(
                                                    ui,
                                                    Pos2::new(
                                                        cell_rect.left() + 9.0 + indent,
                                                        cell_rect.center().y,
                                                    ),
                                                    row.expanded,
                                                    TEXT_DIM,
                                                );
                                                text_x += 14.0;
                                            }
                                            if let Some(icon) = row.icon {
                                                let center = Pos2::new(
                                                    text_x + 8.0,
                                                    cell_rect.center().y,
                                                );
                                                icon_image(icon, 16.0).paint_at(
                                                    ui,
                                                    Rect::from_center_size(center, Vec2::splat(16.0)),
                                                );
                                                paint_status_overlay(ui, center, row.status, row.stale);
                                                text_x += 20.0;
                                            }
                                        }
                                        ui.painter().with_clip_rect(cell_rect).text(
                                            Pos2::new(text_x, cell_rect.center().y),
                                            Align2::LEFT_CENTER,
                                            truncate_text(
                                                ui.ctx(),
                                                &cell.text,
                                                13.0,
                                                (cell_rect.width()
                                                    - (text_x - cell_rect.left())
                                                    - 4.0)
                                                    .max(10.0),
                                            ),
                                            FontId::proportional(13.0),
                                            if selected { TEXT } else { cell.color },
                                        );
                                    }
                                    x += widths[visible_index];
                                }
                            }
                            let pointer = response.interact_pointer_pos();
                            let near_triangle = pointer
                                .map(|point| {
                                    point.x
                                        < row_rect.left() + 26.0 + row.depth as f32 * 20.0
                                })
                                .unwrap_or(false);
                            if row.expandable
                                && ((response.clicked() && near_triangle)
                                    || response.double_clicked())
                            {
                                toggled = Some(row.toggle);
                            } else if response.double_clicked() {
                                ui.memory_mut(|memory| memory.request_focus(table_focus_id));
                                clicked = Some(index);
                                opened = Some(index);
                            } else if response.clicked() {
                                ui.memory_mut(|memory| memory.request_focus(table_focus_id));
                                clicked = Some(index);
                                let (ctrl, shift) = ui.input(|input| {
                                    (
                                        input.modifiers.command || input.modifiers.ctrl,
                                        input.modifiers.shift,
                                    )
                                });
                                clicked_additive = ctrl;
                                clicked_shift = shift;
                            }
                            if response.secondary_clicked() {
                                secondary = Some((index, row_rect));
                            }
                        }
                        ui.allocate_space(Vec2::new(body_rect.width(), 0.0));
                    });
            },
        );
        let _ = child.response;
        if let Some(toggle) = toggled {
            match toggle {
                RowToggle::Change(change) => {
                    if !self.expanded_changes.remove(&change) {
                        self.expanded_changes.insert(change);
                    }
                }
                RowToggle::HistoryRoot => {
                    self.history_root_expanded = !self.history_root_expanded;
                }
                RowToggle::None => {}
            }
        }
        if let Some(index) = clicked {
            if let Some(row) = rows.get(index) {
                self.on_row_selected(tab, index, row);
            }
            if clicked_shift {
                self.extend_selection_to(tab, index);
            } else if clicked_additive {
                self.toggle_row(tab, index);
            } else {
                self.select_single(tab, index);
            }
        }
        if let Some(index) = opened {
            self.open_table_row(index, &rows);
        }
        if let Some((index, row_rect)) = secondary {
            let row = rows.get(index).cloned();
            if let Some(row) = &row {
                self.on_row_selected(tab, index, row);
            }
            let pointer = ui
                .input(|input| input.pointer.interact_pos())
                .unwrap_or(row_rect.center());
            let name = if tab == MainTab::Workspaces {
                row.as_ref()
                    .and_then(|row| row.path.clone())
                    .unwrap_or_default()
            } else {
                row.as_ref()
                    .and_then(|row| row.cells.first())
                    .map(|cell| cell.text.clone())
                    .unwrap_or_default()
            };
            let in_revision = tab == MainTab::History
                && row.as_ref().map(|row| !row.span_all).unwrap_or(false)
                && pointer.x < row_rect.left() + widths[0];
            let kind = if in_revision {
                CtxKind::RevisionCell
            } else {
                match tab {
                    MainTab::Files => CtxKind::FileRow,
                    MainTab::Pending => {
                        if row
                            .as_ref()
                            .map(|row| row.span_all && row.path.is_some())
                            .unwrap_or(false)
                        {
                            CtxKind::PendingFile
                        } else {
                            CtxKind::PendingRow
                        }
                    }
                    MainTab::Streams => CtxKind::StreamRow,
                    MainTab::Workspaces => CtxKind::WorkspaceRow,
                    _ => CtxKind::TableHeader,
                }
            };
            if !self.selected_rows[tab.index()].contains(&index) {
                self.select_single(tab, index);
            }
            ui.memory_mut(|memory| memory.request_focus(table_focus_id));
            let mut paths: Vec<String> = self.selected_rows[tab.index()]
                .iter()
                .filter_map(|selected| rows.get(*selected))
                .filter_map(|selected| selected.path.clone())
                .collect();
            if paths.is_empty() {
                if let Some(path) = row.as_ref().and_then(|row| row.path.clone()) {
                    paths.push(path);
                }
            }
            if matches!(kind, CtxKind::PendingRow) {
                if let Some(change) = row.as_ref().and_then(|row| row.change) {
                    paths = self
                        .pending
                        .iter()
                        .filter(|file| file.change == change)
                        .map(|file| file.depot.clone())
                        .collect();
                }
            }
            self.context = Some(CtxMenu {
                pos: pointer,
                kind,
                target: name.clone(),
                name,
                workspace_path: row
                    .as_ref()
                    .and_then(|row| row.path.clone())
                    .unwrap_or_default(),
                depot_path: row
                    .as_ref()
                    .and_then(|row| row.path.clone())
                    .unwrap_or_default(),
                tracked: tab == MainTab::Files || tab == MainTab::Pending,
                paths,
                change: row.as_ref().and_then(|row| row.change),
                submenu: Vec::new(),
            });
        }
    }

    fn column_schema(&self, tab: MainTab, history_file: bool) -> Vec<Column> {
        if tab == MainTab::History && history_file {
            history_file_columns()
        } else {
            tab.columns()
        }
    }

    fn columns_for(&self, tab: MainTab) -> Vec<Column> {
        self.column_schema(tab, tab == MainTab::History && self.history_is_file())
    }

    fn column_state_for(&self, tab: MainTab, history_file: bool) -> &[ColumnState] {
        if tab == MainTab::History && history_file {
            &self.history_file_state
        } else {
            &self.column_state[tab.index()]
        }
    }

    fn column_state_for_mut(
        &mut self,
        tab: MainTab,
        history_file: bool,
    ) -> &mut Vec<ColumnState> {
        if tab == MainTab::History && history_file {
            &mut self.history_file_state
        } else {
            &mut self.column_state[tab.index()]
        }
    }

    /// Schema positions of the visible columns, in saved display order. The
    /// position is the index into `row.cells`; the returned `Column` supplies
    /// the title/width metadata.
    fn visible_columns_for(
        &self,
        tab: MainTab,
        columns: &[Column],
        history_file: bool,
    ) -> Vec<(usize, Column)> {
        self.column_state_for(tab, history_file)
            .iter()
            .filter(|entry| entry.visible)
            .filter_map(|entry| {
                columns
                    .iter()
                    .position(|column| entry.id == column.id)
                    .map(|position| (position, columns[position]))
            })
            .collect()
    }

    fn visible_columns(&self, tab: MainTab, columns: &[Column]) -> Vec<(usize, Column)> {
        self.visible_columns_for(
            tab,
            columns,
            tab == MainTab::History && self.history_is_file(),
        )
    }

    fn column_widths(
        &self,
        tab: MainTab,
        visible: &[(usize, Column)],
        available: f32,
    ) -> Vec<f32> {
        let history_file = tab == MainTab::History && self.history_is_file();
        let state = self.column_state_for(tab, history_file);
        let mut widths = Vec::with_capacity(visible.len());
        let mut used = 0.0;
        for (_, column) in visible {
            let stored = state
                .iter()
                .find(|entry| entry.id == column.id)
                .map(|entry| entry.width)
                .unwrap_or(column.width);
            let width = if column.flexible { 0.0 } else { stored };
            used += width;
            widths.push(width);
        }
        if let Some(last) = visible.iter().rposition(|(_, column)| column.flexible) {
            widths[last] = (available - used).max(80.0);
        }
        widths
    }

    fn sort_state(&self, tab: MainTab) -> (usize, bool) {
        if tab == MainTab::History && self.history_is_file() {
            (self.history_file_sort_col, self.history_file_sort_asc)
        } else {
            (self.sort_col[tab.index()], self.sort_asc[tab.index()])
        }
    }

    fn set_sort_state(&mut self, tab: MainTab, column: usize, ascending: bool) {
        if tab == MainTab::History && self.history_is_file() {
            self.history_file_sort_col = column;
            self.history_file_sort_asc = ascending;
        } else {
            self.sort_col[tab.index()] = column;
            self.sort_asc[tab.index()] = ascending;
        }
    }

    fn draw_table_header(
        &mut self,
        ui: &mut egui::Ui,
        tab: MainTab,
        visible: &[(usize, Column)],
        rect: Rect,
        widths: &[f32],
    ) {
        let file_history = tab == MainTab::History && self.history_is_file();
        let painter = ui.painter();
        paint_table_header(painter, rect);
        let mut x = rect.left();
        for (visible_index, (column_index, column)) in visible.iter().enumerate() {
            let column_index = *column_index;
            let column = *column;
            let cell_rect =
                Rect::from_min_size(Pos2::new(x, rect.top()), Vec2::new(widths[visible_index], rect.height()));
            let response = ui.interact(
                cell_rect,
                Id::new(("table-header", tab.index(), file_history, column.id)),
                Sense::click(),
            );
            if response.clicked() {
                let (sorted_column, ascending) = self.sort_state(tab);
                if sorted_column == column_index {
                    self.set_sort_state(tab, column_index, !ascending);
                } else {
                    self.set_sort_state(tab, column_index, true);
                }
                self.mark_ui_dirty();
            }
            if response.secondary_clicked() {
                let pointer = ui
                    .input(|input| input.pointer.interact_pos())
                    .unwrap_or(cell_rect.center());
                self.column_chooser = Some(ColumnChooser {
                    tab,
                    history_file: file_history,
                    pos: pointer,
                });
            }
            let (sort_column, sort_ascending) = self.sort_state(tab);
            let sort = sort_column == column_index;
            let label_width = cell_rect.width() - if sort { 26.0 } else { 12.0 };
            ui.painter().with_clip_rect(cell_rect).text(
                Pos2::new(cell_rect.left() + 8.0, cell_rect.center().y),
                Align2::LEFT_CENTER,
                truncate_text(ui.ctx(), column.title, 12.0, label_width),
                FontId::new(12.0, bold_family()),
                HEADER_TEXT,
            );
            if sort {
                let center = Pos2::new(cell_rect.right() - 12.0, cell_rect.center().y);
                let triangle = if sort_ascending {
                    vec![
                        Pos2::new(center.x - 4.0, center.y + 2.0),
                        Pos2::new(center.x + 4.0, center.y + 2.0),
                        Pos2::new(center.x, center.y - 3.0),
                    ]
                } else {
                    vec![
                        Pos2::new(center.x - 4.0, center.y - 2.0),
                        Pos2::new(center.x + 4.0, center.y - 2.0),
                        Pos2::new(center.x, center.y + 3.0),
                    ]
                };
                ui.painter().add(egui::Shape::convex_polygon(
                    triangle,
                    HEADER_TEXT,
                    Stroke::NONE,
                ));
            }
            if visible_index + 1 < widths.len() {
                ui.painter().line_segment(
                    [
                        Pos2::new(cell_rect.right() - 0.5, cell_rect.top() + 3.0),
                        Pos2::new(cell_rect.right() - 0.5, cell_rect.bottom() - 3.0),
                    ],
                    Stroke::new(1.0_f32, HEADER_LINE_BOTTOM),
                );
                let divider_rect = Rect::from_min_max(
                    Pos2::new(cell_rect.right() - 3.0, cell_rect.top()),
                    Pos2::new(cell_rect.right() + 3.0, cell_rect.bottom()),
                );
                let divider_response = ui.interact(
                    divider_rect,
                    Id::new(("col-resize", tab.index(), file_history, column.id)),
                    Sense::drag(),
                );
                if divider_response.dragged() {
                    let delta = ui.input(|input| input.pointer.delta().x);
                    if delta != 0.0 {
                        if let Some(entry) = self
                            .column_state_for_mut(tab, file_history)
                            .iter_mut()
                            .find(|entry| entry.id == column.id)
                        {
                            entry.width = (entry.width + delta).max(50.0);
                        }
                        self.mark_ui_dirty();
                    }
                    ui.ctx().set_cursor_icon(CursorIcon::ResizeHorizontal);
                }
                if divider_response.double_clicked() {
                    let target = text_width(ui.ctx(), column.title, 13.0) + 28.0;
                    if let Some(entry) = self
                        .column_state_for_mut(tab, file_history)
                        .iter_mut()
                        .find(|entry| entry.id == column.id)
                    {
                        entry.width = target.max(60.0);
                    }
                    self.mark_ui_dirty();
                }
            }
            x += widths[visible_index];
        }
    }

    fn sorted_rows(&self, tab: MainTab) -> Vec<TableRow> {
        let mut rows = self.table_rows(tab);
        if rows.iter().any(|row| row.expandable) {
            return rows;
        }
        let columns = self.columns_for(tab);
        let (sort_column, sort_ascending) = self.sort_state(tab);
        let column = sort_column.min(columns.len().saturating_sub(1));
        if rows.iter().all(|row| row.cells.len() > column) {
            let numeric = rows
                .iter()
                .all(|row| row.cells[column].text.parse::<u64>().is_ok());
            if numeric {
                rows.sort_by(|left, right| {
                    let a = left.cells[column].text.parse::<u64>().unwrap_or(0);
                    let b = right.cells[column].text.parse::<u64>().unwrap_or(0);
                    a.cmp(&b)
                });
            } else {
                rows.sort_by(|left, right| {
                    left.cells[column]
                        .text
                        .to_lowercase()
                        .cmp(&right.cells[column].text.to_lowercase())
                });
            }
            if !sort_ascending {
                rows.reverse();
            }
        }
        rows
    }

    fn table_rows(&self, tab: MainTab) -> Vec<TableRow> {
        let rows = self.table_rows_unfiltered(tab);
        self.apply_filters(tab, rows)
    }

    fn table_rows_unfiltered(&self, tab: MainTab) -> Vec<TableRow> {
        if tab == MainTab::Pending {
            return self.pending_rows();
        }
        if self.demo_mode() {
            return match tab {
                MainTab::Files => self.demo_files(),
                MainTab::Pending => Vec::new(),
                MainTab::History => {
                    if self
                        .selected_tree
                        .as_ref()
                        .map(|selection| selection.name == "cache")
                        .unwrap_or(false)
                    {
                        empty_items_row(self.columns_for(MainTab::History).len())
                    } else {
                        self.demo_changes(true)
                    }
                }
                MainTab::Workspaces => self.demo_workspaces(),
                MainTab::Submitted => self.demo_changes(false),
                MainTab::Streams => self.demo_streams(),
                MainTab::Branches | MainTab::Labels | MainTab::Jobs => {
                    empty_items_row(tab.columns().len())
                }
                MainTab::StreamGraph => Vec::new(),
            };
        }
        match tab {
            MainTab::Files => {
                let columns = self.columns_for(tab);
                self.files
                    .iter()
                    .map(|entry| {
                        let name = entry
                            .depot
                            .rsplit('/')
                            .next()
                            .unwrap_or(&entry.depot)
                            .to_string();
                        let (status, stale) = self.file_status(entry);
                        let have = self
                            .have
                            .get(&entry.depot)
                            .map(|rev| format!("#{rev}"))
                            .unwrap_or_default();
                        // TODO(P0-14): local path, file date/size, checked-out
                        // and locked-by data are not in the `files`/`have`
                        // replies, so those columns stay empty rather than
                        // guessing from the client spec.
                        let pending_action = self
                            .pending
                            .iter()
                            .find(|opened| opened.depot == entry.depot)
                            .map(|opened| opened.action.clone())
                            .unwrap_or_default();
                        let latest_changelist = if entry.change > 0 {
                            entry.change.to_string()
                        } else {
                            String::new()
                        };
                        TableRow::new(
                            cells_for(
                                &columns,
                                &[
                                    ("file", cell(name.clone())),
                                    (
                                        "revision",
                                        cell(format!("#{}/{}", entry.rev, entry.rev)),
                                    ),
                                    ("ext", cell(extension(&name).to_uppercase())),
                                    ("filetype", cell(&entry.kind)),
                                    ("depot_location", cell(&entry.depot)),
                                    ("have_revision", cell(have)),
                                    (
                                        "revision_status",
                                        cell(file_status_label(status)),
                                    ),
                                    ("pending_action", cell(pending_action)),
                                    ("latest_changelist", cell(latest_changelist)),
                                ],
                            ),
                            Some(file_icon(&name)),
                        )
                        .with_status(status, stale)
                        .with_path(entry.depot.clone())
                    })
                    .collect()
            }
            MainTab::Pending => Vec::new(),
            MainTab::History | MainTab::Submitted => {
                let columns = self.columns_for(tab);
                self.changes
                    .iter()
                    .map(|change| {
                        TableRow::new(
                            cells_for(
                                &columns,
                                &[
                                    ("change", cell(change.number.to_string())),
                                    (
                                        "date_submitted",
                                        cell(display_date(&change.date)),
                                    ),
                                    ("submitted_by", cell(&change.user)),
                                    ("client", cell(&change.client)),
                                    ("description", cell(&change.description)),
                                ],
                            ),
                            Some("changeset"),
                        )
                    })
                    .collect()
            }
            MainTab::Workspaces => {
                let columns = self.columns_for(tab);
                self.workspaces
                    .iter()
                    .map(|workspace| {
                        TableRow::new(
                            cells_for(
                                &columns,
                                &[
                                    ("workspace", cell(&workspace.name)),
                                    (
                                        "date_accessed",
                                        cell(display_date(&workspace.accessed)),
                                    ),
                                    (
                                        "owner",
                                        cell(if workspace.owner.is_empty() {
                                            self.demo_user()
                                        } else {
                                            &workspace.owner
                                        }),
                                    ),
                                    ("host", cell(&workspace.host)),
                                    ("root", cell(&workspace.root)),
                                ],
                            ),
                            Some("workspaces"),
                        )
                        .with_path(workspace.name.clone())
                    })
                    .collect()
            }
            MainTab::Streams => {
                let columns = self.columns_for(tab);
                self.streams
                    .iter()
                    .map(|stream| {
                        TableRow::new(
                            cells_for(
                                &columns,
                                &[
                                    ("stream", cell(&stream.name)),
                                    ("stream_root", cell(&stream.root)),
                                    ("parent", cell(&stream.parent)),
                                    ("type", cell(&stream.kind)),
                                    ("description", cell(&stream.description)),
                                ],
                            ),
                            Some("streams"),
                        )
                    })
                    .collect()
            }
            MainTab::Branches | MainTab::Labels | MainTab::Jobs => {
                empty_items_row(tab.columns().len())
            }
            MainTab::StreamGraph => Vec::new(),
        }
    }

    fn on_row_selected(&mut self, tab: MainTab, index: usize, row: &TableRow) {
        self.selected_row[tab.index()] = Some(index);
        match tab {
            MainTab::Pending => {
                if let Some(change) = row.change {
                    self.selected_change = Some(change);
                    self.selected_change_row = Some(index);
                }
            }
            MainTab::History | MainTab::Submitted => {
                if !row.span_all {
                    self.selected_change_row = Some(index);
                    self.selected_change = row
                        .change
                        .or_else(|| {
                            row.cells
                                .first()
                                .and_then(|cell| cell.text.parse::<u32>().ok())
                        });
                }
            }
            MainTab::Files => {
                if !self.demo_mode() {
                    if let Some(entry) = self.files.get(index) {
                        self.address = entry.depot.clone();
                    }
                }
            }
            _ => {}
        }
    }

    // Sample tables ------------------------------------------------------

    fn file_status(&self, entry: &FileEntry) -> (FileStatus, bool) {
        let head_rev = self
            .files
            .iter()
            .find(|file| file.depot == entry.depot)
            .map_or(entry.rev, |file| file.rev);
        let synced = self.have.get(&entry.depot).copied().unwrap_or(head_rev);
        let pending = self
            .pending
            .iter()
            .find(|opened| opened.depot == entry.depot);
        let stale = synced < head_rev
            || pending.is_some_and(|opened| opened.rev < head_rev);
        (
            combine(
                Some(FileStatus::Current),
                pending.map(|opened| opened.action.as_str()),
                !stale,
            ),
            stale,
        )
    }

    fn pending_rows(&self) -> Vec<TableRow> {
        let mut rows = Vec::new();
        let columns = MainTab::Pending.columns();
        if self.demo_mode() {
            rows.push(
                TableRow::new(
                    cells_for(
                        &columns,
                        &[
                            ("change", cell("default")),
                            ("user", cell(DEMO_USER)),
                            (
                                "description",
                                cell_colored("<enter description here>", ACCENT),
                            ),
                            ("files", cell("0")),
                        ],
                    ),
                    Some("change"),
                )
                .with_change(0),
            );
            let expanded = self.expanded_changes.contains(&233);
            rows.push(
                TableRow::new(
                    cells_for(
                        &columns,
                        &[
                            ("change", cell("233")),
                            ("user", cell(DEMO_USER)),
                            ("description", cell("sample change")),
                            ("files", cell("2")),
                        ],
                    ),
                    Some("change"),
                )
                .tree(0, expanded, RowToggle::Change(233), Some(233)),
            );
            if expanded {
                rows.push(
                    TableRow::new(
                        vec![cell(
                            "//depot/main/src/configuration/settings.json #5/5 <text>",
                        )],
                        Some("file_json"),
                    )
                    .span_all()
                    .with_change(233)
                    .indent(1, Some(233)),
                );
                rows.push(
                    TableRow::new(
                        vec![cell(
                            "//depot/main/src/configuration/names.json #4/4 <text>",
                        )],
                        Some("file_json"),
                    )
                    .span_all()
                    .with_change(233)
                    .indent(1, Some(233)),
                );
                rows.push(
                    TableRow::new(
                        vec![cell("Shelved Items (0)")],
                        Some("folder"),
                    )
                    .span_all()
                    .with_change(233)
                    .indent(1, Some(233)),
                );
            }
            return rows;
        }
        let mut changes: BTreeMap<u32, Vec<&FileEntry>> = BTreeMap::new();
        for entry in &self.pending {
            changes.entry(entry.change).or_default().push(entry);
        }
        for entry in &self.pending_changes {
            changes.entry(entry.number).or_default();
        }
        for number in self.shelves.keys() {
            changes.entry(*number).or_default();
        }
        for (change, files) in changes {
            let expanded = self.expanded_changes.contains(&change);
            let label = if change == 0 {
                "default".to_string()
            } else {
                change.to_string()
            };
            let (user, description, _, _) = self.pending_change_meta(change);
            rows.push(
                TableRow::new(
                    cells_for(
                        &columns,
                        &[
                            ("change", cell(label)),
                            ("user", cell(user)),
                            ("description", cell(description)),
                            ("files", cell(files.len().to_string())),
                        ],
                    ),
                    Some("change"),
                )
                .tree(0, expanded, RowToggle::Change(change), Some(change)),
            );
            if expanded {
                for entry in files {
                    let (status, stale) = self.file_status(entry);
                    rows.push(
                        TableRow::new(
                            vec![cell(format!(
                                "{} #{}/{} <{}>",
                                entry.depot, entry.rev, entry.rev, entry.kind
                            ))],
                            Some(file_icon(
                                entry.depot.rsplit('/').next().unwrap_or("file"),
                            )),
                        )
                        .span_all()
                        .with_change(change)
                        .with_status(status, stale)
                        .with_path(entry.depot.clone())
                        .indent(1, Some(change)),
                    );
                }
                let shelf = self.shelves.get(&change);
                let shelf_label = match shelf {
                    Some(shelf) if !shelf.files.is_empty() => {
                        format!("Shelved Items ({})", shelf.files.len())
                    }
                    Some(_) => "Shelved Items (shelf present; files not listed)".to_string(),
                    None => "Shelved Items (0)".to_string(),
                };
                rows.push(
                    TableRow::new(vec![cell(shelf_label)], Some("folder"))
                        .span_all()
                        .with_change(change)
                        .indent(1, Some(change)),
                );
                if let Some(shelf) = shelf {
                    for path in &shelf.files {
                        rows.push(
                            TableRow::new(
                                vec![cell(format!("{path}  (shelved)"))],
                                Some(file_icon(
                                    path.rsplit('/').next().unwrap_or("file"),
                                )),
                            )
                            .span_all()
                            .with_change(change)
                            .indent(2, Some(change)),
                        );
                    }
                }
            }
        }
        rows
    }

    fn history_file_rows(&self) -> Vec<TableRow> {
        let depot = self.history_depot_path();
        if depot.is_empty() {
            return Vec::new();
        }
        let name = depot.rsplit('/').next().unwrap_or(&depot).to_string();
        vec![TableRow::new(vec![cell(depot)], Some(file_icon(&name)))
            .span_all()
            .tree(0, self.history_root_expanded, RowToggle::HistoryRoot, None)]
    }

    fn pending_change_meta(&self, change: u32) -> (String, String, String, String) {
        if change == 0 {
            return (
                self.user.clone(),
                String::new(),
                String::new(),
                self.client.clone(),
            );
        }
        if let Some(entry) = self.pending_changes.iter().find(|entry| entry.number == change) {
            return (
                entry.user.clone(),
                entry.description.clone(),
                entry.date.clone(),
                entry.client.clone(),
            );
        }
        if let Some(shelf) = self.shelves.get(&change) {
            return (
                if shelf.user.is_empty() {
                    self.user.clone()
                } else {
                    shelf.user.clone()
                },
                shelf.description.clone(),
                String::new(),
                if shelf.client.is_empty() {
                    self.client.clone()
                } else {
                    shelf.client.clone()
                },
            );
        }
        (
            self.user.clone(),
            String::new(),
            String::new(),
            self.client.clone(),
        )
    }

    fn demo_files(&self) -> Vec<TableRow> {
        let columns = MainTab::Files.columns();
        [
            ("settings.json", "#5/5", "17/09/2026 15:32", "64.8 KB"),
            ("names.json", "#4/4", "01/09/2026 18:59", "649 Bytes"),
            (
                "config.json",
                "#11/11",
                "10/10/2026 20:21",
                "3.7 KB",
            ),
            ("tips.json", "#11/11", "21/09/2026 17:31", "8.2 KB"),
        ]
        .into_iter()
        .map(|(name, revision, date, size)| {
            TableRow::new(
                cells_for(
                    &columns,
                    &[
                        ("file", cell(name)),
                        ("revision", cell(revision)),
                        ("date_modified", cell(date)),
                        ("size", cell(size)),
                        ("ext", cell(extension(name).to_uppercase())),
                        ("filetype", cell("text")),
                    ],
                ),
                Some(file_icon(name)),
            )
        })
        .collect()
    }

    fn demo_changes(&self, history: bool) -> Vec<TableRow> {
        let rows: Vec<(u32, &str, &str)> = vec![
            (232, "10/11/2026 21:04", "Sample change 1 for the project"),
            (231, "10/11/2026 19:22", "Sample change 2 for the project"),
            (230, "09/11/2026 17:10", "Sample change 3 for the project"),
            (229, "10/10/2026 20:23", "Sample change 4 for the project"),
            (228, "21/09/2026 17:39", "Sample change 5 for the project"),
            (227, "17/09/2026 15:36", "Sample change 6 for the project"),
            (226, "17/09/2026 12:43", "Sample change 7 for the project"),
            (225, "17/09/2026 12:33", "Sample change 8 for the project"),
            (224, "17/09/2026 11:17", "Sample change 9 for the project"),
            (223, "17/09/2026 11:10", "Sample change 10 for the project"),
            (222, "17/09/2026 10:50", "Sample change 11 for the project"),
            (221, "16/09/2026 11:48", "Sample change 12 for the project"),
            (220, "16/09/2026 09:47", "Sample change 13 for the project"),
            (219, "09/09/2026 15:29", "Sample change 14 for the project"),
            (218, "08/09/2026 22:42", "Sample change 15 for the project"),
            (217, "06/09/2026 11:57", "Sample change 16 for the project"),
            (216, "06/09/2026 11:55", "Sample change 17 for the project"),
            (215, "06/09/2026 09:49", "Sample change 18 for the project"),
            (214, "06/09/2026 08:28", "Sample change 19 for the project"),
            (213, "01/09/2026 19:24", "Sample change 20 for the project"),
            (212, "01/09/2026 18:51", "Sample change 21 for the project"),
            (211, "01/09/2026 07:05", "Sample change 22 for the project"),
            (210, "31/08/2026 22:44", "Sample change 23 for the project"),
            (209, "31/08/2026 22:39", "Sample change 24 for the project"),
            (208, "31/08/2026 15:50", "Sample change 25 for the project"),
            (207, "31/08/2026 12:48", "Sample change 26 for the project"),
            (206, "30/08/2026 19:30", "Sample change 27 for the project"),
            (205, "23/08/2026 21:20", "Sample change 28 for the project"),
            (204, "22/08/2026 21:53", "Sample change 29 for the project"),
        ];
        let mut selected = rows;
        if history {
            selected.truncate(29);
        }
        let columns = if history {
            MainTab::History.columns()
        } else {
            MainTab::Submitted.columns()
        };
        selected
            .into_iter()
            .map(|(number, date, description)| {
                TableRow::new(
                    cells_for(
                        &columns,
                        &[
                            ("change", cell(number.to_string())),
                            ("date_submitted", cell(date)),
                            ("submitted_by", cell(DEMO_USER)),
                            ("description", cell(description)),
                        ],
                    ),
                    Some("changeset"),
                )
            })
            .collect()
    }

    fn demo_workspaces(&self) -> Vec<TableRow> {
        let columns = MainTab::Workspaces.columns();
        [
            ("demo_workspace_2", "23/07/2026 22:02"),
            (
                "demo_workspace",
                "23/11/2026 19:45",
            ),
            ("stream-tools", "17/09/2026 12:10"),
            ("game-stream", "25/01/2026 09:31"),
            ("SoftwareProspect", "15/10/2026 20:15"),
        ]
        .into_iter()
        .map(|(name, accessed)| {
            TableRow::new(
                cells_for(
                    &columns,
                    &[
                        ("workspace", cell(name)),
                        ("date_accessed", cell(accessed)),
                        ("owner", cell(DEMO_USER)),
                        ("host", cell(DEMO_HOST)),
                    ],
                ),
                Some("workspaces"),
            )
        })
        .collect()
    }

    fn demo_streams(&self) -> Vec<TableRow> {
        let columns = MainTab::Streams.columns();
        [
            (
                "stream-a",
                "//depot/stream-a",
                "",
                "mainline",
                "Created by demo.user.",
                DEMO_USER,
            ),
            (
                "stream-tools",
                "//tools/stream-tools",
                "",
                "mainline",
                "Created by example.",
                "example",
            ),
            (
                "Project",
                "//depot/main",
                "",
                "mainline",
                "Created by demo.user.",
                DEMO_USER,
            ),
            (
                "studio-stream",
                "//studio/studio-stream",
                "",
                "mainline",
                "Created by demo.user.",
                DEMO_USER,
            ),
            (
                "game-stream",
                "//games/game-stream",
                "",
                "mainline",
                "Created by demo.user.",
                DEMO_USER,
            ),
        ]
        .into_iter()
        .map(|(name, root, parent, kind, description, _owner)| {
            TableRow::new(
                cells_for(
                    &columns,
                    &[
                        ("stream", cell(name)),
                        ("stream_root", cell(root)),
                        ("parent", cell(parent)),
                        ("type", cell(kind)),
                        ("description", cell(description)),
                    ],
                ),
                Some("streams"),
            )
        })
        .collect()
    }

    // -----------------------------------------------------------------------
    // Details strip
    // -----------------------------------------------------------------------

    fn detail_labels(&self, tab: MainTab) -> Vec<String> {
        match tab {
            MainTab::Files => vec![
                "Details".to_string(),
                "Checked Out By".to_string(),
                "Preview".to_string(),
            ],
            MainTab::Pending => vec![
                "Details".to_string(),
                "Open Files (0)".to_string(),
                "Jobs (0)".to_string(),
                "Diff Summary".to_string(),
            ],
            MainTab::History => {
                if self.history_is_file() {
                    vec![
                        "Details".to_string(),
                        "Integrations".to_string(),
                        "Labels".to_string(),
                        "Preview".to_string(),
                        "Diff Summary".to_string(),
                    ]
                } else {
                    vec![
                        "Details".to_string(),
                        "Files (0)".to_string(),
                        "Diff Summary".to_string(),
                    ]
                }
            }
            MainTab::Workspaces => vec!["Details".to_string()],
            MainTab::Submitted => vec![
                "Details".to_string(),
                "Files (0)".to_string(),
                "Jobs (0)".to_string(),
                "Diff Summary".to_string(),
            ],
            MainTab::Streams => vec!["Details".to_string()],
            MainTab::Branches => vec!["Details".to_string()],
            MainTab::Labels => vec!["Details".to_string(), "Files (0)".to_string()],
            MainTab::Jobs => vec!["Details".to_string()],
            MainTab::StreamGraph => Vec::new(),
        }
    }

    fn draw_details_strip(&mut self, ui: &mut egui::Ui, rect: Rect) {
        let strip_height = 38.0;
        let tabs_height = 35.0;
        let strip = Rect::from_min_size(
            Pos2::new(rect.left(), rect.bottom() - strip_height),
            Vec2::new(rect.width(), strip_height),
        );
        let painter = ui.painter();
        painter.rect_filled(rect, 0.0, BG);
        painter.line_segment(
            [
                Pos2::new(rect.left(), strip.top() + 0.5),
                Pos2::new(rect.right(), strip.top() + 0.5),
            ],
            Stroke::new(1.0_f32, HAIRLINE),
        );
        let chevron = Rect::from_min_size(
            Pos2::new(strip.left(), strip.top() + 7.0),
            Vec2::new(24.0, 23.0),
        );
        let chevron_response = ui.interact(
            chevron,
            Id::new("details-chevron"),
            Sense::click(),
        );
        if chevron_response.hovered() {
            painter.rect_filled(chevron, 2.0, HOVER);
        }
        icon_image(
            if self.details_expanded[self.active_tab.index()] {
                "chevron_down"
            } else {
                "chevron_up"
            },
            16.0,
        )
        .paint_at(
            ui,
            Rect::from_center_size(chevron.center(), Vec2::splat(16.0)),
        );
        let expanded = self.details_expanded[self.active_tab.index()];
        let chevron_response = chevron_response.on_hover_text(if expanded {
            "Hide Details"
        } else {
            "Show Details"
        });
        if chevron_response.clicked() {
            self.details_expanded[self.active_tab.index()] = !expanded;
            self.mark_ui_dirty();
        }
        let labels = self.detail_labels(self.active_tab);
        self.detail_tab = self.detail_tab.min(labels.len().saturating_sub(1));
        let mut x = strip.left() + 30.0;
        for (index, label) in labels.iter().enumerate() {
            let width = text_width(ui.ctx(), label, 13.0) + 34.0;
            let tab_rect =
                Rect::from_min_size(Pos2::new(x, strip.top()), Vec2::new(width, tabs_height));
            let response = ui.interact(
                tab_rect,
                Id::new(("detail-tab", self.active_tab.index(), index)),
                Sense::click(),
            );
            let active = self.detail_tab == index;
            if active {
                painter.rect_filled(tab_rect, 0.0, BG_RAISED);
                painter.rect_filled(
                    Rect::from_min_size(
                        Pos2::new(tab_rect.left(), tab_rect.bottom() - 2.0),
                        Vec2::new(tab_rect.width(), 2.0),
                    ),
                    0.0,
                    ACCENT,
                );
            }
            painter.text(
                Pos2::new(tab_rect.left() + 17.0, tab_rect.center().y - 1.0),
                Align2::LEFT_CENTER,
                label,
                if active {
                    FontId::new(13.0, bold_family())
                } else {
                    FontId::proportional(13.0)
                },
                if active { TEXT } else { TEXT_DIM },
            );
            if response.clicked() {
                self.detail_tab = index;
            }
            x += width;
        }
        painter.line_segment(
            [
                Pos2::new(strip.left(), strip.bottom() - 0.5),
                Pos2::new(strip.right(), strip.bottom() - 0.5),
            ],
            Stroke::new(1.0_f32, HAIRLINE),
        );
        if self.details_expanded[self.active_tab.index()] {
            let content = Rect::from_min_max(
                Pos2::new(rect.left(), rect.top()),
                Pos2::new(rect.right(), strip.top()),
            );
            self.draw_details_content(ui, content);
        }
    }

    fn draw_details_content(&mut self, ui: &mut egui::Ui, rect: Rect) {
        let painter = ui.painter();
        painter.rect_filled(rect, 0.0, BG);
        if self.detail_tab == 0 {
            match self.active_tab {
                MainTab::Pending => self.draw_pending_details(ui, rect),
                MainTab::History => {
                    if self.history_is_file() {
                        self.draw_file_history_details(ui, rect)
                    } else {
                        self.draw_change_details(ui, rect)
                    }
                }
                MainTab::Submitted => self.draw_change_details(ui, rect),
                MainTab::Files => self.draw_file_details(ui, rect),
                MainTab::Workspaces => self.draw_workspace_details(ui, rect),
                MainTab::Streams => self.draw_stream_details(ui, rect),
                MainTab::Branches => self.draw_branch_details(ui, rect),
                MainTab::Labels => self.draw_label_details(ui, rect),
                MainTab::Jobs => self.draw_job_details(ui, rect),
                MainTab::StreamGraph => {}
            }
        } else {
            let labels = self.detail_labels(self.active_tab);
            let label = labels.get(self.detail_tab).cloned().unwrap_or_default();
            if label.starts_with("Diff Summary") {
                self.draw_diff_summary(ui, rect);
            } else if label.starts_with("Preview") {
                painter.text(
                    Pos2::new(rect.left() + 20.0, rect.top() + 12.0),
                    Align2::LEFT_TOP,
                    "No preview available.",
                    FontId::proportional(13.0),
                    TEXT_MUTED,
                );
            } else {
                let columns: &[&str] = if label.starts_with("Jobs") {
                    &["Job", "Status", "User", "Date", "Description"]
                } else if label.starts_with("Integrations") {
                    &["Integration", "Action", "Change", "Date"]
                } else if label.starts_with("Labels") {
                    &["Label", "Date accessed", "Owner"]
                } else if label.starts_with("Checked Out By") {
                    &["User", "Workspace", "Pending Changelist"]
                } else {
                    &["File", "In Folder", "Workspace Location", "Depot Location", "Revision", "Date Modified", "Size", "Ext.", "FileType", "Action"]
                };
                let header = Rect::from_min_size(
                    Pos2::new(rect.left() + 10.0, rect.top() + 8.0),
                    Vec2::new(rect.width() - 20.0, 23.0),
                );
                ui.painter().rect_filled(header, 0.0, HEADER_BG);
                let mut x = header.left();
                let width = header.width() / columns.len().max(1) as f32;
                for column in columns {
                    ui.painter().text(
                        Pos2::new(x + 8.0, header.center().y),
                        Align2::LEFT_CENTER,
                        *column,
                        FontId::new(12.0, bold_family()),
                        HEADER_TEXT,
                    );
                    x += width;
                }
            }
        }
    }

    fn draw_pending_details(&mut self, ui: &mut egui::Ui, rect: Rect) {
        let painter = ui.painter();
        let Some(change) = self.selected_change else {
            painter.text(
                Pos2::new(rect.left() + 20.0, rect.top() + 12.0),
                Align2::LEFT_TOP,
                "Select a pending changelist.",
                FontId::proportional(13.0),
                TEXT_MUTED,
            );
            return;
        };
        let label = if change == 0 {
            "default".to_string()
        } else {
            change.to_string()
        };
        let (user, description, date, client) = self.pending_change_meta(change);
        let description_color = if change == 0 { ACCENT } else { TEXT_SOFT };
        let changelist = label.as_str();
        let user = user.as_str();
        let description = description.as_str();
        let date = date.as_str();
        let client = client.as_str();
        let left_x = rect.left() + 20.0;
        let value_x = rect.left() + 120.0;
        let right_label_x = rect.left() + 880.0;
        let right_value_x = rect.left() + 980.0;
        let mut y = rect.top() + 6.0;
        painter.text(
            Pos2::new(left_x, y + 8.0),
            Align2::LEFT_CENTER,
            "Changelist:",
            FontId::proportional(13.0),
            TEXT_DIM,
        );
        painter.text(
            Pos2::new(value_x, y + 8.0),
            Align2::LEFT_CENTER,
            changelist,
            FontId::proportional(13.0),
            ACCENT,
        );
        painter.circle_filled(Pos2::new(value_x + text_width(ui.ctx(), changelist, 13.0) + 14.0, y + 8.0), 6.0, TEXT_MUTED);
        painter.text(
            Pos2::new(right_label_x, y + 8.0),
            Align2::LEFT_CENTER,
            "Workspace:",
            FontId::proportional(13.0),
            TEXT_DIM,
        );
        painter.text(
            Pos2::new(right_value_x, y + 8.0),
            Align2::LEFT_CENTER,
            client,
            FontId::proportional(13.0),
            TEXT,
        );
        y += 23.0;
        painter.text(
            Pos2::new(left_x, y + 8.0),
            Align2::LEFT_CENTER,
            "Date:",
            FontId::proportional(13.0),
            TEXT_DIM,
        );
        painter.text(
            Pos2::new(value_x, y + 8.0),
            Align2::LEFT_CENTER,
            date,
            FontId::proportional(13.0),
            TEXT,
        );
        painter.text(
            Pos2::new(right_label_x, y + 8.0),
            Align2::LEFT_CENTER,
            "User:",
            FontId::proportional(13.0),
            TEXT_DIM,
        );
        painter.text(
            Pos2::new(right_value_x, y + 8.0),
            Align2::LEFT_CENTER,
            user,
            FontId::proportional(13.0),
            TEXT,
        );
        y += 23.0;
        painter.text(
            Pos2::new(left_x, y + 8.0),
            Align2::LEFT_CENTER,
            "Status:",
            FontId::proportional(13.0),
            TEXT_DIM,
        );
        let shelf_count = self.shelf_file_count(change);
        let status_text = if change == 0 {
            "default".to_string()
        } else if self.shelf_has_files(change) {
            match shelf_count.unwrap_or(0) {
                0 => "pending; shelved (files not listed)".to_string(),
                count => format!("pending; {count} shelved file(s)"),
            }
        } else {
            "pending".to_string()
        };
        painter.text(
            Pos2::new(value_x, y + 8.0),
            Align2::LEFT_CENTER,
            status_text,
            FontId::proportional(13.0),
            TEXT,
        );
        painter.text(
            Pos2::new(right_label_x, y + 8.0),
            Align2::LEFT_CENTER,
            "Stream:",
            FontId::proportional(13.0),
            TEXT_DIM,
        );
        painter.text(
            Pos2::new(right_value_x, y + 8.0),
            Align2::LEFT_CENTER,
            "",
            FontId::proportional(13.0),
            TEXT,
        );
        y += 23.0;
        painter.text(
            Pos2::new(left_x, y + 8.0),
            Align2::LEFT_CENTER,
            "Description:",
            FontId::proportional(13.0),
            TEXT_DIM,
        );
        let box_rect = Rect::from_min_size(
            Pos2::new(value_x, y),
            Vec2::new((rect.right() - value_x - 20.0).max(200.0), 50.0),
        );
        painter.rect_filled(box_rect, 0.0, BG_PRESSED);
        painter.rect_stroke(box_rect, 0.0, Stroke::new(1.0_f32, FIELD_BORDER));
        painter.text(
            Pos2::new(box_rect.left() + 8.0, box_rect.top() + 7.0),
            Align2::LEFT_TOP,
            description,
            FontId::proportional(13.0),
            description_color,
        );
        let md_rect = Rect::from_min_size(
            Pos2::new(box_rect.right() - 28.0, box_rect.top() + 6.0),
            Vec2::new(20.0, 20.0),
        );
        let md_response = ui.interact(md_rect, Id::new("pending-markdown"), Sense::click());
        if md_response.hovered() {
            painter.rect_filled(md_rect, 2.0, HOVER);
        }
        icon_image("markdown", 16.0)
            .paint_at(ui, Rect::from_center_size(md_rect.center(), Vec2::splat(16.0)));
        md_response.on_hover_text("Click to view the rendered Markdown");
        let edit_rect = Rect::from_min_size(
            Pos2::new(rect.right() - 95.0, rect.bottom() - 32.0),
            Vec2::new(75.0, 25.0),
        );
        let edit_response = ui.interact(edit_rect, Id::new("pending-edit"), Sense::click());
        let can_edit = self.busy.is_none();
        paint_button(ui, edit_rect, "Edit", can_edit, edit_response.hovered());
        if edit_response.clicked() && can_edit {
            self.open_pending_editor(Some(change));
        }
    }

    fn draw_change_details(&mut self, ui: &mut egui::Ui, rect: Rect) {
        let painter = ui.painter();
        let tab = self.active_tab;
        let row = self
            .selected_row[tab.index()]
            .and_then(|index| self.table_rows(tab).into_iter().nth(index));
        let Some(row) = row else {
            painter.text(
                Pos2::new(rect.left() + 20.0, rect.top() + 12.0),
                Align2::LEFT_TOP,
                "Select a changelist.",
                FontId::proportional(13.0),
                TEXT_MUTED,
            );
            return;
        };
        let number = row.cells.first().map(|cell| cell.text.as_str()).unwrap_or("");
        let date = row.cells.get(1).map(|cell| cell.text.as_str()).unwrap_or("");
        let user = row.cells.get(2).map(|cell| cell.text.as_str()).unwrap_or("");
        let description = row.cells.get(3).map(|cell| cell.text.as_str()).unwrap_or("");
        let left_x = rect.left() + 20.0;
        let value_x = rect.left() + 120.0;
        let right_label_x = rect.left() + 880.0;
        let right_value_x = rect.left() + 980.0;
        let mut y = rect.top() + 6.0;
        for (label, value, right_label, right_value) in [
            ("Changelist:", number, "Workspace:", self.demo_workspace()),
            ("Date:", date, "User:", user),
            ("Access type:", "public", "Stream:", ""),
        ] {
            painter.text(
                Pos2::new(left_x, y + 8.0),
                Align2::LEFT_CENTER,
                label,
                FontId::proportional(13.0),
                TEXT_DIM,
            );
            painter.text(
                Pos2::new(value_x, y + 8.0),
                Align2::LEFT_CENTER,
                value,
                FontId::proportional(13.0),
                if label == "Changelist:" { ACCENT } else { TEXT },
            );
            painter.text(
                Pos2::new(right_label_x, y + 8.0),
                Align2::LEFT_CENTER,
                right_label,
                FontId::proportional(13.0),
                TEXT_DIM,
            );
            painter.text(
                Pos2::new(right_value_x, y + 8.0),
                Align2::LEFT_CENTER,
                truncate_text(ui.ctx(), right_value, 13.0, rect.right() - right_value_x - 20.0),
                FontId::proportional(13.0),
                TEXT,
            );
            y += 23.0;
        }
        painter.text(
            Pos2::new(left_x, y + 8.0),
            Align2::LEFT_CENTER,
            "Description:",
            FontId::proportional(13.0),
            TEXT_DIM,
        );
        let box_rect = Rect::from_min_size(
            Pos2::new(value_x, y),
            Vec2::new((rect.right() - value_x - 20.0).max(200.0), 50.0),
        );
        painter.rect_filled(box_rect, 0.0, BG_PRESSED);
        painter.rect_stroke(box_rect, 0.0, Stroke::new(1.0_f32, FIELD_BORDER));
        painter.text(
            Pos2::new(box_rect.left() + 8.0, box_rect.top() + 7.0),
            Align2::LEFT_TOP,
            truncate_text(ui.ctx(), description, 13.0, box_rect.width() - 16.0),
            FontId::proportional(13.0),
            TEXT_SOFT,
        );
        let edit_rect = Rect::from_min_size(
            Pos2::new(rect.right() - 95.0, rect.bottom() - 37.0),
            Vec2::new(75.0, 25.0),
        );
        let edit_response = ui.interact(edit_rect, Id::new("change-edit"), Sense::click());
        paint_button(ui, edit_rect, "Edit", false, edit_response.hovered());
    }

    fn draw_blank_fields(
        ui: &mut egui::Ui,
        rect: Rect,
        left: &[(&str, &str)],
        right: &[(&str, &str)],
    ) {
        let painter = ui.painter();
        let left_x = rect.left() + 20.0;
        let value_x = rect.left() + 150.0;
        let right_label_x = rect.left() + 880.0;
        let right_value_x = rect.left() + 1010.0;
        let mut y = rect.top() + 6.0;
        for index in 0..left.len().max(right.len()) {
            if let Some((label, value)) = left.get(index) {
                painter.text(
                    Pos2::new(left_x, y + 8.0),
                    Align2::LEFT_CENTER,
                    *label,
                    FontId::proportional(13.0),
                    TEXT_DIM,
                );
                painter.text(
                    Pos2::new(value_x, y + 8.0),
                    Align2::LEFT_CENTER,
                    truncate_text(ui.ctx(), value, 13.0, (right_label_x - value_x - 20.0).max(80.0)),
                    FontId::proportional(13.0),
                    TEXT,
                );
            }
            if let Some((label, value)) = right.get(index) {
                painter.text(
                    Pos2::new(right_label_x, y + 8.0),
                    Align2::LEFT_CENTER,
                    *label,
                    FontId::proportional(13.0),
                    TEXT_DIM,
                );
                painter.text(
                    Pos2::new(right_value_x, y + 8.0),
                    Align2::LEFT_CENTER,
                    truncate_text(ui.ctx(), value, 13.0, (rect.right() - right_value_x - 20.0).max(80.0)),
                    FontId::proportional(13.0),
                    TEXT,
                );
            }
            y += 23.0;
        }
    }

    fn draw_branch_details(&mut self, ui: &mut egui::Ui, rect: Rect) {
        Self::draw_blank_fields(
            ui,
            rect,
            &[
                ("Branch Mapping:", ""),
                ("Date accessed:", ""),
                ("Owner:", ""),
                ("Description:", ""),
            ],
            &[("Options:", "")],
        );
    }

    fn draw_label_details(&mut self, ui: &mut egui::Ui, rect: Rect) {
        Self::draw_blank_fields(
            ui,
            rect,
            &[
                ("Label:", ""),
                ("Date accessed:", ""),
                ("Owner:", ""),
                ("Description:", ""),
            ],
            &[("Options:", "")],
        );
    }

    fn draw_job_details(&mut self, ui: &mut egui::Ui, rect: Rect) {
        Self::draw_blank_fields(
            ui,
            rect,
            &[
                ("Job:", ""),
                ("Status:", ""),
                ("User:", self.demo_user()),
                ("Date:", ""),
                ("Description:", ""),
            ],
            &[],
        );
    }

    fn draw_file_history_details(&mut self, ui: &mut egui::Ui, rect: Rect) {
        let painter = ui.painter();
        let depot = self.history_depot_path();
        let rows = self.history_file_rows();
        let selected = self.selected_row[MainTab::History.index()]
            .and_then(|index| rows.get(index))
            .filter(|row| row.cells.len() >= 6);
        let revision = selected
            .and_then(|row| row.cells[0].text.parse::<u32>().ok())
            .unwrap_or(0);
        let changelist = selected
            .and_then(|row| row.cells.get(1).map(|cell| cell.text.clone()))
            .unwrap_or_default();
        let date = selected
            .and_then(|row| row.cells.get(2).cloned())
            .unwrap_or_else(|| cell(""));
        let submitted_by = selected
            .and_then(|row| row.cells.get(3).cloned())
            .unwrap_or_else(|| cell(""));
        let filetype = selected
            .and_then(|row| row.cells.get(4).cloned())
            .unwrap_or_else(|| cell(""));
        let description = selected
            .and_then(|row| row.cells.get(5).cloned())
            .unwrap_or_else(|| cell(""));
        let revision_text = format!("{depot}#{revision}");
        let left_x = rect.left() + 20.0;
        let value_x = rect.left() + 150.0;
        let right_label_x = rect.left() + 880.0;
        let right_value_x = rect.left() + 1010.0;
        let left = [
            ("Revision:", revision_text.as_str()),
            ("Date submitted:", date.text.as_str()),
            ("Submitted by:", submitted_by.text.as_str()),
            ("Workspace:", self.demo_workspace()),
            ("Action:", ""),
        ];
        let right = [
            ("Changelist:", changelist.as_str()),
            ("Filetype:", filetype.text.as_str()),
            ("File size:", ""),
        ];
        let mut y = rect.top() + 6.0;
        for index in 0..left.len() {
            painter.text(
                Pos2::new(left_x, y + 8.0),
                Align2::LEFT_CENTER,
                left[index].0,
                FontId::proportional(13.0),
                TEXT_DIM,
            );
            painter.text(
                Pos2::new(value_x, y + 8.0),
                Align2::LEFT_CENTER,
                truncate_text(ui.ctx(), left[index].1, 13.0, right_label_x - value_x - 20.0),
                FontId::proportional(13.0),
                TEXT,
            );
            if index < right.len() {
                painter.text(
                    Pos2::new(right_label_x, y + 8.0),
                    Align2::LEFT_CENTER,
                    right[index].0,
                    FontId::proportional(13.0),
                    TEXT_DIM,
                );
                let (color, text) = if index == 0 {
                    (ACCENT, right[index].1)
                } else {
                    (TEXT, right[index].1)
                };
                painter.text(
                    Pos2::new(right_value_x, y + 8.0),
                    Align2::LEFT_CENTER,
                    text,
                    FontId::proportional(13.0),
                    color,
                );
                if index == 0 {
                    painter.circle_filled(
                        Pos2::new(
                            right_value_x
                                + text_width(ui.ctx(), right[index].1, 13.0)
                                + 14.0,
                            y + 8.0,
                        ),
                        6.0,
                        TEXT_MUTED,
                    );
                }
            }
            y += 23.0;
        }
        painter.text(
            Pos2::new(left_x, y + 8.0),
            Align2::LEFT_CENTER,
            "Description:",
            FontId::proportional(13.0),
            TEXT_DIM,
        );
        let box_rect = Rect::from_min_size(
            Pos2::new(value_x, y),
            Vec2::new((rect.right() - value_x - 20.0).max(200.0), 50.0),
        );
        painter.rect_filled(box_rect, 0.0, BG_PRESSED);
        painter.rect_stroke(box_rect, 0.0, Stroke::new(1.0_f32, FIELD_BORDER));
        painter.text(
            Pos2::new(box_rect.left() + 8.0, box_rect.top() + 7.0),
            Align2::LEFT_TOP,
            &description.text,
            FontId::proportional(13.0),
            TEXT_SOFT,
        );
        let md_rect = Rect::from_min_size(
            Pos2::new(box_rect.right() - 28.0, box_rect.top() + 6.0),
            Vec2::new(20.0, 20.0),
        );
        let md_response = ui.interact(md_rect, Id::new("history-markdown"), Sense::click());
        if md_response.hovered() {
            painter.rect_filled(md_rect, 2.0, HOVER);
        }
        icon_image("markdown", 16.0)
            .paint_at(ui, Rect::from_center_size(md_rect.center(), Vec2::splat(16.0)));
        md_response.on_hover_text("Click to view the rendered Markdown");
    }

    fn draw_file_details(&mut self, ui: &mut egui::Ui, rect: Rect) {
        let painter = ui.painter();
        let row = self
            .selected_row[MainTab::Files.index()]
            .and_then(|index| self.table_rows(MainTab::Files).into_iter().nth(index))
            .or_else(|| self.table_rows(MainTab::Files).into_iter().next());
        let name = row
            .as_ref()
            .and_then(|row| row.cells.first())
            .map(|cell| cell.text.as_str())
            .unwrap_or("");
        let revision = row
            .as_ref()
            .and_then(|row| row.cells.get(1))
            .map(|cell| cell.text.as_str())
            .unwrap_or("#5/5");
        let revision = revision
            .strip_prefix('#')
            .and_then(|value| value.split_once('/'))
            .map(|(have, head)| format!("#{have} of {head}"))
            .unwrap_or_else(|| revision.to_string());
        let date = row
            .as_ref()
            .and_then(|row| row.cells.get(2))
            .map(|cell| cell.text.as_str())
            .unwrap_or("");
        let size = row
            .as_ref()
            .and_then(|row| row.cells.get(3))
            .map(|cell| cell.text.as_str())
            .unwrap_or("");
        let ext = row
            .as_ref()
            .and_then(|row| row.cells.get(4))
            .map(|cell| cell.text.as_str())
            .unwrap_or("");
        let filetype = row
            .as_ref()
            .and_then(|row| row.cells.get(5))
            .map(|cell| cell.text.as_str())
            .unwrap_or("text");
        let workspace_path = format!("{}/{}", self.address.trim_end_matches('/'), name);
        let depot_path = if self.address.trim().starts_with("//") {
            format!("{}/{}", self.address.trim_end_matches('/'), name)
        } else {
            self.selected_tree
                .as_ref()
                .map(|selection| selection.depot_path.clone())
                .unwrap_or_default()
        };
        let fields = [
            ("Workspace location:", workspace_path),
            ("Depot location:", depot_path),
            ("Revision:", revision),
            ("Date modified:", date.to_string()),
            ("File size:", size.to_string()),
            ("Type:", ext.to_string()),
            ("Filetype:", filetype.to_string()),
        ];
        let left_x = rect.left() + 11.0;
        let value_x = rect.left() + 170.0;
        let mut y = rect.top() + 10.0;
        for (label, value) in fields {
            painter.text(
                Pos2::new(left_x, y + 8.0),
                Align2::LEFT_CENTER,
                label,
                FontId::proportional(13.0),
                TEXT_DIM,
            );
            painter.text(
                Pos2::new(value_x, y + 8.0),
                Align2::LEFT_CENTER,
                truncate_text(
                    ui.ctx(),
                    &value,
                    13.0,
                    (rect.right() - value_x - 20.0).max(80.0),
                ),
                FontId::proportional(13.0),
                TEXT,
            );
            y += 27.0;
        }
        let md_rect = Rect::from_min_size(
            Pos2::new(rect.right() - 44.0, rect.bottom() - 34.0),
            Vec2::new(24.0, 24.0),
        );
        let md_response = ui.interact(md_rect, Id::new("file-markdown"), Sense::click());
        if md_response.hovered() {
            painter.rect_filled(md_rect, 2.0, HOVER);
        }
        icon_image("markdown", 16.0)
            .paint_at(ui, Rect::from_center_size(md_rect.center(), Vec2::splat(16.0)));
        md_response.on_hover_text("Click to view the rendered Markdown");
    }

    fn draw_workspace_details(&mut self, ui: &mut egui::Ui, rect: Rect) {
        let painter = ui.painter();
        let row = self.selected_row[MainTab::Workspaces.index()]
            .and_then(|index| self.table_rows(MainTab::Workspaces).into_iter().nth(index));
        let (name, accessed, owner, host) = match &row {
            Some(row) => (
                row.cells[0].text.as_str(),
                row.cells[1].text.as_str(),
                row.cells[2].text.as_str(),
                row.cells[3].text.as_str(),
            ),
            None => ("", "", "", ""),
        };
        let left = [
            ("Workspace:", name),
            ("Date accessed:", accessed),
            ("Owner:", owner),
            ("Host:", host),
            (
                "Root:",
                self.workspaces
                    .iter()
                    .find(|workspace| workspace.name == name)
                    .map(|workspace| workspace.root.as_str())
                    .unwrap_or(""),
            ),
        ];
        let right = [
            ("Options:", "nomodtime,noclobber,rmdir"),
            ("Submit Options:", "submitunchanged"),
            ("Line Endings:", "local"),
            ("Alt Roots:", ""),
            ("Server ID:", ""),
        ];
        let left_x = rect.left() + 20.0;
        let value_x = rect.left() + 150.0;
        let right_label_x = rect.left() + 880.0;
        let right_value_x = rect.left() + 1010.0;
        let mut y = rect.top() + 6.0;
        for index in 0..left.len() {
            painter.text(
                Pos2::new(left_x, y + 8.0),
                Align2::LEFT_CENTER,
                left[index].0,
                FontId::proportional(13.0),
                TEXT_DIM,
            );
            painter.text(
                Pos2::new(value_x, y + 8.0),
                Align2::LEFT_CENTER,
                truncate_text(
                    ui.ctx(),
                    left[index].1,
                    13.0,
                    (right_label_x - value_x - 20.0).max(80.0),
                ),
                FontId::proportional(13.0),
                TEXT,
            );
            painter.text(
                Pos2::new(right_label_x, y + 8.0),
                Align2::LEFT_CENTER,
                right[index].0,
                FontId::proportional(13.0),
                TEXT_DIM,
            );
            painter.text(
                Pos2::new(right_value_x, y + 8.0),
                Align2::LEFT_CENTER,
                truncate_text(
                    ui.ctx(),
                    right[index].1,
                    13.0,
                    (rect.right() - right_value_x - 20.0).max(80.0),
                ),
                FontId::proportional(13.0),
                TEXT,
            );
            y += 23.0;
        }
    }

    fn draw_stream_details(&mut self, ui: &mut egui::Ui, rect: Rect) {
        let painter = ui.painter();
        let row = self.selected_row[MainTab::Streams.index()]
            .and_then(|index| self.table_rows(MainTab::Streams).into_iter().nth(index));
        let (name, root, parent, kind, description) = match &row {
            Some(row) => (
                row.cells[0].text.as_str(),
                row.cells[1].text.as_str(),
                row.cells[2].text.as_str(),
                row.cells[3].text.as_str(),
                row.cells[4].text.as_str(),
            ),
            None => ("", "", "", "", ""),
        };
        let left = [
            ("Stream:", name),
            ("Stream Root:", root),
            ("Owner:", self.user.as_str()),
            ("Name:", name),
            ("Parent:", parent),
            ("Type:", kind),
            ("ParentView:", "none"),
        ];
        let right = [
            ("Description:", description),
            ("Options:", "allsubmit unlocked"),
            ("Paths:", ""),
            ("Components:", ""),
            ("ChangeView:", ""),
            ("Ignored:", ""),
            ("In Branch:", ""),
            ("Stream at change:", ""),
        ];
        let left_x = rect.left() + 20.0;
        let value_x = rect.left() + 150.0;
        let right_label_x = rect.left() + 880.0;
        let right_value_x = rect.left() + 1010.0;
        let mut y = rect.top() + 6.0;
        for index in 0..left.len() {
            painter.text(
                Pos2::new(left_x, y + 8.0),
                Align2::LEFT_CENTER,
                left[index].0,
                FontId::proportional(13.0),
                TEXT_DIM,
            );
            painter.text(
                Pos2::new(value_x, y + 8.0),
                Align2::LEFT_CENTER,
                truncate_text(
                    ui.ctx(),
                    left[index].1,
                    13.0,
                    (right_label_x - value_x - 20.0).max(80.0),
                ),
                FontId::proportional(13.0),
                TEXT,
            );
            if index < right.len() {
                painter.text(
                    Pos2::new(right_label_x, y + 8.0),
                    Align2::LEFT_CENTER,
                    right[index].0,
                    FontId::proportional(13.0),
                    TEXT_DIM,
                );
                painter.text(
                    Pos2::new(right_value_x, y + 8.0),
                    Align2::LEFT_CENTER,
                    truncate_text(
                        ui.ctx(),
                        right[index].1,
                        13.0,
                        (rect.right() - right_value_x - 20.0).max(80.0),
                    ),
                    FontId::proportional(13.0),
                    TEXT,
                );
            }
            y += 23.0;
        }
    }

    fn draw_diff_window(&mut self, ctx: &egui::Context) {
        if !self.diff.open {
            return;
        }
        let mut open = self.diff.open;
        let mut close_requested = false;
        let mut window = egui::Window::new("Diff")
            .id(Id::new("diff-window"))
            .collapsible(false)
            .resizable(true)
            .default_pos(Pos2::new(DIFF_DEFAULT_POS.0, DIFF_DEFAULT_POS.1))
            .default_size(Vec2::new(DIFF_DEFAULT_SIZE.0, DIFF_DEFAULT_SIZE.1));
        if let Some(rect) = self.diff.geometry {
            window = window.default_pos(rect.min).default_size(rect.size());
        }
        let response = window.open(&mut open).show(ctx, |ui| {
            close_requested = self.draw_diff_window_body(ui);
        });
        if let Some(inner) = response {
            let rect = inner.response.rect;
            let changed = self
                .diff
                .geometry
                .map(|old| {
                    (old.min - rect.min).length() > 0.5
                        || (old.size() - rect.size()).length() > 0.5
                })
                .unwrap_or(true);
            if changed {
                self.diff.geometry = Some(rect);
                self.mark_ui_dirty();
            }
        }
        if close_requested || !open {
            self.diff.open = false;
            self.diff.pending_reload = false;
            self.mark_ui_dirty();
        }
        if self.diff.open && self.diff.pending_reload {
            self.diff.pending_reload = false;
            self.reload_diff();
        }
    }

    fn draw_diff_window_body(&mut self, ui: &mut egui::Ui) -> bool {
        let mut close = false;
        ui.set_min_width(620.0);
        let file_name = basename(&self.diff.depot).to_string();
        let depot = self.diff.depot.clone();
        ui.horizontal(|ui| {
            ui.label(RichText::new(file_name).strong().size(15.0).color(TEXT));
            ui.label(
                RichText::new(depot)
                    .monospace()
                    .size(11.0)
                    .color(TEXT_DIM),
            );
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                if ui.button("Close").clicked() {
                    close = true;
                }
                if ui.button("Refresh").clicked() {
                    self.diff.pending_reload = true;
                }
            });
        });

        let mut pair_changed = false;
        ui.horizontal(|ui| {
            ui.label("Left:");
            if let Some(side) = self.diff_side_combo(ui, true) {
                self.diff.left = side;
                pair_changed = true;
            }
            ui.label("Right:");
            if let Some(side) = self.diff_side_combo(ui, false) {
                self.diff.right = side;
                pair_changed = true;
            }
            ui.separator();
            ui.label(
                RichText::new(format!("+{} / −{}", self.diff.added, self.diff.removed))
                    .monospace()
                    .color(TEXT_SOFT),
            );
            if self.diff.right == DiffSide::Workspace {
                if let (Some(have), Some(head)) = (self.diff.have, self.diff.head) {
                    if have != head {
                        ui.label(
                            RichText::new(format!(
                                "(workspace has #{have}; user-diff compares with head #{head})"
                            ))
                            .size(11.0)
                            .color(TEXT_DIM),
                        );
                    }
                }
            }
        });
        if pair_changed {
            self.diff.pending_reload = true;
        }

        ui.horizontal(|ui| {
            let combined = self.diff.combined;
            if ui.selectable_label(combined, "Combined").clicked() && !combined {
                self.diff.combined = true;
                self.mark_ui_dirty();
            }
            if ui
                .selectable_label(!combined, "Side-by-side")
                .clicked()
                && combined
            {
                self.diff.combined = false;
                self.mark_ui_dirty();
            }
            ui.separator();
            ui.label("Whitespace:");
            let current = self.diff.whitespace;
            let mut chosen = current;
            egui::ComboBox::from_id_salt("diff-whitespace-mode")
                .selected_text(current.label())
                .width(220.0)
                .show_ui(ui, |ui| {
                    for mode in DiffWhitespace::ALL {
                        if ui.selectable_label(chosen == mode, mode.label()).clicked() {
                            chosen = mode;
                        }
                    }
                });
            if chosen != current {
                self.diff.whitespace = chosen;
                self.rebuild_diff_view();
                self.mark_ui_dirty();
            }
        });

        let chunk_count = self.diff.chunks.len();
        let current_chunk = if chunk_count == 0 {
            0
        } else {
            self.diff.chunk.min(chunk_count - 1)
        };
        let mut jump_to: Option<usize> = None;
        ui.horizontal(|ui| {
            if ui
                .add_enabled(current_chunk > 0, egui::Button::new("◀ Prev"))
                .on_hover_text("Previous difference")
                .clicked()
            {
                jump_to = Some(current_chunk.saturating_sub(1));
            }
            if ui
                .add_enabled(
                    current_chunk + 1 < chunk_count,
                    egui::Button::new("Next ▶"),
                )
                .on_hover_text("Next difference")
                .clicked()
            {
                jump_to = Some(current_chunk + 1);
            }
            if chunk_count > 0 {
                ui.label(format!(
                    "Difference {} of {}",
                    current_chunk + 1,
                    chunk_count
                ));
            } else {
                ui.label("No differences");
            }
            ui.separator();
            ui.label("Go to:");
            let response =
                ui.add(egui::TextEdit::singleline(&mut self.diff.jump).desired_width(48.0));
            let go = ui.button("Go").clicked()
                || (response.lost_focus()
                    && ui.input(|input| input.key_pressed(egui::Key::Enter)));
            if go && chunk_count > 0 {
                if let Ok(number) = self.diff.jump.trim().parse::<usize>() {
                    jump_to = Some(number.saturating_sub(1).min(chunk_count - 1));
                }
            }
            if ui
                .checkbox(&mut self.diff.show_chunks, "Chunk list")
                .changed()
            {
                self.mark_ui_dirty();
            }
        });
        if let Some(index) = jump_to {
            self.jump_to_diff_chunk(index);
        }

        if self.diff.loading {
            ui.horizontal(|ui| {
                ui.spinner();
                ui.label("Comparing…");
            });
        }
        if let Some(error) = &self.diff.error {
            ui.label(RichText::new(error).color(DIFF_REMOVE));
        }
        if self.diff.truncated {
            ui.label(
                RichText::new(format!(
                    "Output truncated at {} lines / {} MiB; only the first part is shown.",
                    DIFF_MAX_LINES,
                    DIFF_MAX_BYTES / (1024 * 1024)
                ))
                .color(ACCENT),
            );
        } else if let Some(note) = &self.diff.note {
            if !self.diff.binary {
                ui.label(RichText::new(note).color(TEXT_DIM));
            }
        }

        if self.diff.binary {
            diff_message(
                ui,
                self.diff
                    .note
                    .as_deref()
                    .unwrap_or("Binary file: a text diff is not available."),
                TEXT_DIM,
            );
            return close;
        }
        if self.diff.rows.is_empty() {
            if !self.diff.loading {
                diff_message(ui, "No differences to show.", TEXT_DIM);
            }
            return close;
        }

        let content_height = (ui.available_height() - 4.0).max(80.0);
        let chunks = self.diff.chunks.clone();
        let current = self.diff.chunk.min(chunks.len().saturating_sub(1));
        let show_chunks = self.diff.show_chunks;
        let target_row = self.diff.scroll_to.take();
        let rows = &self.diff.rows;
        let combined = self.diff.combined;
        let split = &mut self.diff.split;
        let mut clicked_chunk = None;
        let mut split_changed = false;
        ui.horizontal_top(|ui| {
            if show_chunks {
                ui.allocate_ui_with_layout(
                    Vec2::new(238.0, content_height),
                    Layout::top_down(Align::Min),
                    |ui| {
                        ui.label(RichText::new("Chunks").strong().color(TEXT_SOFT));
                        egui::ScrollArea::vertical()
                            .id_salt("diff-chunk-list")
                            .auto_shrink([false, false])
                            .show(ui, |ui| {
                                if chunks.is_empty() {
                                    ui.label(RichText::new("No differences").color(TEXT_DIM));
                                }
                                for (index, chunk) in chunks.iter().enumerate() {
                                    let label = format!(
                                        "{}  +{} −{}",
                                        truncate_text(ui.ctx(), &chunk.label, 11.0, 156.0),
                                        chunk.added,
                                        chunk.removed
                                    );
                                    let response = ui.selectable_label(
                                        index == current,
                                        RichText::new(label).monospace().size(11.0),
                                    );
                                    if response.clicked() {
                                        clicked_chunk = Some(index);
                                    }
                                }
                            });
                    },
                );
                ui.separator();
            }
            ui.allocate_ui_with_layout(
                Vec2::new(ui.available_width(), content_height),
                Layout::top_down(Align::Min),
                |ui| {
                    split_changed =
                        draw_diff_rows(ui, rows, combined, split, target_row, "diff");
                },
            );
        });
        if split_changed {
            self.mark_ui_dirty();
        }
        if let Some(index) = clicked_chunk {
            self.jump_to_diff_chunk(index);
        }
        close
    }

    fn draw_diff_summary(&mut self, ui: &mut egui::Ui, rect: Rect) {
        let painter = ui.painter().clone();
        let left = rect.left() + 20.0;
        let y = rect.top() + 6.0;
        painter.text(
            Pos2::new(left, y + 8.0),
            Align2::LEFT_CENTER,
            "Whitespace:",
            FontId::proportional(13.0),
            TEXT_DIM,
        );
        let combo = Rect::from_min_size(Pos2::new(left + 90.0, y), Vec2::new(190.0, 25.0));
        let whitespace = [
            "Show all differences",
            "Ignore Line Endings",
            "Ignore Whitespace Changes",
            "Ignore Whitespace",
        ][self.filters[self.active_tab.index()].whitespace.min(3)];
        self.draw_combo_box(ui, combo, whitespace, Id::new("diff-whitespace"));
        painter.text(
            Pos2::new(combo.right() + 30.0, y + 8.0),
            Align2::LEFT_CENTER,
            "Lines of Context:",
            FontId::proportional(13.0),
            TEXT_DIM,
        );
        let context = Rect::from_min_size(
            Pos2::new(combo.right() + 160.0, y),
            Vec2::new(70.0, 25.0),
        );
        let lines = ["1", "3", "6", "12", "25", "50", "100"]
            [self.filters[self.active_tab.index()].context_lines.min(6)];
        self.draw_combo_box(ui, context, lines, Id::new("diff-context"));
        let summary = if !self.diff.depot.is_empty() {
            let left = self.diff_side_label(self.diff.left);
            let right = self.diff_side_label(self.diff.right);
            format!(
                "In-app diff: {}  +{} / −{}   ({}; {})",
                self.diff.depot, self.diff.added, self.diff.removed, left, right
            )
        } else {
            "No diff loaded. Use Diff to open the in-app viewer.".to_string()
        };
        painter.text(
            Pos2::new(left, y + 48.0),
            Align2::LEFT_TOP,
            summary,
            FontId::monospace(12.0),
            if self.diff.depot.is_empty() {
                TEXT_DIM
            } else {
                TEXT_SOFT
            },
        );
    }

    // -----------------------------------------------------------------------
    // Resolve workflow window (P0-6)
    // -----------------------------------------------------------------------

    fn draw_resolve_window(&mut self, ctx: &egui::Context) {
        if !self.resolve.open {
            return;
        }
        let mut window = std::mem::take(&mut self.resolve);
        self.ensure_resolve_local(&mut window);

        let mut open = true;
        let mut close_clicked = false;
        let mut request_preview = false;
        let mut request_resolved_preview = false;
        let mut request_auto = false;
        let mut request_accept: Option<(String, ResolveAccept)> = None;
        let mut request_diff: Option<String> = None;
        let mut next_selection: Option<usize> = None;
        let mut mode_changed = false;
        let mut split_changed = false;

        let geometry = window.geometry.unwrap_or_else(|| {
            Rect::from_min_size(
                Pos2::new(RESOLVE_DEFAULT_POS.0, RESOLVE_DEFAULT_POS.1),
                Vec2::new(RESOLVE_DEFAULT_SIZE.0, RESOLVE_DEFAULT_SIZE.1),
            )
        });
        let response = egui::Window::new("Resolve")
            .id(Id::new("resolve-window"))
            .open(&mut open)
            .default_pos(geometry.min)
            .default_size([geometry.width(), geometry.height()])
            .min_size([760.0, 480.0])
            .resizable(true)
            .collapsible(false)
            .frame(dialog_frame(ctx))
            .show(ctx, |ui| {
                ui.set_min_width(720.0);
                ui.horizontal(|ui| {
                    for page in [ResolvePage::Auto, ResolvePage::Interactive] {
                        if ui
                            .selectable_label(window.page == page, page.label())
                            .clicked()
                            && window.page != page
                        {
                            window.page = page;
                            mode_changed = true;
                        }
                    }
                    ui.separator();
                    if ui
                        .add_enabled(
                            !window.previewing && self.busy.is_none(),
                            egui::Button::new("Preview"),
                        )
                        .on_disabled_hover_text(if window.previewing {
                            "The resolve preview is already loading."
                        } else {
                            "Wait for the current operation to finish."
                        })
                        .clicked()
                    {
                        request_preview = true;
                    }
                    if window.previewing {
                        ui.spinner();
                        ui.label(RichText::new("Listing unresolved files…").color(TEXT_DIM));
                    }
                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                        if ui.button("Close").clicked() {
                            close_clicked = true;
                        }
                        if ui
                            .add_enabled(
                                !window.previewing
                                    && !window.applying
                                    && self.busy.is_none(),
                                egui::Button::new("Re-resolve…"),
                            )
                            .on_disabled_hover_text("Wait for the current operation to finish.")
                            .clicked()
                        {
                            request_resolved_preview = true;
                        }
                    });
                });
                ui.separator();

                if let Some(error) = &window.error {
                    ui.label(RichText::new(error).color(DIFF_REMOVE));
                }
                if let Some(note) = &window.preview_note {
                    let color = if window.core_unsupported {
                        Color32::from_rgb(0xE0, 0xB0, 0x40)
                    } else {
                        TEXT_DIM
                    };
                    ui.label(RichText::new(note).color(color));
                }

                if window.page == ResolvePage::Auto {
                    let unresolved = window
                        .records
                        .iter()
                        .filter(|record| !record.resolved)
                        .count();
                    let selected = window
                        .records
                        .iter()
                        .filter(|record| record.selected && !record.resolved)
                        .count();
                    ui.add_space(4.0);
                    ui.horizontal(|ui| {
                        ui.label(RichText::new("Files").strong());
                        ui.label(
                            RichText::new(format!(
                                "{unresolved} unresolved; {selected} selected for auto resolve"
                            ))
                            .color(TEXT_DIM),
                        );
                    });
                    if window.records.is_empty() {
                        ui.label(
                            RichText::new(
                                "No unresolved files are listed. Preview with a compatible core, \
                                 or open the Interactive page after selecting a file.",
                            )
                            .color(TEXT_DIM),
                        );
                    } else {
                        let list_height = (ui.available_height() * 0.36).clamp(120.0, 280.0);
                        egui::ScrollArea::vertical()
                            .id_salt("resolve-auto-list")
                            .max_height(list_height)
                            .auto_shrink([false, false])
                            .show(ui, |ui| {
                                for record in &mut window.records {
                                    ui.horizontal(|ui| {
                                        ui.checkbox(&mut record.selected, "");
                                        let status = if record.resolved {
                                            format!("resolved ({})", record.resolved_by)
                                        } else if record.synthetic {
                                            "candidate".to_string()
                                        } else if record.action.is_empty() {
                                            "unresolved".to_string()
                                        } else {
                                            record.action.clone()
                                        };
                                        ui.label(
                                            RichText::new(&record.depot)
                                                .monospace()
                                                .size(11.0)
                                                .color(if record.resolved {
                                                    DIFF_ADD
                                                } else {
                                                    TEXT_SOFT
                                                }),
                                        );
                                        ui.label(
                                            RichText::new(format!("[{status}]")).size(11.0).color(
                                                if record.resolved {
                                                    DIFF_ADD
                                                } else if record.synthetic {
                                                    ACCENT
                                                } else {
                                                    TEXT_DIM
                                                },
                                            ),
                                        );
                                        if !record.source.is_empty() {
                                            ui.label(
                                                RichText::new(format!("from {}", record.source))
                                                    .monospace()
                                                    .size(10.0)
                                                    .color(TEXT_MUTED),
                                            );
                                        }
                                    });
                                    if let Some(result) = &record.result {
                                        ui.label(
                                            RichText::new(format!("    {result}"))
                                                .size(10.0)
                                                .color(if record.resolved {
                                                    DIFF_ADD
                                                } else {
                                                    TEXT_DIM
                                                }),
                                        );
                                    } else if !record.reason.is_empty() {
                                        ui.label(
                                            RichText::new(format!("    {}", record.reason))
                                                .size(10.0)
                                                .color(TEXT_DIM),
                                        );
                                    }
                                }
                            });
                    }
                    ui.add_space(4.0);
                    ui.label(RichText::new("Strategy").strong());
                    let strategy_before = window.strategy;
                    let save_default_before = window.save_default;
                    for strategy in ResolveStrategy::ALL {
                        ui.radio_value(&mut window.strategy, strategy, strategy.label());
                    }
                    ui.checkbox(
                        &mut window.save_default,
                        "Save this strategy as the default auto-resolve option",
                    );
                    if window.strategy != strategy_before
                        || window.save_default != save_default_before
                    {
                        mode_changed = true;
                    }
                    let over_limit = selected > RESOLVE_AUTO_LIMIT;
                    if over_limit {
                        ui.label(
                            RichText::new(format!(
                                "{selected} files exceed the auto-resolve limit of {}; use \
                                 the Interactive page.",
                                RESOLVE_AUTO_LIMIT
                            ))
                            .color(Color32::from_rgb(0xE0, 0xB0, 0x40)),
                        );
                    }
                    let idle = self.busy.is_none() && !window.previewing && !window.applying;
                    let risk_paths: Vec<String> = window
                        .records
                        .iter()
                        .filter(|record| record.selected && !record.resolved)
                        .map(|record| record.depot.clone())
                        .collect();
                    if self.resolve_re_add_risk(&window, &risk_paths) {
                        ui.label(
                            RichText::new(
                                "Some selected files are branches/integrates or pending adds; \
                                 resolving may re-add them to the changelist.",
                            )
                            .color(Color32::from_rgb(0xE0, 0xB0, 0x40)),
                        );
                    }
                    if !window.resolved.is_empty() {
                        ui.separator();
                        ui.label(RichText::new(format!(
                            "Resolved in this session ({})",
                            window.resolved.len()
                        ))
                        .strong());
                        for record in &window.resolved {
                            ui.label(
                                RichText::new(format!(
                                    "{}  [{}]",
                                    record.depot, record.resolved_by
                                ))
                                .monospace()
                                .size(10.0)
                                .color(DIFF_ADD),
                            );
                        }
                    }
                    let disabled_reason = if selected == 0 {
                        "Select at least one unresolved file."
                    } else if over_limit {
                        "Too many files for auto resolve; use Interactive."
                    } else if !idle {
                        "Wait for the current operation to finish."
                    } else {
                        ""
                    };
                    ui.add_space(6.0);
                    ui.horizontal(|ui| {
                        if ui
                            .add_enabled(
                                idle && selected > 0 && !over_limit,
                                egui::Button::new("Do Auto Resolve"),
                            )
                            .on_disabled_hover_text(disabled_reason)
                            .clicked()
                        {
                            let risk = self.resolve_re_add_risk(&window, &risk_paths);
                            let warning = if risk {
                                Some(
                                    "Resolving these files may re-add them to the pending \
                                     changelist."
                                        .to_string(),
                                )
                            } else {
                                None
                            };
                            window.confirm = Some(ResolveConfirm {
                                title: "Auto Resolve".to_string(),
                                message: format!(
                                    "Apply '{}' to {selected} selected file(s)?",
                                    window.strategy.short()
                                ),
                                warning,
                                action: ResolveConfirmAction::Auto,
                            });
                        }
                    });
                } else {
                    let unresolved_indices: Vec<usize> = window
                        .records
                        .iter()
                        .enumerate()
                        .filter(|(_, record)| !record.resolved)
                        .map(|(index, _)| index)
                        .collect();
                    let current_position = unresolved_indices
                        .iter()
                        .position(|index| Some(*index) == window.selected);
                    ui.horizontal(|ui| {
                        if ui
                            .add_enabled(
                                current_position
                                    .map(|position| position > 0)
                                    .unwrap_or(false),
                                egui::Button::new("◀ Previous"),
                            )
                            .on_hover_text("Previous unresolved file")
                            .clicked()
                        {
                            if let Some(position) = current_position {
                                if position > 0 {
                                    next_selection = Some(unresolved_indices[position - 1]);
                                }
                            }
                        }
                        if ui
                            .add_enabled(
                                current_position
                                    .map(|position| position + 1 < unresolved_indices.len())
                                    .unwrap_or(false),
                                egui::Button::new("Next ▶"),
                            )
                            .on_hover_text("Next unresolved file")
                            .clicked()
                        {
                            if let Some(position) = current_position {
                                if position + 1 < unresolved_indices.len() {
                                    next_selection = Some(unresolved_indices[position + 1]);
                                }
                            }
                        }
                        if let Some(position) = current_position {
                            ui.label(format!(
                                "Conflict {} of {}",
                                position + 1,
                                unresolved_indices.len()
                            ));
                        } else if window.records.is_empty() {
                            ui.label(RichText::new("No resolve records").color(TEXT_DIM));
                        } else {
                            ui.label(
                                RichText::new("All listed files are resolved").color(DIFF_ADD),
                            );
                        }
                        ui.separator();
                        let combined = window.diff_combined;
                        if ui.selectable_label(combined, "Combined").clicked() && !combined {
                            window.diff_combined = true;
                            mode_changed = true;
                        }
                        if ui
                            .selectable_label(!combined, "Side-by-side")
                            .clicked()
                            && combined
                        {
                            window.diff_combined = false;
                            mode_changed = true;
                        }
                        let mut whitespace = window.diff_whitespace;
                        let before = whitespace;
                        egui::ComboBox::from_id_salt("resolve-whitespace")
                            .selected_text(whitespace.label())
                            .width(190.0)
                            .show_ui(ui, |ui| {
                                for mode in DiffWhitespace::ALL {
                                    ui.selectable_value(&mut whitespace, mode, mode.label());
                                }
                            });
                        if whitespace != before {
                            window.diff_whitespace = whitespace;
                            if let Some(index) = window.selected {
                                if let Some(record) = window.records.get_mut(index) {
                                    let (rows, chunks, added, removed) =
                                        build_diff_view(&record.diff_raw, whitespace);
                                    record.diff_rows = rows;
                                    record.diff_chunks = chunks;
                                    record.diff_added = added;
                                    record.diff_removed = removed;
                                }
                            }
                            mode_changed = true;
                        }
                    });

                    let area = ui.available_rect_before_wrap();
                    let total_width = area.width().max(300.0);
                    let height = (ui.available_height() - 4.0).max(220.0);
                    let left_width = (window.split * total_width).clamp(180.0, 460.0);
                    let right_width = (total_width - left_width - 6.0).max(200.0);
                    let start_x = area.left();
                    ui.horizontal_top(|ui| {
                        ui.allocate_ui_with_layout(
                            Vec2::new(left_width, height),
                            Layout::top_down(Align::Min),
                            |ui| {
                                ui.label(RichText::new("Resolve records").strong());
                                egui::ScrollArea::vertical()
                                    .id_salt("resolve-record-list")
                                    .max_height(height - 24.0)
                                    .auto_shrink([false, false])
                                    .show(ui, |ui| {
                                        if window.records.is_empty() {
                                            ui.label(
                                                RichText::new(
                                                    "No records. Preview or merge a file first.",
                                                )
                                                .color(TEXT_DIM),
                                            );
                                        }
                                        for (index, record) in
                                            window.records.iter().enumerate()
                                        {
                                            let action = if record.action.is_empty() {
                                                "?"
                                            } else {
                                                record.action.as_str()
                                            };
                                            let label = format!(
                                                "{}  [{action}]{}",
                                                basename(&record.depot),
                                                if record.resolved { "  ✓" } else { "" }
                                            );
                                            let response = ui.selectable_label(
                                                window.selected == Some(index),
                                                RichText::new(label).monospace().size(11.0),
                                            );
                                            if response.clicked() {
                                                next_selection = Some(index);
                                            }
                                            if record.synthetic {
                                                ui.label(
                                                    RichText::new("  candidate from pending list")
                                                        .size(9.0)
                                                        .color(ACCENT),
                                                );
                                            }
                                            if let Some(result) = &record.result {
                                                ui.label(
                                                    RichText::new(format!("  {result}"))
                                                        .size(9.0)
                                                        .color(if record.resolved {
                                                            DIFF_ADD
                                                        } else {
                                                            TEXT_DIM
                                                        }),
                                                );
                                            }
                                        }
                                        if !window.resolved.is_empty() {
                                            ui.separator();
                                            ui.label(
                                                RichText::new(format!(
                                                    "Resolved ({})",
                                                    window.resolved.len()
                                                ))
                                                .strong(),
                                            );
                                            for record in &window.resolved {
                                                ui.label(
                                                    RichText::new(&record.depot)
                                                        .monospace()
                                                        .size(9.0)
                                                        .color(DIFF_ADD),
                                                );
                                            }
                                        }
                                    });
                            },
                        );
                        let (divider, divider_response) = ui.allocate_exact_size(
                            Vec2::new(6.0, height),
                            Sense::drag(),
                        );
                        ui.painter().rect_filled(divider, 0.0, DIVIDER);
                        if divider_response.hovered() {
                            ui.ctx().set_cursor_icon(CursorIcon::ResizeHorizontal);
                        }
                        if divider_response.dragged() {
                            if let Some(position) =
                                ui.input(|input| input.pointer.interact_pos())
                            {
                                window.split =
                                    ((position.x - start_x) / total_width).clamp(0.18, 0.55);
                                split_changed = true;
                            }
                        }
                        ui.allocate_ui_with_layout(
                            Vec2::new(right_width, height),
                            Layout::top_down(Align::Min),
                            |ui| {
                                let Some(index) = window
                                    .selected
                                    .filter(|index| *index < window.records.len())
                                else {
                                    ui.label(
                                        RichText::new(
                                            "Select a resolve record to see its diff and actions.",
                                        )
                                        .color(TEXT_DIM),
                                    );
                                    return;
                                };
                                let idle = self.busy.is_none()
                                    && !window.previewing
                                    && !window.applying;
                                let combined = window.diff_combined;
                                let mut diff_split = window.diff_split;
                                let mut diff_changed = false;
                                let mut detail_confirm: Option<ResolveConfirm> = None;
                                let mut detail_request_diff = false;
                                let re_add_risk = self.resolve_re_add_risk(
                                    &window,
                                    &[window.records[index].depot.clone()],
                                );
                                {
                                    let record = &mut window.records[index];
                                    ui.horizontal(|ui| {
                                        ui.label(
                                            RichText::new(&record.depot)
                                                .monospace()
                                                .size(12.0)
                                                .color(TEXT),
                                        );
                                        if record.resolved {
                                            ui.label(
                                                RichText::new(format!(
                                                    "resolved ({})",
                                                    record.resolved_by
                                                ))
                                                .color(DIFF_ADD),
                                            );
                                        }
                                    });
                                    if !record.source.is_empty() {
                                        ui.label(
                                            RichText::new(format!(
                                                "Reported source: {}. The embedded diff uses depot \
                                                 head vs workspace because the client core cannot \
                                                 diff an arbitrary from-file against the workspace.",
                                                record.source
                                            ))
                                            .size(10.0)
                                            .color(TEXT_DIM),
                                        );
                                    }
                                    ui.horizontal(|ui| {
                                        ui.add_enabled(
                                            false,
                                            egui::Button::new("Run Merge Tool"),
                                        )
                                        .on_disabled_hover_text(
                                            "The client core does not expose external merge-tool \
                                             associations or a resolve-file handoff.",
                                        );
                                        ui.add_enabled(
                                            false,
                                            egui::Button::new("Additional Actions"),
                                        )
                                        .on_disabled_hover_text(
                                            "No additional resolve actions are exposed by this \
                                             client core.",
                                        );
                                        if ui
                                            .add_enabled(
                                                idle && !record.diff_loading,
                                                egui::Button::new("Reload Diff"),
                                            )
                                            .on_disabled_hover_text(
                                                "Wait for the current operation to finish.",
                                            )
                                            .clicked()
                                        {
                                            detail_request_diff = true;
                                        }
                                    });
                                    let local = if record.local.is_empty() {
                                        self.resolve_local_for(&record.depot)
                                    } else {
                                        record.local.clone()
                                    };
                                    let unsaved = record.merged_dirty;
                                    ui.horizontal(|ui| {
                                        if ui
                                            .add_enabled(
                                                idle
                                                    && !record.merged_binary
                                                    && !record.diff_binary,
                                                egui::Button::new("Accept Source"),
                                            )
                                            .on_disabled_hover_text(
                                                if record.merged_binary || record.diff_binary {
                                                    "Binary content is not written by the text \
                                                     resolve view."
                                                } else {
                                                    "Wait for the current operation to finish."
                                                },
                                            )
                                            .clicked()
                                        {
                                            detail_confirm = Some(ResolveConfirm {
                                                title: "Accept Source".to_string(),
                                                message: format!(
                                                    "Replace the workspace file with the source \
                                                     revision content and mark it resolved?\n\n\
                                                     {}\n{local}",
                                                    record.depot
                                                ),
                                                warning: if unsaved {
                                                    Some(
                                                        "The in-app merged buffer has unsaved \
                                                         edits that will be discarded."
                                                            .to_string(),
                                                    )
                                                } else {
                                                    None
                                                },
                                                action: ResolveConfirmAction::Accept {
                                                    depot: record.depot.clone(),
                                                    side: ResolveAccept::Source,
                                                },
                                            });
                                        }
                                        if ui
                                            .add_enabled(idle, egui::Button::new("Accept Target"))
                                            .on_disabled_hover_text(
                                                "Wait for the current operation to finish.",
                                            )
                                            .clicked()
                                        {
                                            detail_confirm = Some(ResolveConfirm {
                                                title: "Accept Target".to_string(),
                                                message: format!(
                                                    "Keep the workspace/target content and mark \
                                                     this file resolved?\n\n{}",
                                                    record.depot
                                                ),
                                                warning: if unsaved {
                                                    Some(
                                                        "The in-app merged buffer has unsaved \
                                                         edits that will be discarded."
                                                            .to_string(),
                                                    )
                                                } else {
                                                    None
                                                },
                                                action: ResolveConfirmAction::Accept {
                                                    depot: record.depot.clone(),
                                                    side: ResolveAccept::Target,
                                                },
                                            });
                                        }
                                        if ui
                                            .add_enabled(
                                                idle && !record.merged_binary,
                                                egui::Button::new("Accept Merged"),
                                            )
                                            .on_disabled_hover_text(if record.merged_binary {
                                                "The workspace file is binary, too large, or not \
                                                 valid UTF-8."
                                            } else {
                                                "Wait for the current operation to finish."
                                            })
                                            .clicked()
                                        {
                                            detail_confirm = Some(ResolveConfirm {
                                                title: "Accept Merged".to_string(),
                                                message: format!(
                                                    "{} the merged buffer and mark this file \
                                                     resolved?\n\n{}",
                                                    if record.merged_dirty {
                                                        "Write"
                                                    } else {
                                                        "Keep the current workspace content as"
                                                    },
                                                    record.depot
                                                ),
                                                warning: if unsaved {
                                                    Some(
                                                        "This confirms the merged content shown \
                                                         in the editor below."
                                                            .to_string(),
                                                    )
                                                } else {
                                                    None
                                                },
                                                action: ResolveConfirmAction::Accept {
                                                    depot: record.depot.clone(),
                                                    side: ResolveAccept::Merged,
                                                },
                                            });
                                        }
                                    });
                                    if re_add_risk && !record.resolved {
                                        ui.label(
                                            RichText::new(
                                                "This file is a branch/integrate or pending add; \
                                                 resolving may re-add it to the changelist.",
                                            )
                                            .color(Color32::from_rgb(0xE0, 0xB0, 0x40)),
                                        );
                                    }
                                    if record.diff_loading {
                                        ui.horizontal(|ui| {
                                            ui.spinner();
                                            ui.label(
                                                RichText::new("Loading source/target diff…")
                                                    .color(TEXT_DIM),
                                            );
                                        });
                                    }
                                    if let Some(error) = &record.diff_error {
                                        ui.label(RichText::new(error).color(DIFF_REMOVE));
                                    }
                                    if record.diff_truncated {
                                        ui.label(
                                            RichText::new(format!(
                                                "Diff truncated at {} lines / {} MiB.",
                                                DIFF_MAX_LINES,
                                                DIFF_MAX_BYTES / (1024 * 1024)
                                            ))
                                            .color(ACCENT),
                                        );
                                    } else if let Some(note) = &record.diff_note {
                                        ui.label(RichText::new(note).color(TEXT_DIM));
                                    }
                                    if record.diff_binary {
                                        ui.label(
                                            RichText::new(
                                                "Binary file: a text resolve diff is not available.",
                                            )
                                            .color(TEXT_DIM),
                                        );
                                    }
                                    if !record.diff_rows.is_empty() {
                                        ui.label(
                                            RichText::new(format!(
                                                "Source (depot) vs Target (workspace)  +{} / −{}",
                                                record.diff_added, record.diff_removed
                                            ))
                                            .size(10.0)
                                            .color(TEXT_DIM),
                                        );
                                        let diff_height =
                                            (ui.available_height() * 0.48).clamp(120.0, 360.0);
                                        let diff_target = record.diff_scroll.take();
                                        ui.allocate_ui_with_layout(
                                            Vec2::new(ui.available_width(), diff_height),
                                            Layout::top_down(Align::Min),
                                            |ui| {
                                                diff_changed = draw_diff_rows(
                                                    ui,
                                                    &record.diff_rows,
                                                    combined,
                                                    &mut diff_split,
                                                    diff_target,
                                                    "resolve",
                                                );
                                            },
                                        );
                                    }
                                    ui.separator();
                                    ui.horizontal(|ui| {
                                        ui.label(RichText::new("Merged content").strong());
                                        ui.label(
                                            RichText::new(
                                                "editable; Accept Merged writes it to the \
                                                 workspace",
                                            )
                                            .size(10.0)
                                            .color(TEXT_DIM),
                                        );
                                    });
                                    if record.merged_binary {
                                        ui.label(
                                            RichText::new(
                                                record
                                                    .merged_note
                                                    .as_deref()
                                                    .unwrap_or(
                                                        "Merged editing is disabled for this file.",
                                                    ),
                                            )
                                            .color(TEXT_DIM),
                                        );
                                    } else if let Some(note) = record.merged_note.clone() {
                                        ui.label(RichText::new(note).color(TEXT_DIM));
                                        ui.add(
                                            egui::TextEdit::multiline(&mut record.merged)
                                                .code_editor()
                                                .desired_rows(6)
                                                .desired_width(f32::INFINITY),
                                        );
                                        if record.merged_dirty {
                                            ui.label(
                                                RichText::new("Unsaved merged edits")
                                                    .color(Color32::from_rgb(0xE0, 0xB0, 0x40)),
                                            );
                                        }
                                    } else {
                                        let response = ui.add(
                                            egui::TextEdit::multiline(&mut record.merged)
                                                .code_editor()
                                                .desired_rows(6)
                                                .desired_width(f32::INFINITY),
                                        );
                                        if response.changed() {
                                            record.merged_dirty = true;
                                        }
                                    }
                                    if record.diff_rows.is_empty()
                                        && !record.diff_loading
                                        && record.diff_note.is_none()
                                        && record.diff_error.is_none()
                                        && self.busy.is_none()
                                    {
                                        detail_request_diff = true;
                                    }
                                }
                                if diff_changed {
                                    window.diff_split = diff_split;
                                    split_changed = true;
                                }
                                if let Some(confirm) = detail_confirm {
                                    window.confirm = Some(confirm);
                                }
                                if detail_request_diff {
                                    if let Some(record) = window.records.get(index) {
                                        request_diff = Some(record.depot.clone());
                                    }
                                }
                            },
                        );
                    });
                }
            });

        if close_clicked {
            open = false;
        }
        if !open {
            let resolve_busy = matches!(
                self.busy,
                Some(Job::ResolvePreview)
                    | Some(Job::ResolveApply)
                    | Some(Job::ResolveDiff)
                    | Some(Job::ResolvePrintSource)
            );
            if resolve_busy || window.previewing || window.applying {
                window.open = true;
                window.error = Some(
                    "An operation is running; wait for it to finish before closing.".to_string(),
                );
            } else if window.confirm.is_some() {
                window.open = true;
            } else if resolve_has_unsaved(&window) {
                window.open = true;
                window.confirm = Some(ResolveConfirm {
                    title: "Discard merged edits?".to_string(),
                    message:
                        "The merged editor contains edits that have not been accepted. Close the \
                         Resolve window and discard them?"
                            .to_string(),
                    warning: None,
                    action: ResolveConfirmAction::Close,
                });
            } else {
                window.open = false;
            }
        } else {
            window.open = true;
        }

        if let Some(confirm) = window.confirm.take() {
            let mut apply = false;
            let mut cancel = false;
            egui::Window::new(confirm.title.clone())
                .id(Id::new("resolve-confirm"))
                .collapsible(false)
                .resizable(false)
                .default_width(460.0)
                .show(ctx, |ui| {
                    ui.label(confirm.message.as_str());
                    if let Some(warning) = &confirm.warning {
                        ui.add_space(4.0);
                        ui.label(
                            RichText::new(warning)
                                .color(Color32::from_rgb(0xE0, 0xB0, 0x40)),
                        );
                    }
                    ui.add_space(8.0);
                    ui.horizontal(|ui| {
                        if ui.button("Yes").clicked() {
                            apply = true;
                        }
                        if ui.button("Cancel").clicked() {
                            cancel = true;
                        }
                    });
                });
            if apply {
                match confirm.action {
                    ResolveConfirmAction::Auto => request_auto = true,
                    ResolveConfirmAction::Accept { depot, side } => {
                        request_accept = Some((depot, side));
                    }
                    ResolveConfirmAction::Close => {
                        window.open = false;
                    }
                }
            } else if !cancel {
                window.confirm = Some(confirm);
            }
        }

        let geometry_changed = response
            .map(|inner| {
                let rect = inner.response.rect;
                let changed = window
                    .geometry
                    .map(|old| {
                        (old.min - rect.min).length() > 0.5
                            || (old.size() - rect.size()).length() > 0.5
                    })
                    .unwrap_or(true);
                if changed {
                    window.geometry = Some(rect);
                }
                changed
            })
            .unwrap_or(false);

        let keep_open = window.open;
        self.resolve = window;
        if mode_changed || split_changed || geometry_changed {
            self.mark_ui_dirty();
        }
        if !keep_open {
            return;
        }
        if let Some(index) = next_selection {
            if index < self.resolve.records.len() {
                self.resolve.selected = Some(index);
                let depot = self.resolve.records[index].depot.clone();
                self.start_resolve_diff(&depot);
            }
        }
        if request_preview {
            self.start_resolve_preview(false);
        }
        if request_resolved_preview {
            if self.resolve.page != ResolvePage::Interactive {
                self.resolve.page = ResolvePage::Interactive;
                self.mark_ui_dirty();
            }
            self.start_resolve_preview(true);
        }
        if let Some((depot, side)) = request_accept {
            self.apply_resolve_accept(&depot, side);
        }
        if request_auto {
            self.apply_resolve_auto();
        }
        if next_selection.is_none() {
            if let Some(depot) = request_diff {
                self.start_resolve_diff(&depot);
            }
        }
    }

    // -----------------------------------------------------------------------
    // Log + status popups
    // -----------------------------------------------------------------------

    fn bottom_panel(&mut self, ctx: &egui::Context) {
        if !self.show_log && !self.dashboard_open {
            return;
        }
        egui::TopBottomPanel::bottom("log_panel")
            .exact_height(self.bottom_height.clamp(120.0, 620.0))
            .frame(
                egui::Frame::none()
                    .fill(BG)
                    .inner_margin(egui::Margin::ZERO),
            )
            .show(ctx, |ui| {
                let rect = ui.max_rect();
                let strip = Rect::from_min_size(rect.min, Vec2::new(rect.width(), 39.0));
                let painter = ui.painter();
                let mut x = strip.left();
                if self.show_log {
                    let tab_rect =
                        Rect::from_min_size(Pos2::new(x, strip.top()), Vec2::new(101.0, 39.0));
                    let tab_response =
                        ui.interact(tab_rect, Id::new("log-tab"), Sense::click());
                    let active = self.bottom_tab == BottomTab::Log;
                    if active {
                        painter.rect_filled(tab_rect, 0.0, BG_RAISED);
                        painter.rect_filled(
                            Rect::from_min_size(
                                Pos2::new(tab_rect.left(), tab_rect.bottom() - 2.0),
                                Vec2::new(tab_rect.width(), 2.0),
                            ),
                            0.0,
                            ACCENT,
                        );
                    }
                    icon_image("log", 16.0).paint_at(
                        ui,
                        Rect::from_center_size(
                            Pos2::new(tab_rect.left() + 18.0, tab_rect.center().y),
                            Vec2::splat(16.0),
                        ),
                    );
                    painter.text(
                        Pos2::new(tab_rect.left() + 32.0, tab_rect.center().y),
                        Align2::LEFT_CENTER,
                        "Log",
                        FontId::proportional(13.0),
                        if active { TEXT } else { TEXT_DIM },
                    );
                    if active {
                        let close_rect = Rect::from_center_size(
                            Pos2::new(tab_rect.right() - 16.0, tab_rect.center().y),
                            Vec2::splat(16.0),
                        );
                        painter.circle_filled(close_rect.center(), 7.0, DIVIDER);
                        painter.text(
                            close_rect.center(),
                            Align2::CENTER_CENTER,
                            "×",
                            FontId::proportional(11.0),
                            TEXT_SOFT,
                        );
                        let close_response =
                            ui.interact(close_rect, Id::new("log-close"), Sense::click());
                        if close_response.clicked() {
                            self.show_log = false;
                            if self.dashboard_open {
                                self.bottom_tab = BottomTab::Dashboard;
                            }
                        }
                    }
                    if tab_response.clicked() {
                        self.bottom_tab = BottomTab::Log;
                    }
                    if tab_response.secondary_clicked() {
                        let pointer = ui
                            .input(|input| input.pointer.interact_pos())
                            .unwrap_or(tab_rect.center());
                        self.context = Some(CtxMenu {
                            pos: pointer,
                            kind: CtxKind::LogTab,
                            target: "Log".to_string(),
                            name: "Log".to_string(),
                            workspace_path: String::new(),
                            depot_path: String::new(),
                            tracked: false,

                            paths: Vec::new(),
                            change: None,
                            submenu: Vec::new(),
                        });
                    }
                    x += 101.0;
                }
                if self.dashboard_open {
                    let tab_rect =
                        Rect::from_min_size(Pos2::new(x, strip.top()), Vec2::new(120.0, 39.0));
                    let tab_response =
                        ui.interact(tab_rect, Id::new("dashboard-tab"), Sense::click());
                    let active = self.bottom_tab == BottomTab::Dashboard;
                    if active {
                        painter.rect_filled(tab_rect, 0.0, BG_RAISED);
                        painter.rect_filled(
                            Rect::from_min_size(
                                Pos2::new(tab_rect.left(), tab_rect.bottom() - 2.0),
                                Vec2::new(tab_rect.width(), 2.0),
                            ),
                            0.0,
                            ACCENT,
                        );
                    }
                    icon_image("dashboard", 16.0).paint_at(
                        ui,
                        Rect::from_center_size(
                            Pos2::new(tab_rect.left() + 18.0, tab_rect.center().y),
                            Vec2::splat(16.0),
                        ),
                    );
                    painter.text(
                        Pos2::new(tab_rect.left() + 32.0, tab_rect.center().y),
                        Align2::LEFT_CENTER,
                        "Dashboard",
                        FontId::proportional(13.0),
                        if active { TEXT } else { TEXT_DIM },
                    );
                    if active {
                        let close_rect = Rect::from_center_size(
                            Pos2::new(tab_rect.right() - 16.0, tab_rect.center().y),
                            Vec2::splat(16.0),
                        );
                        painter.circle_filled(close_rect.center(), 7.0, DIVIDER);
                        painter.text(
                            close_rect.center(),
                            Align2::CENTER_CENTER,
                            "×",
                            FontId::proportional(11.0),
                            TEXT_SOFT,
                        );
                        let close_response = ui.interact(
                            close_rect,
                            Id::new("dashboard-close"),
                            Sense::click(),
                        );
                        if close_response.clicked() {
                            self.dashboard_open = false;
                            self.bottom_tab = BottomTab::Log;
                        }
                    }
                    if tab_response.clicked() {
                        self.bottom_tab = BottomTab::Dashboard;
                    }
                }
                painter.line_segment(
                    [
                        Pos2::new(strip.left(), strip.bottom() - 0.5),
                        Pos2::new(strip.right(), strip.bottom() - 0.5),
                    ],
                    Stroke::new(1.0_f32, HAIRLINE),
                );
                let body = Rect::from_min_max(
                    Pos2::new(rect.left(), strip.bottom()),
                    rect.right_bottom(),
                );
                if self.bottom_tab == BottomTab::Dashboard && self.dashboard_open {
                    self.draw_dashboard(ui, body);
                } else if self.show_log {
                    self.draw_log_body(ui, body);
                }
            });
    }

    fn log_splitter(&mut self, ctx: &egui::Context) {
        if !self.show_log && !self.dashboard_open {
            return;
        }
        egui::TopBottomPanel::bottom("log_splitter")
            .exact_height(8.0)
            .frame(egui::Frame::none().fill(DIVIDER).inner_margin(egui::Margin::ZERO))
            .show(ctx, |ui| {
                let rect = ui.max_rect();
                ui.painter().rect_filled(rect, 0.0, DIVIDER);
                let center = rect.center();
                for index in 0..6 {
                    ui.painter().rect_filled(
                        Rect::from_center_size(
                            Pos2::new(center.x - 10.0 + index as f32 * 4.0, center.y),
                            Vec2::new(2.0, 2.0),
                        ),
                        0.0,
                        Color32::from_rgb(0x9A, 0x9A, 0x9A),
                    );
                }
                let response = ui.interact(
                    rect,
                    Id::new("log-splitter"),
                    Sense::drag(),
                );
                if response.dragged() {
                    let delta = ui.input(|input| input.pointer.delta().y);
                    self.bottom_height = (self.bottom_height - delta).clamp(120.0, 620.0);
                    self.mark_ui_dirty();
                    ui.ctx().set_cursor_icon(CursorIcon::ResizeVertical);
                }
            });
    }

    fn draw_log_body(&mut self, ui: &mut egui::Ui, body: Rect) {
        let body_response = ui.interact(body, Id::new("log-body"), Sense::click());
        if body_response.secondary_clicked() {
            let pointer = ui
                .input(|input| input.pointer.interact_pos())
                .unwrap_or(body.center());
            self.context = Some(CtxMenu {
                pos: pointer,
                kind: CtxKind::LogArea,
                target: String::new(),
                name: String::new(),
                workspace_path: String::new(),
                depot_path: String::new(),
                tracked: false,

                paths: Vec::new(),
                change: None,
                submenu: Vec::new(),
            });
        }
        let filter = self.log_filter.to_lowercase();
        ui.painter().rect_filled(body, 0.0, BG);
        let child = ui.allocate_new_ui(
            egui::UiBuilder::new()
                .max_rect(body.shrink2(Vec2::new(14.0, 6.0)))
                .layout(Layout::top_down(Align::Min)),
            |ui| {
                ui.set_width(body.width() - 28.0);
                egui::ScrollArea::vertical()
                    .auto_shrink([false, false])
                    .stick_to_bottom(true)
                    .show(ui, |ui| {
                        ui.set_width(body.width() - 28.0);
                        let lines: Vec<&LogLine> = self
                            .log
                            .iter()
                            .filter(|line| {
                                filter.is_empty()
                                    || line.text.to_lowercase().contains(&filter)
                            })
                            .collect();
                        if lines.is_empty() {
                            ui.label(egui::RichText::new("").font(FontId::monospace(12.0)));
                        }
                        for line in lines {
                            let color = if line.error { RED } else { LOG_TEXT };
                            ui.label(
                                egui::RichText::new(&line.text)
                                    .font(FontId::monospace(12.0))
                                    .color(color),
                            );
                        }
                    });
            },
        );
        let _ = child.response;
    }

    fn draw_dashboard(&mut self, ui: &mut egui::Ui, body: Rect) {
        let painter = ui.painter();
        painter.rect_filled(body, 0.0, BG);
        let x = body.left() + 10.0;
        painter.text(
            Pos2::new(x, body.top() + 9.0),
            Align2::LEFT_CENTER,
            format!("Workspace folder: {}", if self.demo_mode() { DEMO_ROOT } else { &self.cwd }),
            FontId::proportional(13.0),
            TEXT_SOFT,
        );
        painter.text(
            Pos2::new(x, body.top() + 35.0),
            Align2::LEFT_CENTER,
            "Dashboard last updated: 2026-11-23T22:18:05",
            FontId::proportional(13.0),
            TEXT_SOFT,
        );
        let link_x = x + text_width(ui.ctx(), "Dashboard last updated: 2026-11-23T22:18:05 ", 13.0);
        let link_rect = Rect::from_min_size(Pos2::new(link_x, body.top() + 25.0), Vec2::new(80.0, 20.0));
        let link = ui.interact(link_rect, Id::new("dashboard-update"), Sense::click());
        painter.text(
            Pos2::new(link_x, body.top() + 35.0),
            Align2::LEFT_CENTER,
            "Update now",
            FontId::proportional(13.0),
            ACCENT,
        );
        link.on_hover_text("Update the dashboard");
        painter.text(
            Pos2::new(x, body.top() + 54.0),
            Align2::LEFT_CENTER,
            "Tasks: No tasks available",
            FontId::proportional(13.0),
            TEXT_SOFT,
        );
        painter.text(
            Pos2::new(x + 296.0, body.top() + 54.0),
            Align2::LEFT_CENTER,
            "Folder status: All files are at the latest revision.",
            FontId::proportional(13.0),
            TEXT_SOFT,
        );
        let header = Rect::from_min_size(
            Pos2::new(body.left(), body.top() + 67.0),
            Vec2::new(body.width(), 23.0),
        );
        paint_table_header(&painter, header);
        let columns = [
            ("Change", 100.0),
            ("Potential Conflicts", 200.0),
            ("Date Submitted", 150.0),
            ("Submitted By", 150.0),
            ("Description", (body.width() - 600.0).max(100.0)),
        ];
        let mut cx = header.left();
        for (title, width) in columns {
            painter.with_clip_rect(header).text(
                Pos2::new(cx + 8.0, header.center().y),
                Align2::LEFT_CENTER,
                truncate_text(ui.ctx(), title, 12.0, width - 14.0),
                FontId::new(12.0, bold_family()),
                HEADER_TEXT,
            );
            cx += width;
        }
        let row = Rect::from_min_size(
            Pos2::new(body.left(), header.bottom()),
            Vec2::new(body.width(), 21.0),
        );
        painter.with_clip_rect(row).text(
            Pos2::new(row.left() + 8.0, row.center().y),
            Align2::LEFT_CENTER,
            truncate_text(ui.ctx(), "No Items Available", 13.0, 92.0),
            FontId::proportional(13.0),
            TEXT_DIM,
        );
    }

    fn draw_activity_popup(&mut self, ctx: &egui::Context) {
        if !self.activity_open {
            return;
        }
        let entries: Vec<ActivityEntry> = self
            .activity
            .iter()
            .rev()
            .take(ACTIVITY_POPUP_ROWS)
            .cloned()
            .collect();
        let total = self.activity.len();
        let queued = self.queued.len();
        let busy = self.busy.is_some();
        let last_refresh = self.last_refresh;
        let height = 30.0
            + if entries.is_empty() {
                52.0
            } else {
                entries.len() as f32 * 36.0
            }
            + 34.0
            + 8.0;
        let pos = Pos2::new(
            ctx.screen_rect().right() - 398.0 - 36.0,
            ctx.screen_rect().bottom() - 24.0 - height - 8.0,
        );
        let mut rect = Rect::ZERO;
        let mut clear_requested = false;
        egui::Area::new(Id::new("activity-popup"))
            .order(egui::Order::Foreground)
            .fixed_pos(pos)
            .constrain(true)
            .show(ctx, |ui| {
                let (area, _) = ui.allocate_exact_size(Vec2::new(398.0, height), Sense::hover());
                rect = area;
                let painter = ui.painter().clone();
                painter.rect_filled(area, 0.0, ACTIVITY_BG);
                painter.rect_stroke(area, 0.0, Stroke::new(1.0_f32, HAIRLINE_DARK));

                painter.text(
                    Pos2::new(area.left() + 10.0, area.top() + 15.0),
                    Align2::LEFT_CENTER,
                    "Activity",
                    FontId::new(12.0, bold_family()),
                    TEXT,
                );
                painter.text(
                    Pos2::new(area.right() - 60.0, area.top() + 15.0),
                    Align2::RIGHT_CENTER,
                    format!("{total} command(s)"),
                    FontId::proportional(10.5),
                    TEXT_MUTED,
                );
                let clear_rect = Rect::from_min_size(
                    Pos2::new(area.right() - 52.0, area.top() + 5.0),
                    Vec2::new(42.0, 20.0),
                );
                let clear = ui.interact(
                    clear_rect,
                    Id::new("activity-clear"),
                    Sense::click(),
                );
                if clear.hovered() && !busy {
                    painter.rect_filled(clear_rect, 1.0, HOVER);
                }
                painter.text(
                    clear_rect.center(),
                    Align2::CENTER_CENTER,
                    "Clear",
                    FontId::proportional(10.5),
                    if busy { TEXT_DISABLED } else { TEXT_DIM },
                );
                let clear = clear.on_hover_text(if busy {
                    "Clear the activity history after the running command finishes."
                } else {
                    "Clear the activity history"
                });
                if clear.clicked() && !busy {
                    clear_requested = true;
                }

                let mut y = area.top() + 30.0;
                if entries.is_empty() {
                    painter.text(
                        Pos2::new(area.left() + 12.0, y + 10.0),
                        Align2::LEFT_CENTER,
                        "No command activity yet.",
                        FontId::proportional(13.0),
                        TEXT_DIM,
                    );
                    painter.text(
                        Pos2::new(area.left() + 12.0, y + 29.0),
                        Align2::LEFT_CENTER,
                        "Commands appear here with status, duration and item counts.",
                        FontId::proportional(10.5),
                        TEXT_MUTED,
                    );
                } else {
                    let spinner = ["|", "/", "-", "\\"];
                    let frame = ((ctx.input(|input| input.time) * 8.0) as usize) % spinner.len();
                    for entry in &entries {
                        let row = Rect::from_min_size(
                            Pos2::new(area.left() + 4.0, y),
                            Vec2::new(area.width() - 22.0, 36.0),
                        );
                        let response = ui.interact(
                            row,
                            Id::new(("activity-row", entry.id)),
                            Sense::click(),
                        );
                        if response.hovered() {
                            painter.rect_filled(row, 1.0, HOVER);
                        }
                        let icon = Pos2::new(row.left() + 12.0, row.center().y);
                        match entry.state {
                            ActivityState::Running => {
                                painter.circle_filled(icon, 7.0, Color32::from_rgb(0x2A, 0x4F, 0x66));
                                painter.text(
                                    icon,
                                    Align2::CENTER_CENTER,
                                    spinner[frame],
                                    FontId::proportional(11.0),
                                    ACCENT,
                                );
                            }
                            ActivityState::Ok if entry.warnings > 0 => {
                                painter.circle_filled(icon, 7.0, Color32::from_rgb(0x6B, 0x5A, 0x1A));
                                painter.text(
                                    icon,
                                    Align2::CENTER_CENTER,
                                    "!",
                                    FontId::proportional(10.0),
                                    Color32::from_rgb(0xE8, 0xC9, 0x5A),
                                );
                            }
                            ActivityState::Ok => {
                                painter.circle_filled(icon, 7.0, Color32::from_rgb(0x2E, 0x6B, 0x1A));
                                painter.text(
                                    icon,
                                    Align2::CENTER_CENTER,
                                    "✓",
                                    FontId::proportional(10.0),
                                    Color32::from_rgb(0x7F, 0xCF, 0x8A),
                                );
                            }
                            ActivityState::Error => {
                                painter.circle_filled(icon, 7.0, Color32::from_rgb(0x6B, 0x1A, 0x1A));
                                painter.text(
                                    icon,
                                    Align2::CENTER_CENTER,
                                    "!",
                                    FontId::proportional(10.0),
                                    RED,
                                );
                            }
                        }
                        painter.text(
                            Pos2::new(row.left() + 26.0, row.center().y - 7.0),
                            Align2::LEFT_CENTER,
                            truncate_text(ctx, &entry.command, 12.5, row.width() - 34.0),
                            FontId::proportional(12.5),
                            TEXT,
                        );
                        let state = match entry.state {
                            ActivityState::Running => "running",
                            ActivityState::Ok if entry.warnings > 0 => "finished with warnings",
                            ActivityState::Ok => "completed",
                            ActivityState::Error => "failed",
                        };
                        let detail = format!("{state} · {}", entry.detail());
                        painter.text(
                            Pos2::new(row.left() + 26.0, row.center().y + 9.0),
                            Align2::LEFT_CENTER,
                            truncate_text(ctx, &detail, 10.0, row.width() - 34.0),
                            FontId::proportional(10.0),
                            match entry.state {
                                ActivityState::Running => ACCENT,
                                ActivityState::Ok if entry.warnings > 0 => {
                                    Color32::from_rgb(0xE8, 0xC9, 0x5A)
                                }
                                ActivityState::Ok => TEXT_MUTED,
                                ActivityState::Error => RED,
                            },
                        );
                        let tooltip = if entry.last_output.is_empty() {
                            entry.command.clone()
                        } else {
                            format!("{}\n{}", entry.command, entry.last_output)
                        };
                        let _ = response.on_hover_text(tooltip);
                        y += 36.0;
                    }
                }

                // A slim scrollbar slot is reserved at the right edge.
                painter.rect_filled(
                    Rect::from_min_size(
                        Pos2::new(area.right() - 14.0, area.top() + 3.0),
                        Vec2::new(10.0, area.height() - 6.0),
                    ),
                    0.0,
                    Color32::from_rgb(0x3A, 0x3A, 0x3B),
                );

                let footer_y = area.bottom() - 32.0;
                painter.line_segment(
                    [
                        Pos2::new(area.left(), footer_y),
                        Pos2::new(area.right(), footer_y),
                    ],
                    Stroke::new(1.0_f32, HAIRLINE_DARK),
                );
                let refresh_text = match last_refresh {
                    Some(at) => format!("Last refresh: {}", format_age(at)),
                    None => "Last refresh: never".to_string(),
                };
                painter.text(
                    Pos2::new(area.left() + 10.0, footer_y + 16.0),
                    Align2::LEFT_CENTER,
                    truncate_text(ctx, &refresh_text, 10.5, 175.0),
                    FontId::proportional(10.5),
                    TEXT_MUTED,
                );
                if queued > 0 {
                    painter.text(
                        Pos2::new(area.right() - 82.0, footer_y + 16.0),
                        Align2::RIGHT_CENTER,
                        format!("{queued} queued"),
                        FontId::proportional(10.5),
                        ACCENT,
                    );
                }
                let cancel_rect = Rect::from_min_size(
                    Pos2::new(area.right() - 70.0, footer_y + 5.0),
                    Vec2::new(62.0, 21.0),
                );
                painter.rect_stroke(
                    cancel_rect,
                    1.0,
                    Stroke::new(1.0_f32, HAIRLINE_DARK),
                );
                painter.text(
                    cancel_rect.center(),
                    Align2::CENTER_CENTER,
                    "Cancel",
                    FontId::proportional(10.5),
                    TEXT_DISABLED,
                );
                let cancel = ui.interact(
                    cancel_rect,
                    Id::new("activity-cancel"),
                    Sense::hover(),
                );
                let _ = cancel.on_hover_text(if busy {
                    "Cancellation is not supported by the client core; wait for the command to finish."
                } else {
                    "No command is running."
                });
            });
        if clear_requested {
            self.activity.clear();
            self.active_activity = None;
        }
        if ctx.input(|input| input.pointer.any_pressed()) {
            if let Some(position) = ctx.input(|input| input.pointer.interact_pos()) {
                if !rect.contains(position) {
                    self.activity_open = false;
                }
            }
        }
    }

    fn draw_error_window(&mut self, ctx: &egui::Context) {
        if !self.errors.open {
            return;
        }
        let mut open = true;
        let total = self.errors.entries.len();
        let selected = if total == 0 {
            0
        } else {
            self.errors.selected.min(total - 1)
        };
        let entry = self.errors.entries.get(selected).cloned();
        let warnings = self
            .errors
            .entries
            .iter()
            .filter(|entry| entry.warning)
            .count();
        let mut previous = false;
        let mut next = false;
        let mut clear = false;
        let geometry = self.errors.geometry.unwrap_or_else(|| {
            Rect::from_min_size(
                Pos2::new(ERROR_DEFAULT_POS.0, ERROR_DEFAULT_POS.1),
                Vec2::new(ERROR_DEFAULT_SIZE.0, ERROR_DEFAULT_SIZE.1),
            )
        });
        let response = egui::Window::new("Errors")
            .id(Id::new("error-window"))
            .open(&mut open)
            .default_pos(geometry.min)
            .default_size([geometry.width(), geometry.height()])
            .min_size([560.0, 300.0])
            .resizable(true)
            .collapsible(false)
            .frame(dialog_frame(ctx))
            .show(ctx, |ui| {
                ui.set_min_width(520.0);
                ui.horizontal(|ui| {
                    let position = if total == 0 {
                        "No errors recorded".to_string()
                    } else {
                        format!("{} of {}", selected + 1, total)
                    };
                    ui.label(RichText::new(position).strong().color(TEXT));
                    ui.label(
                        RichText::new(format!(
                            "{} error(s), {} warning(s)",
                            total.saturating_sub(warnings),
                            warnings
                        ))
                        .color(TEXT_DIM),
                    );
                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                        if ui
                            .add_enabled(total > 0, egui::Button::new("Clear"))
                            .on_hover_text("Remove every recorded error and warning")
                            .clicked()
                        {
                            clear = true;
                        }
                        let copy = ui.add_enabled(
                            entry.is_some(),
                            egui::Button::new("Copy"),
                        );
                        if copy
                            .on_hover_text("Copy the selected error to the clipboard")
                            .clicked()
                        {
                            if let Some(entry) = &entry {
                                ui.ctx().copy_text(format!(
                                    "{}\nCommand: {}\nOccurred: {}\nSeen: {} time(s)",
                                    entry.message,
                                    entry.command,
                                    format_age(entry.at),
                                    entry.count
                                ));
                            }
                        }
                        if ui
                            .add_enabled(
                                total > 1 && selected + 1 < total,
                                egui::Button::new("Next"),
                            )
                            .on_hover_text("Show the next newer error")
                            .clicked()
                        {
                            next = true;
                        }
                        if ui
                            .add_enabled(total > 1, egui::Button::new("Previous"))
                            .on_hover_text("Show the previous older error")
                            .clicked()
                        {
                            previous = true;
                        }
                    });
                });
                ui.separator();
                if let Some(entry) = &entry {
                    ui.horizontal(|ui| {
                        let (label, color) = if entry.warning {
                            ("Warning", Color32::from_rgb(0xE8, 0xC9, 0x5A))
                        } else {
                            ("Error", RED)
                        };
                        ui.label(RichText::new(label).strong().color(color));
                        ui.label(
                            RichText::new(format!(
                                "seen {} time(s) · {}",
                                entry.count,
                                format_age(entry.at)
                            ))
                            .color(TEXT_MUTED),
                        );
                    });
                    ui.add_space(6.0);
                    ui.label(
                        RichText::new("Command")
                            .strong()
                            .size(11.0)
                            .color(TEXT_MUTED),
                    );
                    ui.label(
                        RichText::new(&entry.command)
                            .monospace()
                            .size(11.5)
                            .color(TEXT_SOFT),
                    );
                    ui.add_space(8.0);
                    ui.label(
                        RichText::new("Message")
                            .strong()
                            .size(11.0)
                            .color(TEXT_MUTED),
                    );
                    egui::ScrollArea::vertical()
                        .max_height(220.0)
                        .auto_shrink([false, false])
                        .show(ui, |ui| {
                            ui.add(
                                egui::Label::new(
                                    RichText::new(&entry.message)
                                        .monospace()
                                        .size(12.0)
                                        .color(TEXT),
                                )
                                .wrap(),
                            );
                        });
                } else {
                    ui.add_space(12.0);
                    ui.label(
                        RichText::new(
                            "No command errors have been recorded. Failed commands and server \
                             warnings appear here and remain available after the window is \
                             closed.",
                        )
                        .color(TEXT_DIM),
                    );
                }
            });
        if let Some(inner) = response {
            let rect = inner.response.rect;
            let changed = self
                .errors
                .geometry
                .map(|old| {
                    (old.min - rect.min).length() > 0.5
                        || (old.size() - rect.size()).length() > 0.5
                })
                .unwrap_or(true);
            if changed {
                self.errors.geometry = Some(rect);
                self.mark_ui_dirty();
            }
        }
        if previous && total > 0 {
            self.errors.selected = if selected == 0 {
                total - 1
            } else {
                selected - 1
            };
        }
        if next && total > 0 {
            self.errors.selected = (selected + 1) % total;
        }
        if clear {
            self.errors.entries.clear();
            self.errors.selected = 0;
            self.errors.unread = 0;
        }
        self.errors.open = self.errors.open && open;
    }

    // -----------------------------------------------------------------------
    // Context menus + simple popups
    // -----------------------------------------------------------------------

    fn draw_context_menu(&mut self, ctx: &egui::Context) {
        let Some(mut menu) = self.context.take() else {
            return;
        };
        let entries = self.context_entries(&menu);
        let mut rects = Vec::new();
        let mut submenu = std::mem::take(&mut menu.submenu);
        let width = match menu.kind {
            CtxKind::TreeFolder => 340.0,
            CtxKind::TreeFile => 300.0,
            CtxKind::FileRow => 300.0,
            CtxKind::PendingRow => 340.0,
            CtxKind::PendingFile => 300.0,
            CtxKind::StreamRow => 362.0,
            CtxKind::WorkspaceRow => 300.0,
            CtxKind::Tab => 160.0,
            CtxKind::RevisionCell => 360.0,
            CtxKind::LogTab => 160.0,
            CtxKind::LogArea => 180.0,
            CtxKind::TableHeader => 260.0,
        };
        let action = paint_menu_popup(
            ctx,
            "context",
            &entries,
            menu.pos,
            Some(width),
            &mut submenu,
            0,
            &mut rects,
        );
        menu.submenu = submenu;
        if let Some(action) = action {
            self.apply_context_action(action, &menu);
            return;
        }
        let pressed = ctx.input(|input| input.pointer.any_pressed());
        let escape = ctx.input(|input| input.key_pressed(egui::Key::Escape));
        if escape {
            return;
        }
        if pressed {
            if let Some(position) = ctx.input(|input| input.pointer.interact_pos()) {
                if !rects.iter().any(|rect| rect.contains(position)) {
                    return;
                }
            }
        }
        self.context = Some(menu);
    }

    /// Header right-click chooser. It stays open while columns are toggled and
    /// reordered, and every change is queued for the normal debounced save.
    fn draw_column_chooser(&mut self, ctx: &egui::Context) {
        let Some(chooser) = self.column_chooser else {
            return;
        };
        let columns = self.column_schema(chooser.tab, chooser.history_file);
        let mut state = self
            .column_state_for(chooser.tab, chooser.history_file)
            .to_vec();
        let mut open = true;
        let mut changed = false;
        let mut moved: Option<(String, isize)> = None;
        let mut reset = false;
        let title = if chooser.history_file {
            "Columns — History (file)"
        } else {
            "Columns"
        };
        egui::Window::new(title)
            .id(Id::new((
                "column-chooser",
                chooser.tab.index(),
                chooser.history_file,
            )))
            .fixed_pos(chooser.pos)
            .collapsible(false)
            .resizable(false)
            .open(&mut open)
            .show(ctx, |ui| {
                ui.set_min_width(300.0);
                ui.label("Show columns (in order):");
                egui::ScrollArea::vertical()
                    .max_height(380.0)
                    .show(ui, |ui| {
                        let visible_count =
                            state.iter().filter(|entry| entry.visible).count();
                        let state_len = state.len();
                        for position in 0..state_len {
                            let entry = &mut state[position];
                            let column_title = columns
                                .iter()
                                .find(|column| entry.id == column.id)
                                .map(|column| column.title)
                                .unwrap_or(entry.id.as_str());
                            ui.horizontal(|ui| {
                                let can_toggle =
                                    !(entry.visible && visible_count <= 1);
                                let mut visible = entry.visible;
                                if ui
                                    .add_enabled(
                                        can_toggle,
                                        egui::Checkbox::new(&mut visible, column_title),
                                    )
                                    .changed()
                                {
                                    entry.visible = visible;
                                    changed = true;
                                }
                                if ui
                                    .add_enabled(
                                        position > 0,
                                        egui::Button::new("◀").small(),
                                    )
                                    .on_hover_text("Move column left")
                                    .clicked()
                                {
                                    moved = Some((entry.id.clone(), -1));
                                }
                                if ui
                                    .add_enabled(
                                        position + 1 < state_len,
                                        egui::Button::new("▶").small(),
                                    )
                                    .on_hover_text("Move column right")
                                    .clicked()
                                {
                                    moved = Some((entry.id.clone(), 1));
                                }
                            });
                        }
                    });
                ui.separator();
                ui.horizontal(|ui| {
                    if ui.button("Reset to defaults").clicked() {
                        reset = true;
                    }
                    ui.label("Order and visibility are saved automatically.");
                });
            });
        if reset {
            state = default_column_state(&columns);
            changed = true;
        } else if let Some((id, delta)) = moved {
            if let Some(from) = state.iter().position(|entry| entry.id == id) {
                let to = (from as isize + delta)
                    .clamp(0, state.len().saturating_sub(1) as isize)
                    as usize;
                if from != to {
                    let entry = state.remove(from);
                    state.insert(to, entry);
                    changed = true;
                }
            }
        }
        if changed {
            *self.column_state_for_mut(chooser.tab, chooser.history_file) = state;
            self.mark_ui_dirty();
        }
        if !open || ctx.input(|input| input.key_pressed(egui::Key::Escape)) {
            self.column_chooser = None;
        }
    }

    fn context_entries(&self, menu: &CtxMenu) -> Vec<MenuNode> {
        let mut context_paths = menu.paths.clone();
        if context_paths.is_empty()
            && menu.kind != CtxKind::TreeFolder
            && !menu.depot_path.is_empty()
        {
            context_paths.push(menu.depot_path.clone());
        }
        let resolve_context_paths = if context_paths.is_empty() {
            if !menu.depot_path.is_empty() {
                vec![menu.depot_path.clone()]
            } else if !menu.workspace_path.is_empty() {
                vec![menu.workspace_path.clone()]
            } else {
                Vec::new()
            }
        } else {
            context_paths.clone()
        };
        let resolve_context_reason = self.resolve_context_reason(&resolve_context_paths);
        let re_resolve_context_reason = self.re_resolve_reason();
        let rename_context_reason = self.rename_context_reason(menu);
        let filetype_context_reason = self.filetype_context_reason(menu);
        let properties_context_reason = self.properties_context_reason(menu);
        let shelve_context_reason = if menu.kind == CtxKind::TreeFolder {
            self.shelve_reason()
        } else {
            self.shelve_reason_for_paths(&context_paths)
        };
        let unshelve_context_reason = if menu.change.is_some()
            && !menu.change.is_some_and(|change| self.shelves.contains_key(&change))
        {
            Some("This changelist has no shelved files.".to_string())
        } else {
            self.unshelve_reason()
        };
        let delete_shelved_context_reason = if menu.change.is_some()
            && !menu.change.is_some_and(|change| self.shelves.contains_key(&change))
        {
            Some("This changelist has no shelved files.".to_string())
        } else {
            self.delete_shelved_reason()
        };
        match menu.kind {
            CtxKind::TreeFolder => vec![
                item_sc("Get Latest Revision", "Ctrl+Shift+G", Action::GetLatest),
                item("Get Revision...", Action::Noop),
                item_disabled("Remove from Workspace", ""),
                item_sc_state("Delete Local File", "", false, Action::CtxDeleteLocal),
                separator(),
                item_sc_state("Check Out...", "Ctrl+E", menu.tracked, Action::CtxCheckout),
                item_sc_state("Mark for Add...", "", !menu.tracked, Action::CtxMarkAdd),
                item_sc_state("Mark for Delete...", "", menu.tracked, Action::CtxMarkDelete),
                separator(),
                item_sc("Submit...", "Ctrl+S", Action::SubmitDialog),
                item("Revert Unchanged Files", Action::RevertAll),
                item_sc("Revert Files", "Ctrl+R", Action::Revert),
                separator(),
                item_sc_reason(
                    "Resolve Files…",
                    "",
                    Action::ResolveDialog,
                    resolve_context_reason.clone(),
                ),
                item_sc_reason(
                    "Re-resolve Previously Resolved Files…",
                    "",
                    Action::ReResolveDialog,
                    re_resolve_context_reason.clone(),
                ),
                item("Reconcile Offline Work...", Action::ReconcileDialog),
                item_sc_reason(
                    "Shelve Files...",
                    "",
                    Action::ShelveFiles,
                    shelve_context_reason.clone(),
                ),
                separator(),
                item(MainTab::Files.label(), Action::SelectTab(MainTab::Files)),
                item_sc("Folder History", "Ctrl+T", Action::SelectTab(MainTab::History)),
                item_sc("Diff Files Against...", "Ctrl+Shift+D", Action::Diff),
                item_sc("Find File...", "Ctrl+Shift+F", Action::FindFile),
                separator(),
                item_sc("Lock", "Ctrl+L", Action::Lock),
                item_sc("Unlock", "Ctrl+U", Action::Unlock),
                separator(),
                item("Merge/Integrate Files...", Action::Noop),
                item("Copy Files...", Action::Noop),
                item_disabled("Branch File...", ""),
                separator(),
                item_sc_reason(
                    "Rename/Move...",
                    "F2",
                    Action::RenameMove,
                    rename_context_reason.clone(),
                ),
                item("Undo Changes...", Action::Noop),
                item("Clean...", Action::Noop),
                separator(),
                item("Tag with Label...", Action::Noop),
                item("New Folder...", Action::Noop),
                item("Bookmark...", Action::Noop),
                submenu_w(
                    "Show In",
                    180.0,
                    vec![
                        item("Depot", Action::ShowIn(LeftTab::Depot)),
                        item("Workspace", Action::ShowIn(LeftTab::Workspace)),
                        item("File Browser", Action::ShowInBrowser),
                    ],
                ),
                item("Open Terminal Window Here", Action::Noop),
                separator(),
                item_sc(
                    format!("Refresh '{}'", menu.name),
                    "",
                    Action::Refresh,
                ),
                item("SetEnvironment", Action::Noop),
            ],
            CtxKind::TreeFile => vec![
                item("Open", Action::CtxOpen),
                submenu_disabled("Open With"),
                item_sc("Get Latest Revision", "Ctrl+Shift+G", Action::GetLatest),
                item_sc_state("Check Out...", "Ctrl+E", menu.tracked, Action::CtxCheckout),
                item_sc_state("Mark for Add...", "", !menu.tracked, Action::CtxMarkAdd),
                item_sc_state("Mark for Delete...", "", menu.tracked, Action::CtxMarkDelete),
                item_sc_state("Delete Local File", "", !menu.tracked, Action::CtxDeleteLocal),
                separator(),
                item_sc_reason(
                    "Rename/Move...",
                    "F2",
                    Action::RenameMove,
                    rename_context_reason.clone(),
                ),
                item_sc_reason(
                    "Change Filetype...",
                    "",
                    Action::ChangeFiletype,
                    filetype_context_reason.clone(),
                ),
                item_sc_reason(
                    "File Properties...",
                    "",
                    Action::FileProperties,
                    properties_context_reason.clone(),
                ),
                separator(),
                item_sc("Diff Files Against...", "Ctrl+Shift+D", Action::Diff),
                item_sc_reason(
                    "Resolve Files…",
                    "",
                    Action::ResolveDialog,
                    resolve_context_reason.clone(),
                ),
                item_sc_reason(
                    "Re-resolve Previously Resolved Files…",
                    "",
                    Action::ReResolveDialog,
                    re_resolve_context_reason.clone(),
                ),
                item_sc_reason(
                    "Shelve Files...",
                    "",
                    Action::ShelveFiles,
                    shelve_context_reason.clone(),
                ),
                item("Bookmark...", Action::Noop),
                submenu_w(
                    "Show In",
                    180.0,
                    vec![
                        item("Depot", Action::ShowIn(LeftTab::Depot)),
                        item("Workspace", Action::ShowIn(LeftTab::Workspace)),
                        item("File Browser", Action::ShowInBrowser),
                    ],
                ),
                item("Open Terminal Window Here", Action::Noop),
                separator(),
                item_sc(
                    format!("Refresh '{}'", menu.name),
                    "",
                    Action::Refresh,
                ),
                item("SetEnvironment", Action::Noop),
            ],
            CtxKind::FileRow => vec![
                item("Open", Action::CtxOpen),
                submenu_disabled("Open With"),
                item_sc("Get Latest Revision", "Ctrl+Shift+G", Action::GetLatest),
                item_sc_state("Check Out...", "Ctrl+E", menu.tracked, Action::CtxCheckout),
                item_sc_state("Mark for Add...", "", !menu.tracked, Action::CtxMarkAdd),
                item_sc_state("Mark for Delete...", "", menu.tracked, Action::CtxMarkDelete),
                item_sc_state("Delete Local File", "", !menu.tracked, Action::CtxDeleteLocal),
                item_sc("Revert Files", "Ctrl+R", Action::CtxRevertSelected),
                item("Revert Unchanged Files", Action::CtxRevertUnchangedSelected),
                separator(),
                item_sc_reason(
                    "Rename/Move...",
                    "F2",
                    Action::RenameMove,
                    rename_context_reason.clone(),
                ),
                item_sc_reason(
                    "Change Filetype...",
                    "",
                    Action::ChangeFiletype,
                    filetype_context_reason.clone(),
                ),
                item_sc_reason(
                    "File Properties...",
                    "",
                    Action::FileProperties,
                    properties_context_reason.clone(),
                ),
                separator(),
                item_sc("Diff Files Against...", "Ctrl+Shift+D", Action::Diff),
                item_sc_reason(
                    "Resolve Files…",
                    "",
                    Action::ResolveDialog,
                    resolve_context_reason.clone(),
                ),
                item_sc_reason(
                    "Re-resolve Previously Resolved Files…",
                    "",
                    Action::ReResolveDialog,
                    re_resolve_context_reason.clone(),
                ),
                item_sc_reason(
                    "Shelve Files...",
                    "",
                    Action::ShelveFiles,
                    shelve_context_reason.clone(),
                ),
                item("Bookmark...", Action::Noop),
                submenu_w(
                    "Show In",
                    180.0,
                    vec![
                        item("Depot", Action::ShowIn(LeftTab::Depot)),
                        item("Workspace", Action::ShowIn(LeftTab::Workspace)),
                        item("File Browser", Action::ShowInBrowser),
                    ],
                ),
                item("Open Terminal Window Here", Action::Noop),
                separator(),
                item_sc(
                    format!("Refresh '{}'", menu.name),
                    "",
                    Action::Refresh,
                ),
                item("SetEnvironment", Action::Noop),
            ],
            CtxKind::PendingRow => {
                let number = menu.change.unwrap_or(0);
                let has_files = !menu.paths.is_empty();
                let idle = self.busy.is_none();
                let row_shelve_reason = if has_files {
                    shelve_context_reason.clone()
                } else {
                    Some("This changelist has no open files to shelve.".to_string())
                };
                let row_resolve_reason = if !idle {
                    Some("Another operation is running; wait for it to finish.".to_string())
                } else if !has_files {
                    Some("This changelist has no open files to resolve.".to_string())
                } else {
                    resolve_context_reason.clone()
                };
                vec![
                    item_sc("Submit...", "Ctrl+S", Action::SubmitDialog),
                    item(format!("View Pending Changelist '{}'", menu.name), Action::Noop),
                    item("Copy Pending Changelist Number", Action::Noop),
                    separator(),
                    item("Revert Unchanged Files", Action::CtxRevertUnchangedSelected),
                    item_sc("Revert Files", "Ctrl+R", Action::CtxRevertSelected),
                    separator(),
                    item_sc_reason(
                        "Resolve Files…",
                        "",
                        Action::ResolveDialog,
                        row_resolve_reason,
                    ),
                    item_sc_reason(
                        "Re-resolve Previously Resolved Files…",
                        "",
                        Action::ReResolveDialog,
                        re_resolve_context_reason.clone(),
                    ),
                    item_sc_state(
                        "Move All Files to Another Changelist...",
                        "",
                        has_files && idle,
                        Action::PendingMoveFiles,
                    ),
                    item_sc_reason(
                        "Shelve Files…",
                        "",
                        Action::ShelveFiles,
                        row_shelve_reason,
                    ),
                    item_sc_reason(
                        "Unshelve…",
                        "",
                        Action::Unshelve,
                        unshelve_context_reason.clone(),
                    ),
                    item_sc_reason(
                        "Delete Shelved…",
                        "",
                        Action::DeleteShelved,
                        delete_shelved_context_reason.clone(),
                    ),
                    separator(),
                    item_sc("Diff Files Against Have Revisions", "Ctrl+D", Action::Diff),
                    separator(),
                    item_sc("New Pending Changelist...", "Ctrl+N", Action::NewChange),
                    item_sc_state(
                        format!("Edit Pending Changelist '{}'", menu.name),
                        "",
                        idle,
                        Action::EditPendingChange,
                    ),
                    item_sc_state(
                        format!("Delete Pending Changelist '{}'", menu.name),
                        "",
                        self.can_delete_pending_change(number),
                        Action::PendingDeleteChange,
                    ),
                    item("Remove All Jobs", Action::Noop),
                    separator(),
                    item("Refresh All Pending Changelists", Action::Refresh),
                    item(
                        format!("Refresh Pending Changelist '{}'", menu.name),
                        Action::Refresh,
                    ),
                    separator(),
                    item("SetEnvironment", Action::Noop),
                ]
            }
            CtxKind::PendingFile => {
                let number = menu.change.unwrap_or(0);
                let has_paths = !menu.paths.is_empty();
                let idle = self.busy.is_none();
                let file_shelve_reason = if has_paths {
                    shelve_context_reason.clone()
                } else {
                    Some("No open file is selected to shelve.".to_string())
                };
                let file_resolve_reason = if !idle {
                    Some("Another operation is running; wait for it to finish.".to_string())
                } else if !has_paths {
                    Some("No open file is selected to resolve.".to_string())
                } else {
                    resolve_context_reason.clone()
                };
                vec![
                    item("Open", Action::CtxOpen),
                    separator(),
                    item_sc("Revert Files", "Ctrl+R", Action::CtxRevertSelected),
                    item("Revert Unchanged Files", Action::CtxRevertUnchangedSelected),
                    separator(),
                    item_sc_state(
                        "Move to Changelist...",
                        "",
                        has_paths && idle,
                        Action::PendingMoveFiles,
                    ),
                    item_sc_state(
                        "Remove from Changelist (to Default)",
                        "",
                        has_paths && idle && number > 0,
                        Action::PendingRemoveFiles,
                    ),
                    separator(),
                    item_sc_reason(
                        "Shelve Files…",
                        "",
                        Action::ShelveFiles,
                        file_shelve_reason,
                    ),
                    item_sc_reason(
                        "Unshelve…",
                        "",
                        Action::Unshelve,
                        unshelve_context_reason.clone(),
                    ),
                    item_sc_reason(
                        "Delete Shelved…",
                        "",
                        Action::DeleteShelved,
                        delete_shelved_context_reason.clone(),
                    ),
                    separator(),
                    item_sc_reason(
                        "Rename/Move...",
                        "F2",
                        Action::RenameMove,
                        rename_context_reason.clone(),
                    ),
                    item_sc_reason(
                        "Change Filetype...",
                        "",
                        Action::ChangeFiletype,
                        filetype_context_reason.clone(),
                    ),
                    item_sc_reason(
                        "File Properties...",
                        "",
                        Action::FileProperties,
                        properties_context_reason.clone(),
                    ),
                    separator(),
                    item_sc("Diff Files Against Have Revisions", "Ctrl+D", Action::Diff),
                    item_sc_reason(
                        "Resolve Files…",
                        "",
                        Action::ResolveDialog,
                        file_resolve_reason,
                    ),
                    item_sc_reason(
                        "Re-resolve Previously Resolved Files…",
                        "",
                        Action::ReResolveDialog,
                        re_resolve_context_reason.clone(),
                    ),
                    submenu_w(
                        "Show In",
                        180.0,
                        vec![
                            item("Depot", Action::ShowIn(LeftTab::Depot)),
                            item("Workspace", Action::ShowIn(LeftTab::Workspace)),
                            item("File Browser", Action::ShowInBrowser),
                        ],
                    ),
                    separator(),
                    item("Refresh", Action::Refresh),
                ]
            }
            CtxKind::StreamRow => vec![
                item(format!("View Stream '{}'", menu.name), Action::Noop),
                item("Show in Stream Graph", Action::Noop),
                item("Copy Stream Location", Action::Noop),
                separator(),
                item(
                    format!("Merge/Integrate Files to '{}'...", menu.name),
                    Action::Noop,
                ),
                item(format!("Copy Files to '{}'...", menu.name), Action::Noop),
                item_disabled("Branch Files...", ""),
                separator(),
                item_sc("Diff Files Against...", "Ctrl+Shift+D", Action::Diff),
                separator(),
                item("Work in this Stream...", Action::Noop),
                item("New Workspace...", Action::NewWorkspace),
                separator(),
                item(
                    format!("Create New Stream from '{}'...", menu.name),
                    Action::Noop,
                ),
                item(format!("Edit Stream '{}'", menu.name), Action::Noop),
                item(format!("Delete Stream '{}'…", menu.name), Action::DeleteStreamSpec),
                item(
                    format!("Merge Stream Spec to {}...", menu.name),
                    Action::Noop,
                ),
                item(format!("Copy Stream Spec to '{}'...", menu.name), Action::Noop),
                separator(),
                item_sc(
                    "Diff Stream Against Have Revision...",
                    "Ctrl+D",
                    Action::Noop,
                ),
                item_sc("Stream History", "Ctrl+T", Action::Noop),
                item("Stream Revision Graph...", Action::Noop),
                separator(),
                item("Tag with Label...", Action::Noop),
                item("Show in Depot Tree", Action::Noop),
                separator(),
                item("Refresh All Streams", Action::Refresh),
                item(
                    format!("Refresh Stream '{}'", menu.name),
                    Action::Refresh,
                ),
                separator(),
                item("SetEnvironment", Action::Noop),
            ],
            CtxKind::WorkspaceRow => vec![
                item(
                    format!("Edit Workspace '{}'...", menu.name),
                    Action::EditWorkspace,
                ),
                item("New Workspace...", Action::NewWorkspace),
                separator(),
                item("Refresh", Action::Refresh),
            ],
            CtxKind::Tab => {
                let tab = MainTab::ALL_TABS
                    .iter()
                    .copied()
                    .find(|tab| tab.label() == menu.target);
                vec![
                    item_disabled("Undock Tab", ""),
                    item_sc_state(
                        "Close Tab",
                        "",
                        tab.is_some(),
                        tab.map(Action::CloseTab).unwrap_or(Action::Noop),
                    ),
                ]
            }
            CtxKind::LogTab => vec![
                item_disabled("Undock Tab", ""),
                item("Close Tab", Action::CloseLog),
            ],
            CtxKind::LogArea => vec![
                item("Copy Log", Action::CopyLog),
                item("Clear Log", Action::ClearLog),
                item("Filter Log...", Action::LogFilterDialog),
            ],
            CtxKind::TableHeader => {
                let tab = MainTab::ALL_TABS
                    .iter()
                    .copied()
                    .find(|tab| tab.label() == menu.target)
                    .unwrap_or(self.active_tab);
                let history_file = tab == MainTab::History && self.history_is_file();
                let visible: Vec<&str> = self
                    .column_state_for(tab, history_file)
                    .iter()
                    .filter(|entry| entry.visible)
                    .map(|entry| entry.id.as_str())
                    .collect();
                self.column_schema(tab, history_file)
                    .into_iter()
                    .map(|column| {
                        item_check(
                            column.title,
                            visible.contains(&column.id),
                            Action::Noop,
                        )
                    })
                    .collect()
            }
            CtxKind::RevisionCell => vec![
                item("Open", Action::Noop),
                submenu_disabled("Open With"),
                item("Get This Revision", Action::Noop),
                separator(),
                item_sc("Revision Graph", "Ctrl+Shift+R", Action::Noop),
                item_sc("Time-lapse View", "Ctrl+Shift+T", Action::Noop),
                item_sc("Diff Against Previous Revision", "Ctrl+D", Action::DiffPrevious),
                item("Diff Against Workspace File", Action::Diff),
                item_sc("Diff Files Against...", "Ctrl+Shift+D", Action::Diff),
                item("View Changelist", Action::Noop),
                submenu(
                    "Show In",
                    vec![
                        item("Depot Tree", Action::SelectLeft(LeftTab::Depot)),
                        item("Workspace Tree", Action::SelectLeft(LeftTab::Workspace)),
                    ],
                ),
                separator(),
                item("Merge/Integrate Files...", Action::Noop),
                item("Copy Files...", Action::Noop),
                item("Branch File...", Action::Noop),
                separator(),
                item("Undo Revision...", Action::Noop),
                item("Tag with Label...", Action::Noop),
                separator(),
                item("SetEnvironment", Action::Noop),
            ],
        }
    }

    fn apply_context_action(&mut self, action: Action, menu: &CtxMenu) {
        match action {
            Action::RenameMove | Action::ChangeFiletype | Action::FileProperties => {
                if matches!(
                    menu.kind,
                    CtxKind::TreeFile | CtxKind::FileRow | CtxKind::PendingFile
                ) {
                    let target = self.file_target_from_menu(menu);
                    self.action_target = Some(target);
                }
                self.handle_action(action);
            }
            Action::CtxOpen => {
                if menu.tracked || !menu.workspace_path.is_empty() {
                    self.open_external(&menu.workspace_path);
                }
            }
            Action::ResolveDialog => {
                let mut paths = menu.paths.clone();
                if paths.is_empty() {
                    if !menu.depot_path.is_empty() {
                        paths.push(menu.depot_path.clone());
                    } else if !menu.workspace_path.is_empty() {
                        paths.push(menu.workspace_path.clone());
                    }
                }
                self.open_resolve_dialog(paths, true, false);
            }
            Action::ReResolveDialog => {
                self.open_resolve_dialog(Vec::new(), false, true);
            }
            Action::CtxMarkAdd => {
                let path = if !menu.workspace_path.is_empty() {
                    menu.workspace_path.clone()
                } else {
                    menu.target.clone()
                };
                self.start(Job::Add, "user-add", vec![path]);
            }
            Action::CtxMarkDelete => {
                let path = if !menu.depot_path.is_empty() {
                    menu.depot_path.clone()
                } else {
                    menu.target.clone()
                };
                self.start(Job::Delete, "user-delete", vec![path]);
            }
            Action::CtxCheckout => {
                let path = if !menu.depot_path.is_empty() {
                    menu.depot_path.clone()
                } else {
                    menu.target.clone()
                };
                self.start(Job::Edit, "user-edit", vec![path]);
            }
            Action::CtxDeleteLocal => {
                let path = &menu.workspace_path;
                if path.is_empty() {
                    self.status = "No local file to delete".to_string();
                } else {
                    self.confirm_delete = Some(path.clone());
                }
            }
            Action::CtxRevertSelected | Action::CtxRevertUnchangedSelected => {
                let mut args = Vec::new();
                if matches!(action, Action::CtxRevertUnchangedSelected) {
                    args.push("-a".to_string());
                }
                args.extend(menu.paths.iter().cloned());
                if args.is_empty() {
                    self.status = "No files selected".to_string();
                } else {
                    self.start(Job::Revert, "user-revert", args);
                }
            }
            Action::PendingMoveFiles => {
                let source = menu.change.or(self.selected_change).unwrap_or(0);
                self.open_move_dialog(menu.paths.clone(), source, None);
            }
            Action::PendingRemoveFiles => {
                let source = menu.change.or(self.selected_change).unwrap_or(0);
                self.open_move_dialog(menu.paths.clone(), source, Some(0));
            }
            Action::PendingDeleteChange => {
                let number = menu.change.unwrap_or(0);
                self.open_delete_change_dialog(number);
            }
            Action::ShelveFiles => {
                let mut paths = menu.paths.clone();
                if paths.is_empty()
                    && menu.kind != CtxKind::TreeFolder
                    && !menu.depot_path.is_empty()
                {
                    paths.push(menu.depot_path.clone());
                }
                self.open_shelve_dialog(paths, menu.change);
            }
            Action::Unshelve => {
                self.open_unshelve_dialog(menu.change);
            }
            Action::DeleteShelved => {
                self.open_delete_shelf_dialog(menu.change);
            }
            Action::MakeShelfGlobal => {
                self.status =
                    "Global shelf promotion is not supported by the client core".to_string();
            }
            Action::ShowIn(tab) => {
                let target = if tab == LeftTab::Depot {
                    &menu.depot_path
                } else {
                    &menu.workspace_path
                };
                self.show_in_tree(tab, target);
            }
            Action::ShowInBrowser => self.open_file_browser(&menu.workspace_path),
            Action::EditWorkspace => {
                if menu.name.trim().is_empty() {
                    self.status = "Select a workspace first".to_string();
                } else {
                    self.open_workspace_editor(Some(menu.name.clone()), false);
                }
            }
            Action::Diff | Action::DiffPrevious => {
                let path = if !menu.depot_path.is_empty() {
                    menu.depot_path.clone()
                } else {
                    menu.paths.first().cloned().unwrap_or_default()
                };
                if matches!(action, Action::DiffPrevious) {
                    self.open_diff_for_path(&path, DiffSide::Previous, DiffSide::Head);
                } else {
                    self.open_diff_for_path(&path, DiffSide::Head, DiffSide::Workspace);
                }
            }
            _ => {
                match menu.kind {
                    CtxKind::Tab => {
                if let Some(tab) = MainTab::ALL_TABS
                    .iter()
                    .copied()
                    .find(|tab| tab.label() == menu.target)
                {
                    if matches!(action, Action::Noop) {
                        self.handle_action(Action::CloseTab(tab));
                    } else {
                        self.handle_action(action);
                    }
                }
            }
                    CtxKind::LogTab if matches!(action, Action::Noop) => {
                        self.show_log = false;
                    }
                    _ => self.handle_action(action),
                }
            }
        }
    }

    fn show_in_tree(&mut self, tab: LeftTab, target: &str) {
        self.left_tab = tab;
        let tree = match tab {
            LeftTab::Depot => self.depot_tree(),
            LeftTab::Workspace => self.workspace_tree(),
        };
        let mut ancestors = Vec::new();
        if let Some((node, ids)) = find_tree_path(&tree, target, tab == LeftTab::Depot, &mut ancestors) {
            for id in ids {
                self.expanded.insert(id);
            }
            self.selected_tree = Some(tree_selection(&node));
            self.selected_row[MainTab::Files.index()] = None;
            self.address = if tab == LeftTab::Depot {
                node.depot_path.clone()
            } else {
                node.workspace_path.clone()
            };
        } else {
            self.status = format!("Not found in {} tree: {target}", if tab == LeftTab::Depot { "depot" } else { "workspace" });
        }
    }

    fn open_file_browser(&mut self, path: &str) {
        let path = if path.is_empty() { &self.cwd } else { path };
        let target = std::path::Path::new(path);
        let directory = if target.is_dir() {
            target.to_path_buf()
        } else {
            target.parent().map(std::path::Path::to_path_buf).unwrap_or_else(|| target.to_path_buf())
        };
        #[cfg(target_os = "windows")]
        let result = std::process::Command::new("explorer")
            .arg(format!("/select,{}", target.display()))
            .spawn();
        #[cfg(target_os = "macos")]
        let result = std::process::Command::new("open").arg("-R").arg(target).spawn();
        #[cfg(all(unix, not(target_os = "macos")))]
        let result = std::process::Command::new("xdg-open").arg(&directory).spawn();
        match result {
            Ok(_) => self.status = format!("Opened {}", directory.display()),
            Err(error) => self.status = format!("Could not open file browser: {error}"),
        }
    }

    fn draw_nav_popup(&mut self, ctx: &egui::Context) {
        let Some(popup) = self.nav_popup.take() else {
            return;
        };
        let mut rects = Vec::new();
        let mut submenu = Vec::new();
        let action = paint_menu_popup(
            ctx,
            "nav-popup",
            &popup.entries,
            popup.pos,
            None,
            &mut submenu,
            0,
            &mut rects,
        );
        if let Some(action) = action {
            self.handle_action(action);
            return;
        }
        if ctx.input(|input| input.pointer.any_pressed()) {
            if let Some(position) = ctx.input(|input| input.pointer.interact_pos()) {
                if rects.iter().any(|rect| rect.contains(position)) {
                    self.nav_popup = Some(popup);
                }
            }
        }
    }

    fn draw_combo_popups(&mut self, ctx: &egui::Context) {
        let mut rects = Vec::new();
        let mut submenu = Vec::new();
        if self.workspace_combo_open {
            let mut entries: Vec<MenuNode> = self
                .workspaces
                .iter()
                .enumerate()
                .map(|(index, workspace)| {
                    item(
                        format!("{} ({})", workspace.name, workspace.owner),
                        Action::WorkspaceChoice(index),
                    )
                })
                .collect();
            if entries.is_empty() {
                entries.push(item_disabled("No workspaces loaded", ""));
            }
            entries.push(separator());
            entries.push(item("New Workspace...", Action::NewWorkspace));
            let pos = self.workspace_combo_rect.left_bottom();
            let width = self.workspace_combo_rect.width().max(300.0);
            let action = paint_menu_popup(
                ctx,
                "workspace-list",
                &entries,
                pos,
                Some(width),
                &mut submenu,
                0,
                &mut rects,
            );
            if let Some(action) = action {
                self.workspace_combo_open = false;
                self.handle_action(action);
            } else if ctx.input(|input| input.pointer.any_pressed()) {
                if let Some(position) = ctx.input(|input| input.pointer.interact_pos()) {
                    if !rects.iter().any(|rect| rect.contains(position))
                        && !self.workspace_combo_rect.contains(position)
                    {
                        self.workspace_combo_open = false;
                    }
                }
            }
        }
        if self.address_combo_open {
            let entries = vec![
                MenuNode::Item {
                    label: self.address.clone(),
                    shortcut: "",
                    enabled: true,
                    checked: true,
                    icon: None,
                    action: Action::Noop,
                    reason: None,
                },
                item(self.cwd.clone(), Action::Noop),
                item(self.address.clone(), Action::Noop),
            ];
            let pos = self.address_field_rect.left_bottom();
            let action = paint_menu_popup(
                ctx,
                "address-list",
                &entries,
                pos,
                Some(self.address_field_rect.width().min(700.0)),
                &mut submenu,
                0,
                &mut rects,
            );
            if let Some(_action) = action {
                self.address_combo_open = false;
            } else if ctx.input(|input| input.pointer.any_pressed()) {
                if let Some(position) = ctx.input(|input| input.pointer.interact_pos()) {
                    if !rects.iter().any(|rect| rect.contains(position)) {
                        self.address_combo_open = false;
                    }
                }
            }
        }
        if self.add_tab_open {
            let missing: Vec<MainTab> = MainTab::ALL_TABS
                .iter()
                .copied()
                .filter(|tab| !self.open_tabs.contains(tab))
                .collect();
            if missing.is_empty() {
                self.add_tab_open = false;
            } else {
                let entries: Vec<MenuNode> = missing
                    .iter()
                    .map(|tab| MenuNode::Item {
                        label: tab.label().to_string(),
                        shortcut: tab_shortcut(*tab),
                        enabled: true,
                        checked: false,
                        icon: Some(tab.icon()),
                        action: Action::AddTab(*tab),
                        reason: None,
                    })
                    .collect();
                // Wide enough for the longest reference label plus its
                // reserved shortcut.
                let width = 250.0;
                let pos = self.add_tab_rect.left_bottom();
                let action = paint_menu_popup(
                    ctx,
                    "add-tab-list",
                    &entries,
                    pos,
                    Some(width),
                    &mut submenu,
                    0,
                    &mut rects,
                );
                if let Some(action) = action {
                    self.add_tab_open = false;
                    self.handle_action(action);
                } else if ctx.input(|input| input.pointer.any_pressed()) {
                    if let Some(position) = ctx.input(|input| input.pointer.interact_pos()) {
                        if !rects.iter().any(|rect| rect.contains(position)) {
                            self.add_tab_open = false;
                        }
                    }
                }
            }
        }
        if self.view_mode_open {
            let entries = if self.active_tab == MainTab::Streams {
                vec![
                    item("List", Action::StreamViewList),
                    item("Tree", Action::StreamViewTree),
                ]
            } else if self.active_tab == MainTab::StreamGraph {
                vec![
                    item_check("Picker", true, Action::Noop),
                    item("Filter", Action::Noop),
                ]
            } else {
                vec![
                    item("List", Action::FileViewList),
                    item("Large Thumbnail (160x160)", Action::Noop),
                    item("Medium Thumbnail (120x120)", Action::Noop),
                    item("Small Thumbnail (80x80)", Action::Noop),
                ]
            };
            let pos = Pos2::new(self.view_mode_rect.left(), self.view_mode_rect.bottom());
            let action = paint_menu_popup(
                ctx,
                "view-mode-list",
                &entries,
                pos,
                None,
                &mut submenu,
                0,
                &mut rects,
            );
            if let Some(action) = action {
                self.view_mode_open = false;
                self.handle_action(action);
            } else if ctx.input(|input| input.pointer.any_pressed()) {
                if let Some(position) = ctx.input(|input| input.pointer.interact_pos()) {
                    if !rects.iter().any(|rect| rect.contains(position)) {
                        self.view_mode_open = false;
                    }
                }
            }
        }
    }

    // -----------------------------------------------------------------------
    // Dialogs
    // -----------------------------------------------------------------------

    fn connection_dialog(&mut self, ctx: &egui::Context) {
        if !self.connection_open {
            return;
        }
        let mut open = true;
        let mut close = false;
        let mut command: Option<u8> = None;
        egui::Window::new("Open Connection")
            .open(&mut open)
            .fixed_size([880.0, 376.0])
            .resizable(false)
            .collapsible(false)
            .frame(dialog_frame(ctx))
            .show(ctx, |ui| {
                ui.style_mut().visuals.window_fill = Color32::from_rgb(0x22, 0x22, 0x22);
                ui.style_mut().visuals.window_stroke = Stroke::new(1.0_f32, HAIRLINE_DARK);
                ui.horizontal(|ui| {
                    ui.add(icon_image("logo", 26.0));
                    ui.label(egui::RichText::new("ForceCraft").size(15.0).strong());
                    ui.label(
                        egui::RichText::new("version control, forged")
                            .size(12.0)
                            .color(TEXT_DIM),
                    );
                });
                ui.add_space(4.0);
                ui.horizontal(|ui| {
                    ui.label("Type in connection settings or choose a recent or favorite connection:");
                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                        egui::ComboBox::from_id_salt("connection_choices")
                            .width(140.0)
                            .selected_text("Connections")
                            .show_ui(ui, |ui| {
                                if ui.selectable_label(false, "Connect").clicked() {
                                    command = Some(0);
                                }
                                if ui.selectable_label(false, "Log In").clicked() {
                                    command = Some(1);
                                }
                                if ui.selectable_label(false, "Trust Certificate").clicked() {
                                    command = Some(2);
                                }
                                if ui.selectable_label(false, "Log Off").clicked() {
                                    command = Some(3);
                                }
                                ui.separator();
                                ui.label(self.server.clone());
                            });
                    });
                });
                ui.add_space(6.0);
                egui::Frame::none()
                    .fill(BG)
                    .stroke(Stroke::new(1.0_f32, FIELD_BORDER))
                    .inner_margin(egui::Margin::same(10.0))
                    .show(ui, |ui| {
                        ui.label(
                            "Input your remote P4 Server and user information below. A workspace can optionally be created/chosen after you connect.",
                        );
                        ui.add_space(6.0);
                        egui::Grid::new("connection_fields")
                            .num_columns(4)
                            .spacing([8.0, 8.0])
                            .show(ui, |ui| {
                                ui.label("Server:");
                                ui.add_sized(
                                    [530.0, 25.0],
                                    egui::TextEdit::singleline(&mut self.server),
                                );
                                ui.label("");
                                ui.label("");
                                ui.end_row();
                                ui.label("User:");
                                ui.add_sized(
                                    [530.0, 25.0],
                                    egui::TextEdit::singleline(&mut self.user),
                                );
                                let _ = ui.add_sized([72.0, 25.0], egui::Button::new("Browse..."));
                                let _ = ui.add_sized([72.0, 25.0], egui::Button::new("New..."));
                                ui.end_row();
                                ui.label("Workspace:");
                                ui.add_sized(
                                    [530.0, 25.0],
                                    egui::TextEdit::singleline(&mut self.client),
                                );
                                let _ = ui.add_sized([72.0, 25.0], egui::Button::new("Browse..."));
                                if ui
                                    .add_sized([72.0, 25.0], egui::Button::new("New..."))
                                    .clicked()
                                {
                                    self.new_workspace_open = true;
                                    self.nw_name = self.client.clone();
                                    close = true;
                                    if self.nw_root.trim().is_empty() {
                                        self.nw_root = self.cwd.clone();
                                    }
                                }
                                ui.end_row();
                            });
                    });
                ui.add_space(10.0);
                ui.horizontal(|ui| {
                    if ui.button("Help").clicked() {}
                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                        if ui.button("Cancel").clicked() {
                            close = true;
                        }
                        if ui.button("OK").clicked() {
                            close = true;
                        }
                    },
                    );
                });
                ui.add_space(6.0);
                ui.label(
                    RichText::new("Version:   ForceCraft/0.1.0")
                        .color(TEXT_SOFT),
                );
            });
        self.connection_open = open && !close;
        match command {
            Some(0) => {
                self.persist_settings();
                self.configured = true;
                self.live_data = true;
                self.connection_open = false;
                self.begin_initial_load();
            }
            Some(1) => {
                self.persist_settings();
                self.start(Job::Login, "user-login", vec![]);
            }
            Some(2) => self.start(Job::Trust, "", vec![]),
            Some(3) => self.start(Job::Logout, "user-logout", vec![]),
            _ => {}
        }
    }

    fn preferences_dialog(&mut self, ctx: &egui::Context) {
        if !self.preferences_open {
            return;
        }
        let mut open = true;
        let mut close = false;
        egui::Window::new("Preferences")
            .open(&mut open)
            .fixed_size([1276.0, 658.0])
            .resizable(false)
            .collapsible(false)
            .frame(dialog_frame(ctx))
            .show(ctx, |ui| {
                ui.style_mut().visuals.window_fill = Color32::from_rgb(0x22, 0x22, 0x22);
                ui.style_mut().visuals.window_stroke = Stroke::new(1.0_f32, HAIRLINE_DARK);
                ui.horizontal_top(|ui| {
                    ui.allocate_ui_with_layout(
                        Vec2::new(224.0, 590.0),
                        Layout::top_down(Align::Min),
                        |ui| {
                        let pages: &[(&str, usize)] = &[
                            ("Connections", 0),
                            ("Streams", 1),
                            ("Performance", 2),
                            ("Behavior", usize::MAX),
                            ("Merge-Integrate", 3),
                            ("Integrate Flags", 4),
                            ("Copy", 5),
                            ("Branch", 6),
                            ("Drag and Drop", 7),
                            ("Double Click", 8),
                            ("Context Menus", 9),
                            ("Shortcuts", 10),
                            ("Logging", 11),
                            ("Display", 12),
                            ("Files and History", 13),
                            ("Fonts", 14),
                            ("Features", 15),
                            ("Tools", usize::MAX),
                            ("Image Timelapse", 16),
                            ("File Editors", 17),
                            ("Terminal and File Manager", 18),
                            ("Diff", 19),
                            ("Merge", 20),
                            ("HTML Tools", 21),
                        ];
                        egui::ScrollArea::vertical().show(ui, |ui| {
                            for (label, page) in pages {
                                if *page == usize::MAX {
                                    ui.add_space(4.0);
                                    ui.label(
                                        RichText::new(*label)
                                            .strong()
                                            .color(TEXT_SOFT),
                                    );
                                    continue;
                                }
                                let indent = if *page >= 3 && *page <= 8 || *page >= 16 {
                                    14.0
                                } else {
                                    0.0
                                };
                                ui.horizontal(|ui| {
                                    ui.add_space(indent);
                                    let response = ui.selectable_label(
                                        self.preferences_page == *page,
                                        *label,
                                    );
                                    if response.clicked() {
                                        self.preferences_page = *page;
                                    }
                                });
                            }
                        });
                    },
                    );
                    let (line_rect, _) = ui.allocate_exact_size(
                        Vec2::new(1.0, 590.0),
                        Sense::hover(),
                    );
                    ui.painter().rect_filled(line_rect, 0.0, HAIRLINE_DARK);
                    ui.add_space(14.0);
                    ui.allocate_ui_with_layout(
                        Vec2::new(1000.0, 590.0),
                        Layout::top_down(Align::Min),
                        |ui| {
                        match self.preferences_page {
                            0 => self.pref_connections_page(ui),
                            2 => self.pref_performance_page(ui),
                            12 => self.pref_display_page(ui),
                            14 => self.pref_fonts_page(ui),
                            page => {
                                let titles = [
                                    "Connections", "Streams", "Performance", "Merge-Integrate",
                                    "Integrate Flags", "Copy", "Branch", "Drag and Drop",
                                    "Double Click", "Context Menus", "Shortcuts", "Logging",
                                    "Display", "Files and History", "Fonts", "Features",
                                    "Image Timelapse", "File Editors", "Terminal and File Manager",
                                    "Diff", "Merge", "HTML Tools",
                                ];
                                ui.label(
                                    RichText::new(format!(
                                        "{} settings are not available in this build.",
                                        titles.get(page).copied().unwrap_or("These")
                                    ))
                                    .color(TEXT_DIM),
                                );
                            }
                        }
                    },
                    );
                });
                ui.add_space(6.0);
                ui.separator();
                ui.horizontal(|ui| {
                    if ui.button("Help").clicked() {}
                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                        if ui.button("Cancel").clicked() {
                            close = true;
                        }
                        if ui.button("Apply").clicked() {}
                        if ui.button("OK").clicked() {
                            close = true;
                        }
                    });
                });
            });
        self.preferences_open = open && !close;
    }

    fn pref_connections_page(&mut self, ui: &mut egui::Ui) {
        ui.add_space(2.0);
        ui.label(RichText::new("When the application launches:").strong());
        ui.add_space(8.0);
        ui.radio_value(
            &mut self.pref_launch,
            0u8,
            "Show the connection dialog",
        );
        ui.radio_value(
            &mut self.pref_launch,
            1u8,
            "Restore all previously opened connections",
        );
        ui.radio_value(
            &mut self.pref_launch,
            2u8,
            "Open the connection specified by your environment settings",
        );
        ui.add_space(12.0);
        ui.separator();
        ui.add_space(8.0);
        ui.label(RichText::new("Opening and closing connections:").strong());
        ui.add_space(6.0);
        ui.checkbox(
            &mut self.pref_ip_tickets,
            "Use IP-specific tickets when logging in",
        );
        ui.checkbox(
            &mut self.pref_logoff_close,
            "Automatically log off when closing a connection",
        );
        ui.checkbox(
            &mut self.pref_no_expand,
            "Don't expand Workspace and Depot trees to their previous state when opening connections",
        );
        ui.add_space(10.0);
        ui.horizontal(|ui| {
            ui.checkbox(
                &mut self.pref_auto_updates,
                "Automatically check for updates",
            );
            ui.label(
                RichText::new("◈")
                    .color(Color32::from_rgb(0xE0, 0xC3, 0x41)),
            );
        });
        ui.checkbox(
            &mut self.pref_usage_data,
            "Contribute your anonymous usage data to help us improve our products",
        );
        ui.horizontal(|ui| {
            ui.checkbox(
                &mut self.pref_autoreconnect,
                "Automatically try to reconnect to the server every:",
            );
            ui.add(
                egui::TextEdit::singleline(&mut self.pref_reconnect_secs)
                    .desired_width(70.0),
            );
            ui.label("seconds");
        });
    }

    fn pref_performance_page(&mut self, ui: &mut egui::Ui) {
        ui.add_space(2.0);
        ui.label(RichText::new("Refresh").strong());
        ui.add_space(8.0);
        ui.horizontal(|ui| {
            ui.label("Automatically refresh the active view every:");
            let mut secs = self.refresh_interval_secs.min(MAX_REFRESH_SECS);
            if ui
                .add(
                    egui::DragValue::new(&mut secs)
                        .range(0..=MAX_REFRESH_SECS)
                        .suffix(" s"),
                )
                .on_hover_text("0 disables timed refresh")
                .changed()
            {
                self.refresh_interval_secs = secs;
                self.reset_refresh_timer();
                self.mark_ui_dirty();
            }
            ui.label("seconds (0 disables)");
        });
        ui.label(
            RichText::new(
                "Default: 60 seconds. Manual Refresh and F5 restart the timer. Timed refresh \
                 pauses while a command is running, a dialog is open, or the connection is not \
                 established.",
            )
            .color(TEXT_DIM),
        );
        ui.add_space(12.0);
        ui.separator();
        ui.add_space(8.0);
        ui.label(RichText::new("Command activity").strong());
        ui.add_space(6.0);
        ui.label(
            RichText::new(
                "The activity popup lists the most recent commands with their state, duration \
                 and item count. Commands are queued behind the single worker instead of being \
                 dropped. The bundled client core exposes no cancellation hook, so Cancel stays \
                 disabled and a running command must finish.",
            )
            .color(TEXT_DIM),
        );
    }

    fn pref_display_page(&mut self, ui: &mut egui::Ui) {
        ui.add_space(2.0);
        ui.label(RichText::new("Application:").strong());
        ui.add_space(8.0);
        ui.checkbox(
            &mut self.pref_show_item_count,
            "Show item count on tabs for the detail sections",
        );
        ui.horizontal(|ui| {
            ui.label("Dates:");
            egui::ComboBox::from_id_salt("pref_dates")
                .selected_text(["OS format", "Server time", "Local time"][self.pref_dates.min(2)])
                .show_ui(ui, |ui| {
                    for (index, label) in ["OS format", "Server time", "Local time"].iter().enumerate() {
                        ui.selectable_value(&mut self.pref_dates, index, *label);
                    }
                });
        });
        ui.horizontal(|ui| {
            ui.label("Show date and time as:");
            egui::ComboBox::from_id_salt("pref_time")
                .selected_text(["Server time", "Local time"][self.pref_time.min(1)])
                .show_ui(ui, |ui| {
                    ui.selectable_value(&mut self.pref_time, 0, "Server time");
                    ui.selectable_value(&mut self.pref_time, 1, "Local time");
                });
        });
        ui.label(RichText::new("(requires refresh to see changes)").color(TEXT_DIM));
        ui.add_space(8.0);
        ui.label("Scale application icons based on (requires restart):");
        ui.radio_value(
            &mut self.pref_icon_mode,
            0u8,
            "Calculated primary monitor resolution",
        );
        ui.horizontal(|ui| {
            ui.radio_value(&mut self.pref_icon_mode, 1u8, "Custom size");
            ui.label("S");
            ui.add(
                egui::Slider::new(&mut self.pref_icon_scale, 0.0..=1.0)
                    .show_value(false),
            );
            ui.label("L");
        });
        ui.horizontal(|ui| {
            ui.label("Application color scheme (requires restart):");
            egui::ComboBox::from_id_salt("pref_scheme")
                .selected_text(["Light", "Dark"][self.pref_scheme.min(1)])
                .show_ui(ui, |ui| {
                    ui.selectable_value(&mut self.pref_scheme, 0, "Light");
                    ui.selectable_value(&mut self.pref_scheme, 1, "Dark");
                });
        });
        ui.add_space(12.0);
        ui.separator();
        ui.add_space(8.0);
        ui.label(RichText::new("Localization:").strong());
        ui.add_space(6.0);
        ui.horizontal(|ui| {
            ui.label("Language used for application menus, labels and dialogs (requires restart):");
            egui::ComboBox::from_id_salt("pref_language")
                .selected_text("English")
                .show_ui(ui, |ui| {
                    ui.selectable_value(&mut self.pref_language, 0, "English");
                });
        });
        ui.horizontal(|ui| {
            ui.checkbox(
                &mut self.pref_encoding,
                "Set encoding for all new connections to unicode servers to:",
            );
            egui::ComboBox::from_id_salt("pref_encoding")
                .selected_text("Unicode (UTF-8)")
                .show_ui(ui, |ui| {
                    ui.selectable_value(&mut self.pref_encoding_value, 0, "Unicode (UTF-8)");
                });
        });
        ui.label(
            RichText::new("(will not affect connections for which the encoding was previously set)")
                .color(TEXT_DIM),
        );
        ui.checkbox(
            &mut self.pref_merge_encoding,
            "Use the system character encoding when connected to non-unicode servers",
        );
    }

    fn pref_fonts_page(&mut self, ui: &mut egui::Ui) {
        ui.add_space(2.0);
        ui.label(RichText::new("Application font").strong());
        ui.add_space(6.0);
        ui.horizontal(|ui| {
            ui.label("Font family:");
            egui::ComboBox::from_id_salt("app_font_family")
                .width(390.0)
                .selected_text("Artifakt Element")
                .show_ui(ui, |_ui| {});
            ui.label("Font style:");
            egui::ComboBox::from_id_salt("app_font_style")
                .width(240.0)
                .selected_text("Bold")
                .show_ui(ui, |_ui| {});
            ui.label("Size:");
            egui::ComboBox::from_id_salt("app_font_size")
                .width(120.0)
                .selected_text("10")
                .show_ui(ui, |_ui| {});
        });
        ui.add_space(8.0);
        ui.label("Sample:");
        egui::Frame::none()
            .fill(BG)
            .stroke(Stroke::new(1.0_f32, HAIRLINE_DARK))
            .inner_margin(egui::Margin::same(8.0))
            .show(ui, |ui| {
                ui.label("abcdefghijklmnopqrstuvwxyz");
                ui.label("ABCDEFGHIJKLMNOPQRSTUVWXYZ");
                ui.label("1234567890");
            });
        ui.label("Application font will change the next time you start ForceCraft.");
        ui.add_space(10.0);
        ui.separator();
        ui.add_space(8.0);
        ui.label(RichText::new("File content font").strong());
        ui.add_space(6.0);
        ui.horizontal(|ui| {
            ui.label("Font family:");
            egui::ComboBox::from_id_salt("file_font_family")
                .width(390.0)
                .selected_text("Artifakt Element")
                .show_ui(ui, |_ui| {});
            ui.label("Font style:");
            egui::ComboBox::from_id_salt("file_font_style")
                .width(240.0)
                .selected_text("Bold")
                .show_ui(ui, |_ui| {});
            ui.label("Size:");
            egui::ComboBox::from_id_salt("file_font_size")
                .width(120.0)
                .selected_text("10")
                .show_ui(ui, |_ui| {});
        });
        ui.add_space(8.0);
        ui.label("Sample:");
        egui::Frame::none()
            .fill(BG)
            .stroke(Stroke::new(1.0_f32, HAIRLINE_DARK))
            .inner_margin(egui::Margin::same(8.0))
            .show(ui, |ui| {
                ui.label("abcdefghijklmnopqrstuvwxyz");
                ui.label("ABCDEFGHIJKLMNOPQRSTUVWXYZ");
                ui.label("1234567890");
            });
        ui.add_space(8.0);
        ui.checkbox(&mut self.pref_show_fixed_fonts, "Show fixed sized fonts only");
        if ui.button("Restore Defaults").clicked() {}
    }

    fn search_dialog(&mut self, ctx: &egui::Context) {
        if !self.search_open {
            return;
        }
        let mut open = self.search_open;
        egui::Window::new("Find")
            .frame(dialog_frame(ctx))
            .open(&mut open)
            .resizable(false)
            .show(ctx, |ui| {
                ui.horizontal(|ui| {
                    ui.label("Search for");
                    ui.add(egui::TextEdit::singleline(&mut self.search_text).desired_width(300.0));
                });
                ui.horizontal(|ui| {
                    if ui.button("Find").clicked() {
                        if !self.search_text.trim().is_empty() {
                            self.address = self.search_text.trim().to_string();
                        }
                        self.search_open = false;
                        self.active_tab = MainTab::Files;
                        self.refresh_active();
                    }
                    if ui.button("Close").clicked() {
                        self.search_open = false;
                    }
                });
            });
        self.search_open = open && self.search_open;
    }

    fn add_files_dialog(&mut self, ctx: &egui::Context) {
        if !self.add_open {
            return;
        }
        let mut open = true;
        egui::Window::new("Add Files")
            .open(&mut open)
            .fixed_size([520.0, 165.0])
            .resizable(false)
            .collapsible(false)
            .frame(dialog_frame(ctx))
            .show(ctx, |ui| {
                ui.label("Local file or directory to add:");
                ui.add_sized(
                    [480.0, 25.0],
                    egui::TextEdit::singleline(&mut self.add_path),
                );
                ui.add_space(6.0);
                ui.label(
                    RichText::new("Relative paths are resolved from the workspace root.")
                        .color(TEXT_DIM),
                );
                ui.add_space(8.0);
                ui.horizontal(|ui| {
                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                        if ui.button("Cancel").clicked() {
                            self.add_open = false;
                            }
                        let path = self.add_path.trim().to_string();
                        if ui
                            .add_enabled(
                                !path.is_empty() && self.busy.is_none(),
                                egui::Button::new("Add"),
                            )
                            .clicked()
                        {
                            self.start(Job::Add, "user-add", vec![path]);
                            self.add_open = false;
                            }
                    });
                });
            });
        self.add_open = open && self.add_open;
    }

    fn pending_edit_dialog(&mut self, ctx: &egui::Context) {
        let Some(mut editor) = self.pending_editor.take() else {
            return;
        };
        let files: Vec<FileEntry> = if editor.create {
            Vec::new()
        } else {
            self.pending
                .iter()
                .filter(|file| file.change == editor.target)
                .cloned()
                .collect()
        };
        let present: BTreeSet<String> = files.iter().map(|file| file.depot.clone()).collect();
        editor.selected_files.retain(|path| present.contains(path));
        let idle = self.busy.is_none();
        let can_delete = self.can_delete_pending_change(editor.target);
        let owned = self.pending_change_owned(editor.target);
        let editable = editor.target == 0 || owned;
        let title = if editor.create {
            "Pending Changelist: New".to_string()
        } else if editor.target == 0 {
            "Pending Changelist: default".to_string()
        } else {
            format!("Pending Changelist: {}", editor.target)
        };
        let mut open = true;
        let mut close = false;
        let mut save = false;
        let mut new_change = false;
        let mut delete_change = false;
        let mut move_files = false;
        let mut remove_files = false;
        let mut add_job = false;
        let mut remove_job = false;

        egui::Window::new(title)
            .open(&mut open)
            .default_size([680.0, 720.0])
            .min_size([540.0, 420.0])
            .resizable(true)
            .collapsible(false)
            .frame(dialog_frame(ctx))
            .show(ctx, |ui| {
                if editor.loading {
                    ui.horizontal(|ui| {
                        ui.spinner();
                        ui.label("Loading changelist…");
                    });
                }
                if let Some(error) = &editor.error {
                    ui.label(RichText::new(error).color(RED));
                }
                egui::Grid::new("pending-editor-meta")
                    .num_columns(2)
                    .spacing([18.0, 4.0])
                    .show(ui, |ui| {
                        let number = if editor.create {
                            "New".to_string()
                        } else if editor.target == 0 {
                            "default".to_string()
                        } else {
                            editor.target.to_string()
                        };
                        let spec = editor.spec.clone().unwrap_or_default();
                        let client = if spec.client.is_empty() {
                            self.client.clone()
                        } else {
                            spec.client.clone()
                        };
                        let user = if spec.user.is_empty() {
                            self.user.clone()
                        } else {
                            spec.user.clone()
                        };
                        let date = if spec.date.is_empty() {
                            "—".to_string()
                        } else {
                            spec.date.clone()
                        };
                        let status = if spec.status.is_empty() {
                            if editor.target == 0 {
                                "new".to_string()
                            } else {
                                "pending".to_string()
                            }
                        } else {
                            spec.status.clone()
                        };
                        ui.label("Changelist:");
                        ui.label(RichText::new(number).color(ACCENT));
                        ui.end_row();
                        ui.label("Workspace:");
                        ui.label(client);
                        ui.end_row();
                        ui.label("User:");
                        ui.label(user);
                        ui.end_row();
                        ui.label("Date:");
                        ui.label(date);
                        ui.end_row();
                        ui.label("Status:");
                        ui.label(status);
                        ui.end_row();
                    });
                ui.add_space(4.0);
                ui.label("Description:");
                ui.add(
                    egui::TextEdit::multiline(&mut editor.description)
                        .desired_rows(4)
                        .desired_width(f32::INFINITY),
                );
                ui.add_space(6.0);
                ui.separator();
                let selected = editor.selected_files.len();
                ui.label(format!(
                    "Files ({selected} of {} selected):{}",
                    files.len(),
                    if editor.create {
                        "  (default changelist files will join this new changelist)"
                    } else {
                        ""
                    }
                ));
                if !files.is_empty() {
                    ui.horizontal(|ui| {
                        if ui.small_button("Select All").clicked() {
                            editor.selected_files = present.clone();
                        }
                        if ui.small_button("Select None").clicked() {
                            editor.selected_files.clear();
                        }
                    });
                    egui::ScrollArea::vertical()
                        .id_salt("pending-editor-files")
                        .max_height(170.0)
                        .auto_shrink([false, false])
                        .show(ui, |ui| {
                            for file in &files {
                                let mut checked = editor.selected_files.contains(&file.depot);
                                let label = format!("{}  [{}]", file.depot, file.action);
                                if ui.checkbox(&mut checked, label).changed() {
                                    if checked {
                                        editor.selected_files.insert(file.depot.clone());
                                    } else {
                                        editor.selected_files.remove(&file.depot);
                                    }
                                }
                            }
                        });
                    ui.horizontal(|ui| {
                        if ui
                            .add_enabled(
                                idle && editable && !editor.selected_files.is_empty(),
                                egui::Button::new("Move to Changelist…"),
                            )
                            .clicked()
                        {
                            move_files = true;
                        }
                        if ui
                            .add_enabled(
                                idle
                                    && editable
                                    && editor.target > 0
                                    && !editor.selected_files.is_empty(),
                                egui::Button::new("Remove from Changelist (to default)"),
                            )
                            .clicked()
                        {
                            remove_files = true;
                        }
                    });
                }
                ui.add_space(6.0);
                ui.separator();
                ui.label(format!("Jobs ({}):", editor.jobs.len()));
                if editor.jobs.is_empty() {
                    ui.label(RichText::new("No jobs fixed by this changelist.").color(TEXT_DIM));
                } else {
                    egui::ScrollArea::vertical()
                        .id_salt("pending-editor-jobs")
                        .max_height(90.0)
                        .auto_shrink([false, false])
                        .show(ui, |ui| {
                            for job in &editor.jobs {
                                let selected = editor.selected_job.as_deref() == Some(job.as_str());
                                if ui.selectable_label(selected, job.as_str()).clicked() {
                                    editor.selected_job = if selected {
                                        None
                                    } else {
                                        Some(job.clone())
                                    };
                                }
                            }
                        });
                }
                ui.horizontal(|ui| {
                    ui.label("Job:");
                    ui.add_sized(
                        [180.0, 22.0],
                        egui::TextEdit::singleline(&mut editor.job_input),
                    );
                    if ui
                        .add_enabled(
                            idle
                                && editable
                                && editor.target > 0
                                && !editor.job_input.trim().is_empty(),
                            egui::Button::new("Add"),
                        )
                        .clicked()
                    {
                        add_job = true;
                    }
                    if ui
                        .add_enabled(
                            idle && editable && editor.target > 0 && editor.selected_job.is_some(),
                            egui::Button::new("Remove"),
                        )
                        .clicked()
                    {
                        remove_job = true;
                    }
                });
                ui.add_space(8.0);
                ui.separator();
                ui.horizontal(|ui| {
                    if ui
                        .add_enabled(
                            idle && editable && !editor.loading && editor.error.is_none(),
                            egui::Button::new("Save"),
                        )
                        .on_hover_text("Write the description with change -i")
                        .clicked()
                    {
                        save = true;
                    }
                    if ui
                        .add_enabled(idle, egui::Button::new("New Numbered Changelist…"))
                        .clicked()
                    {
                        new_change = true;
                    }
                    if ui
                        .add_enabled(can_delete, egui::Button::new("Delete Changelist…"))
                        .clicked()
                    {
                        delete_change = true;
                    }
                    if ui.button("Cancel").clicked() {
                        close = true;
                    }
                });
                if editor.target > 0 && !owned {
                    ui.label(
                        RichText::new("Only the changelist owner can modify or delete this changelist.")
                            .color(TEXT_DIM),
                    );
                }
            });

        if close {
            self.pending_editor = None;
            return;
        }
        self.pending_editor = Some(editor);
        if new_change {
            self.open_pending_editor(None);
            return;
        }
        if save {
            self.save_pending_editor();
        }
        if delete_change {
            if let Some(target) = self.pending_editor.as_ref().map(|editor| editor.target) {
                self.open_delete_change_dialog(target);
            }
        }
        if move_files {
            let request = self.pending_editor.as_ref().map(|editor| {
                (
                    editor.selected_files.iter().cloned().collect::<Vec<_>>(),
                    editor.target,
                )
            });
            if let Some((paths, source)) = request {
                self.open_move_dialog(paths, source, None);
            }
        }
        if remove_files {
            let request = self.pending_editor.as_ref().map(|editor| {
                (
                    editor.selected_files.iter().cloned().collect::<Vec<_>>(),
                    editor.target,
                )
            });
            if let Some((paths, source)) = request {
                self.open_move_dialog(paths, source, Some(0));
            }
        }
        if add_job {
            let request = self.pending_editor.as_ref().and_then(|editor| {
                let target = editor.target;
                let job = editor.job_input.trim().to_string();
                if target > 0 && !job.is_empty() {
                    Some((target, job))
                } else {
                    None
                }
            });
            if let Some((target, job)) = request {
                if self.busy.is_none() {
                    if let Some(editor) = self.pending_editor.as_mut() {
                        editor.job_input.clear();
                    }
                    self.start_batch(
                        Job::Fix,
                        "user-fix",
                        vec![vec!["-c".to_string(), target.to_string(), job]],
                    );
                }
            }
        }
        if remove_job {
            let request = self.pending_editor.as_ref().and_then(|editor| {
                let target = editor.target;
                let job = editor.selected_job.clone();
                if target > 0 {
                    job.map(|job| (target, job))
                } else {
                    None
                }
            });
            if let Some((target, job)) = request {
                if self.busy.is_none() {
                    if let Some(editor) = self.pending_editor.as_mut() {
                        editor.selected_job = None;
                    }
                    self.start_batch(
                        Job::Fix,
                        "user-fix",
                        vec![vec![
                            "-d".to_string(),
                            "-c".to_string(),
                            target.to_string(),
                            job,
                        ]],
                    );
                }
            }
        }
    }

    fn pending_move_dialog(&mut self, ctx: &egui::Context) {
        let Some(mut mv) = self.pending_move.take() else {
            return;
        };
        let mut open = true;
        let mut apply = false;
        let mut cancel = false;
        let numbers: Vec<u32> = self
            .pending_change_numbers()
            .into_iter()
            .filter(|number| *number != mv.source)
            .collect();
        if mv
            .target
            .parse::<u32>()
            .ok()
            .map(|number| number == mv.source)
            .unwrap_or(false)
        {
            mv.target = numbers
                .first()
                .map(u32::to_string)
                .unwrap_or_else(|| "0".to_string());
        }
        egui::Window::new("Move Files to Changelist")
            .open(&mut open)
            .fixed_size([420.0, 190.0])
            .resizable(false)
            .collapsible(false)
            .frame(dialog_frame(ctx))
            .show(ctx, |ui| {
                ui.label(format!(
                    "Move {} file(s) from {} to:",
                    mv.paths.len(),
                    if mv.source == 0 {
                        "the default changelist".to_string()
                    } else {
                        format!("change {}", mv.source)
                    }
                ));
                egui::ComboBox::from_id_salt("pending-move-target")
                    .selected_text(if mv.target == "0" {
                        "default".to_string()
                    } else {
                        mv.target.clone()
                    })
                    .show_ui(ui, |ui| {
                        ui.selectable_value(&mut mv.target, "0".to_string(), "default");
                        for number in &numbers {
                            ui.selectable_value(
                                &mut mv.target,
                                number.to_string(),
                                number.to_string(),
                            );
                        }
                    });
                ui.add_space(8.0);
                ui.horizontal(|ui| {
                    if ui
                        .add_enabled(
                            !mv.paths.is_empty()
                                && self.busy.is_none()
                                && mv.target.parse::<u32>().ok() != Some(mv.source),
                            egui::Button::new("Move"),
                        )
                        .clicked()
                    {
                        apply = true;
                    }
                    if ui.button("Cancel").clicked() {
                        cancel = true;
                    }
                });
            });
        if apply {
            let target = mv.target.parse::<u32>().unwrap_or(0);
            self.apply_pending_move(mv.paths, target);
        } else if !cancel && open {
            self.pending_move = Some(mv);
        }
    }

    fn rename_move_dialog(&mut self, ctx: &egui::Context) {
        let Some(mut dialog) = self.rename_dialog.take() else {
            return;
        };
        let preview = self.rename_validation(&dialog);
        let idle = self.busy.is_none() && !dialog.submitting;
        let geometry = self.rename_geometry.unwrap_or_else(|| {
            Rect::from_min_size(
                Pos2::new(RENAME_DEFAULT_POS.0, RENAME_DEFAULT_POS.1),
                Vec2::new(RENAME_DEFAULT_SIZE.0, RENAME_DEFAULT_SIZE.1),
            )
        });
        let title = if dialog.from_depot.is_empty() {
            "Rename/Move".to_string()
        } else {
            format!("Rename/Move: {}", basename(&dialog.from_depot))
        };
        let mut open = true;
        let mut apply = false;
        let mut cancel = false;
        let response = egui::Window::new(title)
            .open(&mut open)
            .default_pos(geometry.min)
            .default_size([geometry.width(), geometry.height()])
            .min_size([520.0, 300.0])
            .resizable(true)
            .collapsible(false)
            .frame(dialog_frame(ctx))
            .show(ctx, |ui| {
                ui.label("Current path");
                ui.horizontal(|ui| {
                    ui.add(
                        egui::Label::new(
                            RichText::new(&dialog.from_depot).monospace().color(TEXT),
                        )
                        .wrap(),
                    );
                    if ui.small_button("Copy").clicked() {
                        ui.ctx().copy_text(dialog.from_depot.clone());
                    }
                });
                ui.label(
                    RichText::new(format!("Workspace file: {}", dialog.from_local))
                        .monospace()
                        .color(TEXT_DIM),
                );
                ui.add_space(8.0);
                egui::Grid::new("rename-fields")
                    .num_columns(2)
                    .spacing([8.0, 6.0])
                    .show(ui, |ui| {
                        ui.label("New name:");
                        let field_width = ui.available_width();
                        ui.add_sized(
                            [field_width, 24.0],
                            egui::TextEdit::singleline(&mut dialog.new_name),
                        );
                        ui.end_row();
                        ui.label("New location:");
                        let field_width = ui.available_width();
                        ui.add_sized(
                            [field_width, 24.0],
                            egui::TextEdit::singleline(&mut dialog.new_location),
                        );
                        ui.end_row();
                    });
                ui.add_space(6.0);
                ui.label("Destination");
                ui.horizontal(|ui| {
                    ui.add(
                        egui::Label::new(
                            RichText::new(if preview.to_depot.is_empty() {
                                "—"
                            } else {
                                preview.to_depot.as_str()
                            })
                            .monospace()
                            .color(TEXT),
                        )
                        .wrap(),
                    );
                    if !preview.to_depot.is_empty() && ui.small_button("Copy").clicked() {
                        ui.ctx().copy_text(preview.to_depot.clone());
                    }
                });
                if !preview.to_local.is_empty() {
                    ui.label(
                        RichText::new(format!("Workspace file: {}", preview.to_local))
                            .monospace()
                            .color(TEXT_DIM),
                    );
                }
                if preview.destination_exists {
                    ui.add_space(4.0);
                    ui.checkbox(
                        &mut dialog.confirm_overwrite,
                        "Overwrite the existing destination",
                    );
                }
                if !dialog.from_depot.is_empty() {
                    ui.label(
                        RichText::new(
                            "The old workspace file is kept until the move is submitted; the client core reads it during submit.",
                        )
                        .color(TEXT_DIM),
                    );
                    let is_open = self
                        .pending
                        .iter()
                        .any(|file| file.depot == dialog.from_depot);
                    if !is_open && !dialog.checked_out {
                        ui.label(
                            RichText::new(
                                "The source is not open; Apply checks it out into the default changelist first.",
                            )
                            .color(TEXT_DIM),
                        );
                    }
                }
                if dialog.submitting {
                    ui.horizontal(|ui| {
                        ui.spinner();
                        ui.label(RichText::new("Moving…").color(TEXT_DIM));
                    });
                }
                if let Some(error) = preview.error.as_ref() {
                    ui.add_space(4.0);
                    ui.label(RichText::new(error).color(Color32::from_rgb(0xE0, 0xB0, 0x40)));
                }
                if let Some(error) = dialog.error.as_ref() {
                    ui.add_space(4.0);
                    ui.separator();
                    egui::ScrollArea::vertical()
                        .id_salt("rename-error")
                        .max_height(100.0)
                        .show(ui, |ui| {
                            ui.label(RichText::new(error).color(RED));
                        });
                }
                ui.add_space(8.0);
                ui.separator();
                ui.horizontal(|ui| {
                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                        let can_apply = idle && preview.error.is_none();
                        if ui
                            .add_enabled(can_apply, egui::Button::new("Rename/Move"))
                            .on_disabled_hover_text(
                                "Fix the validation message, wait for the running command, or enable overwrite.",
                            )
                            .clicked()
                        {
                            apply = true;
                        }
                        if ui
                            .add_enabled(!dialog.submitting, egui::Button::new("Cancel"))
                            .clicked()
                        {
                            cancel = true;
                        }
                    });
                });
            });
        if apply {
            self.apply_rename(dialog);
            return;
        }
        if cancel {
            self.rename_dialog = None;
            return;
        }
        if !open {
            if dialog.submitting {
                self.rename_dialog = Some(dialog);
            } else {
                self.rename_dialog = None;
            }
            return;
        }
        self.rename_dialog = Some(dialog);
        if let Some(inner) = response {
            let rect = inner.response.rect;
            if rect.width() > 1.0
                && rect.height() > 1.0
                && self
                    .rename_geometry
                    .map(|saved| {
                        (saved.min - rect.min).length() > 0.5
                            || (saved.size() - rect.size()).length() > 0.5
                    })
                    .unwrap_or(true)
            {
                self.rename_geometry = Some(rect);
                self.mark_ui_dirty();
            }
        }
    }

    fn change_filetype_dialog(&mut self, ctx: &egui::Context) {
        let Some(mut dialog) = self.filetype_dialog.take() else {
            return;
        };
        let (new_type, validation_error) = self.filetype_validation(&dialog);
        let idle = self.busy.is_none() && !dialog.submitting;
        let geometry = self.filetype_geometry.unwrap_or_else(|| {
            Rect::from_min_size(
                Pos2::new(FILETYPE_DEFAULT_POS.0, FILETYPE_DEFAULT_POS.1),
                Vec2::new(FILETYPE_DEFAULT_SIZE.0, FILETYPE_DEFAULT_SIZE.1),
            )
        });
        let title = if dialog.label.is_empty() {
            "Change Filetype".to_string()
        } else {
            format!("Change Filetype: {}", dialog.label)
        };
        let mut open = true;
        let mut apply = false;
        let mut cancel = false;
        let response = egui::Window::new(title)
            .open(&mut open)
            .default_pos(geometry.min)
            .default_size([geometry.width(), geometry.height()])
            .min_size([440.0, 300.0])
            .resizable(true)
            .collapsible(false)
            .frame(dialog_frame(ctx))
            .show(ctx, |ui| {
                ui.label("Depot path");
                ui.add(
                    egui::Label::new(RichText::new(&dialog.depot).monospace().color(TEXT))
                        .wrap(),
                );
                ui.add_space(6.0);
                ui.horizontal(|ui| {
                    ui.label("Current filetype:");
                    ui.add(
                        egui::Label::new(
                            RichText::new(&dialog.current_type).monospace().color(TEXT),
                        ),
                    );
                });
                ui.add_space(8.0);
                ui.horizontal(|ui| {
                    ui.label("Base type:");
                    egui::ComboBox::from_id_salt("filetype-base")
                        .selected_text(dialog.base.as_str())
                        .width(150.0)
                        .show_ui(ui, |ui| {
                            for base in ["text", "binary", "utf16", "unicode"] {
                                ui.selectable_value(
                                    &mut dialog.base,
                                    base.to_string(),
                                    base,
                                );
                            }
                        });
                });
                ui.add_space(4.0);
                ui.label(RichText::new("Modifiers").strong());
                ui.horizontal_wrapped(|ui| {
                    for (modifier, label) in FILETYPE_MODIFIERS {
                        let mut checked = dialog.modifiers.contains(modifier);
                        if ui.checkbox(&mut checked, label).changed() {
                            if checked {
                                dialog.modifiers.insert(modifier.to_string());
                            } else {
                                dialog.modifiers.remove(modifier);
                            }
                        }
                    }
                });
                ui.add_space(6.0);
                ui.horizontal(|ui| {
                    ui.label("New filetype:");
                    ui.add(
                        egui::Label::new(
                            RichText::new(new_type.as_str()).monospace().color(ACCENT),
                        ),
                    );
                });
                ui.label(
                    RichText::new(
                        "The new type is applied to the open file; it is stored by the depot when the pending change is submitted.",
                    )
                    .color(TEXT_DIM),
                );
                if dialog.submitting {
                    ui.horizontal(|ui| {
                        ui.spinner();
                        ui.label(RichText::new("Applying…").color(TEXT_DIM));
                    });
                }
                if let Some(error) = validation_error.as_ref() {
                    ui.add_space(4.0);
                    ui.label(RichText::new(error).color(Color32::from_rgb(0xE0, 0xB0, 0x40)));
                }
                if let Some(error) = dialog.error.as_ref() {
                    ui.add_space(4.0);
                    ui.separator();
                    egui::ScrollArea::vertical()
                        .id_salt("filetype-error")
                        .max_height(100.0)
                        .show(ui, |ui| {
                            ui.label(RichText::new(error).color(RED));
                        });
                }
                ui.add_space(8.0);
                ui.separator();
                ui.horizontal(|ui| {
                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                        let can_apply = idle && validation_error.is_none();
                        if ui
                            .add_enabled(can_apply, egui::Button::new("Apply"))
                            .clicked()
                        {
                            apply = true;
                        }
                        if ui
                            .add_enabled(!dialog.submitting, egui::Button::new("Cancel"))
                            .clicked()
                        {
                            cancel = true;
                        }
                    });
                });
            });
        if apply {
            self.apply_filetype(dialog);
            return;
        }
        if cancel {
            self.filetype_dialog = None;
            return;
        }
        if !open {
            if dialog.submitting {
                self.filetype_dialog = Some(dialog);
            } else {
                self.filetype_dialog = None;
            }
            return;
        }
        self.filetype_dialog = Some(dialog);
        if let Some(inner) = response {
            let rect = inner.response.rect;
            if rect.width() > 1.0
                && rect.height() > 1.0
                && self
                    .filetype_geometry
                    .map(|saved| {
                        (saved.min - rect.min).length() > 0.5
                            || (saved.size() - rect.size()).length() > 0.5
                    })
                    .unwrap_or(true)
            {
                self.filetype_geometry = Some(rect);
                self.mark_ui_dirty();
            }
        }
    }

    fn file_properties_dialog(&mut self, ctx: &egui::Context) {
        let Some(dialog) = self.properties_dialog.take() else {
            return;
        };
        let idle = self.busy.is_none();
        let refreshable = !dialog.depot.is_empty()
            && dialog.depot.starts_with("//depot/")
            && self.files.iter().any(|file| file.depot == dialog.depot);
        let geometry = self.properties_geometry.unwrap_or_else(|| {
            Rect::from_min_size(
                Pos2::new(PROPERTIES_DEFAULT_POS.0, PROPERTIES_DEFAULT_POS.1),
                Vec2::new(PROPERTIES_DEFAULT_SIZE.0, PROPERTIES_DEFAULT_SIZE.1),
            )
        });
        let title = if dialog.label.is_empty() {
            "File Properties".to_string()
        } else {
            format!("File Properties: {}", dialog.label)
        };
        let mut open = true;
        let mut close = false;
        let mut refresh = false;
        let mut copy_all: Option<String> = None;
        let response = egui::Window::new(title)
            .open(&mut open)
            .default_pos(geometry.min)
            .default_size([geometry.width(), geometry.height()])
            .min_size([480.0, 320.0])
            .resizable(true)
            .collapsible(false)
            .frame(dialog_frame(ctx))
            .show(ctx, |ui| {
                if dialog.loading {
                    ui.horizontal(|ui| {
                        ui.spinner();
                        ui.label(RichText::new("Reading fstat…").color(TEXT_DIM));
                    });
                }
                if let Some(note) = dialog.note.as_ref() {
                    ui.label(RichText::new(note).color(TEXT_DIM));
                    ui.add_space(4.0);
                }
                if let Some(error) = dialog.error.as_ref() {
                    ui.label(RichText::new(error).color(RED));
                    ui.add_space(4.0);
                }
                egui::ScrollArea::vertical()
                    .id_salt("file-properties-rows")
                    .auto_shrink([false, false])
                    .max_height((ui.available_height() - 40.0).max(80.0))
                    .show(ui, |ui| {
                        egui::Grid::new("file-properties")
                            .num_columns(3)
                            .spacing([10.0, 4.0])
                            .striped(true)
                            .show(ui, |ui| {
                                for (label, value) in &dialog.rows {
                                    ui.add(
                                        egui::Label::new(
                                            RichText::new(label.as_str())
                                                .strong()
                                                .color(TEXT_SOFT),
                                        )
                                        .wrap(),
                                    );
                                    ui.add(
                                        egui::Label::new(
                                            RichText::new(value.as_str())
                                                .monospace()
                                                .color(TEXT),
                                        )
                                        .wrap(),
                                    );
                                    if ui.small_button("Copy").clicked() {
                                        ui.ctx().copy_text(value.clone());
                                    }
                                    ui.end_row();
                                }
                            });
                        if dialog.rows.is_empty() && !dialog.loading {
                            ui.label(RichText::new("No properties are available.").color(TEXT_DIM));
                        }
                    });
                ui.add_space(6.0);
                ui.separator();
                ui.horizontal(|ui| {
                    let can_refresh = idle && refreshable;
                    if ui
                        .add_enabled(can_refresh, egui::Button::new("Refresh"))
                        .on_disabled_hover_text(
                            "Only depot files have fstat properties to refresh.",
                        )
                        .clicked()
                    {
                        refresh = true;
                    }
                    if ui.button("Copy All").clicked() {
                        copy_all = Some(
                            dialog
                                .rows
                                .iter()
                                .map(|(label, value)| format!("{label}: {value}"))
                                .collect::<Vec<_>>()
                                .join("\n"),
                        );
                    }
                    if ui.button("Close").clicked() {
                        close = true;
                    }
                });
            });
        if let Some(text) = copy_all {
            ctx.copy_text(text);
        }
        if refresh {
            self.properties_dialog = Some(dialog);
            self.refresh_properties();
            return;
        }
        if close || !open {
            self.properties_dialog = None;
            return;
        }
        self.properties_dialog = Some(dialog);
        if let Some(inner) = response {
            let rect = inner.response.rect;
            if rect.width() > 1.0
                && rect.height() > 1.0
                && self
                    .properties_geometry
                    .map(|saved| {
                        (saved.min - rect.min).length() > 0.5
                            || (saved.size() - rect.size()).length() > 0.5
                    })
                    .unwrap_or(true)
            {
                self.properties_geometry = Some(rect);
                self.mark_ui_dirty();
            }
        }
    }

    /// Re-run fstat for the currently displayed properties dialog.
    fn refresh_properties(&mut self) {
        let Some(depot) = self
            .properties_dialog
            .as_ref()
            .map(|dialog| dialog.depot.clone())
            .filter(|depot| !depot.is_empty())
        else {
            return;
        };
        if self.busy.is_some() {
            return;
        }
        self.fstat_buf.clear();
        self.fstat_records.clear();
        self.file_op_errors.clear();
        if let Some(dialog) = self.properties_dialog.as_mut() {
            dialog.loading = true;
            dialog.error = None;
        }
        self.start(Job::FstatProps, "user-fstat", vec![depot]);
        if self.busy.is_none() {
            let error = self.take_file_op_errors(
                "The fstat command could not be started; see the Log.",
            );
            if let Some(dialog) = self.properties_dialog.as_mut() {
                dialog.loading = false;
                dialog.error = Some(error);
            }
        }
    }

    fn shelve_dialog(&mut self, ctx: &egui::Context) {
        let Some(mut dialog) = self.shelve.take() else {
            return;
        };
        let targets = self.shelve_target_numbers();
        let files: Vec<FileEntry> = self
            .pending
            .iter()
            .filter(|file| file.change == dialog.target)
            .cloned()
            .collect();
        let all: BTreeSet<String> = files.iter().map(|file| file.depot.clone()).collect();
        dialog.included.retain(|path| all.contains(path));
        let shelf_exists = self.shelves.contains_key(&dialog.target);
        let idle = self.busy.is_none() && self.shelf_stage == ShelfStage::Idle;
        let target_label = if dialog.target == 0 {
            "default".to_string()
        } else {
            dialog.target.to_string()
        };
        let title = format!("Shelve Files: {target_label}");
        let progress_text = self.status.clone();
        let revert_before = dialog.revert_after;
        let geometry = self.shelve_geometry.unwrap_or_else(|| {
            Rect::from_min_size(
                Pos2::new(SHELVE_DEFAULT_POS.0, SHELVE_DEFAULT_POS.1),
                Vec2::new(SHELVE_DEFAULT_SIZE.0, SHELVE_DEFAULT_SIZE.1),
            )
        });
        let mut open = true;
        let mut apply = false;
        let mut close = false;
        let mut new_target = None;
        let response = egui::Window::new(title)
            .open(&mut open)
            .default_pos(geometry.min)
            .default_size([geometry.width(), geometry.height()])
            .min_size([520.0, 360.0])
            .resizable(true)
            .collapsible(false)
            .frame(dialog_frame(ctx))
            .show(ctx, |ui| {
                ui.horizontal(|ui| {
                    ui.label("Target changelist:");
                    egui::ComboBox::from_id_salt("shelve-target")
                        .selected_text(if dialog.target == 0 {
                            "default".to_string()
                        } else {
                            dialog.target.to_string()
                        })
                        .width(150.0)
                        .show_ui(ui, |ui| {
                            for target in &targets {
                                let label = if *target == 0 {
                                    "default".to_string()
                                } else {
                                    target.to_string()
                                };
                                if ui
                                    .selectable_value(
                                        &mut dialog.target,
                                        *target,
                                        format!(
                                            "{label}  ({} open file(s))",
                                            self.pending
                                                .iter()
                                                .filter(|file| file.change == *target)
                                                .count()
                                        ),
                                    )
                                    .clicked()
                                {
                                    new_target = Some(*target);
                                }
                            }
                        });
                });
                if dialog.target == 0 {
                    ui.label(
                        RichText::new(
                            "Shelving from the default changelist first saves a new numbered changelist.",
                        )
                        .color(TEXT_DIM),
                    );
                }
                let (_, description, _, _) = self.pending_change_meta(dialog.target);
                if !description.is_empty() {
                    ui.label(
                        RichText::new(truncate_text(
                            ui.ctx(),
                            &description,
                            13.0,
                            ui.available_width(),
                        ))
                        .color(TEXT_DIM),
                    );
                }
                ui.add_space(4.0);
                ui.label(format!(
                    "Files ({} of {} included):",
                    dialog.included.len(),
                    files.len()
                ));
                if files.is_empty() {
                    ui.label(
                        RichText::new("No open files remain in this changelist.").color(TEXT_DIM),
                    );
                } else {
                    ui.horizontal(|ui| {
                        if ui.small_button("Select All").clicked() {
                            dialog.included = all.clone();
                        }
                        if ui.small_button("Select None").clicked() {
                            dialog.included.clear();
                        }
                    });
                    egui::ScrollArea::vertical()
                        .id_salt("shelve-files")
                        .max_height(200.0)
                        .auto_shrink([false, false])
                        .show(ui, |ui| {
                            for file in &files {
                                let mut checked = dialog.included.contains(&file.depot);
                                let label = format!("{}  [{}]", file.depot, file.action);
                                if ui.checkbox(&mut checked, label).changed() {
                                    if checked {
                                        dialog.included.insert(file.depot.clone());
                                    } else {
                                        dialog.included.remove(&file.depot);
                                    }
                                }
                            }
                        });
                }
                ui.add_space(6.0);
                ui.separator();
                ui.label(RichText::new("Options").strong());
                if ui
                    .checkbox(
                        &mut dialog.revert_after,
                        "Revert checked out files after shelving them",
                    )
                    .changed()
                {
                    self.shelve_revert_after = dialog.revert_after;
                    self.mark_ui_dirty();
                }
                if shelf_exists {
                    ui.checkbox(
                        &mut dialog.overwrite,
                        "Replace the existing shelf (required by the client core)",
                    );
                }
                ui.label(
                    RichText::new(
                        "The client core shelves every open file in the selected changelist; a per-file subset cannot be honoured. Skip-unchanged and revert+delete options are not exposed by this core.",
                    )
                    .color(TEXT_DIM),
                );
                if !all.is_empty() && dialog.included != all {
                    ui.label(
                        RichText::new(
                            "Include all files in the changelist to enable Shelve, or move the others first.",
                        )
                        .color(Color32::from_rgb(0xE0, 0xB0, 0x40)),
                    );
                }
                if shelf_exists && !dialog.overwrite {
                    ui.label(
                        RichText::new("The existing shelf would be kept, which this core cannot do.")
                            .color(Color32::from_rgb(0xE0, 0xB0, 0x40)),
                    );
                }
                if dialog.completed {
                    ui.label(
                        RichText::new(
                            "The shelf was created. Correct the reported post-shelve error, then close this window.",
                        )
                        .color(RED),
                    );
                }
                if let Some(error) = dialog.error.as_ref() {
                    ui.add_space(4.0);
                    ui.separator();
                    egui::ScrollArea::vertical()
                        .id_salt("shelve-error")
                        .max_height(100.0)
                        .show(ui, |ui| {
                            ui.label(RichText::new(error).color(RED));
                        });
                }
                ui.add_space(8.0);
                ui.separator();
                if self.busy.is_some() {
                    ui.horizontal(|ui| {
                        ui.spinner();
                        ui.label(RichText::new(&progress_text).color(TEXT_DIM));
                    });
                }
                let can_shelve = idle
                    && !dialog.completed
                    && !all.is_empty()
                    && dialog.included == all
                    && (!shelf_exists || dialog.overwrite);
                ui.horizontal(|ui| {
                    if dialog.completed {
                        if ui.button("Close").clicked() {
                            close = true;
                        }
                    } else {
                        if ui
                            .add_enabled(can_shelve, egui::Button::new("Shelve"))
                            .on_disabled_hover_text(
                                "Include the whole changelist and resolve any option error first.",
                            )
                            .clicked()
                        {
                            apply = true;
                        }
                        if ui
                            .add_enabled(idle, egui::Button::new("Cancel"))
                            .clicked()
                        {
                            close = true;
                        }
                    }
                });
            });
        if let Some(target) = new_target {
            dialog.target = target;
            dialog.included = self
                .pending
                .iter()
                .filter(|file| file.change == target)
                .map(|file| file.depot.clone())
                .collect();
            dialog.error = None;
        }
        if dialog.revert_after != revert_before {
            self.shelve_revert_after = dialog.revert_after;
            self.mark_ui_dirty();
        }
        if apply {
            self.shelve = Some(dialog);
            self.apply_shelve();
            return;
        }
        if close || !open {
            self.shelve = None;
            return;
        }
        self.shelve = Some(dialog);
        if let Some(inner) = response {
            let rect = inner.response.rect;
            if rect.width() > 1.0
                && rect.height() > 1.0
                && self
                    .shelve_geometry
                    .map(|saved| {
                        (saved.min - rect.min).length() > 0.5
                            || (saved.size() - rect.size()).length() > 0.5
                    })
                    .unwrap_or(true)
            {
                self.shelve_geometry = Some(rect);
                self.mark_ui_dirty();
            }
        }
    }

    fn unshelve_dialog(&mut self, ctx: &egui::Context) {
        let Some(mut dialog) = self.unshelve.take() else {
            return;
        };
        let sources: Vec<u32> = self.shelves.keys().copied().collect();
        let files = self.shelf_files(dialog.source);
        let all: BTreeSet<String> = files.iter().cloned().collect();
        dialog.included.retain(|path| all.contains(path));
        let shelf_exists = self.shelves.contains_key(&dialog.source);
        let idle = self.busy.is_none() && self.shelf_stage == ShelfStage::Idle;
        let targets = self.pending_change_numbers();
        let target_label = if dialog.target == 0 {
            "default".to_string()
        } else {
            dialog.target.to_string()
        };
        let title = format!("Unshelve: {target_label}");
        let progress_text = self.status.clone();
        let delete_before = dialog.delete_after;
        let geometry = self.unshelve_geometry.unwrap_or_else(|| {
            Rect::from_min_size(
                Pos2::new(UNSHELVE_DEFAULT_POS.0, UNSHELVE_DEFAULT_POS.1),
                Vec2::new(UNSHELVE_DEFAULT_SIZE.0, UNSHELVE_DEFAULT_SIZE.1),
            )
        });
        let target_conflicts = files
            .iter()
            .filter(|path| {
                self.pending
                    .iter()
                    .any(|file| file.depot.as_str() == path.as_str() && file.change == dialog.target)
            })
            .count();
        let local_overwrites = files
            .iter()
            .filter(|path| {
                std::path::Path::new(&self.cwd)
                    .join(basename(path.as_str()))
                    .exists()
            })
            .count();
        let mut open = true;
        let mut apply = false;
        let mut close = false;
        let mut new_source = None;
        let response = egui::Window::new(title)
            .open(&mut open)
            .default_pos(geometry.min)
            .default_size([geometry.width(), geometry.height()])
            .min_size([540.0, 420.0])
            .resizable(true)
            .collapsible(false)
            .frame(dialog_frame(ctx))
            .show(ctx, |ui| {
                ui.horizontal(|ui| {
                    ui.label("Shelf:");
                    egui::ComboBox::from_id_salt("unshelve-source")
                        .selected_text(if dialog.source == 0 {
                            "none".to_string()
                        } else {
                            dialog.source.to_string()
                        })
                        .width(150.0)
                        .show_ui(ui, |ui| {
                            for source in &sources {
                                let shelf = self.shelves.get(source);
                                let description = shelf
                                    .map(|shelf| shelf.description.as_str())
                                    .unwrap_or("");
                                if ui
                                    .selectable_value(
                                        &mut dialog.source,
                                        *source,
                                        format!(
                                            "{source}{}",
                                            if description.is_empty() {
                                                String::new()
                                            } else {
                                                format!("  {description}")
                                            }
                                        ),
                                    )
                                    .clicked()
                                {
                                    new_source = Some(*source);
                                }
                            }
                        });
                });
                if let Some(shelf) = self.shelves.get(&dialog.source) {
                    ui.label(
                        RichText::new(format!(
                            "Source change {} by {}@{}",
                            shelf.change,
                            if shelf.user.is_empty() {
                                &self.user
                            } else {
                                &shelf.user
                            },
                            if shelf.client.is_empty() {
                                &self.client
                            } else {
                                &shelf.client
                            }
                        ))
                        .color(TEXT_DIM),
                    );
                }
                ui.horizontal(|ui| {
                    ui.label("Target changelist:");
                    egui::ComboBox::from_id_salt("unshelve-target")
                        .selected_text(if dialog.target == 0 {
                            "default".to_string()
                        } else {
                            dialog.target.to_string()
                        })
                        .width(150.0)
                        .show_ui(ui, |ui| {
                            ui.selectable_value(&mut dialog.target, 0, "default");
                            for target in &targets {
                                ui.selectable_value(&mut dialog.target, *target, target.to_string());
                            }
                        });
                });
                ui.add_space(4.0);
                ui.label(format!(
                    "Files ({} of {} included):",
                    dialog.included.len(),
                    files.len()
                ));
                if files.is_empty() {
                    ui.label(
                        RichText::new(
                            "This client core does not enumerate the shelf; the server will unshelve every shelved file.",
                        )
                        .color(TEXT_DIM),
                    );
                } else {
                    ui.horizontal(|ui| {
                        if ui.small_button("Select All").clicked() {
                            dialog.included = all.clone();
                        }
                        if ui.small_button("Select None").clicked() {
                            dialog.included.clear();
                        }
                    });
                    egui::ScrollArea::vertical()
                        .id_salt("unshelve-files")
                        .max_height(190.0)
                        .auto_shrink([false, false])
                        .show(ui, |ui| {
                            for path in &files {
                                let mut checked = dialog.included.contains(path);
                                if ui.checkbox(&mut checked, path.as_str()).changed() {
                                    if checked {
                                        dialog.included.insert(path.clone());
                                    } else {
                                        dialog.included.remove(path);
                                    }
                                }
                            }
                        });
                }
                ui.add_space(6.0);
                ui.separator();
                ui.label(RichText::new("Preview / status").strong());
                ui.label(format!(
                    "Shelf files: {}{}",
                    files.len(),
                    if files.is_empty() {
                        " (not listed by the server)"
                    } else {
                        ""
                    }
                ));
                if target_conflicts > 0 {
                    ui.label(
                        RichText::new(format!(
                            "{target_conflicts} file(s) are already open in the target changelist and will be overwritten.",
                        ))
                        .color(Color32::from_rgb(0xE0, 0xB0, 0x40)),
                    );
                }
                if local_overwrites > 0 {
                    ui.label(
                        RichText::new(format!(
                            "{local_overwrites} local workspace file(s) already exist and will be overwritten.",
                        ))
                        .color(Color32::from_rgb(0xE0, 0xB0, 0x40)),
                    );
                }
                ui.label(
                    RichText::new(
                        "Conflict detection is limited: the client core has no shelf-revision query. Unshelve writes the shelf contents over the workspace files and opens them in the target changelist.",
                    )
                    .color(TEXT_DIM),
                );
                ui.separator();
                ui.label(RichText::new("Options").strong());
                let mut forced_overwrite = true;
                ui.add_enabled(
                    false,
                    egui::Checkbox::new(
                        &mut forced_overwrite,
                        "Overwrite workspace files (required by the client core)",
                    ),
                );
                if ui
                    .checkbox(
                        &mut dialog.delete_after,
                        "Delete the shelved files after a successful unshelve",
                    )
                    .changed()
                {
                    self.unshelve_delete_after = dialog.delete_after;
                    self.mark_ui_dirty();
                }
                ui.label(
                    RichText::new(
                        "Per-file subsets and revert-before-unshelve are not supported by this client core.",
                    )
                    .color(TEXT_DIM),
                );
                if !all.is_empty() && dialog.included != all {
                    ui.label(
                        RichText::new(
                            "Include all shelved files to enable Unshelve, or split the shelf first.",
                        )
                        .color(Color32::from_rgb(0xE0, 0xB0, 0x40)),
                    );
                }
                if dialog.completed {
                    ui.label(
                        RichText::new(
                            "The unshelve completed. Correct the reported post-unshelve error, then close this window.",
                        )
                        .color(RED),
                    );
                }
                if let Some(error) = dialog.error.as_ref() {
                    ui.add_space(4.0);
                    ui.separator();
                    egui::ScrollArea::vertical()
                        .id_salt("unshelve-error")
                        .max_height(100.0)
                        .show(ui, |ui| {
                            ui.label(RichText::new(error).color(RED));
                        });
                }
                ui.add_space(8.0);
                ui.separator();
                if self.busy.is_some() {
                    ui.horizontal(|ui| {
                        ui.spinner();
                        ui.label(RichText::new(&progress_text).color(TEXT_DIM));
                    });
                }
                let can_unshelve = idle
                    && !dialog.completed
                    && shelf_exists
                    && (all.is_empty() || dialog.included == all);
                ui.horizontal(|ui| {
                    if dialog.completed {
                        if ui.button("Close").clicked() {
                            close = true;
                        }
                    } else {
                        if ui
                            .add_enabled(can_unshelve, egui::Button::new("Unshelve"))
                            .on_disabled_hover_text(
                                "Choose a loaded shelf and include every file it reports.",
                            )
                            .clicked()
                        {
                            apply = true;
                        }
                        if ui
                            .add_enabled(idle, egui::Button::new("Cancel"))
                            .clicked()
                        {
                            close = true;
                        }
                    }
                });
            });
        if let Some(source) = new_source {
            dialog.source = source;
            dialog.included = self.shelf_files(source).into_iter().collect();
            dialog.error = None;
        }
        if dialog.delete_after != delete_before {
            self.unshelve_delete_after = dialog.delete_after;
            self.mark_ui_dirty();
        }
        if apply {
            self.unshelve = Some(dialog);
            self.apply_unshelve();
            return;
        }
        if close || !open {
            self.unshelve = None;
            return;
        }
        self.unshelve = Some(dialog);
        if let Some(inner) = response {
            let rect = inner.response.rect;
            if rect.width() > 1.0
                && rect.height() > 1.0
                && self
                    .unshelve_geometry
                    .map(|saved| {
                        (saved.min - rect.min).length() > 0.5
                            || (saved.size() - rect.size()).length() > 0.5
                    })
                    .unwrap_or(true)
            {
                self.unshelve_geometry = Some(rect);
                self.mark_ui_dirty();
            }
        }
    }

    fn delete_shelf_confirm_dialog(&mut self, ctx: &egui::Context) {
        let Some(mut confirm) = self.delete_shelf_confirm.take() else {
            return;
        };
        let count = self.shelf_file_count(confirm.change);
        let idle = self.busy.is_none() && self.shelf_stage == ShelfStage::Idle;
        let mut open = true;
        let mut delete = false;
        let mut cancel = false;
        egui::Window::new("Delete Shelved Files")
            .open(&mut open)
            .fixed_size([480.0, 210.0])
            .resizable(false)
            .collapsible(false)
            .frame(dialog_frame(ctx))
            .show(ctx, |ui| {
                ui.label(format!(
                    "Delete the shelved files in change {}? This cannot be undone.",
                    confirm.change
                ));
                match count {
                    Some(0) => {
                        ui.label(
                            RichText::new(
                                "The shelf is present but the client core did not list its files.",
                            )
                            .color(TEXT_DIM),
                        );
                    }
                    Some(count) => {
                        ui.label(
                            RichText::new(format!("{count} shelved file(s) will be removed."))
                                .color(TEXT_DIM),
                        );
                    }
                    None => {
                        ui.label(
                            RichText::new("No shelf is loaded for this changelist.")
                                .color(TEXT_DIM),
                        );
                    }
                }
                if let Some(error) = confirm.error.as_ref() {
                    ui.add_space(4.0);
                    ui.label(RichText::new(error).color(RED));
                }
                ui.add_space(10.0);
                ui.horizontal(|ui| {
                    if ui
                        .add_enabled(idle && count.is_some(), egui::Button::new("Delete"))
                        .clicked()
                    {
                        delete = true;
                    }
                    if ui
                        .add_enabled(idle, egui::Button::new("Cancel"))
                        .clicked()
                    {
                        cancel = true;
                    }
                });
            });
        if delete {
            let change = confirm.change;
            if self.start_delete_shelf(change) {
                self.delete_shelf_confirm = Some(confirm);
            } else {
                confirm.error = Some("Could not start the shelf deletion.".to_string());
                self.delete_shelf_confirm = Some(confirm);
            }
            return;
        }
        if cancel || !open {
            self.delete_shelf_confirm = None;
            return;
        }
        self.delete_shelf_confirm = Some(confirm);
    }

    fn delete_change_confirm_dialog(&mut self, ctx: &egui::Context) {
        let Some(number) = self.confirm_delete_change else {
            return;
        };
        let mut open = true;
        let mut confirmed = false;
        let mut cancel = false;
        let can_delete = self.can_delete_pending_change(number);
        let idle = self.busy.is_none();
        egui::Window::new("Delete Changelist")
            .open(&mut open)
            .fixed_size([460.0, 180.0])
            .resizable(false)
            .collapsible(false)
            .frame(dialog_frame(ctx))
            .show(ctx, |ui| {
                ui.label(format!(
                    "Delete pending changelist {}? This cannot be undone.",
                    number
                ));
                ui.label(
                    RichText::new(
                        "Only empty numbered changelists owned by you can be deleted; the default changelist is never deletable.",
                    )
                    .color(TEXT_DIM),
                );
                ui.add_space(10.0);
                ui.horizontal(|ui| {
                    if ui
                        .add_enabled(idle && can_delete, egui::Button::new("Delete"))
                        .clicked()
                    {
                        confirmed = true;
                    }
                    if ui.button("Cancel").clicked() {
                        cancel = true;
                    }
                });
            });
        if confirmed {
            self.confirm_delete_change = None;
            self.delete_pending_change(number);
        } else if cancel || !open {
            self.confirm_delete_change = None;
        }
    }

    fn delete_confirm_dialog(&mut self, ctx: &egui::Context) {
        let Some(path) = self.confirm_delete.clone() else {
            return;
        };
        let mut open = true;
        let mut confirmed = false;
        egui::Window::new("Delete Local File")
            .open(&mut open)
            .fixed_size([520.0, 170.0])
            .resizable(false)
            .collapsible(false)
            .frame(dialog_frame(ctx))
            .show(ctx, |ui| {
                ui.add_space(6.0);
                ui.label("Delete this untracked local file?");
                ui.label(egui::RichText::new(&path).monospace());
                ui.add_space(10.0);
                ui.horizontal(|ui| {
                    if ui.button("Delete").clicked() {
                        confirmed = true;
                    }
                    if ui.button("Cancel").clicked() {
                        self.confirm_delete = None;
                    }
                });
            });
        if confirmed {
            match std::fs::remove_file(&path) {
                Ok(()) => self.status = format!("Deleted local file {path}"),
                Err(error) => self.status = format!("Could not delete {path}: {error}"),
            }
            self.confirm_delete = None;
        } else if !open {
            self.confirm_delete = None;
        }
    }

    fn submit_dialog(&mut self, ctx: &egui::Context) {
        let Some(mut state) = self.submit.take() else {
            return;
        };
        let validation = self.submit_validation(&state);
        let busy = self.submit_stage != SubmitStage::Idle || self.busy.is_some();
        let stage_text = match self.submit_stage {
            SubmitStage::Idle if busy => self.status.clone(),
            SubmitStage::Idle => String::new(),
            SubmitStage::Saving => "Saving changelist description…".to_string(),
            SubmitStage::Fixing => "Updating changelist jobs…".to_string(),
            SubmitStage::Submitting => "Submitting…".to_string(),
        };
        let change_label = if state.change == 0 {
            "default".to_string()
        } else {
            state.change.to_string()
        };
        let title = format!("Submit Changelist: {change_label}");
        let mut open = true;
        let mut do_save = false;
        let mut do_submit = false;
        let mut close = false;

        egui::Window::new(title)
            .open(&mut open)
            .default_size([720.0, 680.0])
            .min_size([560.0, 420.0])
            .resizable(true)
            .collapsible(false)
            .frame(dialog_frame(ctx))
            .show(ctx, |ui| {
                egui::Grid::new("submit-meta")
                    .num_columns(2)
                    .spacing([18.0, 4.0])
                    .show(ui, |ui| {
                        ui.label("Changelist:");
                        ui.label(RichText::new(&change_label).color(ACCENT));
                        ui.end_row();
                        ui.label("Client:");
                        ui.label(state.client.as_str());
                        ui.end_row();
                        ui.label("User:");
                        ui.label(state.user.as_str());
                        ui.end_row();
                        if state.change == 0 {
                            ui.label("Save/Submit:");
                            ui.label(
                                RichText::new(
                                    "a new numbered changelist will be created; default-changelist files move with it, but only included files are submitted",
                                )
                                .color(TEXT_DIM),
                            );
                            ui.end_row();
                        }
                    });
                if let Some(change) = state.last_submitted {
                    ui.label(
                        RichText::new(format!("Change {change} was submitted.")).color(ACCENT),
                    );
                }
                ui.add_space(4.0);
                ui.label("Description:");
                ui.add(
                    egui::TextEdit::multiline(&mut state.description)
                        .desired_rows(4)
                        .desired_width(f32::INFINITY),
                );

                ui.add_space(6.0);
                egui::Frame::none()
                    .fill(BG_ALT)
                    .stroke(Stroke::new(1.0_f32, HAIRLINE_DARK))
                    .inner_margin(egui::Margin::same(8.0))
                    .show(ui, |ui| {
                        ui.label(RichText::new("Validation").strong());
                        for blocker in &validation.blockers {
                            ui.label(RichText::new(format!("✖ {blocker}")).color(RED));
                        }
                        for warning in &validation.warnings {
                            ui.label(
                                RichText::new(format!("! {warning}"))
                                    .color(Color32::from_rgb(0xE0, 0xB0, 0x40)),
                            );
                        }
                        for note in &validation.notes {
                            ui.label(RichText::new(format!("• {note}")).color(TEXT_DIM));
                        }
                    });

                ui.add_space(6.0);
                egui::CollapsingHeader::new(format!(
                    "Files ({} of {} included)",
                    validation.included, validation.total
                ))
                .default_open(true)
                .show(ui, |ui| {
                    if state.files.is_empty() {
                        ui.label(
                            RichText::new("No open files are associated with this changelist.")
                                .color(TEXT_DIM),
                        );
                        return;
                    }
                    ui.horizontal(|ui| {
                        if ui.small_button("Select All").clicked() {
                            for file in &mut state.files {
                                file.included = true;
                            }
                        }
                        if ui.small_button("Select None").clicked() {
                            for file in &mut state.files {
                                file.included = false;
                            }
                        }
                    });
                    egui::ScrollArea::vertical()
                        .id_salt("submit-files")
                        .max_height(190.0)
                        .auto_shrink([false, false])
                        .show(ui, |ui| {
                            for file in &mut state.files {
                                let mut label = format!(
                                    "{}  [{}]",
                                    file.depot,
                                    if file.action.is_empty() {
                                        "unknown"
                                    } else {
                                        file.action.as_str()
                                    }
                                );
                                if file.checked {
                                    if let (Some(head), Some(have)) =
                                        (file.head_rev, file.have_rev)
                                    {
                                        label.push_str(&format!("  head #{head} / have #{have}"));
                                    }
                                    if let Some(owner) = file.action_owner.as_ref() {
                                        if !owner.is_empty() {
                                            label.push_str(&format!("  opened by {owner}"));
                                        }
                                    }
                                }
                                if self.submit_sync_state(file) == Some(true) {
                                    label.push_str("  NOT AT HEAD");
                                }
                                ui.checkbox(&mut file.included, label);
                            }
                        });
                });

                ui.add_space(4.0);
                egui::CollapsingHeader::new(format!("Jobs ({})", state.jobs.len()))
                    .default_open(true)
                    .show(ui, |ui| {
                        if state.loading_jobs {
                            ui.horizontal(|ui| {
                                ui.spinner();
                                ui.label("Loading existing jobs…");
                            });
                        }
                        if state.jobs.is_empty() {
                            ui.label(
                                RichText::new("No jobs are fixed by this changelist.")
                                    .color(TEXT_DIM),
                            );
                        } else {
                            let jobs = state.jobs.clone();
                            for job in jobs {
                                ui.horizontal(|ui| {
                                    ui.monospace(job.as_str());
                                    if ui
                                        .add_enabled(
                                            !busy && !state.loading_jobs,
                                            egui::Button::new("Remove"),
                                        )
                                        .clicked()
                                    {
                                        state.jobs.retain(|candidate| candidate != &job);
                                        if state.original_jobs.contains(&job) {
                                            state.removed_jobs.insert(job.clone());
                                        }
                                    }
                                });
                            }
                        }
                        ui.horizontal(|ui| {
                            ui.label("Job:");
                            ui.add_sized(
                                [180.0, 22.0],
                                egui::TextEdit::singleline(&mut state.job_input),
                            );
                            if ui
                                .add_enabled(
                                    !busy && !state.loading_jobs && !state.job_input.trim().is_empty(),
                                    egui::Button::new("Add"),
                                )
                                .clicked()
                            {
                                let job = state.job_input.trim().to_string();
                                if job.split_whitespace().count() != 1 {
                                    state.error = Some(
                                        "Job names must not contain whitespace.".to_string(),
                                    );
                                } else if !state.jobs.contains(&job) {
                                    state.jobs.push(job.clone());
                                    state.removed_jobs.remove(&job);
                                    state.job_input.clear();
                                    state.error = None;
                                }
                            }
                        });
                    });

                ui.add_space(4.0);
                egui::CollapsingHeader::new("Shelved (0)")
                    .default_open(false)
                    .show(ui, |ui| {
                        ui.label(
                            RichText::new(
                                "Shelved files are not exposed by the current client core; none are shown or submitted from this window.",
                            )
                            .color(TEXT_DIM),
                        );
                    });

                ui.add_space(4.0);
                egui::CollapsingHeader::new("Options")
                    .default_open(true)
                    .show(ui, |ui| {
                        egui::ComboBox::from_id_salt("submit-unchanged")
                            .selected_text(state.unchanged.label())
                            .show_ui(ui, |ui| {
                                for option in SubmitUnchanged::ALL {
                                    ui.selectable_value(
                                        &mut state.unchanged,
                                        option,
                                        option.label(),
                                    );
                                }
                            });
                        ui.checkbox(
                            &mut state.keep_open,
                            "Keep this window open after a successful submit",
                        );
                        ui.label(
                            RichText::new(
                                "The current client core enforces reopen with submit -r; submitunchanged/revertunchanged/leaveunchanged are shown for parity but are not applied by the server.",
                            )
                            .color(TEXT_DIM),
                        );
                    });

                if let Some(error) = state.error.as_ref() {
                    ui.add_space(4.0);
                    ui.separator();
                    egui::ScrollArea::vertical()
                        .id_salt("submit-error")
                        .max_height(120.0)
                        .show(ui, |ui| {
                            ui.label(RichText::new(error).color(RED));
                        });
                }

                ui.add_space(8.0);
                ui.separator();
                if busy {
                    ui.horizontal(|ui| {
                        ui.spinner();
                        ui.label(RichText::new(&stage_text).color(TEXT_DIM));
                    });
                }
                ui.horizontal(|ui| {
                    let can_edit = !busy && !state.loading_jobs;
                    if ui
                        .add_enabled(can_edit, egui::Button::new("Save"))
                        .on_hover_text("Save the description without submitting")
                        .clicked()
                    {
                        do_save = true;
                    }
                    if ui
                        .add_enabled(
                            can_edit && validation.blockers.is_empty(),
                            egui::Button::new("Submit"),
                        )
                        .on_hover_text(if validation.blockers.is_empty() {
                            "Submit the included files"
                        } else {
                            "Resolve the validation blockers first"
                        })
                        .clicked()
                    {
                        do_submit = true;
                    }
                    if ui
                        .add_enabled(!busy, egui::Button::new("Cancel"))
                        .on_hover_text("Close without submitting")
                        .clicked()
                    {
                        close = true;
                    }
                });
            });

        if do_save {
            self.submit = Some(state);
            self.start_submit_save(false);
            return;
        }
        if do_submit {
            self.submit = Some(state);
            let valid = self
                .submit
                .as_ref()
                .map(|state| self.submit_validation(state).blockers.is_empty())
                .unwrap_or(false);
            if valid {
                self.start_submit_save(true);
            }
            return;
        }
        if close || !open {
            if self.submit_stage == SubmitStage::Idle {
                self.submit = None;
                self.submit_fstat_buf.clear();
            } else {
                // An in-flight submit keeps its working copy so a failure can
                // return to an editable dialog.
                self.submit = Some(state);
            }
            return;
        }
        self.submit = Some(state);
    }

    fn reconcile_dialog(&mut self, ctx: &egui::Context) {
        if !self.reconcile_open {
            return;
        }
        let mut open = self.reconcile_open;
        egui::Window::new("Reconcile Offline Work")
            .frame(dialog_frame(ctx))
            .open(&mut open)
            .resizable(false)
            .show(ctx, |ui| {
                ui.label("Add files to pending changelist: default");
                ui.checkbox(&mut self.reconcile_preview, "Preview only");
                ui.label("Detect moved files when reconciling offline work");
                ui.label("Apply P4IGNORE files for this workspace");
                ui.horizontal(|ui| {
                    if ui.button("Preview").clicked() {
                        self.start(
                            Job::ReconcilePreview,
                            "user-reconcile",
                            vec!["-n".into(), "//...".into()],
                        );
                        self.reconcile_open = false;
                    }
                    if ui.button("Reconcile").clicked() {
                        self.start(Job::Reconcile, "user-reconcile", vec!["//...".into()]);
                        self.reconcile_open = false;
                    }
                    if ui.button("Cancel").clicked() {
                        self.reconcile_open = false;
                    }
                });
            });
        self.reconcile_open = open && self.reconcile_open;
    }

    /// Open a structured spec editor. A new workspace starts empty (no fixed
    /// `//depot/...` mapping); an existing workspace is fetched by name using a
    /// per-command client override so it does not disturb the current one.
    fn open_workspace_editor(&mut self, name: Option<String>, is_new: bool) {
        if is_new {
            let root = if self.nw_root.trim().is_empty() {
                self.cwd.clone()
            } else {
                self.nw_root.trim().to_string()
            };
            let form = ClientSpecForm {
                client: self.nw_name.trim().to_string(),
                owner: self.user.clone(),
                host: net::hostname(),
                root,
                options: "noallwrite noclobber nocompress unlocked nomodtime normdir"
                    .to_string(),
                submit_options: "submitunchanged".to_string(),
                line_end: "local".to_string(),
                ..ClientSpecForm::default()
            };
            let form = if self.workspace_sections.advanced {
                let raw = render_client_spec(&form);
                ClientSpecForm { raw, ..form }
            } else {
                form
            };
            self.workspace_editor = Some(WorkspaceEditor {
                form,
                original_raw: String::new(),
                editing_name: String::new(),
                is_new: true,
                switch_after: self.nw_switch,
                loading: false,
                saving: false,
                load_error: None,
                confirm_stream_save: false,
                advanced: self.workspace_sections.advanced,
            });
            self.nw_name.clear();
            self.mark_ui_dirty();
            return;
        }
        let name = name.unwrap_or_else(|| self.client.clone());
        if name.trim().is_empty() {
            self.status = "Select a workspace first".to_string();
            return;
        }
        self.workspace_editor = Some(WorkspaceEditor {
            form: ClientSpecForm::default(),
            original_raw: String::new(),
            editing_name: name.clone(),
            is_new: false,
            switch_after: false,
            loading: true,
            saving: false,
            load_error: None,
            confirm_stream_save: false,
            advanced: self.workspace_sections.advanced,
        });
        self.start_with_client(
            Job::GetClientSpec,
            "user-client",
            vec!["-o".into(), name.clone()],
            None,
            Some(name),
        );
    }

    fn reload_workspace_editor(&mut self) {
        let Some(editor) = self.workspace_editor.as_ref() else {
            return;
        };
        if editor.is_new || editor.loading || editor.saving {
            return;
        }
        let name = editor.editing_name.clone();
        if let Some(editor) = self.workspace_editor.as_mut() {
            editor.loading = true;
            editor.load_error = None;
            editor.form.errors.clear();
            editor.form.notice = None;
        }
        self.start_with_client(
            Job::GetClientSpec,
            "user-client",
            vec!["-o".into(), name.clone()],
            None,
            Some(name),
        );
    }

    fn save_workspace_editor(&mut self) {
        let Some(mut editor) = self.workspace_editor.take() else {
            return;
        };
        if editor.loading || editor.saving {
            self.workspace_editor = Some(editor);
            return;
        }
        editor.form.notice = None;
        let existing: Vec<String> = self
            .workspaces
            .iter()
            .map(|workspace| workspace.name.clone())
            .collect();
        let (spec, target, root) = if editor.advanced {
            // The raw view is the escape hatch: save it verbatim and do not
            // reject fields the structured form does not understand.
            let parsed = parse_client_spec(&editor.form.raw);
            let target = parsed.client.trim().to_string();
            if target.is_empty() {
                editor.form.errors = vec![
                    "Advanced spec has no Client: field; add one before saving.".to_string(),
                ];
                self.workspace_editor = Some(editor);
                return;
            }
            if !editor.is_new && target != editor.editing_name {
                editor.form.errors = vec![format!(
                    "The Client field cannot be changed while editing '{}'. Use New Workspace to create another workspace.",
                    editor.editing_name
                )];
                self.workspace_editor = Some(editor);
                return;
            }
            if parsed.needs_stream_confirmation() && !editor.confirm_stream_save {
                editor.form = parsed;
                editor.confirm_stream_save = true;
                self.workspace_editor = Some(editor);
                return;
            }
            let root = parsed.root.trim().to_string();
            editor.form = parsed;
            (editor.form.raw.clone(), target, root)
        } else {
            editor.form.validate(editor.is_new, &existing);
            if !editor.form.errors.is_empty() {
                self.workspace_editor = Some(editor);
                return;
            }
            if editor.form.needs_stream_confirmation() && !editor.confirm_stream_save {
                editor.confirm_stream_save = true;
                self.workspace_editor = Some(editor);
                return;
            }
            let original = parse_client_spec(&editor.original_raw);
            let spec = if !editor.is_new
                && !editor.original_raw.is_empty()
                && editor.form.same_editable_fields(&original)
            {
                editor.original_raw.clone()
            } else {
                render_client_spec(&editor.form)
            };
            editor.form.raw = spec.clone();
            let target = editor.form.client.trim().to_string();
            let root = editor.form.root.trim().to_string();
            (spec, target, root)
        };
        let spec = client_spec_body(&spec);
        if editor.is_new && !root.is_empty() {
            if let Err(error) = std::fs::create_dir_all(&root) {
                editor.form.errors = vec![format!("Could not create workspace root: {error}")];
                self.workspace_editor = Some(editor);
                return;
            }
        }
        editor.saving = true;
        editor.confirm_stream_save = false;
        self.workspace_editor = Some(editor);
        self.start_with_client(
            Job::SaveClientSpec,
            "user-client",
            vec!["-i".into()],
            Some(spec),
            Some(target),
        );
    }

    fn client_spec_dialog(&mut self, ctx: &egui::Context) {
        let Some(mut editor) = self.workspace_editor.take() else {
            return;
        };
        let existing: Vec<String> = self
            .workspaces
            .iter()
            .map(|workspace| workspace.name.clone())
            .collect();
        if !editor.loading {
            editor.form.validate(editor.is_new, &existing);
        }
        let mut sections = self.workspace_sections;
        let geometry = self.workspace_geometry.unwrap_or_else(|| {
            Rect::from_min_size(
                Pos2::new(WORKSPACE_DEFAULT_POS.0, WORKSPACE_DEFAULT_POS.1),
                Vec2::new(WORKSPACE_DEFAULT_SIZE.0, WORKSPACE_DEFAULT_SIZE.1),
            )
        });
        let title = if editor.is_new {
            "New Workspace".to_string()
        } else {
            format!("Workspace: {}", editor.editing_name)
        };
        let mut open = true;
        let mut close_requested = false;
        let mut reload_requested = false;
        let mut save_requested = false;
        let mut remove_row: Option<usize> = None;
        let mut move_up: Option<usize> = None;
        let mut move_down: Option<usize> = None;
        let response = egui::Window::new(title)
            .open(&mut open)
            .default_pos(geometry.min)
            .default_size([geometry.width(), geometry.height()])
            .min_size([560.0, 420.0])
            .resizable(true)
            .collapsible(false)
            .frame(dialog_frame(ctx))
            .show(ctx, |ui| {
                ui.horizontal(|ui| {
                    if editor.is_new {
                        ui.label(
                            RichText::new(
                                "Create a workspace with an explicit client view. No mapping is assumed.",
                            )
                            .color(TEXT_DIM),
                        );
                    } else {
                        ui.label(
                            RichText::new(format!(
                                "Loaded from the server; unedited fields are preserved on save."
                            ))
                            .color(TEXT_DIM),
                        );
                    }
                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                        if ui
                            .add_enabled(
                                !editor.is_new && !editor.loading && !editor.saving,
                                egui::Button::new("Reload"),
                            )
                            .on_hover_text("Discard edits and load the spec again")
                            .clicked()
                        {
                            reload_requested = true;
                        }
                    });
                });
                if editor.loading {
                    ui.horizontal(|ui| {
                        ui.spinner();
                        ui.label(RichText::new("Loading workspace spec…").color(TEXT_DIM));
                    });
                }
                if let Some(error) = &editor.load_error {
                    ui.label(RichText::new(error).color(RED));
                }
                ui.add_space(4.0);
                egui::ScrollArea::vertical()
                    .auto_shrink([false, false])
                    .max_height(440.0)
                    .show(ui, |ui| {
                        ui.add_enabled_ui(!editor.loading && !editor.saving, |ui| {
                            collapsed_section(ui, "workspace-details", "Details", &mut sections.details, |ui| {
                                egui::Grid::new("workspace-detail-fields")
                                    .num_columns(2)
                                    .spacing([10.0, 6.0])
                                    .show(ui, |ui| {
                                        ui.label("Client:");
                                        if editor.is_new {
                                            ui.add(
                                                egui::TextEdit::singleline(&mut editor.form.client)
                                                    .desired_width(430.0),
                                            );
                                        } else {
                                            ui.label(
                                                RichText::new(editor.form.client.clone())
                                                    .color(TEXT_SOFT),
                                            );
                                        }
                                        ui.end_row();
                                        ui.label("Owner:");
                                        ui.add(
                                            egui::TextEdit::singleline(&mut editor.form.owner)
                                                .desired_width(430.0),
                                        );
                                        ui.end_row();
                                        ui.label("Host:");
                                        ui.add(
                                            egui::TextEdit::singleline(&mut editor.form.host)
                                                .desired_width(430.0),
                                        );
                                        ui.end_row();
                                        ui.label("Root:");
                                        ui.add(
                                            egui::TextEdit::singleline(&mut editor.form.root)
                                                .desired_width(430.0),
                                        );
                                        ui.end_row();
                                        ui.label("AltRoots:");
                                        ui.add(
                                            egui::TextEdit::multiline(&mut editor.form.alt_roots)
                                                .desired_width(430.0)
                                                .desired_rows(2)
                                                .hint_text("One absolute path per line"),
                                        );
                                        ui.end_row();
                                        ui.label("Description:");
                                        ui.add(
                                            egui::TextEdit::multiline(&mut editor.form.description)
                                                .desired_width(430.0)
                                                .desired_rows(3),
                                        );
                                        ui.end_row();
                                    });
                            });

                            collapsed_section(ui, "workspace-options", "Workspace options", &mut sections.options, |ui| {
                                egui::Grid::new("workspace-option-fields")
                                    .num_columns(2)
                                    .spacing([10.0, 6.0])
                                    .show(ui, |ui| {
                                        ui.label("Options:");
                                        ui.add(
                                            egui::TextEdit::singleline(&mut editor.form.options)
                                                .desired_width(430.0),
                                        );
                                        ui.end_row();
                                        ui.label("SubmitOptions:");
                                        ui.add(
                                            egui::TextEdit::singleline(
                                                &mut editor.form.submit_options,
                                            )
                                            .desired_width(430.0),
                                        );
                                        ui.end_row();
                                        ui.label("LineEnd:");
                                        ui.add(
                                            egui::TextEdit::singleline(&mut editor.form.line_end)
                                                .desired_width(160.0),
                                        );
                                        ui.end_row();
                                        ui.label("Stream:");
                                        ui.add(
                                            egui::TextEdit::singleline(&mut editor.form.stream)
                                                .desired_width(430.0)
                                                .hint_text("//depot/stream (optional)"),
                                        );
                                        ui.end_row();
                                        ui.label("StreamAtChange:");
                                        ui.add(
                                            egui::TextEdit::singleline(
                                                &mut editor.form.stream_at_change,
                                            )
                                            .desired_width(430.0),
                                        );
                                        ui.end_row();
                                        ui.label("ServerID:");
                                        ui.add(
                                            egui::TextEdit::singleline(&mut editor.form.server_id)
                                                .desired_width(430.0),
                                        );
                                        ui.end_row();
                                        ui.label("Type:");
                                        ui.add(
                                            egui::TextEdit::singleline(&mut editor.form.type_field)
                                                .desired_width(430.0),
                                        );
                                        ui.end_row();
                                    });
                            });

                            let stream_set = !editor.form.stream.trim().is_empty();
                            if stream_set {
                                let warning = if editor.form.has_custom_mappings() {
                                    format!(
                                        "Stream is set. The server generates the view for a stream workspace, so saving will replace the {} custom mapping(s) below.",
                                        editor.form.view.len()
                                    )
                                } else {
                                    "Stream is set. The server generates the workspace view; no custom mapping is needed.".to_string()
                                };
                                ui.label(
                                    RichText::new(warning)
                                        .color(Color32::from_rgb(0xE0, 0xB0, 0x40)),
                                );
                            }

                            collapsed_section(ui, "workspace-mapping", "View mapping", &mut sections.mapping, |ui| {
                                if editor.form.view.is_empty() {
                                    ui.label(
                                        RichText::new(
                                            "No mappings. Add a depot/client pair, or set a Stream above.",
                                        )
                                        .color(TEXT_DIM),
                                    );
                                } else {
                                    egui::Grid::new("workspace-view-rows")
                                        .num_columns(6)
                                        .striped(true)
                                        .spacing([8.0, 4.0])
                                        .show(ui, |ui| {
                                            ui.label(RichText::new("Depot path").strong());
                                            ui.label(RichText::new("Client path").strong());
                                            ui.label(RichText::new("Exclude").strong());
                                            ui.label("");
                                            ui.label("");
                                            ui.label("");
                                            ui.end_row();
                                            let row_count = editor.form.view.len();
                                            for (index, line) in
                                                editor.form.view.iter_mut().enumerate()
                                            {
                                                ui.add(
                                                    egui::TextEdit::singleline(&mut line.depot)
                                                        .desired_width(230.0)
                                                        .hint_text("//depot/path/..."),
                                                );
                                                ui.add(
                                                    egui::TextEdit::singleline(&mut line.client)
                                                        .desired_width(230.0)
                                                        .hint_text("//client/path/..."),
                                                );
                                                ui.checkbox(&mut line.exclude, "");
                                                if ui
                                                    .add_enabled(
                                                        index > 0,
                                                        egui::Button::new("↑").small(),
                                                    )
                                                    .on_hover_text("Move mapping up")
                                                    .clicked()
                                                {
                                                    move_up = Some(index);
                                                }
                                                if ui
                                                    .add_enabled(
                                                        index + 1 < row_count,
                                                        egui::Button::new("↓").small(),
                                                    )
                                                    .on_hover_text("Move mapping down")
                                                    .clicked()
                                                {
                                                    move_down = Some(index);
                                                }
                                                if ui.small_button("Remove").clicked() {
                                                    remove_row = Some(index);
                                                }
                                                ui.end_row();
                                            }
                                        });
                                }
                                ui.horizontal(|ui| {
                                    if ui.button("Add Include").clicked() {
                                        editor.form.view.push(ClientViewLine::default());
                                    }
                                    if ui.button("Add Exclude").clicked() {
                                        editor.form.view.push(ClientViewLine {
                                            exclude: true,
                                            ..ClientViewLine::default()
                                        });
                                    }
                                    ui.label(
                                        RichText::new(
                                            "Exclude rows are saved as -//depot/... ; '...' is allowed.",
                                        )
                                        .color(TEXT_DIM),
                                    );
                                });
                                ui.separator();
                                ui.horizontal(|ui| {
                                    ui.label("Test depot path:");
                                    ui.add(
                                        egui::TextEdit::singleline(
                                            &mut editor.form.test_path,
                                        )
                                        .desired_width(340.0)
                                        .hint_text("//depot/main/src/file.txt"),
                                    );
                                    if ui.button("Test Mapping").clicked() {
                                        let result = resolve_client_view(
                                            &editor.form.view,
                                            &editor.form.test_path,
                                        );
                                        let (ok, text) = match result {
                                            Ok(client_path) => {
                                                let local = client_path_to_local(
                                                    &editor.form.root,
                                                    &client_path,
                                                );
                                                (
                                                    true,
                                                    format!(
                                                        "Maps to {client_path}\nLocal path: {local}"
                                                    ),
                                                )
                                            }
                                            Err(error) => (false, error),
                                        };
                                        editor.form.test_result = Some((ok, text));
                                    }
                                });
                                if let Some((ok, text)) = &editor.form.test_result {
                                    ui.label(
                                        RichText::new(text).color(if *ok {
                                            Color32::from_rgb(0x7F, 0xC8, 0x7F)
                                        } else {
                                            RED
                                        }),
                                    );
                                }
                                ui.label(
                                    RichText::new(
                                        "The mapping test is evaluated locally from this edited view without saving. The core has no non-mutating server-side mapping test; server validation happens on save.",
                                    )
                                    .color(TEXT_MUTED),
                                );
                                if !editor.form.stream.trim().is_empty() {
                                    ui.label(
                                        RichText::new(
                                            "This test covers explicit View lines only; a stream workspace's view is generated by the server.",
                                        )
                                        .color(TEXT_MUTED),
                                    );
                                }
                            });

                            ui.separator();
                            let advanced_changed = ui
                                .checkbox(
                                    &mut editor.advanced,
                                    "Advanced: edit the raw client spec",
                                )
                                .on_hover_text(
                                    "Saved as-is; unsupported fields are never dropped in this mode.",
                                )
                                .changed();
                            if advanced_changed {
                                if editor.advanced {
                                    editor.form.raw = render_client_spec(&editor.form);
                                } else {
                                    let raw = editor.form.raw.clone();
                                    editor.form = parse_client_spec(&raw);
                                }
                            }
                            if editor.advanced {
                                ui.label(
                                    RichText::new(
                                        "Raw mode saves this text exactly. Switching back parses the fields above.",
                                    )
                                    .color(TEXT_DIM),
                                );
                                ui.add(
                                    egui::TextEdit::multiline(&mut editor.form.raw)
                                        .font(egui::TextStyle::Monospace)
                                        .desired_width(f32::INFINITY)
                                        .desired_rows(14),
                                );
                            }
                        });
                    });
                ui.separator();
                if !editor.form.errors.is_empty() {
                    egui::Frame::none()
                        .fill(BG_RAISED)
                        .stroke(Stroke::new(1.0_f32, RED))
                        .inner_margin(egui::Margin::same(6.0))
                        .show(ui, |ui| {
                            for error in &editor.form.errors {
                                ui.label(RichText::new(format!("✖ {error}")).color(RED));
                            }
                        });
                }
                if let Some(notice) = &editor.form.notice {
                    ui.label(RichText::new(notice).color(TEXT_DIM));
                }
                if editor.confirm_stream_save {
                    egui::Frame::none()
                        .fill(BG_RAISED)
                        .stroke(Stroke::new(1.0_f32, Color32::from_rgb(0xE0, 0xB0, 0x40)))
                        .inner_margin(egui::Margin::same(6.0))
                        .show(ui, |ui| {
                            ui.label(
                                RichText::new(format!(
                                    "Stream '{}' is set. The server generates/replaces the workspace view. Save anyway and let it replace the custom mapping(s)?",
                                    editor.form.stream.trim()
                                ))
                                .color(Color32::from_rgb(0xE0, 0xB0, 0x40)),
                            );
                            ui.horizontal(|ui| {
                                if ui.button("Save anyway").clicked() {
                                    save_requested = true;
                                }
                                if ui.button("Keep custom mapping").clicked() {
                                    editor.confirm_stream_save = false;
                                }
                            });
                        });
                }
                ui.add_space(6.0);
                ui.horizontal(|ui| {
                    if !editor.is_new {
                        ui.checkbox(
                            &mut editor.switch_after,
                            "Switch to this workspace after saving",
                        );
                    } else {
                        ui.checkbox(
                            &mut editor.switch_after,
                            "Switch to new workspace immediately",
                        );
                    }
                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                        if ui
                            .add_enabled(!editor.saving, egui::Button::new("Cancel"))
                            .clicked()
                        {
                            close_requested = true;
                        }
                        if ui
                            .add_enabled(
                                !editor.loading && !editor.saving,
                                egui::Button::new("Validate"),
                            )
                            .on_hover_text("Check the form and mappings without saving")
                            .clicked()
                        {
                            editor.form.notice = if editor.form.errors.is_empty() {
                                Some(
                                    "Validation passed. Nothing was sent to the server."
                                        .to_string(),
                                )
                            } else {
                                None
                            };
                        }
                        let can_save = !editor.loading
                            && !editor.saving
                            && (editor.advanced || editor.form.errors.is_empty());
                        let save_label = if editor.confirm_stream_save {
                            "Save anyway"
                        } else if editor.is_new {
                            "Create"
                        } else {
                            "Save"
                        };
                        if ui
                            .add_enabled(can_save, egui::Button::new(save_label))
                            .clicked()
                        {
                            save_requested = true;
                        }
                    });
                });
            });
        for index in [move_up, move_down].into_iter().flatten() {
            if move_up == Some(index) && index > 0 {
                editor.form.view.swap(index, index - 1);
            } else if move_down == Some(index) && index + 1 < editor.form.view.len() {
                editor.form.view.swap(index, index + 1);
            }
        }
        if let Some(index) = remove_row {
            if index < editor.form.view.len() {
                editor.form.view.remove(index);
            }
        }
        if let Some(inner) = response {
            let rect = inner.response.rect;
            if self.workspace_geometry.map(|saved| saved != rect).unwrap_or(true) {
                self.workspace_geometry = Some(rect);
                self.mark_ui_dirty();
            }
        }
        sections.advanced = editor.advanced;
        if sections.details != self.workspace_sections.details
            || sections.mapping != self.workspace_sections.mapping
            || sections.options != self.workspace_sections.options
            || sections.advanced != self.workspace_sections.advanced
        {
            self.workspace_sections = sections;
            self.mark_ui_dirty();
        }
        if reload_requested {
            self.workspace_editor = Some(editor);
            self.reload_workspace_editor();
            return;
        }
        if save_requested {
            self.workspace_editor = Some(editor);
            self.save_workspace_editor();
            return;
        }
        if close_requested || !open {
            if !editor.saving {
                self.workspace_editor = None;
                self.mark_ui_dirty();
            } else {
                self.workspace_editor = Some(editor);
            }
            return;
        }
        self.workspace_editor = Some(editor);
    }

    fn about_dialog(&mut self, ctx: &egui::Context) {
        if !self.about_open {
            return;
        }
        let mut open = true;
        egui::Window::new("About ForceCraft")
            .open(&mut open)
            .fixed_size([419.0, 182.0])
            .resizable(false)
            .collapsible(false)
            .frame(dialog_frame(ctx))
            .show(ctx, |ui| {
                let (area, _) = ui.allocate_exact_size(Vec2::new(399.0, 162.0), Sense::hover());
                let painter = ui.painter().with_clip_rect(area);
                let logo_rect = Rect::from_min_size(
                    area.min + Vec2::new(12.0, 8.0),
                    Vec2::splat(84.0),
                );
                icon_image("logo", 84.0).paint_at(ui, logo_rect);
                painter.text(
                    Pos2::new(area.left() + 116.0, area.top() + 18.0),
                    Align2::LEFT_CENTER,
                    "ForceCraft",
                    FontId::new(18.0, bold_family()),
                    TEXT,
                );
                painter.text(
                    Pos2::new(area.left() + 116.0, area.top() + 46.0),
                    Align2::LEFT_CENTER,
                    format!("Version {}", env!("CARGO_PKG_VERSION")),
                    FontId::proportional(13.0),
                    TEXT_SOFT,
                );
                painter.text(
                    Pos2::new(area.left() + 116.0, area.top() + 66.0),
                    Align2::LEFT_CENTER,
                    "Clean-room version control tooling",
                    FontId::proportional(13.0),
                    TEXT_SOFT,
                );
                painter.line_segment(
                    [
                        Pos2::new(area.left() + 116.0, area.top() + 92.0),
                        Pos2::new(area.right() - 14.0, area.top() + 92.0),
                    ],
                    Stroke::new(1.0_f32, HAIRLINE_DARK),
                );
                painter.text(
                    Pos2::new(area.left() + 116.0, area.top() + 112.0),
                    Align2::LEFT_CENTER,
                    "© 2026 ForceCraft contributors",
                    FontId::proportional(13.0),
                    TEXT_SOFT,
                );
                painter.text(
                    Pos2::new(area.left() + 116.0, area.top() + 146.0),
                    Align2::LEFT_CENTER,
                    concat!("Rev. ForceCraft/", env!("CARGO_PKG_VERSION")),
                    FontId::proportional(13.0),
                    TEXT_SOFT,
                );
            });
        self.about_open = open;
    }

    fn new_workspace_dialog(&mut self, ctx: &egui::Context) {
        let _ = ctx;
        if !self.new_workspace_open {
            return;
        }
        self.new_workspace_open = false;
        self.open_workspace_editor(None, true);
    }

    fn unloaded_dialog(&mut self, ctx: &egui::Context) {
        if !self.unloaded_open {
            return;
        }
        let mut open = true;
        egui::Window::new(format!("Unloaded Streams ({})", self.server))
            .open(&mut open)
            .fixed_size([990.0, 568.0])
            .resizable(false)
            .collapsible(false)
            .frame(dialog_frame(ctx))
            .show(ctx, |ui| {
                let (area, _) = ui.allocate_exact_size(Vec2::new(970.0, 548.0), Sense::hover());
                let painter = ui.painter().with_clip_rect(area);
                let left = area.left();
                let top = area.top();
                let width = area.width();
                // Filter header
                draw_disclosure(ui, Pos2::new(left + 14.0, top + 12.0), true, TEXT_DIM);
                painter.text(
                    Pos2::new(left + 30.0, top + 12.0),
                    Align2::LEFT_CENTER,
                    "Filter:",
                    FontId::proportional(13.0),
                    TEXT_DIM,
                );
                painter.text(
                    Pos2::new(left + 76.0, top + 12.0),
                    Align2::LEFT_CENTER,
                    "Owner is ",
                    FontId::proportional(13.0),
                    TEXT_MUTED,
                );
                painter.text(
                    Pos2::new(left + 135.0, top + 12.0),
                    Align2::LEFT_CENTER,
                    format!("\"{}\"", self.user),
                    FontId::proportional(13.0),
                    TEXT,
                );
                painter.text(
                    Pos2::new(left + width - 128.0, top + 12.0),
                    Align2::RIGHT_CENTER,
                    "no matches",
                    FontId::proportional(13.0),
                    TEXT_DIM,
                );
                painter.text(
                    Pos2::new(left + width - 70.0, top + 12.0),
                    Align2::CENTER_CENTER,
                    "×",
                    FontId::proportional(14.0),
                    TEXT_DIM,
                );
                painter.text(
                    Pos2::new(left + width - 34.0, top + 12.0),
                    Align2::CENTER_CENTER,
                    "⚙",
                    FontId::proportional(14.0),
                    TEXT_DIM,
                );
                let row_y = top + 38.0;
                self.draw_combo_box(
                    ui,
                    Rect::from_min_size(Pos2::new(left + 10.0, row_y), Vec2::new(75.0, 25.0)),
                    "Owner",
                    Id::new("unloaded-owner"),
                );
                self.draw_combo_box(
                    ui,
                    Rect::from_min_size(Pos2::new(left + 91.0, row_y), Vec2::new(97.0, 25.0)),
                    "is",
                    Id::new("unloaded-op"),
                );
                let value = Rect::from_min_size(
                    Pos2::new(left + 194.0, row_y),
                    Vec2::new(width - 194.0 - 130.0, 25.0),
                );
                painter.rect_filled(value, 0.0, FIELD_BG);
                painter.rect_stroke(value, 0.0, Stroke::new(1.0_f32, FIELD_BORDER));
                painter.text(
                    Pos2::new(value.left() + 6.0, value.center().y),
                    Align2::LEFT_CENTER,
                    "Current User",
                    FontId::proportional(13.0),
                    TEXT_SOFT,
                );
                painter.text(
                    Pos2::new(left + width - 104.0, row_y + 12.0),
                    Align2::CENTER_CENTER,
                    "⊗",
                    FontId::proportional(13.0),
                    TEXT_DIM,
                );
                painter.text(
                    Pos2::new(left + width - 72.0, row_y + 12.0),
                    Align2::CENTER_CENTER,
                    "▼",
                    FontId::proportional(12.0),
                    TEXT_DIM,
                );
                paint_button(ui, Rect::from_min_size(Pos2::new(left + width - 62.0, row_y), Vec2::new(24.0, 25.0)), "−", true, false);
                paint_button(ui, Rect::from_min_size(Pos2::new(left + width - 32.0, row_y), Vec2::new(24.0, 25.0)), "+", true, false);
                if checkbox(ui, Rect::from_min_size(Pos2::new(left + 10.0, top + 84.0), Vec2::new(240.0, 20.0)), false, "Show deleted streams") {}
                let header = Rect::from_min_size(Pos2::new(left, top + 118.0), Vec2::new(width, 23.0));
                paint_table_header(&painter, header);
                let cols = [("Stream", 203.0), ("Stream Root", 125.0), ("Parent", 100.0), ("Type", 100.0), ("Description", width - 528.0)];
                let mut cx = header.left();
                for (title, cw) in cols {
                    painter.with_clip_rect(header).text(
                        Pos2::new(cx + 6.0, header.center().y),
                        Align2::LEFT_CENTER,
                        title,
                        FontId::new(12.0, bold_family()),
                        HEADER_TEXT,
                    );
                    cx += cw;
                }
                painter.text(
                    Pos2::new(left + 6.0, header.bottom() + 12.0),
                    Align2::LEFT_CENTER,
                    "No Items Available",
                    FontId::proportional(13.0),
                    TEXT_SOFT,
                );
            });
        self.unloaded_open = open;
    }

    fn log_filter_dialog(&mut self, ctx: &egui::Context) {
        if !self.log_filter_open {
            return;
        }
        let mut open = self.log_filter_open;
        egui::Window::new("Filter Log")
            .frame(dialog_frame(ctx))
            .open(&mut open)
            .resizable(false)
            .show(ctx, |ui| {
                ui.horizontal(|ui| {
                    ui.label("Filter");
                    ui.add(egui::TextEdit::singleline(&mut self.log_filter).desired_width(260.0));
                });
                if ui.button("Close").clicked() {
                    self.log_filter_open = false;
                }
            });
        self.log_filter_open = open;
    }
}

impl eframe::App for App {
    fn update(&mut self, ctx: &egui::Context, _frame: &mut eframe::Frame) {
        self.poll();
        self.maybe_auto_refresh();
        // Track the real inner size for a best-effort geometry restore. This
        // is a no-op unless the OS actually resized the window.
        let (close_requested, inner_size) = ctx.input(|input| {
            (
                input.viewport().close_requested(),
                input.viewport().inner_rect.map(|rect| rect.size()),
            )
        });
        if let Some(size) = inner_size {
            if size.x > 0.0
                && size.y > 0.0
                && ((size.x - self.window_size.x).abs() > 0.5
                    || (size.y - self.window_size.y).abs() > 0.5)
            {
                self.window_size = size;
                self.mark_ui_dirty();
            }
        }
        if !self.started {
            self.started = true;
            if std::env::var("FORCECRAFT_GUI_DETAILS")
                .map(|value| value == "1")
                .unwrap_or(false)
            {
                self.details_expanded = [true; 10];
            }
            if let Ok(page) = std::env::var("FORCECRAFT_GUI_PREF_PAGE") {
                if let Ok(page) = page.parse::<usize>() {
                    self.preferences_page = page;
                }
            }
            if std::env::var("FORCECRAFT_GUI_ACTIVITY")
                .map(|value| value == "1")
                .unwrap_or(false)
            {
                self.activity_open = true;
            }
            if let Ok(menu) = std::env::var("FORCECRAFT_GUI_MENU") {
                let labels = [
                    "File", "Edit", "Search", "View", "Actions", "Connection", "Tools",
                    "Window", "Help",
                ];
                self.open_menu = labels
                    .iter()
                    .position(|label| label.eq_ignore_ascii_case(&menu));
            }
            if let Ok(context) = std::env::var("FORCECRAFT_GUI_CONTEXT") {
                let kind = match context.as_str() {
                    "header" => CtxKind::TableHeader,
                    "revision" => CtxKind::RevisionCell,
                    "folder" => CtxKind::TreeFolder,
                    _ => CtxKind::TableHeader,
                };
                self.context = Some(CtxMenu {
                    pos: Pos2::new(1200.0, 400.0),
                    kind,
                    target: if matches!(kind, CtxKind::TableHeader) {
                        MainTab::Files.label().to_string()
                    } else {
                        "Revision".to_string()
                    },
                    name: MainTab::Files.label().to_string(),
                    workspace_path: String::new(),
                    depot_path: String::new(),
                    tracked: false,

                    paths: Vec::new(),
                    change: None,
                    submenu: Vec::new(),
                });
            }
            if let Ok(dialog) = std::env::var("FORCECRAFT_GUI_DIALOG") {
                match dialog.to_ascii_lowercase().as_str() {
                    "preferences" => self.preferences_open = true,
                    "connection" => self.connection_open = true,
                    "workspace" => self.new_workspace_open = true,
                    "pending" => self.open_pending_editor(None),
                    "add" => self.add_open = true,
                    "about" => self.about_open = true,
                    "unloaded" => self.unloaded_open = true,
                    _ => {}
                }
            }
            if self.configured {
                self.begin_initial_load();
            }
        }
        if self.exit_requested {
            ctx.send_viewport_cmd(egui::ViewportCommand::Close);
        }
        let title = self.window_title();
        if title != self.last_title {
            self.last_title = title.clone();
            ctx.send_viewport_cmd(egui::ViewportCommand::Title(title));
        }

        // F2 is global for the tree and non-table focus; the focused data
        // table handles it in `handle_table_keyboard` so the key is not
        // consumed twice.
        if !self.modal_open()
            && !ctx.wants_keyboard_input()
            && !ctx.memory(|memory| {
                memory.has_focus(Id::new(("fc-table-body", self.active_tab.index())))
            })
            && ctx.input(|input| input.key_pressed(egui::Key::F2))
        {
            self.handle_action(Action::RenameMove);
        }
        self.menu_bar(ctx);
        if self.show_toolbar {
            self.toolbar(ctx);
        }
        if self.show_address {
            self.address_bar(ctx);
        }
        self.status_bar(ctx);
        self.bottom_panel(ctx);
        self.log_splitter(ctx);
        if self.show_left {
            self.navigation_panel(ctx);
        }
        self.right_panel(ctx);

        self.connection_dialog(ctx);
        self.preferences_dialog(ctx);
        self.search_dialog(ctx);
        self.submit_dialog(ctx);
        self.pending_edit_dialog(ctx);
        self.pending_move_dialog(ctx);
        self.rename_move_dialog(ctx);
        self.change_filetype_dialog(ctx);
        self.file_properties_dialog(ctx);
        self.shelve_dialog(ctx);
        self.unshelve_dialog(ctx);
        self.delete_shelf_confirm_dialog(ctx);
        self.delete_change_confirm_dialog(ctx);
        self.delete_confirm_dialog(ctx);
        self.add_files_dialog(ctx);
        self.reconcile_dialog(ctx);
        self.new_workspace_dialog(ctx);
        self.client_spec_dialog(ctx);
        self.about_dialog(ctx);
        self.unloaded_dialog(ctx);
        self.log_filter_dialog(ctx);
        self.draw_diff_window(ctx);
        self.draw_resolve_window(ctx);
        self.draw_error_window(ctx);

        // Popups are drawn last so they sit above every panel.
        self.draw_main_menu(ctx);
        self.draw_context_menu(ctx);
        self.draw_column_chooser(ctx);
        self.draw_nav_popup(ctx);
        self.draw_combo_popups(ctx);
        self.draw_activity_popup(ctx);

        if self.busy.is_some() {
            ctx.request_repaint_after(std::time::Duration::from_millis(50));
        } else if self.refresh_interval_secs > 0 && self.connected {
            // Wake for the next timed refresh and once a second so the
            // "refreshed N ago" label stays current. This is a low-frequency
            // timer, not a permanent frame spin.
            let until = self
                .next_refresh
                .saturating_duration_since(Instant::now())
                .min(Duration::from_secs(1));
            ctx.request_repaint_after(until.max(Duration::from_millis(100)));
        }
        // Closing the window from the title bar is also a clean shutdown.
        if close_requested {
            self.mark_ui_dirty();
        }
        self.flush_ui_state(close_requested);
        if self.ui_dirty {
            // Wake up once the debounce window has elapsed even if the user
            // stopped interacting (egui otherwise stops repainting).
            let remaining = std::time::Duration::from_millis(350)
                .saturating_sub(self.ui_dirty_since.elapsed());
            ctx.request_repaint_after(remaining);
        }
    }
}

fn main() -> eframe::Result<()> {
    // Window geometry is applied before the native window is created so the
    // first frame already has the restored size. Position is not persisted
    // (Wayland compositors may ignore it); this is best effort.
    let settings = load_settings();
    let (width, height) = saved_window_size(&settings);
    let mut viewport = egui::ViewportBuilder::default()
        .with_inner_size([width, height])
        .with_min_inner_size([1000.0, 700.0]);
    if let Ok(icon) = eframe::icon_data::from_png_bytes(include_bytes!(
        "../../assets/logo/forcecraft-mark-256.png"
    )) {
        viewport = viewport.with_icon(icon);
    }
    let options = eframe::NativeOptions {
        viewport,
        ..Default::default()
    };
    eframe::run_native(
        "ForceCraft",
        options,
        Box::new(|cc| Ok(Box::new(App::new(cc.egui_ctx.clone())))),
    )
}

fn initial_tab() -> MainTab {
    match std::env::var("FORCECRAFT_GUI_TAB")
        .unwrap_or_default()
        .to_ascii_lowercase()
        .as_str()
    {
        "pending" => MainTab::Pending,
        "history" => MainTab::History,
        "workspaces" => MainTab::Workspaces,
        "submitted" => MainTab::Submitted,
        "streams" => MainTab::Streams,
        "branches" | "branch" => MainTab::Branches,
        "labels" => MainTab::Labels,
        "jobs" => MainTab::Jobs,
        "streamgraph" | "stream_graph" => MainTab::StreamGraph,
        _ => MainTab::Files,
    }
}

fn bold_family() -> FontFamily {
    FontFamily::Name("bold".into())
}

fn install_fonts(ctx: &egui::Context) {
    let mut fonts = egui::FontDefinitions::default();
    let mut proportional = fonts
        .families
        .get(&FontFamily::Proportional)
        .cloned()
        .unwrap_or_default();
    if let Ok(bytes) = std::fs::read("/usr/share/fonts/google-noto/NotoSans-Regular.ttf") {
        fonts
            .font_data
            .insert("noto-sans".to_owned(), egui::FontData::from_owned(bytes));
        proportional.insert(0, "noto-sans".to_owned());
    }
    if let Ok(bytes) = std::fs::read("/usr/share/fonts/google-noto/NotoSans-Bold.ttf") {
        fonts
            .font_data
            .insert("noto-sans-bold".to_owned(), egui::FontData::from_owned(bytes));
        fonts.families.insert(
            bold_family(),
            vec!["noto-sans-bold".to_owned(), "noto-sans".to_owned()],
        );
    } else {
        fonts
            .families
            .insert(bold_family(), proportional.clone());
    }
    fonts.families.insert(FontFamily::Proportional, proportional);
    let mut monospace = fonts
        .families
        .get(&FontFamily::Monospace)
        .cloned()
        .unwrap_or_default();
    if let Ok(bytes) = std::fs::read("/usr/share/fonts/dejavu-sans-mono-fonts/DejaVuSansMono.ttf") {
        fonts
            .font_data
            .insert("dejavu-mono".to_owned(), egui::FontData::from_owned(bytes));
        monospace.insert(0, "dejavu-mono".to_owned());
    }
    fonts.families.insert(FontFamily::Monospace, monospace);
    ctx.set_fonts(fonts);
}

fn configure_style(ctx: &egui::Context) {
    let mut visuals = egui::Visuals::dark();
    visuals.panel_fill = BG;
    visuals.window_fill = TOOLTIP_BG;
    visuals.extreme_bg_color = FIELD_BG;
    visuals.faint_bg_color = BG_ALT;
    visuals.selection.bg_fill = SELECTION;
    visuals.selection.stroke = Stroke::new(1.0_f32, SELECTION_LINE);
    visuals.hyperlink_color = ACCENT;
    visuals.override_text_color = Some(TEXT_SOFT);
    visuals.window_rounding = egui::Rounding::ZERO;
    visuals.window_stroke = Stroke::new(1.0_f32, HAIRLINE_DARK);
    visuals.menu_rounding = egui::Rounding::ZERO;
    visuals.widgets.noninteractive.bg_fill = BG;
    visuals.widgets.noninteractive.bg_stroke = Stroke::new(1.0_f32, HAIRLINE);
    visuals.widgets.noninteractive.fg_stroke = Stroke::new(1.0_f32, TEXT_SOFT);
    visuals.widgets.inactive.bg_fill = DIVIDER;
    visuals.widgets.inactive.weak_bg_fill = DIVIDER;
    visuals.widgets.inactive.bg_stroke = Stroke::new(1.0_f32, FIELD_BORDER);
    visuals.widgets.inactive.fg_stroke = Stroke::new(1.0_f32, TEXT_SOFT);
    visuals.widgets.hovered.bg_fill = HOVER;
    visuals.widgets.hovered.weak_bg_fill = HOVER;
    visuals.widgets.hovered.bg_stroke = Stroke::new(1.0_f32, DIVIDER);
    visuals.widgets.hovered.fg_stroke = Stroke::new(1.0_f32, TEXT);
    visuals.widgets.active.bg_fill = BG_PRESSED;
    visuals.widgets.active.weak_bg_fill = BG_PRESSED;
    visuals.widgets.active.bg_stroke = Stroke::new(1.0_f32, DIVIDER);
    visuals.widgets.active.fg_stroke = Stroke::new(1.0_f32, TEXT);
    visuals.widgets.open.bg_fill = BG_POPUP;
    visuals.widgets.open.weak_bg_fill = BG_POPUP;
    visuals.widgets.open.bg_stroke = Stroke::new(1.0_f32, FIELD_BORDER);
    ctx.set_visuals(visuals);

    let mut style = (*ctx.style()).clone();
    style.spacing.item_spacing = egui::vec2(6.0, 4.0);
    style.spacing.button_padding = egui::vec2(8.0, 4.0);
    style.spacing.interact_size = egui::vec2(8.0, 20.0);
    style.spacing.scroll.floating = true;
    style.spacing.scroll.bar_width = 14.0;
    style.spacing.scroll.floating_width = 14.0;
    style.spacing.scroll.floating_allocated_width = 0.0;
    style.spacing.scroll.bar_inner_margin = 4.0;
    style.spacing.scroll.bar_outer_margin = 0.0;
    style.spacing.scroll.dormant_background_opacity = 0.0;
    style.spacing.scroll.active_background_opacity = 0.0;
    style.spacing.scroll.interact_background_opacity = 0.15;
    style.spacing.scroll.dormant_handle_opacity = 1.0;
    style.spacing.scroll.active_handle_opacity = 1.0;
    style.spacing.scroll.interact_handle_opacity = 1.0;
    style.text_styles.insert(
        egui::TextStyle::Body,
        FontId::new(13.0, FontFamily::Proportional),
    );
    style.text_styles.insert(
        egui::TextStyle::Button,
        FontId::new(13.0, FontFamily::Proportional),
    );
    style.text_styles.insert(
        egui::TextStyle::Small,
        FontId::new(11.0, FontFamily::Proportional),
    );
    style.text_styles.insert(
        egui::TextStyle::Monospace,
        FontId::new(12.0, FontFamily::Monospace),
    );
    style.text_styles.insert(
        egui::TextStyle::Heading,
        FontId::new(15.0, FontFamily::Proportional),
    );
    ctx.set_style(style);
}

// ---------------------------------------------------------------------------
// Small shared UI helpers
// ---------------------------------------------------------------------------

fn ctx(ui: &egui::Ui) -> &egui::Context {
    ui.ctx()
}

fn dialog_frame(ctx: &egui::Context) -> egui::Frame {
    egui::Frame::window(&ctx.style())
        .fill(BG)
        .stroke(Stroke::new(1.0_f32, HAIRLINE_DARK))
        .inner_margin(egui::Margin::same(10.0))
        .rounding(egui::Rounding::ZERO)
}

fn paint_table_header(painter: &egui::Painter, rect: Rect) {
    painter.rect_filled(
        Rect::from_min_size(rect.min, Vec2::new(rect.width(), 2.0)),
        0.0,
        HEADER_LINE_TOP,
    );
    let gradient = Rect::from_min_max(
        Pos2::new(rect.left(), rect.top() + 2.0),
        Pos2::new(rect.right(), rect.bottom() - 1.0),
    );
    let steps = 12;
    for index in 0..steps {
        let t = index as f32 / (steps - 1) as f32;
        let color = if t < 0.5 {
            let u = t * 2.0;
            Color32::from_rgb(
                (HEADER_TOP.r() as f32 * (1.0 - u) + HEADER_MID.r() as f32 * u) as u8,
                (HEADER_TOP.g() as f32 * (1.0 - u) + HEADER_MID.g() as f32 * u) as u8,
                (HEADER_TOP.b() as f32 * (1.0 - u) + HEADER_MID.b() as f32 * u) as u8,
            )
        } else {
            let u = (t - 0.5) * 2.0;
            Color32::from_rgb(
                (HEADER_MID.r() as f32 * (1.0 - u) + HEADER_BOTTOM.r() as f32 * u) as u8,
                (HEADER_MID.g() as f32 * (1.0 - u) + HEADER_BOTTOM.g() as f32 * u) as u8,
                (HEADER_MID.b() as f32 * (1.0 - u) + HEADER_BOTTOM.b() as f32 * u) as u8,
            )
        };
        let step_rect = Rect::from_min_max(
            Pos2::new(
                gradient.left(),
                gradient.top() + gradient.height() * index as f32 / steps as f32,
            ),
            Pos2::new(
                gradient.right(),
                gradient.top() + gradient.height() * (index + 1) as f32 / steps as f32,
            ),
        );
        painter.rect_filled(step_rect, 0.0, color);
    }
    painter.rect_filled(
        Rect::from_min_size(
            Pos2::new(rect.left(), rect.bottom() - 1.0),
            Vec2::new(rect.width(), 1.0),
        ),
        0.0,
        HEADER_LINE_BOTTOM,
    );
}

fn draw_diff_rows(
    ui: &mut egui::Ui,
    rows: &[DiffRow],
    combined: bool,
    split: &mut f32,
    target: Option<usize>,
    salt: &'static str,
) -> bool {
    if rows.is_empty() {
        return false;
    }
    let row_height = 18.0;
    let mut split_changed = false;
    if !combined {
        let width = ui.available_width().max(120.0);
        let left = ui.max_rect().left();
        let clip = ui.clip_rect();
        let x = left + width * (*split).clamp(0.2, 0.8);
        let divider = Rect::from_min_max(
            Pos2::new(x - 2.0, clip.top()),
            Pos2::new(x + 2.0, clip.bottom()),
        );
        let response = ui.interact(divider, Id::new(("diff-splitter", salt)), Sense::drag());
        if response.dragged() {
            if let Some(pos) = ui.input(|input| input.pointer.interact_pos()) {
                *split = ((pos.x - left) / width).clamp(0.2, 0.8);
                split_changed = true;
            }
        }
        if response.hovered() {
            ui.ctx().set_cursor_icon(CursorIcon::ResizeHorizontal);
        }
    }

    let mut area = egui::ScrollArea::vertical()
        .id_salt(("diff-rows", salt))
        .auto_shrink([false, false]);
    if let Some(row) = target {
        let offset = (row as f32 * row_height - row_height * 2.0).max(0.0);
        area = area.vertical_scroll_offset(offset);
    }
    area.show_rows(ui, row_height, rows.len(), |ui, range| {
        for index in range {
            let Some(row) = rows.get(index) else {
                continue;
            };
            if combined {
                paint_diff_combined(ui, row, row_height);
            } else {
                paint_diff_side(ui, row, row_height, *split);
            }
        }
    });
    split_changed
}

fn paint_diff_combined(ui: &mut egui::Ui, row: &DiffRow, row_height: f32) {
    let width = ui.available_width().max(80.0);
    let (rect, _) = ui.allocate_exact_size(Vec2::new(width, row_height), Sense::hover());
    let painter = ui.painter().with_clip_rect(rect);
    let (background, foreground) = diff_row_colors(row.kind);
    painter.rect_filled(rect, 0.0, background);
    if row.kind == DiffLineKind::Hunk {
        painter.text(
            Pos2::new(rect.left() + 8.0, rect.center().y),
            Align2::LEFT_CENTER,
            diff_display_text(row),
            FontId::monospace(12.0),
            foreground,
        );
        return;
    }
    let gutter = 116.0;
    painter.rect_filled(
        Rect::from_min_size(rect.min, Vec2::new(gutter, row_height)),
        0.0,
        DIFF_GUTTER,
    );
    let font = FontId::monospace(12.0);
    let left = row.left_no.map(|value| value.to_string()).unwrap_or_default();
    let right = row.right_no.map(|value| value.to_string()).unwrap_or_default();
    painter.text(
        Pos2::new(rect.left() + 44.0, rect.center().y),
        Align2::RIGHT_CENTER,
        left,
        font.clone(),
        TEXT_MUTED,
    );
    painter.text(
        Pos2::new(rect.left() + 96.0, rect.center().y),
        Align2::RIGHT_CENTER,
        right,
        font.clone(),
        TEXT_MUTED,
    );
    let marker = match row.kind {
        DiffLineKind::Add => "+",
        DiffLineKind::Remove => "-",
        _ => " ",
    };
    painter.text(
        Pos2::new(rect.left() + 104.0, rect.center().y),
        Align2::LEFT_CENTER,
        marker,
        font.clone(),
        foreground,
    );
    painter.text(
        Pos2::new(rect.left() + gutter + 4.0, rect.center().y),
        Align2::LEFT_CENTER,
        diff_display_text(row),
        font,
        foreground,
    );
}

fn paint_diff_side(ui: &mut egui::Ui, row: &DiffRow, row_height: f32, split: f32) {
    let width = ui.available_width().max(120.0);
    let (rect, _) = ui.allocate_exact_size(Vec2::new(width, row_height), Sense::hover());
    let painter = ui.painter().with_clip_rect(rect);
    if row.kind == DiffLineKind::Hunk {
        painter.rect_filled(rect, 0.0, DIFF_HUNK_BG);
        painter.text(
            Pos2::new(rect.left() + 8.0, rect.center().y),
            Align2::LEFT_CENTER,
            diff_display_text(row),
            FontId::monospace(12.0),
            TEXT_DIM,
        );
        return;
    }
    let divider_x = rect.left() + width * split.clamp(0.2, 0.8);
    let left_rect = Rect::from_min_max(
        rect.min,
        Pos2::new(divider_x - 1.0, rect.bottom()),
    );
    let right_rect = Rect::from_min_max(
        Pos2::new(divider_x + 1.0, rect.top()),
        rect.max,
    );
    painter.rect_filled(
        left_rect,
        0.0,
        if row.kind == DiffLineKind::Remove {
            DIFF_REMOVE_BG
        } else {
            BG
        },
    );
    painter.rect_filled(
        right_rect,
        0.0,
        if row.kind == DiffLineKind::Add {
            DIFF_ADD_BG
        } else {
            BG_ALT
        },
    );
    painter.line_segment(
        [
            Pos2::new(divider_x, rect.top()),
            Pos2::new(divider_x, rect.bottom()),
        ],
        Stroke::new(1.0_f32, HAIRLINE),
    );

    let font = FontId::monospace(12.0);
    let left_text = if row.kind == DiffLineKind::Add {
        None
    } else {
        Some(diff_display_text(row))
    };
    let right_text = if row.kind == DiffLineKind::Remove {
        None
    } else {
        Some(diff_display_text(row))
    };

    if let Some(number) = row.left_no.filter(|_| left_text.is_some()) {
        painter.rect_filled(
            Rect::from_min_size(
                Pos2::new(left_rect.left(), left_rect.top()),
                Vec2::new(52.0, row_height),
            ),
            0.0,
            DIFF_GUTTER,
        );
        painter.text(
            Pos2::new(left_rect.left() + 44.0, left_rect.center().y),
            Align2::RIGHT_CENTER,
            number.to_string(),
            font.clone(),
            TEXT_MUTED,
        );
        painter.text(
            Pos2::new(left_rect.left() + 56.0, left_rect.center().y),
            Align2::LEFT_CENTER,
            if row.kind == DiffLineKind::Remove { "-" } else { " " },
            font.clone(),
            if row.kind == DiffLineKind::Remove {
                DIFF_REMOVE
            } else {
                foreground_for_side(row.kind)
            },
        );
    }
    if let Some(text) = left_text {
        let clip = Rect::from_min_max(
            Pos2::new(left_rect.left() + 66.0, left_rect.top()),
            left_rect.max,
        );
        painter.with_clip_rect(clip).text(
            Pos2::new(left_rect.left() + 66.0, left_rect.center().y),
            Align2::LEFT_CENTER,
            text,
            font.clone(),
            foreground_for_side(row.kind),
        );
    }

    if let Some(number) = row.right_no.filter(|_| right_text.is_some()) {
        let gutter_left = right_rect.left();
        painter.rect_filled(
            Rect::from_min_size(
                Pos2::new(gutter_left, right_rect.top()),
                Vec2::new(52.0, row_height),
            ),
            0.0,
            DIFF_GUTTER,
        );
        painter.text(
            Pos2::new(gutter_left + 44.0, right_rect.center().y),
            Align2::RIGHT_CENTER,
            number.to_string(),
            font.clone(),
            TEXT_MUTED,
        );
        painter.text(
            Pos2::new(gutter_left + 56.0, right_rect.center().y),
            Align2::LEFT_CENTER,
            if row.kind == DiffLineKind::Add { "+" } else { " " },
            font.clone(),
            if row.kind == DiffLineKind::Add {
                DIFF_ADD
            } else {
                foreground_for_side(row.kind)
            },
        );
    }
    if let Some(text) = right_text {
        let clip = Rect::from_min_max(
            Pos2::new(right_rect.left() + 66.0, right_rect.top()),
            right_rect.max,
        );
        painter.with_clip_rect(clip).text(
            Pos2::new(right_rect.left() + 66.0, right_rect.center().y),
            Align2::LEFT_CENTER,
            text,
            font,
            foreground_for_side(row.kind),
        );
    }
}

fn diff_row_colors(kind: DiffLineKind) -> (Color32, Color32) {
    match kind {
        DiffLineKind::Add => (DIFF_ADD_BG, DIFF_ADD),
        DiffLineKind::Remove => (DIFF_REMOVE_BG, DIFF_REMOVE),
        DiffLineKind::Hunk => (DIFF_HUNK_BG, TEXT_DIM),
        DiffLineKind::Context => (BG, TEXT_SOFT),
    }
}

fn foreground_for_side(kind: DiffLineKind) -> Color32 {
    match kind {
        DiffLineKind::Add => DIFF_ADD,
        DiffLineKind::Remove => DIFF_REMOVE,
        _ => TEXT_SOFT,
    }
}

fn diff_message(ui: &mut egui::Ui, text: &str, color: Color32) {
    ui.add_space(24.0);
    ui.vertical_centered(|ui| {
        ui.label(RichText::new(text).color(color));
    });
}

fn draw_disclosure(ui: &egui::Ui, center: Pos2, expanded: bool, color: Color32) {
    let triangle = if expanded {
        vec![
            Pos2::new(center.x - 4.0, center.y - 2.0),
            Pos2::new(center.x + 4.0, center.y - 2.0),
            Pos2::new(center.x, center.y + 3.0),
        ]
    } else {
        vec![
            Pos2::new(center.x - 2.0, center.y - 4.0),
            Pos2::new(center.x - 2.0, center.y + 4.0),
            Pos2::new(center.x + 3.0, center.y),
        ]
    };
    ui.painter()
        .add(egui::Shape::convex_polygon(triangle, color, Stroke::NONE));
}

fn paint_button(ui: &mut egui::Ui, rect: Rect, label: &str, enabled: bool, hovered: bool) {
    let painter = ui.painter();
    painter.rect_filled(rect, 0.0, if hovered && enabled { HOVER } else { BG_ALT });
    painter.rect_stroke(rect, 0.0, Stroke::new(1.0_f32, FIELD_BORDER));
    painter.text(
        rect.center(),
        Align2::CENTER_CENTER,
        label,
        FontId::proportional(13.0),
        if enabled { TEXT_SOFT } else { TEXT_DISABLED },
    );
}

fn draw_square_button(
    ui: &mut egui::Ui,
    rect: Rect,
    label: &str,
    enabled: bool,
    tooltip: &str,
) {
    let hovered = rect.contains(
        ui.input(|input| input.pointer.interact_pos())
            .unwrap_or(Pos2::new(-100.0, -100.0)),
    );
    paint_button(ui, rect, label, enabled, hovered);
    ui.interact(rect, Id::new(("square", label, rect.min.x as i32, rect.min.y as i32)), Sense::hover())
        .on_hover_text(tooltip);
}

fn checkbox(ui: &mut egui::Ui, rect: Rect, checked: bool, label: &str) -> bool {
    let painter = ui.painter();
    let box_rect = Rect::from_center_size(
        Pos2::new(rect.left() + 8.0, rect.center().y),
        Vec2::splat(13.0),
    );
    painter.rect_filled(box_rect, 0.0, BG_ALT);
    painter.rect_stroke(box_rect, 0.0, Stroke::new(1.0_f32, Color32::from_rgb(0x6A, 0x6B, 0x6D)));
    if checked {
        painter.text(
            box_rect.center(),
            Align2::CENTER_CENTER,
            "✓",
            FontId::proportional(11.0),
            TEXT_SOFT,
        );
    }
    painter.text(
        Pos2::new(rect.left() + 22.0, rect.center().y),
        Align2::LEFT_CENTER,
        label,
        FontId::proportional(13.0),
        TEXT_SOFT,
    );
    let response = ui.interact(
        Rect::from_min_size(rect.min, Vec2::new(rect.width(), rect.height().max(17.0))),
        Id::new(("checkbox", label, rect.min.x as i32, rect.min.y as i32)),
        Sense::click(),
    );
    if response.hovered() {
        painter.rect_stroke(box_rect, 0.0, Stroke::new(1.0_f32, TEXT_DIM));
    }
    response.clicked()
}

fn extension(name: &str) -> &str {
    name.rsplit_once('.')
        .map(|(_, extension)| extension)
        .unwrap_or("")
}

fn file_icon(name: &str) -> &'static str {
    match extension(name).to_ascii_lowercase().as_str() {
        "json" => "file_json",
        "py" => "file_python",
        _ => "file_text",
    }
}

fn display_date(value: &str) -> String {
    // ForceCraft shows dates as dd/mm/yyyy hh:mm. The server may give ISO timestamps.
    if let Some((date, time)) = value.split_once('T') {
        let mut parts = date.split('-');
        if let (Some(year), Some(month), Some(day)) =
            (parts.next(), parts.next(), parts.next())
        {
            let hhmm = time.get(0..5).unwrap_or(time);
            return format!("{day}/{month}/{year} {hhmm}");
        }
    }
    value.to_string()
}

impl App {
    fn filter_column(tab: MainTab, field: usize) -> Option<usize> {
        match tab {
            MainTab::Pending => [Some(1), None, None].get(field).copied().flatten(),
            MainTab::Submitted => [Some(2), None, None].get(field).copied().flatten(),
            MainTab::Workspaces => [Some(2), Some(0), None].get(field).copied().flatten(),
            MainTab::Branches | MainTab::Labels => {
                [Some(2), Some(0)].get(field).copied().flatten()
            }
            MainTab::Streams => [Some(1), None, Some(0), Some(2), Some(3), Some(1)]
                .get(field)
                .copied()
                .flatten(),
            _ => None,
        }
    }

    fn filter_value(&self, tab: MainTab, field: usize, raw: &str) -> String {
        let value = raw.trim();
        if matches!(tab, MainTab::Pending | MainTab::Submitted) && field == 0 {
            if value.eq_ignore_ascii_case("Current User") {
                return self.user.clone();
            }
        }
        if tab == MainTab::Pending && field == 1 {
            if value.eq_ignore_ascii_case("Current workspace") {
                return self.client.clone();
            }
        }
        if matches!(tab, MainTab::Workspaces | MainTab::Branches | MainTab::Labels)
            && field == 0
            && value.eq_ignore_ascii_case("Current User")
        {
            return self.user.clone();
        }
        value.to_string()
    }

    fn apply_filters(&self, tab: MainTab, rows: Vec<TableRow>) -> Vec<TableRow> {
        let filter = &self.filters[tab.index()];
        let active: Vec<&FilterRow> = filter
            .rows
            .iter()
            .filter(|row| {
                let op = operators_for(tab).get(row.op).copied().unwrap_or("is");
                !row.value.trim().is_empty() || matches!(op, "is empty" | "is not empty")
            })
            .collect();
        if active.is_empty() {
            return rows;
        }
        rows.into_iter()
            .filter(|row| {
                active.iter().all(|condition| {
                    let Some(column) = Self::filter_column(tab, condition.field) else {
                        return true;
                    };
                    let cell = row
                        .cells
                        .get(column)
                        .map(|cell| cell.text.as_str())
                        .unwrap_or("");
                    let value = self.filter_value(tab, condition.field, &condition.value);
                    let (cell_cmp, value_cmp) = if filter.match_case {
                        (cell.to_string(), value.clone())
                    } else {
                        (cell.to_lowercase(), value.to_lowercase())
                    };
                    match operators_for(tab)
                        .get(condition.op)
                        .copied()
                        .unwrap_or("is")
                    {
                        "is" => cell_cmp == value_cmp,
                        "is not" => cell_cmp != value_cmp,
                        "contains" => cell_cmp.contains(&value_cmp),
                        "does not contain" => !cell_cmp.contains(&value_cmp),
                        "starts with" => cell_cmp.starts_with(&value_cmp),
                        "does not start with" => !cell_cmp.starts_with(&value_cmp),
                        "ends with" => cell_cmp.ends_with(&value_cmp),
                        "does not end with" => !cell_cmp.ends_with(&value_cmp),
                        "is empty" => cell.trim().is_empty(),
                        "is not empty" => !cell.trim().is_empty(),
                        "match any of" => value_cmp
                            .split(',')
                            .map(str::trim)
                            .filter(|part| !part.is_empty())
                            .any(|part| cell_cmp == part),
                        _ => cell_cmp.contains(&value_cmp),
                    }
                })
            })
            .collect()
    }
}

fn fields_for(tab: MainTab) -> &'static [&'static str] {
    match tab {
        MainTab::Pending | MainTab::Submitted => &["User", "Workspace", "Files"],
        MainTab::Workspaces => &["Owner", "Name", "Stream"],
        MainTab::Branches | MainTab::Labels => &["Owner", "Name"],
        MainTab::Streams => &["Stream Root", "Owner", "Name", "Parent", "Type", "Depot"],
        _ => &["Name"],
    }
}

fn operators_for(tab: MainTab) -> &'static [&'static str] {
    match tab {
        MainTab::Pending | MainTab::Submitted => {
            &["is", "match any of", "starts with", "contains", "ends with"]
        }
        MainTab::Workspaces | MainTab::Branches | MainTab::Labels => {
            &["is", "is empty", "starts with", "contains", "ends with"]
        }
        MainTab::Streams => &[
            "contains",
            "does not contain",
            "is",
            "is not",
            "starts with",
            "does not start with",
            "ends with",
            "does not end with",
        ],
        _ => &["is"],
    }
}

// ---------------------------------------------------------------------------
// Demo trees
// ---------------------------------------------------------------------------

fn tree_node(
    parent_workspace: impl AsRef<str>,
    parent_depot: impl AsRef<str>,
    name: &str,
    suffix: &str,
    icon: &'static str,
    is_file: bool,
    children: Vec<TreeNode>,
) -> TreeNode {
    let workspace_path = format!(
        "{}/{}",
        parent_workspace.as_ref().trim_end_matches('/'),
        name
    );
    let depot_path = format!(
        "{}/{}",
        parent_depot.as_ref().trim_end_matches('/'),
        name
    );
    TreeNode {
        id: format!("ws:{workspace_path}"),
        name: name.to_string(),
        suffix: suffix.to_string(),
        icon,
        workspace_path,
        depot_path,
        is_file,
        status: None,
        stale: false,
        children,
    }
}

fn demo_workspace_tree() -> TreeNode {
    let config = vec![
        tree_node(
            &format!("{DEMO_ROOT}/src"),
            DEMO_DEPOT_CONFIG.trim_end_matches('/').rsplit_once('/').map(|(p, _)| p).unwrap_or(""),
            "settings.json",
            "#5/5 <text>",
            "file_json",
            true,
            Vec::new(),
        ),
        tree_node(
            &format!("{DEMO_ROOT}/src"),
            DEMO_DEPOT_CONFIG.trim_end_matches('/').rsplit_once('/').map(|(p, _)| p).unwrap_or(""),
            "names.json",
            "#4/4 <text>",
            "file_json",
            true,
            Vec::new(),
        ),
        tree_node(
            &format!("{DEMO_ROOT}/src"),
            DEMO_DEPOT_CONFIG.trim_end_matches('/').rsplit_once('/').map(|(p, _)| p).unwrap_or(""),
            "config.json",
            "#11/11 <text>",
            "file_json",
            true,
            Vec::new(),
        ),
        tree_node(
            &format!("{DEMO_ROOT}/src"),
            DEMO_DEPOT_CONFIG.trim_end_matches('/').rsplit_once('/').map(|(p, _)| p).unwrap_or(""),
            "tips.json",
            "#11/11 <text>",
            "file_json",
            true,
            Vec::new(),
        ),
    ];
    let configuration = tree_node(
        &format!("{DEMO_ROOT}/src"),
        "//depot/main/src",
        "configuration",
        "",
        "folder",
        false,
        config,
    );
    let skeleton = tree_node(
        DEMO_ROOT,
        "//depot/main",
        "src",
        "",
        "folder",
        false,
        vec![configuration],
    );
    let ui_utils = tree_node(
        DEMO_ROOT,
        "//depot/main",
        "utilities",
        "",
        "folder",
        false,
        vec![
            tree_node(
                &format!("{DEMO_ROOT}/utilities"),
                "//depot/main/utilities",
                "cache",
                "",
                "folder",
                false,
                Vec::new(),
            ),
            tree_node(
                &format!("{DEMO_ROOT}/utilities"),
                "//depot/main/utilities",
                "__init__.py",
                "#1/1 <text>",
                "file_python",
                true,
                Vec::new(),
            ),
            tree_node(
                &format!("{DEMO_ROOT}/utilities"),
                "//depot/main/utilities",
                "widgets.py",
                "#16/16 <text>",
                "file_python",
                true,
                Vec::new(),
            ),
            tree_node(
                &format!("{DEMO_ROOT}/utilities"),
                "//depot/main/utilities",
                "controls.py",
                "#14/14 <text>",
                "file_python",
                true,
                Vec::new(),
            ),
            tree_node(
                &format!("{DEMO_ROOT}/utilities"),
                "//depot/main/utilities",
                "utils.py",
                "#32/32 <text>",
                "file_python",
                true,
                Vec::new(),
            ),
            tree_node(
                &format!("{DEMO_ROOT}/utilities"),
                "//depot/main/utilities",
                "ui_utils.py",
                "#12/12 <text>",
                "file_python",
                true,
                Vec::new(),
            ),
        ],
    );
    TreeNode {
        id: "ws:".to_string(),
        name: DEMO_ROOT.to_string(),
        suffix: String::new(),
        icon: "workspace_root",
        workspace_path: DEMO_ROOT.to_string(),
        depot_path: "//depot/main".to_string(),
        is_file: false,
        status: None,
        stale: false,
        children: vec![
            tree_node(DEMO_ROOT, "//depot/main", ".git", "", "folder", false, Vec::new()),
            tree_node(DEMO_ROOT, "//depot/main", ".idea", "", "folder", false, Vec::new()),
            tree_node(DEMO_ROOT, "//depot/main", ".venv", "", "folder", false, Vec::new()),
            tree_node(DEMO_ROOT, "//depot/main", "assets", "", "folder", false, Vec::new()),
            skeleton,
            ui_utils,
            tree_node(DEMO_ROOT, "//depot/main", ".gitattributes", "", "file_text", true, Vec::new()),
            tree_node(DEMO_ROOT, "//depot/main", ".gitignore", "", "file_text", true, Vec::new()),
            tree_node(DEMO_ROOT, "//depot/main", "LICENSE", "#1/1 <text>", "file_text", true, Vec::new()),
            tree_node(DEMO_ROOT, "//depot/main", "README.md", "#2/2 <text>", "file_text", true, Vec::new()),
            tree_node(DEMO_ROOT, "//depot/main", "setup.py", "#1/1 <text>", "file_python", true, Vec::new()),
        ],
    }
}

fn demo_depot_tree() -> TreeNode {
    let depot_root = "//depot";
    let stream_root = "//depot/main";
    let config = vec![
        tree_node(
            &format!("{DEMO_ROOT}/src"),
            format!("{stream_root}/src/configuration"),
            "settings.json",
            "#5/5 <text>",
            "file_json",
            true,
            Vec::new(),
        ),
        tree_node(
            &format!("{DEMO_ROOT}/src"),
            format!("{stream_root}/src/configuration"),
            "names.json",
            "#4/4 <text>",
            "file_json",
            true,
            Vec::new(),
        ),
        tree_node(
            &format!("{DEMO_ROOT}/src"),
            format!("{stream_root}/src/configuration"),
            "config.json",
            "#11/11 <text>",
            "file_json",
            true,
            Vec::new(),
        ),
        tree_node(
            &format!("{DEMO_ROOT}/src"),
            format!("{stream_root}/src/configuration"),
            "tips.json",
            "#11/11 <text>",
            "file_json",
            true,
            Vec::new(),
        ),
    ];
    let configuration = tree_node(
        &format!("{DEMO_ROOT}/src"),
        format!("{stream_root}/src"),
        "configuration",
        "",
        "folder",
        false,
        config,
    );
    let skeleton = tree_node(
        &format!("{DEMO_ROOT}"),
        stream_root,
        "src",
        "",
        "folder",
        false,
        vec![configuration],
    );
    let ui_utils = tree_node(
        &format!("{DEMO_ROOT}"),
        stream_root,
        "utilities",
        "",
        "folder",
        false,
        vec![
            tree_node(
                &format!("{DEMO_ROOT}/utilities"),
                format!("{stream_root}/utilities"),
                "__init__.py",
                "#1/1 <text>",
                "file_python",
                true,
                Vec::new(),
            ),
            tree_node(
                &format!("{DEMO_ROOT}/utilities"),
                format!("{stream_root}/utilities"),
                "widgets.py",
                "#16/16 <text>",
                "file_python",
                true,
                Vec::new(),
            ),
            tree_node(
                &format!("{DEMO_ROOT}/utilities"),
                format!("{stream_root}/utilities"),
                "controls.py",
                "#14/14 <text>",
                "file_python",
                true,
                Vec::new(),
            ),
            tree_node(
                &format!("{DEMO_ROOT}/utilities"),
                format!("{stream_root}/utilities"),
                "utils.py",
                "#32/32 <text>",
                "file_python",
                true,
                Vec::new(),
            ),
            tree_node(
                &format!("{DEMO_ROOT}/utilities"),
                format!("{stream_root}/utilities"),
                "ui_utils.py",
                "#12/12 <text>",
                "file_python",
                true,
                Vec::new(),
            ),
        ],
    );
    let stream = TreeNode {
        id: format!("depot:{stream_root}"),
        name: "Project (Project)".to_string(),
        suffix: String::new(),
        icon: "stream",
        workspace_path: DEMO_ROOT.to_string(),
        depot_path: stream_root.to_string(),
        is_file: false,
        status: None,
        stale: false,
        children: vec![
            tree_node(
                &format!("{DEMO_ROOT}"),
                stream_root,
                "assets",
                "",
                "folder",
                false,
                Vec::new(),
            ),
            skeleton,
            ui_utils,
        ],
    };
    let o3de = TreeNode {
        id: format!("depot:{depot_root}"),
        name: "Project".to_string(),
        suffix: String::new(),
        icon: "depot_db",
        workspace_path: DEMO_ROOT.to_string(),
        depot_path: depot_root.to_string(),
        is_file: false,
        status: None,
        stale: false,
        children: vec![stream],
    };
    TreeNode {
        id: "depot:".to_string(),
        name: "depot".to_string(),
        suffix: String::new(),
        icon: "depot_db",
        workspace_path: DEMO_ROOT.to_string(),
        depot_path: "//".to_string(),
        is_file: false,
        status: None,
        stale: false,
        children: vec![
            TreeNode {
                id: "depot://tools-depot".to_string(),
                name: "tools-depot".to_string(),
                suffix: String::new(),
                icon: "depot_db",
                workspace_path: DEMO_ROOT.to_string(),
                depot_path: "//tools-depot".to_string(),
                is_file: false,
                status: None,
                stale: false,
                children: vec![tree_node(
                    DEMO_ROOT,
                    "//tools-depot",
                    "stream-tools",
                    "",
                    "folder",
                    false,
                    Vec::new(),
                )],
            },
            o3de,
            TreeNode {
                id: "depot://depot-a".to_string(),
                name: "depot-a".to_string(),
                suffix: String::new(),
                icon: "depot_db",
                workspace_path: DEMO_ROOT.to_string(),
                depot_path: "//depot-a".to_string(),
                is_file: false,
                status: None,
                stale: false,
                children: Vec::new(),
            },
            TreeNode {
                id: "depot://games-depot".to_string(),
                name: "games-depot".to_string(),
                suffix: String::new(),
                icon: "depot_db",
                workspace_path: DEMO_ROOT.to_string(),
                depot_path: "//games-depot".to_string(),
                is_file: false,
                status: None,
                stale: false,
                children: Vec::new(),
            },
            TreeNode {
                id: "depot://studio-depot".to_string(),
                name: "studio-depot".to_string(),
                suffix: String::new(),
                icon: "depot_db",
                workspace_path: DEMO_ROOT.to_string(),
                depot_path: "//studio-depot".to_string(),
                is_file: false,
                status: None,
                stale: false,
                children: Vec::new(),
            },
        ],
    }
}

fn build_live_tree(files: &[FileEntry], opened: &[FileEntry], have: &BTreeMap<String, u32>, depot: bool, cwd: &str) -> TreeNode {
    let mut root = TreeNode {
        id: if depot { "depot:" } else { "ws:" }.to_string(),
        name: if depot {
            "depot".to_string()
        } else {
            cwd.to_string()
        },
        suffix: String::new(),
        icon: if depot { "depot_db" } else { "workspace_root" },
        workspace_path: cwd.to_string(),
        depot_path: "//".to_string(),
        is_file: false,
        status: None,
        stale: false,
        children: Vec::new(),
    };
    for entry in files {
        let mut parts: Vec<&str> = entry.depot.trim_start_matches("//").split('/').collect();
        if parts.is_empty() {
            continue;
        }
        let depot_name = parts.remove(0);
        let mut node = &mut root;
        for (depth, component) in parts.iter().enumerate() {
            let last = depth + 1 == parts.len();
            let mut workspace = node.workspace_path.clone();
            let mut depot_path = node.depot_path.clone();
            if depth == 0 {
                depot_path = format!("//{depot_name}");
            }
            let name = if last {
                (*component).to_string()
            } else {
                (*component).to_string()
            };
            workspace = format!("{}/{}", workspace.trim_end_matches('/'), name);
            depot_path = format!("{}/{}", depot_path.trim_end_matches('/'), name);
            let pos = node.children.iter().position(|child| child.name == name);
            let index = match pos {
                Some(index) => index,
                None => {
                    let pending = opened.iter().find(|entry| entry.depot == depot_path);
                    let head_rev = files
                        .iter()
                        .find(|file| file.depot == depot_path)
                        .map_or(0, |file| file.rev);
                    let synced = have.get(&depot_path).copied().unwrap_or(head_rev);
                    let stale = synced < head_rev
                        || pending.is_some_and(|entry| entry.rev < head_rev);
                    let status = if last {
                        Some(combine(
                            Some(FileStatus::Current),
                            pending.map(|entry| entry.action.as_str()),
                            !stale,
                        ))
                    } else {
                        None
                    };
                    let child = TreeNode {
                        id: if depot {
                            format!("depot:{depot_path}")
                        } else {
                            format!("ws:{workspace}")
                        },
                        name,
                        suffix: String::new(),
                        icon: if last {
                            file_icon(component)
                        } else {
                            "folder"
                        },
                        workspace_path: workspace,
                        depot_path,
                        is_file: last,
                        status,
                        stale,
                        children: Vec::new(),
                    };
                    node.children.push(child);
                    node.children.len() - 1
                }
            };
            node = &mut node.children[index];
            if last {
                node.suffix = format!("#{}/{} <{}>", entry.rev, entry.rev, entry.kind);
            }
        }
    }
    if !depot {
        let tracked: BTreeSet<String> = files
            .iter()
            .map(|entry| depot_relative(&entry.depot))
            .collect();
        let mut local = Vec::new();
        collect_local_files(std::path::Path::new(cwd), "", &mut local);
        for relative in local {
            if tracked.contains(&relative) {
                continue;
            }
            let pending = opened.iter().find(|entry| {
                depot_relative(&entry.depot) == relative
            });
            insert_local_file(&mut root, cwd, &relative, pending);
        }
    }
    root
}

fn depot_relative(depot: &str) -> String {
    depot
        .trim_start_matches("//")
        .split_once('/')
        .map(|(_, rest)| rest.to_string())
        .unwrap_or_default()
}

fn collect_local_files(root: &std::path::Path, relative: &str, out: &mut Vec<String>) {
    if out.len() >= 10_000 {
        return;
    }
    let Ok(entries) = std::fs::read_dir(root) else {
        return;
    };
    for entry in entries.flatten() {
        let name = entry.file_name().to_string_lossy().into_owned();
        if name == ".git" || name == ".forcecraft_gui.conf" {
            continue;
        }
        let path = entry.path();
        let next = if relative.is_empty() {
            name
        } else {
            format!("{relative}/{name}")
        };
        match entry.file_type() {
            Ok(kind) if kind.is_dir() => collect_local_files(&path, &next, out),
            Ok(kind) if kind.is_file() => out.push(next),
            _ => {}
        }
    }
}

fn insert_local_file(root: &mut TreeNode, cwd: &str, relative: &str, pending: Option<&FileEntry>) {
    let parts: Vec<&str> = relative.split('/').collect();
    let mut node = root;
    for (index, name) in parts.iter().enumerate() {
        let last = index + 1 == parts.len();
        let workspace = format!("{}/{}", node.workspace_path.trim_end_matches('/'), name);
        let position = node.children.iter().position(|child| child.name == *name);
        let position = match position {
            Some(position) => position,
            None => {
                let status = if last {
                    Some(combine(None, pending.map(|entry| entry.action.as_str()), true))
                } else {
                    None
                };
                node.children.push(TreeNode {
                    id: format!("ws:{workspace}"),
                    name: (*name).to_string(),
                    suffix: String::new(),
                    icon: if last { file_icon(name) } else { "folder" },
                    workspace_path: workspace,
                    depot_path: String::new(),
                    is_file: last,
                    status,
                    stale: false,
                    children: Vec::new(),
                });
                node.children.len() - 1
            }
        };
        node = &mut node.children[position];
    }
    let _ = cwd;
}

fn find_tree_path(
    node: &TreeNode,
    target: &str,
    depot: bool,
    ancestors: &mut Vec<String>,
) -> Option<(TreeNode, Vec<String>)> {
    ancestors.push(node.id.clone());
    let path = if depot { &node.depot_path } else { &node.workspace_path };
    if path == target {
        return Some((node.clone(), ancestors.clone()));
    }
    for child in &node.children {
        if let Some(found) = find_tree_path(child, target, depot, ancestors) {
            return Some(found);
        }
    }
    ancestors.pop();
    None
}

fn flatten_tree(
    node: &TreeNode,
    depth: usize,
    expanded: &BTreeSet<String>,
    out: &mut Vec<(usize, TreeNode)>,
) {
    out.push((depth, node.clone()));
    if node.children.is_empty() || !expanded.contains(&node.id) {
        return;
    }
    for child in &node.children {
        flatten_tree(child, depth + 1, expanded, out);
    }
}

fn tree_selection(node: &TreeNode) -> TreeSelection {
    TreeSelection {
        id: node.id.clone(),
        name: node.name.clone(),
        workspace_path: node.workspace_path.clone(),
        depot_path: node.depot_path.clone(),
        is_file: node.is_file,
    }
}
