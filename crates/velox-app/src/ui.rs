use crate::ipc::{IpcCommand, IpcServer};
use crate::sparkline::ThroughputChart;
use crate::theme::{
    VeloxPalette, app_bg, banner_style, bar_style, card_style, danger_button,
    drop_overlay_style, ghost_button, inset_style, pill_style, primary_button, secondary_button,
    selected_card_style, velox_progress,
};
use iced::event::{self, Event};
use iced::futures::channel::oneshot;
use iced::widget::canvas;
use iced::widget::{
    Column, Row, Space, button, checkbox, column, container, image, pick_list, progress_bar, row,
    scrollable, text, text_input,
};
use iced::window;
use iced::{Alignment, Color, Element, Length, Padding, Size, Subscription, Task, Theme};
use std::path::PathBuf;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};
use velox_core::{
    AutoPowerController, ConflictDecision, ConflictPolicy, EngineCapabilities, EngineConfig,
    FileId, FileManagerKind, FileStatus, IntegrationStatus, JobId, JobSnapshot, JobSpec, JobStatus,
    Operation, PowerAction, PowerState, QueueManager, available_disk_space, detect_integrations,
    export_b3sum_report, format_bytes, format_duration, format_speed, install_integration,
    uninstall_integration,
};

const ICON_64_PNG: &[u8] = include_bytes!("../../../assets/velox-icon-64.png");
const ICON_256_PNG: &[u8] = include_bytes!("../../../assets/velox-icon-256.png");
const ICON_SVG: &[u8] = include_bytes!("../../../assets/velox-icon.svg");
const PAGE_SIZE: usize = 80;

pub struct LaunchOptions {
    pub initial_operation: Option<Operation>,
    pub initial_sources: Vec<PathBuf>,
    pub initial_destination: Option<PathBuf>,
    pub initial_verify: Option<bool>,
    pub initial_conflict: Option<ConflictPolicy>,
    pub initial_power: Option<PowerAction>,
    pub ipc_server: Option<IpcServer>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ActivePanel {
    None,
    Integration,
    Settings,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FileFilter {
    All,
    Active,
    Verified,
    Failed,
    Skipped,
}

impl FileFilter {
    fn label(self) -> &'static str {
        match self {
            Self::All => "All",
            Self::Active => "Active",
            Self::Verified => "Verified",
            Self::Failed => "Failed",
            Self::Skipped => "Skipped",
        }
    }
}

#[derive(Debug, Clone)]
pub enum Message {
    Tick,
    ToggleTheme,
    ToggleComposer,
    OpenPanel(ActivePanel),
    // Drag and drop
    FileHovered,
    FileDropped(PathBuf),
    FilesHoveredLeft,
    // Composer
    SetComposerOp(Operation),
    PickSourceFiles,
    PickSourceFolder,
    SourcesPicked(Vec<PathBuf>),
    ClearSources,
    RemoveSource(usize),
    SetDestInput(String),
    PickDestFolder,
    DestPicked(Option<PathBuf>),
    SetComposerVerify(bool),
    SetComposerConflict(ConflictPolicy),
    SubmitJob,
    // Queue & Job actions
    SelectJob(JobId),
    PauseJob(JobId),
    ResumeJob(JobId),
    PauseAll,
    ResumeAll,
    CancelJob(JobId),
    RemoveJob(JobId),
    ClearFinished,
    MoveJobUp(JobId),
    MoveJobDown(JobId),
    SkipCurrentFile(JobId),
    SkipFile(JobId, FileId),
    RetryAllFailed(JobId),
    RetryFile(JobId, FileId),
    VerifyNow(JobId),
    ResolveConflict(JobId, ConflictDecision),
    // Report export
    ExportB3Sum(JobId),
    B3SumSavePath(JobId, Option<PathBuf>),
    // File inspector
    SetFileFilter(FileFilter),
    SetSearchQuery(String),
    PrevPage,
    NextPage,
    // Auto power
    ToggleAutoPower(bool),
    SetPowerAction(PowerAction),
    CancelPowerCountdown,
    ExecutePowerNow,
    // OS Integration
    RefreshIntegrations,
    InstallIntegration(FileManagerKind),
    UninstallIntegration(FileManagerKind),
    // Settings
    SetCfgSmallWorkers(String),
    SetCfgLargeWorkers(String),
    SetCfgThresholdKb(String),
    SetCfgConcurrentJobs(String),
    SetCfgCountdownSecs(String),
    SetCfgIoUring(bool),
    SetCfgReflink(bool),
    SetCfgVerifyDefault(bool),
    SetCfgPreserveMeta(bool),
    SetCfgConflict(ConflictPolicy),
    SaveSettings,
    DismissToast,
}

struct SettingsDraft {
    small_workers: String,
    large_workers: String,
    threshold_kb: String,
    concurrent_jobs: String,
    countdown_secs: String,
    use_io_uring: bool,
    use_reflink: bool,
    default_verify: bool,
    preserve_meta: bool,
    default_conflict: ConflictPolicy,
}

impl SettingsDraft {
    fn from_config(cfg: &EngineConfig) -> Self {
        Self {
            small_workers: cfg.small_file_workers.to_string(),
            large_workers: cfg.large_file_workers.to_string(),
            threshold_kb: (cfg.small_file_threshold / 1024).to_string(),
            concurrent_jobs: cfg.max_concurrent_jobs.to_string(),
            countdown_secs: cfg.auto_power_countdown_secs.to_string(),
            use_io_uring: cfg.use_io_uring,
            use_reflink: cfg.use_reflink,
            default_verify: cfg.default_verify_blake3,
            preserve_meta: cfg.preserve_metadata,
            default_conflict: cfg.default_conflict_policy,
        }
    }

