//! ForceCraft desktop client.
//!
//! A thin egui front end over the clean-room `forcecraft-client` core: the same
//! framing, TLS trust, tickets, password mangling, and transfer code as `fcc`.
//! Commands run on a worker thread and stream output events back to the UI.

use eframe::egui;
use forcecraft_client::net;
use forcecraft_client::session::{Config, Session};
use forcecraft_client::ui::Ui;
use std::sync::mpsc::{channel, Receiver, Sender};

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Job {
    Info,
    Depots,
    Files,
    Opened,
    Changes,
    Sync,
    Login,
    Logout,
    Print,
    Diff,
    Trust,
    GetClientSpec,
    SaveClientSpec,
    Edit,
    Revert,
    Submit,
    SyncAll,
    Describe,
    RevertAll,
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
        Err("enter the password in the connection panel".to_string())
    }
}

struct LogLine {
    text: String,
    error: bool,
}

#[derive(Default)]
struct FileTree {
    dirs: std::collections::BTreeMap<String, FileTree>,
    files: Vec<(String, usize)>,
}

fn build_file_tree(files: &[String]) -> FileTree {
    let mut root = FileTree::default();
    for (index, line) in files.iter().enumerate() {
        let path = line.split('#').next().unwrap_or(line);
        let mut parts = path.trim_start_matches("//").split('/');
        let _depot = parts.next();
        let mut node = &mut root;
        let components: Vec<&str> = parts.collect();
        for component in &components[..components.len().saturating_sub(1)] {
            node = node.dirs.entry((*component).to_string()).or_default();
        }
        if let Some(name) = components.last() {
            node.files.push(((*name).to_string(), index));
        }
    }
    root
}