    fn apply_to(&self, base: &EngineConfig) -> EngineConfig {
        let mut cfg = base.clone();
        if let Ok(v) = self.small_workers.trim().parse::<usize>() {
            cfg.small_file_workers = v;
        }
        if let Ok(v) = self.large_workers.trim().parse::<usize>() {
            cfg.large_file_workers = v;
        }
        if let Ok(v) = self.threshold_kb.trim().parse::<u64>() {
            cfg.small_file_threshold = v.max(16) * 1024;
        }
        if let Ok(v) = self.concurrent_jobs.trim().parse::<usize>() {
            cfg.max_concurrent_jobs = v;
        }
        if let Ok(v) = self.countdown_secs.trim().parse::<u64>() {
            cfg.auto_power_countdown_secs = v;
        }
        cfg.use_io_uring = self.use_io_uring;
        cfg.use_reflink = self.use_reflink;
        cfg.default_verify_blake3 = self.default_verify;
        cfg.preserve_metadata = self.preserve_meta;
        cfg.default_conflict_policy = self.default_conflict;
        cfg.normalized()
    }
}

pub struct VeloxApp {
    queue: Arc<QueueManager>,
    capabilities: EngineCapabilities,
    snapshots: Vec<JobSnapshot>,
    selected_job: Option<JobId>,
    ipc_server: Option<Arc<Mutex<IpcServer>>>,
    logo_handle: image::Handle,
    dark_mode: bool,
    composer_open: bool,
    active_panel: ActivePanel,
    // Composer
    composer_op: Operation,
    composer_sources: Vec<PathBuf>,
    composer_dest: String,
    composer_dest_free: Option<u64>,
    composer_verify: bool,
    composer_conflict: ConflictPolicy,
    // File inspector
    file_filter: FileFilter,
    search_query: String,
    file_page: usize,
    // Drag & drop
    is_dragging: bool,
    // Auto power
    power_enabled: bool,
    power_action: PowerAction,
    power_ctrl: AutoPowerController,
    last_power_tick: Instant,
    was_queue_busy: bool,
    // Integration & settings
    integrations: Vec<IntegrationStatus>,
    settings_draft: SettingsDraft,
    toast: Option<(String, bool)>,
}

pub fn run_gui(opts: LaunchOptions) -> iced::Result {
    let icon = window::icon::from_file_data(ICON_64_PNG, None).ok();
    let launch_cell = Arc::new(Mutex::new(Some(opts)));

    iced::application(
        move || {
            let launch = launch_cell.lock().unwrap().take().unwrap_or(LaunchOptions {
                initial_operation: None,
                initial_sources: Vec::new(),
                initial_destination: None,
                initial_verify: None,
                initial_conflict: None,
                initial_power: None,
                ipc_server: None,
            });
            VeloxApp::boot(launch)
        },
        VeloxApp::update,
        VeloxApp::view,
    )
    .title(VeloxApp::title)
    .theme(VeloxApp::theme)
    .subscription(VeloxApp::subscription)
    .window(window::Settings {
        size: Size::new(1120.0, 740.0),
        min_size: Some(Size::new(820.0, 560.0)),
        icon,
        ..Default::default()
    })
    .centered()
    .run()
}

impl VeloxApp {
    fn boot(opts: LaunchOptions) -> (Self, Task<Message>) {
        let cfg = EngineConfig::load();
        let queue = Arc::new(QueueManager::new(cfg.clone()));
        let capabilities = queue.capabilities();

        let composer_op = opts.initial_operation.unwrap_or(Operation::Copy);
        let composer_verify = opts.initial_verify.unwrap_or(cfg.default_verify_blake3);
        let composer_conflict = opts.initial_conflict.unwrap_or(cfg.default_conflict_policy);

        let mut composer_sources = Vec::new();
        let mut composer_dest = String::new();
        let mut composer_open = true;
        let mut selected_job = None;

        if !opts.initial_sources.is_empty()
            && let Some(dest) = opts.initial_destination.clone()
        {
            let id = queue.enqueue(JobSpec {
                operation: composer_op,
                sources: opts.initial_sources,
                destination: dest,
                verify_blake3: composer_verify,
                conflict_policy: composer_conflict,
            });
            selected_job = Some(id);
            composer_open = false;
        } else {
            composer_sources = opts.initial_sources;
            if let Some(dest) = opts.initial_destination {
                composer_dest = dest.display().to_string();
            }
        }

        let (power_enabled, power_action) = match opts.initial_power {
            Some(a) if a != PowerAction::None => (true, a),
            _ => (false, PowerAction::Shutdown),
        };
        let mut power_ctrl = AutoPowerController::system(cfg.auto_power_countdown_secs);
        if power_enabled {
            power_ctrl.arm(power_action);
        }

        let dest_free = if composer_dest.is_empty() {
            None
        } else {
            available_disk_space(&PathBuf::from(&composer_dest))
        };

        let app = Self {
            queue,
            capabilities,
            snapshots: Vec::new(),
            selected_job,
            ipc_server: opts.ipc_server.map(|s| Arc::new(Mutex::new(s))),
            logo_handle: image::Handle::from_bytes(ICON_256_PNG),
            dark_mode: true,
            composer_open,
            active_panel: ActivePanel::None,
            composer_op,
            composer_sources,
            composer_dest,
            composer_dest_free: dest_free,
            composer_verify,
            composer_conflict,
            file_filter: FileFilter::All,
            search_query: String::new(),
            file_page: 0,
            is_dragging: false,
            power_enabled,
            power_action,
            power_ctrl,
            last_power_tick: Instant::now(),
            was_queue_busy: false,
            integrations: detect_integrations(),
            settings_draft: SettingsDraft::from_config(&cfg),
            toast: None,
        };

        (app, Task::none())
    }

    fn title(&self) -> String {
        if let Some(active) = self.snapshots.iter().find(|j| j.status.is_active()) {
            let pct = (active.progress_ratio() * 100.0).round() as u32;
            format!("Velox — {pct}% ({})", active.display_title())
        } else {
            "Velox — Fast File Transfer".to_string()
        }
    }

    fn theme(&self) -> Theme {
        if self.dark_mode {
            Theme::Dark
        } else {
            Theme::Light
        }
    }

    fn palette(&self) -> VeloxPalette {
        if self.dark_mode {
            VeloxPalette::dark()
        } else {
            VeloxPalette::light()
        }
    }

    fn subscription(&self) -> Subscription<Message> {
        let tick = iced::time::every(Duration::from_millis(120)).map(|_| Message::Tick);
        let dnd = event::listen_with(|evt, _status, _window_id| match evt {
            Event::Window(window::Event::FileHovered(_)) => Some(Message::FileHovered),
            Event::Window(window::Event::FileDropped(path)) => Some(Message::FileDropped(path)),
            Event::Window(window::Event::FilesHoveredLeft) => Some(Message::FilesHoveredLeft),
            _ => None,
        });
        Subscription::batch([tick, dnd])
    }

    fn update(&mut self, msg: Message) -> Task<Message> {
        match msg {
            Message::Tick => {
                // Drain IPC queue handoff commands
                if let Some(server) = self.ipc_server.clone()
                    && let Ok(guard) = server.lock()
                {
                    while let Some(cmd) = guard.try_recv() {
                        match cmd {
                            IpcCommand::Enqueue {
                                operation,
                                sources,
                                destination,
                                verify,
                                conflict,
                            } => {
                                let cfg = self.queue.config();
                                let v = verify.unwrap_or(cfg.default_verify_blake3);
                                let c = conflict.unwrap_or(cfg.default_conflict_policy);
                                if let Some(dest) = destination {
                                    let id = self.queue.enqueue(JobSpec {
                                        operation,
                                        sources,
                                        destination: dest,
                                        verify_blake3: v,
                                        conflict_policy: c,
                                    });
                                    self.selected_job = Some(id);
                                    self.composer_open = false;
                                } else {
                                    self.composer_op = operation;
                                    self.composer_sources.extend(sources);
                                    self.composer_verify = v;
                                    self.composer_conflict = c;
                                    self.composer_open = true;
                                }
                            }
                            IpcCommand::Focus => {}
                        }
                    }
                }

                self.snapshots = self.queue.snapshots();
                if self.selected_job.is_none()
                    || !self
                        .snapshots
                        .iter()
                        .any(|j| Some(j.id) == self.selected_job)
                {
                    self.selected_job = self.snapshots.first().map(|j| j.id);
                }

                // Auto-power state machine
                let busy = self.queue.has_active_or_queued();
                if busy {
                    self.was_queue_busy = true;
                    self.power_ctrl.on_queue_busy();
                } else if self.was_queue_busy && self.queue.all_finished() {
                    self.was_queue_busy = false;
                    if self.power_enabled {
                        self.power_ctrl.on_queue_idle();
                        self.last_power_tick = Instant::now();
                    }
                }

                if matches!(self.power_ctrl.state(), PowerState::Countdown { .. })
                    && self.last_power_tick.elapsed() >= Duration::from_secs(1)
                {
                    self.last_power_tick = Instant::now();
                    if let Some(res) = self.power_ctrl.tick_one_second() {
                        match res {
                            Ok(PowerAction::QuitApp) => {
                                return iced::exit();
                            }
                            Ok(action) => {
                                self.toast = Some((
                                    format!("Executed power action: {}", action.label()),
                                    false,
                                ));
                            }
                            Err(err) => {
                                self.toast = Some((format!("Power action failed: {err}"), true));
                            }
                        }
                    }
                }
            }
            Message::ToggleTheme => self.dark_mode = !self.dark_mode,
            Message::ToggleComposer => {
                self.composer_open = !self.composer_open;
                if self.composer_open {
                    self.active_panel = ActivePanel::None;
                }
            }
            Message::OpenPanel(panel) => {
                if self.active_panel == panel {
                    self.active_panel = ActivePanel::None;
                } else {
                    self.active_panel = panel;
                    if panel == ActivePanel::Integration {
                        self.integrations = detect_integrations();
                    } else if panel == ActivePanel::Settings {
                        self.settings_draft = SettingsDraft::from_config(&self.queue.config());
                    }
                }
            }
            Message::FileHovered => self.is_dragging = true,
            Message::FilesHoveredLeft => self.is_dragging = false,
            Message::FileDropped(path) => {
                self.is_dragging = false;
                if !self.composer_sources.contains(&path) {
                    self.composer_sources.push(path);
                }
                self.composer_open = true;
                self.active_panel = ActivePanel::None;
            }
            Message::SetComposerOp(op) => self.composer_op = op,
            Message::PickSourceFiles => {
                return spawn_dialog(
                    || rfd::FileDialog::new().set_title("Select files to transfer").pick_files().unwrap_or_default(),
                    Message::SourcesPicked,
                );
            }
            Message::PickSourceFolder => {
                return spawn_dialog(
                    || {
                        rfd::FileDialog::new()
                            .set_title("Select folder to transfer")
                            .pick_folders()
                            .unwrap_or_default()
                    },
                    Message::SourcesPicked,
                );
            }
            Message::SourcesPicked(paths) => {
                for p in paths {
                    if !self.composer_sources.contains(&p) {
                        self.composer_sources.push(p);
                    }
                }
            }
            Message::ClearSources => self.composer_sources.clear(),
            Message::RemoveSource(idx) => {
                if idx < self.composer_sources.len() {
                    self.composer_sources.remove(idx);
                }
            }
            Message::SetDestInput(val) => {
                self.composer_dest_free = if val.trim().is_empty() {
                    None
                } else {
                    available_disk_space(&PathBuf::from(val.trim()))
                };
                self.composer_dest = val;
            }
            Message::PickDestFolder => {
                return spawn_dialog(
                    || rfd::FileDialog::new().set_title("Select destination folder").pick_folder(),
                    Message::DestPicked,
                );
            }
            Message::DestPicked(Some(path)) => {
                self.composer_dest_free = available_disk_space(&path);
                self.composer_dest = path.display().to_string();
            }
            Message::DestPicked(None) => {}
            Message::SetComposerVerify(v) => self.composer_verify = v,
            Message::SetComposerConflict(c) => self.composer_conflict = c,
            Message::SubmitJob => {
                let dest_trimmed = self.composer_dest.trim();
                if self.composer_sources.is_empty() {
                    self.toast = Some(("Add at least one source file or folder.".into(), true));
                    return Task::none();
                }
                if dest_trimmed.is_empty() {
                    self.toast = Some(("Choose a destination directory.".into(), true));
                    return Task::none();
                }
                let sources = std::mem::take(&mut self.composer_sources);
                let id = self.queue.enqueue(JobSpec {
                    operation: self.composer_op,
                    sources,
                    destination: PathBuf::from(dest_trimmed),
                    verify_blake3: self.composer_verify,
                    conflict_policy: self.composer_conflict,
                });
                self.selected_job = Some(id);
                self.composer_open = false;
                self.file_page = 0;
                self.snapshots = self.queue.snapshots();
                self.toast = Some((format!("Queued job {id}."), false));
            }
            Message::SelectJob(id) => {
                self.selected_job = Some(id);
                self.file_page = 0;
                self.active_panel = ActivePanel::None;
            }
            Message::PauseJob(id) => self.queue.pause_job(id),
            Message::ResumeJob(id) => self.queue.resume_job(id),
            Message::PauseAll => self.queue.pause_all(),
            Message::ResumeAll => self.queue.resume_all(),
            Message::CancelJob(id) => self.queue.cancel_job(id),
            Message::RemoveJob(id) => {
                self.queue.remove_job(id);
                self.snapshots = self.queue.snapshots();
                if self.selected_job == Some(id) {
                    self.selected_job = self.snapshots.first().map(|j| j.id);
                }
            }
            Message::ClearFinished => {
                self.queue.clear_finished();
                self.snapshots = self.queue.snapshots();
                if !self
                    .snapshots
                    .iter()
                    .any(|j| Some(j.id) == self.selected_job)
                {
                    self.selected_job = self.snapshots.first().map(|j| j.id);
                }
            }
            Message::MoveJobUp(id) => self.queue.move_job_up(id),
            Message::MoveJobDown(id) => self.queue.move_job_down(id),
            Message::SkipCurrentFile(id) => self.queue.skip_current_file(id),
            Message::SkipFile(job_id, fid) => self.queue.skip_file(job_id, fid),
            Message::RetryAllFailed(id) => self.queue.retry_all_failed(id),
            Message::RetryFile(job_id, fid) => self.queue.retry_file(job_id, fid),
            Message::VerifyNow(id) => self.queue.verify_job_now(id),
            Message::ResolveConflict(job_id, decision) => {
                self.queue.resolve_conflict(job_id, decision);
            }
            Message::ExportB3Sum(id) => {
                let default_name = format!("velox-job-{}.b3sum", id.0);
                return spawn_dialog(
                    move || {
                        rfd::FileDialog::new()
                            .set_title("Export BLAKE3 Checksum Manifest")
                            .set_file_name(default_name)
                            .save_file()
                    },
                    move |path| Message::B3SumSavePath(id, path),
                );
            }
            Message::B3SumSavePath(id, Some(path)) => {
                if let Some(snap) = self.queue.snapshot(id) {
                    match export_b3sum_report(&snap, &path) {
                        Ok(()) => {
                            self.toast =
                                Some((format!("Exported checksums to {}", path.display()), false));
                        }
                        Err(e) => {
                            self.toast = Some((format!("Export failed: {e}"), true));
                        }
                    }
                }
            }
            Message::B3SumSavePath(_, None) => {}
            Message::SetFileFilter(f) => {
                self.file_filter = f;
                self.file_page = 0;
            }
            Message::SetSearchQuery(q) => {
                self.search_query = q;
                self.file_page = 0;
            }
            Message::PrevPage => {
                self.file_page = self.file_page.saturating_sub(1);
            }
            Message::NextPage => {
                self.file_page = self.file_page.saturating_add(1);
            }
            Message::ToggleAutoPower(enabled) => {
                self.power_enabled = enabled;
                if enabled {
                    self.power_ctrl.arm(self.power_action);
                } else {
                    self.power_ctrl.disarm();
                }
            }
            Message::SetPowerAction(action) => {
                self.power_action = action;
                if self.power_enabled {
                    self.power_ctrl.arm(action);
                }
            }
            Message::CancelPowerCountdown => {
                self.power_ctrl.cancel();
                self.power_enabled = false;
                self.toast = Some(("Auto-power action cancelled.".into(), false));
            }
            Message::ExecutePowerNow => match self.power_ctrl.execute_now() {
                Ok(PowerAction::QuitApp) => return iced::exit(),
                Ok(a) => {
                    self.toast = Some((format!("Executed {}", a.label()), false));
                }
                Err(e) => {
                    self.toast = Some((format!("Power action failed: {e}"), true));
                }
            },
            Message::RefreshIntegrations => {
                self.integrations = detect_integrations();
            }
            Message::InstallIntegration(kind) => {
                let exe = std::env::current_exe().unwrap_or_else(|_| PathBuf::from("velox"));
                match install_integration(kind, &exe, Some(ICON_SVG), Some(ICON_256_PNG)) {
                    Ok(msg) => {
                        self.integrations = detect_integrations();
                        self.toast = Some((msg, false));
                    }
                    Err(e) => self.toast = Some((e.to_string(), true)),
                }
            }
            Message::UninstallIntegration(kind) => match uninstall_integration(kind) {
                Ok(msg) => {
                    self.integrations = detect_integrations();
                    self.toast = Some((msg, false));
                }
                Err(e) => self.toast = Some((e.to_string(), true)),
            },
            Message::SetCfgSmallWorkers(v) => self.settings_draft.small_workers = v,
            Message::SetCfgLargeWorkers(v) => self.settings_draft.large_workers = v,
            Message::SetCfgThresholdKb(v) => self.settings_draft.threshold_kb = v,
            Message::SetCfgConcurrentJobs(v) => self.settings_draft.concurrent_jobs = v,
            Message::SetCfgCountdownSecs(v) => self.settings_draft.countdown_secs = v,
            Message::SetCfgIoUring(v) => self.settings_draft.use_io_uring = v,
            Message::SetCfgReflink(v) => self.settings_draft.use_reflink = v,
            Message::SetCfgVerifyDefault(v) => self.settings_draft.default_verify = v,
            Message::SetCfgPreserveMeta(v) => self.settings_draft.preserve_meta = v,
            Message::SetCfgConflict(c) => self.settings_draft.default_conflict = c,
            Message::SaveSettings => {
                let updated = self.settings_draft.apply_to(&self.queue.config());
                self.queue.update_config(updated.clone());
                self.power_ctrl
                    .set_countdown_secs(updated.auto_power_countdown_secs);
                match updated.save() {
                    Ok(()) => {
                        self.toast = Some(("Settings saved.".into(), false));
                        self.active_panel = ActivePanel::None;
                    }
                    Err(e) => {
                        self.toast = Some((format!("Applied, but failed to persist: {e}"), true));
                    }
                }
            }
            Message::DismissToast => self.toast = None,
        }
        Task::none()
    }