fn file_tree_ui(
    ui: &mut egui::Ui,
    node: &FileTree,
    selected: Option<usize>,
    clicked: &mut Option<usize>,
) {
    for (name, child) in &node.dirs {
        egui::CollapsingHeader::new(name)
            .default_open(true)
            .show(ui, |ui| file_tree_ui(ui, child, selected, clicked));
    }
    for (name, index) in &node.files {
        if ui.selectable_label(selected == Some(*index), name).clicked() {
            *clicked = Some(*index);
        }
    }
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

fn save_settings(values: &[(&str, &str)]) -> Result<(), String> {
    let path = settings_path();
    let mut text = String::from("# ForceCraft GUI settings\n");
    for (key, value) in values {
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
    Ok(format!(
        "Pinned {} for {}",
        fingerprint,
        cfg.addr.key()
    ))
}

struct App {
    server: String,
    user: String,
    client: String,
    cwd: String,
    password: String,
    insecure: bool,
    files: Vec<String>,
    selected: Option<usize>,
    log: Vec<LogLine>,
    busy: Option<Job>,
    rx: Option<Receiver<UiEvent>>,
    status: String,
    spec_text: String,
    description: String,
    changes: Vec<u32>,
    selected_change: u32,
    ctx: egui::Context,
}

impl App {
    fn new(ctx: egui::Context) -> Self {
        let settings = load_settings();
        let setting = |key: &str, default: String| {
            settings.get(key).cloned().unwrap_or(default)
        };
        Self {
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
            selected: None,
            log: Vec::new(),
            busy: None,
            rx: None,
            status: "Ready".to_string(),
            spec_text: String::new(),
            description: String::new(),
            changes: Vec::new(),
            selected_change: 0,
            ctx,
        }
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

    fn start(&mut self, job: Job, func: &str, args: Vec<String>) {
        self.start_with(job, func, args, None);
    }

    fn start_with(
        &mut self,
        job: Job,
        func: &str,
        args: Vec<String>,
        input_spec: Option<String>,
    ) {
        if self.busy.is_some() {
            return;
        }
        let cfg = match self.config(input_spec) {
            Ok(cfg) => cfg,
            Err(error) => {
                self.push(format!("fcc: {error}"), true);
                return;
            }
        };
        let func = func.to_string();
        let (tx, rx) = channel();
        self.rx = Some(rx);
        self.busy = Some(job);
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
            Job::Depots => "Listing depots…",
            Job::Files => "Listing files…",
            Job::Opened => "Listing opened files…",
            Job::Changes => "Listing changes…",
            Job::Sync => "Synchronizing…",
            Job::Login => "Logging in…",
            Job::Logout => "Logging out…",
            Job::Print => "Reading file…",
            Job::Diff => "Comparing file…",
            Job::Trust => "Pinning server certificate…",
            Job::GetClientSpec => "Loading client spec…",
            Job::SaveClientSpec => "Saving client spec…",
            Job::Edit => "Opening file for edit…",
            Job::Revert => "Reverting file…",
            Job::Submit => "Submitting…",
            Job::SyncAll => "Synchronizing workspace…",
            Job::Describe => "Describing change…",
            Job::RevertAll => "Reverting opened files…",
        }
        .to_string();
        if job == Job::Files {
            self.files.clear();
            self.selected = None;
        }
        if job == Job::Opened {
            self.changes.clear();
            self.selected_change = 0;
        }
        let ctx = self.ctx.clone();
        std::thread::spawn(move || {
            let tx_events = tx.clone();
            let mut ui = ChannelUi { tx: tx_events };
            let outcome = Session::open(&cfg, &mut ui).and_then(|session| session.run(func.as_str(), &args));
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

    fn push(&mut self, text: String, error: bool) {
        self.log.push(LogLine { text, error });
        if self.log.len() > 5000 {
            self.log.drain(..1000);
        }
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
                    if self.busy == Some(Job::Files) && text.starts_with("//") {
                        self.files.push(text.clone());
                    }
                    if self.busy == Some(Job::Opened) && text.starts_with("//") {
                        if let Some(rest) = text.split("change ").nth(1) {
                            if let Some(number) = rest
                                .split_whitespace()
                                .next()
                                .and_then(|value| value.parse::<u32>().ok())
                            {
                                if number > 0 && !self.changes.contains(&number) {
                                    self.changes.push(number);
                                    self.changes.sort_unstable();
                                }
                            }
                        }
                    }
                    self.push(text, error);
                }
                UiEvent::Text(data) => {
                    let text = String::from_utf8_lossy(&data).into_owned();
                    if self.busy == Some(Job::GetClientSpec) {
                        self.spec_text = text;
                    } else {
                        self.push(text, false);
                    }
                }
                UiEvent::Finished { job, error } => finished = Some((job, error)),
            }
        }
        if let Some((job, error)) = finished {
            self.busy = None;
            self.rx = None;
            self.status = if error {
                format!("{job:?} failed")
            } else {
                format!("{job:?} complete")
            };
        }
    }

    fn action_button(&mut self, ui: &mut egui::Ui, label: &str, job: Job, func: &str, args: Vec<String>) {
        if ui
            .add_enabled(self.busy.is_none(), egui::Button::new(label))
            .clicked()
        {
            self.start(job, func, args);
        }
    }
}

impl eframe::App for App {
    fn update(&mut self, ctx: &egui::Context, _frame: &mut eframe::Frame) {
        self.poll();

        egui::TopBottomPanel::top("connection").show(ctx, |ui| {
            ui.horizontal_wrapped(|ui| {
                ui.label("Server");
                ui.add(egui::TextEdit::singleline(&mut self.server).desired_width(150.0));
                ui.label("User");
                ui.add(egui::TextEdit::singleline(&mut self.user).desired_width(110.0));
                ui.label("Client");
                ui.add(egui::TextEdit::singleline(&mut self.client).desired_width(110.0));
                ui.label("Password");
                ui.add(
                    egui::TextEdit::singleline(&mut self.password)
                        .password(true)
                        .desired_width(110.0),
                );
                ui.checkbox(&mut self.insecure, "insecure TLS");
                if ui.button("Save settings").clicked() {
                    match save_settings(&[
                        ("server", &self.server),
                        ("user", &self.user),
                        ("client", &self.client),
                        ("cwd", &self.cwd),
                        ("insecure", if self.insecure { "1" } else { "0" }),
                    ]) {
                        Ok(()) => self.status = "Settings saved".to_string(),
                        Err(error) => self.push(format!("fcc: {error}"), true),
                    }
                }
            });
            ui.horizontal_wrapped(|ui| {
                ui.label("Workspace");
                ui.add(egui::TextEdit::singleline(&mut self.cwd).desired_width(420.0));
                self.action_button(ui, "Info", Job::Info, "user-info", vec![]);
                self.action_button(ui, "Login", Job::Login, "user-login", vec![]);
                self.action_button(ui, "Logout", Job::Logout, "user-logout", vec![]);
                self.action_button(ui, "Trust server", Job::Trust, "", vec![]);
                self.action_button(ui, "Depots", Job::Depots, "user-depots", vec![]);
                self.action_button(ui, "Files", Job::Files, "user-files", vec!["//...".into()]);
                self.action_button(ui, "Opened", Job::Opened, "user-opened", vec![]);
                self.action_button(ui, "Changes", Job::Changes, "user-changes", vec![]);
                let target = self
                    .selected
                    .and_then(|index| self.files.get(index))
                    .and_then(|line| line.split('#').next())
                    .map(str::to_string);
                if ui
                    .add_enabled(
                        self.busy.is_none() && target.is_some(),
                        egui::Button::new("Sync selected"),
                    )
                    .clicked()
                {
                    if let Some(path) = target.clone() {
                        self.start(Job::Sync, "user-sync", vec!["-f".into(), path]);
                    }
                }
                if ui
                    .add_enabled(
                        self.busy.is_none() && target.is_some(),
                        egui::Button::new("Print selected"),
                    )
                    .clicked()
                {
                    if let Some(path) = target.clone() {
                        self.start(Job::Print, "user-print", vec![path]);
                    }
                }
                if ui
                    .add_enabled(
                        self.busy.is_none() && target.is_some(),
                        egui::Button::new("Diff selected"),
                    )
                    .clicked()
                {
                    if let Some(path) = target.clone() {
                        self.start(Job::Diff, "user-diff", vec![path]);
                    }
                }
                if ui
                    .add_enabled(
                        self.busy.is_none() && target.is_some(),
                        egui::Button::new("Edit selected"),
                    )
                    .clicked()
                {
                    if let Some(path) = target.clone() {
                        self.start(Job::Edit, "user-edit", vec![path]);
                    }
                }
                if ui
                    .add_enabled(
                        self.busy.is_none() && target.is_some(),
                        egui::Button::new("Revert selected"),
                    )
                    .clicked()
                {
                    if let Some(path) = target.clone() {
                        self.start(Job::Revert, "user-revert", vec![path]);
                    }
                }
                self.action_button(
                    ui,
                    "Sync all",
                    Job::SyncAll,
                    "user-sync",
                    vec!["-f".into(), "//...".into()],
                );
                if !self.changes.is_empty() {
                    egui::ComboBox::from_label("Change")
                        .selected_text(if self.selected_change == 0 {
                            "default".to_string()
                        } else {
                            self.selected_change.to_string()
                        })
                        .show_ui(ui, |ui| {
                            ui.selectable_value(&mut self.selected_change, 0, "default");
                            for number in self.changes.clone() {
                                ui.selectable_value(
                                    &mut self.selected_change,
                                    number,
                                    number.to_string(),
                                );
                            }
                        });
                }
                ui.label("Changelist description");
                ui.add(
                    egui::TextEdit::singleline(&mut self.description)
                        .desired_width(240.0)
                        .hint_text("required for submit"),
                );
                if ui
                    .add_enabled(
                        self.busy.is_none() && !self.description.trim().is_empty(),
                        egui::Button::new("Submit opened"),
                    )
                    .clicked()
                {
                    let mut args = Vec::new();
                    if self.selected_change > 0 {
                        args.push("-c".to_string());
                        args.push(self.selected_change.to_string());
                    }
                    args.push("-d".to_string());
                    args.push(self.description.trim().to_string());
                    self.start(Job::Submit, "user-submit", args);
                }
                if ui
                    .add_enabled(
                        self.busy.is_none() && self.selected_change > 0,
                        egui::Button::new("Describe change"),
                    )
                    .clicked()
                {
                    self.start(
                        Job::Describe,
                        "user-describe",
                        vec!["-s".into(), self.selected_change.to_string()],
                    );
                }
                if ui
                    .add_enabled(self.busy.is_none(), egui::Button::new("Revert all"))
                    .clicked()
                {
                    self.start(Job::RevertAll, "user-revert", vec!["-a".into()]);
                }
            });
            ui.horizontal(|ui| {
                if self.busy.is_some() {
                    ui.spinner();
                }
                ui.label(format!("Status: {}", self.status));
            });
        });

        egui::SidePanel::left("files")
            .resizable(true)
            .default_width(430.0)
            .show(ctx, |ui| {
                ui.heading("Depot files");
                let tree = build_file_tree(&self.files);
                let list_height = (ui.available_height() - 190.0).max(120.0);
                let mut clicked = None;
                egui::ScrollArea::vertical()
                    .max_height(list_height)
                    .show(ui, |ui| {
                        file_tree_ui(ui, &tree, self.selected, &mut clicked);
                    });
                if clicked.is_some() {
                    self.selected = clicked;
                }
                ui.separator();
                ui.horizontal(|ui| {
                    ui.heading("Client spec");
                    if ui
                        .add_enabled(self.busy.is_none(), egui::Button::new("Load"))
                        .clicked()
                    {
                        self.start(Job::GetClientSpec, "user-client", vec!["-o".into()]);
                    }
                    if ui
                        .add_enabled(
                            self.busy.is_none() && !self.spec_text.is_empty(),
                            egui::Button::new("Save"),
                        )
                        .clicked()
                    {
                        self.start_with(
                            Job::SaveClientSpec,
                            "user-client",
                            vec!["-i".into()],
                            Some(self.spec_text.clone()),
                        );
                    }
                });
                egui::ScrollArea::vertical().max_height(150.0).show(ui, |ui| {
                    ui.add(
                        egui::TextEdit::multiline(&mut self.spec_text)
                            .font(egui::TextStyle::Monospace)
                            .desired_width(f32::INFINITY)
                            .desired_rows(8),
                    );
                });
            });

        egui::CentralPanel::default().show(ctx, |ui| {
            ui.horizontal(|ui| {
                ui.heading("Output");
                if ui.button("Clear").clicked() {
                    self.log.clear();
                }
                if ui.button("Copy").clicked() {
                    let text = self
                        .log
                        .iter()
                        .map(|line| line.text.as_str())
                        .collect::<Vec<_>>()
                        .join("\n");
                    ui.ctx().copy_text(text);
                }
            });
            egui::ScrollArea::vertical()
                .stick_to_bottom(true)
                .show(ui, |ui| {
                    for line in &self.log {
                        let text = egui::RichText::new(&line.text).monospace();
                        if line.error {
                            ui.colored_label(egui::Color32::LIGHT_RED, text);
                        } else {
                            ui.label(text);
                        }
                    }
                });
        });

        if self.busy.is_some() {
            ctx.request_repaint_after(std::time::Duration::from_millis(50));
        }
    }
}

fn main() -> eframe::Result<()> {
    let options = eframe::NativeOptions {
        viewport: egui::ViewportBuilder::default().with_inner_size([1100.0, 720.0]),
        ..Default::default()
    };
    eframe::run_native(
        "ForceCraft",
        options,
        Box::new(|cc| Ok(Box::new(App::new(cc.egui_ctx.clone())))),
    )
}