    fn view(&self) -> Element<'_, Message> {
        let p = self.palette();

        let header = self.view_header(p);
        let toast_bar = self.view_toast(p);
        let countdown_bar = self.view_power_countdown(p);

        let body: Element<'_, Message> = if self.is_dragging {
            self.view_drop_overlay(p)
        } else if self.active_panel == ActivePanel::Integration {
            self.view_integration_panel(p)
        } else if self.active_panel == ActivePanel::Settings {
            self.view_settings_panel(p)
        } else {
            self.view_workspace(p)
        };

        let footer = self.view_footer(p);

        let mut root = Column::new().push(header);
        if let Some(t) = toast_bar {
            root = root.push(t);
        }
        if let Some(c) = countdown_bar {
            root = root.push(c);
        }
        root = root.push(
            container(body)
                .width(Length::Fill)
                .height(Length::Fill)
                .padding(14),
        );
        root = root.push(footer);

        container(root)
            .width(Length::Fill)
            .height(Length::Fill)
            .style(app_bg(p))
            .into()
    }

    fn view_header(&self, p: VeloxPalette) -> Element<'_, Message> {
        let logo = image(self.logo_handle.clone())
            .width(Length::Fixed(30.0))
            .height(Length::Fixed(30.0));

        let badge = container(
            text(self.capabilities.summary_badge())
                .size(11)
                .color(p.cyan),
        )
        .padding(Padding::from([3, 10]))
        .style(pill_style(p.cyan_soft, p.cyan));

        let is_open = self.composer_open;
        let new_btn = button(
            text(if is_open {
                "Close Composer"
            } else {
                "+ New Job"
            })
            .size(13),
        )
        .padding(Padding::from([7, 13]))
        .style(move |t, s| {
            if is_open {
                secondary_button(p)(t, s)
            } else {
                primary_button(p)(t, s)
            }
        })
        .on_press(Message::ToggleComposer);

        let integ_btn = button(text("OS Integration").size(12))
            .padding(Padding::from([7, 11]))
            .style(ghost_button(p, self.active_panel == ActivePanel::Integration))
            .on_press(Message::OpenPanel(ActivePanel::Integration));

        let settings_btn = button(text("Settings").size(12))
            .padding(Padding::from([7, 11]))
            .style(ghost_button(p, self.active_panel == ActivePanel::Settings))
            .on_press(Message::OpenPanel(ActivePanel::Settings));

        let theme_btn = button(text(if self.dark_mode { "Light" } else { "Dark" }).size(12))
            .padding(Padding::from([7, 10]))
            .style(ghost_button(p, false))
            .on_press(Message::ToggleTheme);

        container(
            row![
                logo,
                text("Velox").size(19).color(p.text),
                badge,
                Space::new().width(Length::Fill),
                new_btn,
                integ_btn,
                settings_btn,
                theme_btn,
            ]
            .spacing(10)
            .align_y(Alignment::Center),
        )
        .width(Length::Fill)
        .padding(Padding::from([10, 16]))
        .style(bar_style(p))
        .into()
    }

    fn view_toast(&self, p: VeloxPalette) -> Option<Element<'_, Message>> {
        let (msg, is_err) = self.toast.as_ref()?;
        let (bg, border, fg) = if *is_err {
            (p.red_soft, p.red, p.red)
        } else {
            (p.green_soft, p.green, p.green)
        };
        Some(
            container(
                container(
                    row![
                        text(msg).size(12).color(fg),
                        Space::new().width(Length::Fill),
                        button(text("Dismiss").size(11))
                            .padding(Padding::from([3, 8]))
                            .style(ghost_button(p, false))
                            .on_press(Message::DismissToast),
                    ]
                    .align_y(Alignment::Center),
                )
                .width(Length::Fill)
                .padding(Padding::from([7, 12]))
                .style(banner_style(bg, border, fg)),
            )
            .padding(Padding {
                top: 8.0,
                right: 14.0,
                bottom: 0.0,
                left: 14.0,
            })
            .into(),
        )
    }

    fn view_power_countdown(&self, p: VeloxPalette) -> Option<Element<'_, Message>> {
        let PowerState::Countdown {
            action,
            remaining_secs,
        } = self.power_ctrl.state()
        else {
            return None;
        };
        Some(
            container(
                container(
                    row![
                        text(format!(
                            "Queue complete — {} in {remaining_secs}s",
                            action.verb_present()
                        ))
                        .size(13)
                        .color(p.amber),
                        Space::new().width(Length::Fill),
                        button(text("Cancel").size(12))
                            .padding(Padding::from([5, 14]))
                            .style(danger_button(p))
                            .on_press(Message::CancelPowerCountdown),
                        button(text("Execute Now").size(12))
                            .padding(Padding::from([5, 12]))
                            .style(secondary_button(p))
                            .on_press(Message::ExecutePowerNow),
                    ]
                    .spacing(10)
                    .align_y(Alignment::Center),
                )
                .width(Length::Fill)
                .padding(Padding::from([9, 14]))
                .style(banner_style(p.amber_soft, p.amber, p.amber)),
            )
            .padding(Padding {
                top: 8.0,
                right: 14.0,
                bottom: 0.0,
                left: 14.0,
            })
            .into(),
        )
    }

    fn view_drop_overlay(&self, p: VeloxPalette) -> Element<'_, Message> {
        container(
            column![
                image(self.logo_handle.clone())
                    .width(Length::Fixed(64.0))
                    .height(Length::Fixed(64.0)),
                text("Drop files or folders to add to Velox")
                    .size(20)
                    .color(p.cyan),
                text("Dropped paths will be staged in the transfer composer.")
                    .size(13)
                    .color(p.text_muted),
            ]
            .spacing(12)
            .align_x(Alignment::Center),
        )
        .width(Length::Fill)
        .height(Length::Fill)
        .center(Length::Fill)
        .style(drop_overlay_style(p))
        .into()
    }

    fn view_workspace(&self, p: VeloxPalette) -> Element<'_, Message> {
        let mut main_col = Column::new().spacing(12);

        if self.composer_open {
            main_col = main_col.push(self.view_composer(p));
        }

        let split = row![
            self.view_queue_sidebar(p),
            container(self.view_inspector(p))
                .width(Length::Fill)
                .height(Length::Fill),
        ]
        .spacing(12)
        .height(Length::Fill);

        main_col.push(split).height(Length::Fill).into()
    }

    fn view_composer(&self, p: VeloxPalette) -> Element<'_, Message> {
        let is_copy = self.composer_op == Operation::Copy;
        let copy_btn = button(text("Copy").size(12))
            .padding(Padding::from([6, 16]))
            .style(move |t, s| {
                if is_copy {
                    primary_button(p)(t, s)
                } else {
                    secondary_button(p)(t, s)
                }
            })
            .on_press(Message::SetComposerOp(Operation::Copy));

        let is_move = self.composer_op == Operation::Move;
        let move_btn = button(text("Move").size(12))
            .padding(Padding::from([6, 16]))
            .style(move |t, s| {
                if is_move {
                    primary_button(p)(t, s)
                } else {
                    secondary_button(p)(t, s)
                }
            })
            .on_press(Message::SetComposerOp(Operation::Move));

        let mut sources_list = Row::new().spacing(6).align_y(Alignment::Center);
        if self.composer_sources.is_empty() {
            sources_list = sources_list.push(
                text("No sources yet — click Add Files/Folder or drag & drop anywhere")
                    .size(12)
                    .color(p.text_muted),
            );
        } else {
            for (i, path) in self.composer_sources.iter().take(4).enumerate() {
                let name = path
                    .file_name()
                    .map(|n| n.to_string_lossy().into_owned())
                    .unwrap_or_else(|| path.display().to_string());
                let chip = container(
                    row![
                        text(name).size(12).color(p.text),
                        button(text("x").size(11))
                            .padding(Padding::from([0, 4]))
                            .style(ghost_button(p, false))
                            .on_press(Message::RemoveSource(i)),
                    ]
                    .spacing(4)
                    .align_y(Alignment::Center),
                )
                .padding(Padding::from([3, 8]))
                .style(inset_style(p));
                sources_list = sources_list.push(chip);
            }
            if self.composer_sources.len() > 4 {
                sources_list = sources_list.push(
                    text(format!("+{} more", self.composer_sources.len() - 4))
                        .size(12)
                        .color(p.cyan),
                );
            }
        }

        let free_label = match self.composer_dest_free {
            Some(bytes) => format!("{} free", format_bytes(bytes)),
            None => String::new(),
        };

        let verify_check = checkbox(self.composer_verify)
            .label("Verify BLAKE3")
            .on_toggle(Message::SetComposerVerify)
            .size(16)
            .text_size(12);

        let conflict_pick = pick_list(
            &ConflictPolicy::ALL[..],
            Some(self.composer_conflict),
            Message::SetComposerConflict,
        )
        .text_size(12)
        .padding(Padding::from([5, 10]));

        let submit_label = if self.snapshots.iter().any(|j| j.status.is_active()) {
            format!("Queue {}", self.composer_op.label())
        } else {
            format!("Start {}", self.composer_op.label())
        };

        container(
            column![
                row![
                    text("New Transfer Job").size(14).color(p.text),
                    Space::new().width(Length::Fixed(8.0)),
                    copy_btn,
                    move_btn,
                    Space::new().width(Length::Fill),
                    button(text("Add Files").size(12))
                        .padding(Padding::from([6, 12]))
                        .style(secondary_button(p))
                        .on_press(Message::PickSourceFiles),
                    button(text("Add Folder").size(12))
                        .padding(Padding::from([6, 12]))
                        .style(secondary_button(p))
                        .on_press(Message::PickSourceFolder),
                    button(text("Clear").size(12))
                        .padding(Padding::from([6, 10]))
                        .style(ghost_button(p, false))
                        .on_press(Message::ClearSources),
                ]
                .spacing(8)
                .align_y(Alignment::Center),
                container(sources_list)
                    .width(Length::Fill)
                    .padding(Padding::from([7, 10]))
                    .style(inset_style(p)),
                row![
                    text("To:").size(12).color(p.text_muted),
                    text_input("Destination directory path...", &self.composer_dest)
                        .on_input(Message::SetDestInput)
                        .size(12)
                        .padding(Padding::from([7, 10]))
                        .width(Length::Fill),
                    button(text("Browse...").size(12))
                        .padding(Padding::from([7, 12]))
                        .style(secondary_button(p))
                        .on_press(Message::PickDestFolder),
                    if free_label.is_empty() {
                        Element::from(Space::new().width(Length::Fixed(0.0)))
                    } else {
                        Element::from(text(free_label).size(11).color(p.text_muted))
                    },
                ]
                .spacing(8)
                .align_y(Alignment::Center),
                row![
                    verify_check,
                    Space::new().width(Length::Fixed(10.0)),
                    text("Conflicts:").size(12).color(p.text_muted),
                    conflict_pick,
                    Space::new().width(Length::Fill),
                    button(text(submit_label).size(13))
                        .padding(Padding::from([8, 18]))
                        .style(primary_button(p))
                        .on_press(Message::SubmitJob),
                ]
                .spacing(8)
                .align_y(Alignment::Center),
            ]
            .spacing(10),
        )
        .width(Length::Fill)
        .padding(14)
        .style(card_style(p))
        .into()
    }

    fn view_queue_sidebar(&self, p: VeloxPalette) -> Element<'_, Message> {
        let header = row![
            text(format!("Queue ({})", self.snapshots.len()))
                .size(13)
                .color(p.text),
            Space::new().width(Length::Fill),
            button(text("Pause All").size(11))
                .padding(Padding::from([3, 7]))
                .style(ghost_button(p, false))
                .on_press(Message::PauseAll),
            button(text("Resume").size(11))
                .padding(Padding::from([3, 7]))
                .style(ghost_button(p, false))
                .on_press(Message::ResumeAll),
            button(text("Clear").size(11))
                .padding(Padding::from([3, 7]))
                .style(ghost_button(p, false))
                .on_press(Message::ClearFinished),
        ]
        .spacing(4)
        .align_y(Alignment::Center);

        let mut list = Column::new().spacing(8);
        if self.snapshots.is_empty() {
            list = list.push(
                container(
                    column![
                        text("Queue is empty").size(13).color(p.text_muted),
                        text("Create a job above or drag files here.")
                            .size(11)
                            .color(p.text_muted),
                    ]
                    .spacing(4)
                    .align_x(Alignment::Center),
                )
                .width(Length::Fill)
                .padding(24)
                .style(inset_style(p)),
            );
        } else {
            for job in &self.snapshots {
                let is_selected = self.selected_job == Some(job.id);
                let status_color = match job.status {
                    JobStatus::Completed => p.green,
                    JobStatus::CompletedWithErrors | JobStatus::Failed => p.red,
                    JobStatus::Paused | JobStatus::Cancelled => p.amber,
                    JobStatus::Running | JobStatus::Verifying | JobStatus::Scanning => p.cyan,
                    JobStatus::Queued => p.text_muted,
                };
                let op_color = if job.operation == Operation::Move {
                    p.amber
                } else {
                    p.cyan
                };
                let pct = (job.progress_ratio() * 100.0).round() as u32;

                let mut mini_controls = Row::new().spacing(4).align_y(Alignment::Center);
                if job.status == JobStatus::Queued {
                    mini_controls = mini_controls
                        .push(
                            button(text("↑").size(11))
                                .padding(Padding::from([2, 5]))
                                .style(ghost_button(p, false))
                                .on_press(Message::MoveJobUp(job.id)),
                        )
                        .push(
                            button(text("↓").size(11))
                                .padding(Padding::from([2, 5]))
                                .style(ghost_button(p, false))
                                .on_press(Message::MoveJobDown(job.id)),
                        );
                }
                if job.status == JobStatus::Paused {
                    mini_controls = mini_controls.push(
                        button(text("Resume").size(10))
                            .padding(Padding::from([2, 6]))
                            .style(ghost_button(p, true))
                            .on_press(Message::ResumeJob(job.id)),
                    );
                } else if job.status.is_active() {
                    mini_controls = mini_controls.push(
                        button(text("Pause").size(10))
                            .padding(Padding::from([2, 6]))
                            .style(ghost_button(p, false))
                            .on_press(Message::PauseJob(job.id)),
                    );
                }
                if job.status.is_finished() || job.status == JobStatus::Queued {
                    mini_controls = mini_controls.push(
                        button(text("x").size(10))
                            .padding(Padding::from([2, 5]))
                            .style(ghost_button(p, false))
                            .on_press(Message::RemoveJob(job.id)),
                    );
                }

                let card_body = column![
                    row![
                        container(text(job.operation.label()).size(10).color(op_color))
                            .padding(Padding::from([2, 6]))
                            .style(pill_style(
                                Color::from_rgba(op_color.r, op_color.g, op_color.b, 0.14),
                                op_color,
                            )),
                        text(job.display_title()).size(12).color(p.text),
                    ]
                    .spacing(6)
                    .align_y(Alignment::Center),
                    progress_bar(0.0..=1.0, job.progress_ratio())
                        .girth(6)
                        .style(velox_progress(p, status_color)),
                    row![
                        text(format!("{} • {pct}%", job.status.label()))
                            .size(11)
                            .color(status_color),
                        Space::new().width(Length::Fill),
                        mini_controls,
                    ]
                    .align_y(Alignment::Center),
                    text(format!(
                        "{} / {} • {}/{} files",
                        format_bytes(job.bytes_copied),
                        format_bytes(job.total_bytes),
                        job.files_done + job.files_failed + job.files_skipped,
                        job.total_files,
                    ))
                    .size(10)
                    .color(p.text_muted),
                ]
                .spacing(6);

                let card = button(card_body)
                    .width(Length::Fill)
                    .padding(10)
                    .style(move |t, _| {
                        let c = if is_selected {
                            selected_card_style(p)(t)
                        } else {
                            card_style(p)(t)
                        };
                        button::Style {
                            background: c.background,
                            text_color: p.text,
                            border: c.border,
                            shadow: c.shadow,
                            snap: false,
                        }
                    })
                    .on_press(Message::SelectJob(job.id));

                list = list.push(card);
            }
        }

        container(
            column![header, scrollable(list).height(Length::Fill)]
                .spacing(10)
                .height(Length::Fill),
        )
        .width(Length::Fixed(300.0))
        .height(Length::Fill)
        .padding(12)
        .style(card_style(p))
        .into()
    }

    fn view_inspector(&self, p: VeloxPalette) -> Element<'_, Message> {
        let Some(job) = self
            .selected_job
            .and_then(|id| self.snapshots.iter().find(|j| j.id == id))
        else {
            return container(
                column![
                    image(self.logo_handle.clone())
                        .width(Length::Fixed(72.0))
                        .height(Length::Fixed(72.0)),
                    text("Ready for high-velocity transfers")
                        .size(18)
                        .color(p.text),
                    text(format!(
                        "Active OS engine: {} • Built-in BLAKE3 verification • Smart Queue",
                        self.capabilities.summary_badge()
                    ))
                    .size(12)
                    .color(p.text_muted),
                ]
                .spacing(10)
                .align_x(Alignment::Center),
            )
            .width(Length::Fill)
            .height(Length::Fill)
            .center(Length::Fill)
            .style(card_style(p))
            .into();
        };

        let status_color = match job.status {
            JobStatus::Completed => p.green,
            JobStatus::CompletedWithErrors | JobStatus::Failed => p.red,
            JobStatus::Paused | JobStatus::Cancelled => p.amber,
            JobStatus::Running | JobStatus::Verifying | JobStatus::Scanning => p.cyan,
            JobStatus::Queued => p.text_muted,
        };

        let method_text = job
            .current_method
            .map(|m| m.label().to_string())
            .unwrap_or_else(|| "auto".to_string());

        let pct = (job.progress_ratio() * 100.0).round() as u32;
        let current_label = job
            .current_file
            .as_deref()
            .unwrap_or(match job.status {
                JobStatus::Completed => "All files transferred cleanly.",
                JobStatus::CompletedWithErrors => "Finished with errors — retry failed files below.",
                JobStatus::Cancelled => "Transfer cancelled.",
                JobStatus::Paused => "Paused by user.",
                _ => "Preparing transfer...",
            });

        // Action toolbar
        let mut actions = Row::new().spacing(6).align_y(Alignment::Center);
        if job.status == JobStatus::Paused {
            actions = actions.push(
                button(text("Resume").size(12))
                    .padding(Padding::from([6, 12]))
                    .style(primary_button(p))
                    .on_press(Message::ResumeJob(job.id)),
            );
        } else if job.status.is_active() {
            actions = actions.push(
                button(text("Pause").size(12))
                    .padding(Padding::from([6, 12]))
                    .style(secondary_button(p))
                    .on_press(Message::PauseJob(job.id)),
            );
            actions = actions.push(
                button(text("Skip File").size(12))
                    .padding(Padding::from([6, 11]))
                    .style(secondary_button(p))
                    .on_press(Message::SkipCurrentFile(job.id)),
            );
        }
        if job.files_failed > 0 && job.status.is_finished() {
            actions = actions.push(
                button(text(format!("Retry Failed ({})", job.files_failed)).size(12))
                    .padding(Padding::from([6, 12]))
                    .style(primary_button(p))
                    .on_press(Message::RetryAllFailed(job.id)),
            );
        }
        if job.status.is_finished() && job.files_done > 0 {
            actions = actions.push(
                button(text("Verify Now").size(12))
                    .padding(Padding::from([6, 11]))
                    .style(secondary_button(p))
                    .on_press(Message::VerifyNow(job.id)),
            );
            actions = actions.push(
                button(text("Export .b3sum").size(12))
                    .padding(Padding::from([6, 11]))
                    .style(secondary_button(p))
                    .on_press(Message::ExportB3Sum(job.id)),
            );
        }
        if !job.status.is_finished() {
            actions = actions.push(
                button(text("Cancel").size(12))
                    .padding(Padding::from([6, 12]))
                    .style(danger_button(p))
                    .on_press(Message::CancelJob(job.id)),
            );
        }

        let eta_str = job
            .eta_secs
            .map(format_duration)
            .unwrap_or_else(|| "—".to_string());

        let chart = canvas(ThroughputChart {
            samples: job.speed_history.clone(),
            palette: p,
            accent: if job.status == JobStatus::Verifying {
                p.green
            } else {
                p.cyan
            },
        })
        .width(Length::Fill)
        .height(Length::Fixed(72.0));

        let stats = row![
            stat_tile(p, "Speed", format_speed(job.current_speed_bps), p.cyan),
            stat_tile(p, "Peak", format_speed(job.peak_speed_bps), p.text),
            stat_tile(p, "Elapsed", format_duration(job.elapsed_secs as u64), p.text),
            stat_tile(p, "ETA", eta_str, p.text),
            stat_tile(
                p,
                "Files",
                format!("{}/{}", job.files_done, job.total_files),
                p.text
            ),
            stat_tile(p, "Verified", job.files_verified.to_string(), p.green),
            stat_tile(
                p,
                "Failed",
                job.files_failed.to_string(),
                if job.files_failed > 0 { p.red } else { p.text_muted }
            ),
        ]
        .spacing(8);

        let mut hero_col = column![
            row![
                text(format!("{} — {}", job.operation.label(), job.display_title()))
                    .size(16)
                    .color(p.text),
                container(text(job.status.label()).size(11).color(status_color))
                    .padding(Padding::from([3, 8]))
                    .style(pill_style(
                        Color::from_rgba(status_color.r, status_color.g, status_color.b, 0.14),
                        status_color,
                    )),
                container(text(method_text).size(11).color(p.amber))
                    .padding(Padding::from([3, 8]))
                    .style(pill_style(p.amber_soft, p.amber)),
                Space::new().width(Length::Fill),
                text(format!("{pct}%")).size(16).color(status_color),
            ]
            .spacing(8)
            .align_y(Alignment::Center),
            text(format!("Destination: {}", job.destination.display()))
                .size(11)
                .color(p.text_muted),
            progress_bar(0.0..=1.0, job.progress_ratio())
                .girth(10)
                .style(velox_progress(p, status_color)),
            row![
                text(current_label).size(11).color(p.text_muted),
                Space::new().width(Length::Fill),
                text(format!(
                    "{} / {}",
                    format_bytes(job.bytes_copied),
                    format_bytes(job.total_bytes)
                ))
                .size(11)
                .color(p.text),
            ],
            stats,
            chart,
            actions,
        ]
        .spacing(9);

        if let Some(err) = &job.error {
            hero_col = hero_col.push(
                container(text(err).size(12).color(p.red))
                    .width(Length::Fill)
                    .padding(Padding::from([7, 10]))
                    .style(banner_style(p.red_soft, p.red, p.red)),
            );
        }

        if let Some(conflict) = &job.active_conflict {
            let banner = container(
                column![
                    text(format!(
                        "File already exists: {}",
                        conflict.destination.display()
                    ))
                    .size(13)
                    .color(p.amber),
                    text(format!(
                        "Source: {}  •  Existing: {}",
                        format_bytes(conflict.source_size),
                        format_bytes(conflict.dest_size),
                    ))
                    .size(11)
                    .color(p.text_muted),
                    row![
                        button(text("Overwrite").size(11))
                            .padding(Padding::from([5, 10]))
                            .style(primary_button(p))
                            .on_press(Message::ResolveConflict(job.id, ConflictDecision::Overwrite)),
                        button(text("Auto-Rename").size(11))
                            .padding(Padding::from([5, 10]))
                            .style(secondary_button(p))
                            .on_press(Message::ResolveConflict(job.id, ConflictDecision::Rename)),
                        button(text("Skip").size(11))
                            .padding(Padding::from([5, 10]))
                            .style(secondary_button(p))
                            .on_press(Message::ResolveConflict(job.id, ConflictDecision::Skip)),
                        button(text("Overwrite All").size(11))
                            .padding(Padding::from([5, 10]))
                            .style(secondary_button(p))
                            .on_press(Message::ResolveConflict(job.id, ConflictDecision::OverwriteAll)),
                        button(text("Skip All").size(11))
                            .padding(Padding::from([5, 10]))
                            .style(secondary_button(p))
                            .on_press(Message::ResolveConflict(job.id, ConflictDecision::SkipAll)),
                        button(text("Cancel Job").size(11))
                            .padding(Padding::from([5, 10]))
                            .style(danger_button(p))
                            .on_press(Message::ResolveConflict(job.id, ConflictDecision::CancelJob)),
                    ]
                    .spacing(6),
                ]
                .spacing(6),
            )
            .width(Length::Fill)
            .padding(10)
            .style(banner_style(p.amber_soft, p.amber, p.amber));
            hero_col = hero_col.push(banner);
        }

        let hero_card = container(hero_col)
            .width(Length::Fill)
            .padding(14)
            .style(card_style(p));

        let files_card = self.view_files_table(p, job);

        column![hero_card, files_card]
            .spacing(12)
            .height(Length::Fill)
            .into()
    }

    fn view_files_table<'a>(&'a self, p: VeloxPalette, job: &'a JobSnapshot) -> Element<'a, Message> {
        let filters = [
            FileFilter::All,
            FileFilter::Active,
            FileFilter::Verified,
            FileFilter::Failed,
            FileFilter::Skipped,
        ];
        let mut tab_row = Row::new().spacing(4).align_y(Alignment::Center);
        for f in filters {
            tab_row = tab_row.push(
                button(text(f.label()).size(11))
                    .padding(Padding::from([4, 9]))
                    .style(ghost_button(p, self.file_filter == f))
                    .on_press(Message::SetFileFilter(f)),
            );
        }

        let q_lower = self.search_query.to_lowercase();
        let filtered: Vec<_> = job
            .files
            .iter()
            .filter(|e| !e.is_dir)
            .filter(|e| match self.file_filter {
                FileFilter::All => true,
                FileFilter::Active => matches!(
                    e.status,
                    FileStatus::Pending | FileStatus::Copying | FileStatus::Verifying
                ),
                FileFilter::Verified => matches!(e.status, FileStatus::Verified),
                FileFilter::Failed => e.status.is_failed(),
                FileFilter::Skipped => e.status.is_skipped(),
            })
            .filter(|e| {
                q_lower.is_empty()
                    || e.relative_path
                        .to_string_lossy()
                        .to_lowercase()
                        .contains(&q_lower)
            })
            .collect();

        let total_pages = filtered.len().div_ceil(PAGE_SIZE).max(1);
        let page = self.file_page.min(total_pages - 1);
        let start = page * PAGE_SIZE;
        let end = (start + PAGE_SIZE).min(filtered.len());

        let mut rows_col = Column::new().spacing(4);
        if filtered.is_empty() {
            rows_col = rows_col.push(
                text("No files match the current filter.")
                    .size(12)
                    .color(p.text_muted),
            );
        } else {
            for entry in &filtered[start..end] {
                let (badge_txt, badge_col) = match &entry.status {
                    FileStatus::Verified => ("OK+", p.green),
                    FileStatus::Completed => ("OK", p.cyan),
                    FileStatus::Copying => ("CP", p.cyan),
                    FileStatus::Verifying => ("VRF", p.green),
                    FileStatus::Pending => ("...", p.text_muted),
                    FileStatus::Skipped(_) => ("SKP", p.amber),
                    FileStatus::Failed(_) => ("ERR", p.red),
                    FileStatus::VerificationFailed { .. } => ("BAD", p.red),
                };

                let detail = match &entry.status {
                    FileStatus::Failed(msg) => msg.clone(),
                    FileStatus::Skipped(msg) => msg.clone(),
                    FileStatus::VerificationFailed { expected, actual } => {
                        format!(
                            "exp {}.. got {}..",
                            &expected[..8.min(expected.len())],
                            &actual[..8.min(actual.len())]
                        )
                    }
                    _ => entry
                        .dest_blake3
                        .as_deref()
                        .or(entry.source_blake3.as_deref())
                        .map(|h| format!("b3:{}..", &h[..10.min(h.len())]))
                        .unwrap_or_else(|| {
                            entry
                                .method
                                .map(|m| m.label().to_string())
                                .unwrap_or_default()
                        }),
                };

                let mut action_btn: Element<'a, Message> = Space::new().width(Length::Fixed(0.0)).into();
                if entry.status.is_failed() {
                    action_btn = button(text("Retry").size(10))
                        .padding(Padding::from([2, 7]))
                        .style(secondary_button(p))
                        .on_press(Message::RetryFile(job.id, entry.id))
                        .into();
                } else if matches!(entry.status, FileStatus::Pending) {
                    action_btn = button(text("Skip").size(10))
                        .padding(Padding::from([2, 7]))
                        .style(ghost_button(p, false))
                        .on_press(Message::SkipFile(job.id, entry.id))
                        .into();
                }

                let row_item = container(
                    row![
                        container(text(badge_txt).size(10).color(badge_col))
                            .width(Length::Fixed(38.0))
                            .center_x(Length::Fixed(38.0))
                            .padding(Padding::from([2, 4]))
                            .style(pill_style(
                                Color::from_rgba(badge_col.r, badge_col.g, badge_col.b, 0.14),
                                badge_col,
                            )),
                        text(entry.relative_path.display().to_string())
                            .size(11)
                            .color(p.text)
                            .width(Length::FillPortion(5)),
                        text(format_bytes(entry.size))
                            .size(11)
                            .color(p.text_muted)
                            .width(Length::Fixed(72.0)),
                        text(detail)
                            .size(10)
                            .color(if entry.status.is_failed() {
                                p.red
                            } else {
                                p.text_muted
                            })
                            .width(Length::FillPortion(3)),
                        action_btn,
                    ]
                    .spacing(8)
                    .align_y(Alignment::Center),
                )
                .width(Length::Fill)
                .padding(Padding::from([5, 8]))
                .style(inset_style(p));

                rows_col = rows_col.push(row_item);
            }
        }

        let pager = row![
            text(format!(
                "Showing {}–{} of {} files",
                if filtered.is_empty() { 0 } else { start + 1 },
                end,
                filtered.len()
            ))
            .size(11)
            .color(p.text_muted),
            Space::new().width(Length::Fill),
            button(text("Prev").size(11))
                .padding(Padding::from([3, 10]))
                .style(secondary_button(p))
                .on_press_maybe((page > 0).then_some(Message::PrevPage)),
            text(format!("Page {}/{}", page + 1, total_pages))
                .size(11)
                .color(p.text_muted),
            button(text("Next").size(11))
                .padding(Padding::from([3, 10]))
                .style(secondary_button(p))
                .on_press_maybe((page + 1 < total_pages).then_some(Message::NextPage)),
        ]
        .spacing(8)
        .align_y(Alignment::Center);

        container(
            column![
                row![
                    tab_row,
                    Space::new().width(Length::Fill),
                    text_input("Filter files...", &self.search_query)
                        .on_input(Message::SetSearchQuery)
                        .size(11)
                        .padding(Padding::from([4, 9]))
                        .width(Length::Fixed(190.0)),
                ]
                .align_y(Alignment::Center),
                scrollable(rows_col).height(Length::Fill),
                pager,
            ]
            .spacing(8)
            .height(Length::Fill),
        )
        .width(Length::Fill)
        .height(Length::Fill)
        .padding(12)
        .style(card_style(p))
        .into()
    }

    fn view_integration_panel(&self, p: VeloxPalette) -> Element<'_, Message> {
        let mut cards = Column::new().spacing(10);
        for item in &self.integrations {
            let status_txt = if item.installed {
                "Installed"
            } else if item.detected {
                "Available"
            } else {
                "Not detected"
            };
            let status_col = if item.installed {
                p.green
            } else if item.detected {
                p.cyan
            } else {
                p.text_muted
            };

            let action = if item.installed {
                button(text("Uninstall").size(12))
                    .padding(Padding::from([6, 14]))
                    .style(danger_button(p))
                    .on_press(Message::UninstallIntegration(item.kind))
            } else {
                button(text("Install").size(12))
                    .padding(Padding::from([6, 14]))
                    .style(primary_button(p))
                    .on_press(Message::InstallIntegration(item.kind))
            };

            cards = cards.push(
                container(
                    row![
                        column![
                            row![
                                text(item.kind.label()).size(14).color(p.text),
                                container(text(status_txt).size(10).color(status_col))
                                    .padding(Padding::from([2, 8]))
                                    .style(pill_style(
                                        Color::from_rgba(
                                            status_col.r,
                                            status_col.g,
                                            status_col.b,
                                            0.14
                                        ),
                                        status_col,
                                    )),
                            ]
                            .spacing(8)
                            .align_y(Alignment::Center),
                            text(item.kind.description()).size(12).color(p.text_muted),
                            text(&item.location).size(10).color(p.text_muted),
                        ]
                        .spacing(3),
                        Space::new().width(Length::Fill),
                        action,
                    ]
                    .spacing(10)
                    .align_y(Alignment::Center),
                )
                .width(Length::Fill)
                .padding(14)
                .style(inset_style(p)),
            );
        }

        container(
            column![
                row![
                    text("File-Manager Context Menu Integration")
                        .size(17)
                        .color(p.text),
                    Space::new().width(Length::Fill),
                    button(text("Refresh").size(12))
                        .padding(Padding::from([6, 12]))
                        .style(secondary_button(p))
                        .on_press(Message::RefreshIntegrations),
                    button(text("Back").size(12))
                        .padding(Padding::from([6, 14]))
                        .style(ghost_button(p, false))
                        .on_press(Message::OpenPanel(ActivePanel::None)),
                ]
                .spacing(8)
                .align_y(Alignment::Center),
                text("Install user-level context menus for right-click Copy/Move with Velox (no admin/root required).")
                    .size(12)
                    .color(p.text_muted),
                scrollable(cards).height(Length::Fill),
            ]
            .spacing(12)
            .height(Length::Fill),
        )
        .width(Length::Fill)
        .height(Length::Fill)
        .padding(18)
        .style(card_style(p))
        .into()
    }

    fn view_settings_panel(&self, p: VeloxPalette) -> Element<'_, Message> {
        let d = &self.settings_draft;
        let form = column![
            setting_row(
                p,
                "Small-file worker threads",
                "Parallel workers for directories with thousands of small files (1–64)",
                text_input("8", &d.small_workers)
                    .on_input(Message::SetCfgSmallWorkers)
                    .width(Length::Fixed(100.0))
                    .size(12)
                    .padding(Padding::from([6, 9])),
            ),
            setting_row(
                p,
                "Large-file worker threads",
                "Concurrent streams for large sequential media files (1–16)",
                text_input("2", &d.large_workers)
                    .on_input(Message::SetCfgLargeWorkers)
                    .width(Length::Fixed(100.0))
                    .size(12)
                    .padding(Padding::from([6, 9])),
            ),
            setting_row(
                p,
                "Small-file threshold (KiB)",
                "Files at or below this size use the batched small-file engine",
                text_input("256", &d.threshold_kb)
                    .on_input(Message::SetCfgThresholdKb)
                    .width(Length::Fixed(100.0))
                    .size(12)
                    .padding(Padding::from([6, 9])),
            ),
            setting_row(
                p,
                "Max concurrent jobs",
                "1 = sequential queue; increase to run multiple jobs simultaneously",
                text_input("1", &d.concurrent_jobs)
                    .on_input(Message::SetCfgConcurrentJobs)
                    .width(Length::Fixed(100.0))
                    .size(12)
                    .padding(Padding::from([6, 9])),
            ),
            setting_row(
                p,
                "Auto-power countdown (secs)",
                "Grace period before shutdown/sleep so you can cancel safely",
                text_input("30", &d.countdown_secs)
                    .on_input(Message::SetCfgCountdownSecs)
                    .width(Length::Fixed(100.0))
                    .size(12)
                    .padding(Padding::from([6, 9])),
            ),
            setting_row(
                p,
                "Default conflict policy",
                "Used when starting new transfer jobs",
                pick_list(
                    &ConflictPolicy::ALL[..],
                    Some(d.default_conflict),
                    Message::SetCfgConflict,
                )
                .text_size(12)
                .padding(Padding::from([5, 10])),
            ),
            container(
                column![
                    checkbox(d.use_io_uring)
                        .label("Enable Linux io_uring batched small-file I/O (auto-fallback if restricted)")
                        .on_toggle(Message::SetCfgIoUring)
                        .text_size(12),
                    checkbox(d.use_reflink)
                        .label("Enable instant CoW reflink cloning (FICLONE on Btrfs / XFS / bcachefs)")
                        .on_toggle(Message::SetCfgReflink)
                        .text_size(12),
                    checkbox(d.default_verify)
                        .label("Verify BLAKE3 checksums by default on new transfers")
                        .on_toggle(Message::SetCfgVerifyDefault)
                        .text_size(12),
                    checkbox(d.preserve_meta)
                        .label("Preserve file timestamps and permissions")
                        .on_toggle(Message::SetCfgPreserveMeta)
                        .text_size(12),
                ]
                .spacing(10),
            )
            .width(Length::Fill)
            .padding(14)
            .style(inset_style(p)),
        ]
        .spacing(10);

        container(
            column![
                row![
                    text("Engine Settings").size(17).color(p.text),
                    Space::new().width(Length::Fill),
                    button(text("Save").size(12))
                        .padding(Padding::from([7, 18]))
                        .style(primary_button(p))
                        .on_press(Message::SaveSettings),
                    button(text("Cancel").size(12))
                        .padding(Padding::from([7, 12]))
                        .style(ghost_button(p, false))
                        .on_press(Message::OpenPanel(ActivePanel::None)),
                ]
                .spacing(8)
                .align_y(Alignment::Center),
                scrollable(form).height(Length::Fill),
            ]
            .spacing(12)
            .height(Length::Fill),
        )
        .width(Length::Fill)
        .height(Length::Fill)
        .padding(18)
        .style(card_style(p))
        .into()
    }

    fn view_footer(&self, p: VeloxPalette) -> Element<'_, Message> {
        let active_jobs = self.snapshots.iter().filter(|j| j.status.is_active()).count();
        let queued_jobs = self
            .snapshots
            .iter()
            .filter(|j| j.status == JobStatus::Queued)
            .count();
        let total_speed: f64 = self.snapshots.iter().map(|j| j.current_speed_bps).sum();

        let summary = if active_jobs > 0 {
            format!(
                "{active_jobs} active • {queued_jobs} queued • {}",
                format_speed(total_speed)
            )
        } else {
            format!("{} job(s) in history • Idle", self.snapshots.len())
        };

        let power_check = checkbox(self.power_enabled)
            .label("When all transfers finish:")
            .on_toggle(Message::ToggleAutoPower)
            .size(16)
            .text_size(12);

        let power_pick = pick_list(
            &PowerAction::AUTO_OPTIONS[..],
            Some(self.power_action),
            Message::SetPowerAction,
        )
        .text_size(12)
        .padding(Padding::from([4, 10]));

        container(
            row![
                text(summary).size(11).color(p.text_muted),
                Space::new().width(Length::Fill),
                power_check,
                power_pick,
            ]
            .spacing(10)
            .align_y(Alignment::Center),
        )
        .width(Length::Fill)
        .padding(Padding::from([8, 16]))
        .style(bar_style(p))
        .into()
    }
}

fn stat_tile<'a>(
    p: VeloxPalette,
    label: &'a str,
    value: String,
    val_color: Color,
) -> Element<'a, Message> {
    container(
        column![
            text(label).size(10).color(p.text_muted),
            text(value).size(13).color(val_color),
        ]
        .spacing(2),
    )
    .width(Length::Fill)
    .padding(Padding::from([6, 9]))
    .style(inset_style(p))
    .into()
}

fn setting_row<'a>(
    p: VeloxPalette,
    title: &'a str,
    subtitle: &'a str,
    control: impl Into<Element<'a, Message>>,
) -> Element<'a, Message> {
    container(
        row![
            column![
                text(title).size(13).color(p.text),
                text(subtitle).size(11).color(p.text_muted),
            ]
            .spacing(2),
            Space::new().width(Length::Fill),
            control.into(),
        ]
        .spacing(12)
        .align_y(Alignment::Center),
    )
    .width(Length::Fill)
    .padding(Padding::from([10, 14]))
    .style(inset_style(p))
    .into()
}

fn spawn_dialog<T, F, M>(work: F, map: M) -> Task<Message>
where
    T: Send + 'static,
    F: FnOnce() -> T + Send + 'static,
    M: FnOnce(T) -> Message + Send + 'static,
{
    Task::perform(
        async move {
            let (tx, rx) = oneshot::channel();
            std::thread::spawn(move || {
                let _ = tx.send(work());
            });
            rx.await
        },
        move |res| match res {
            Ok(val) => map(val),
            Err(_) => Message::DismissToast,
        },
    )
}
