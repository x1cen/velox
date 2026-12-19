mod cli;
mod ipc;
mod sparkline;
mod theme;
mod ui;

use clap::Parser;
use cli::{Cli, Commands, IntegrationAction};
use ipc::IpcCommand;
use std::io::{self, Write};
use std::path::PathBuf;
use std::process::ExitCode;
use std::thread;
use std::time::Duration;
use tracing_subscriber::EnvFilter;
use ui::LaunchOptions;
use velox_core::{
    ConflictPolicy, EngineConfig, FileManagerKind, JobSpec, JobStatus, Operation, PowerAction,
    QueueManager, detect_integrations, format_bytes, format_speed, install_integration,
    uninstall_integration,
};

const ICON_SVG: &[u8] = include_bytes!("../../../assets/velox-icon.svg");
const ICON_256_PNG: &[u8] = include_bytes!("../../../assets/velox-icon-256.png");

fn main() -> ExitCode {
    tracing_subscriber::fmt()
        .with_env_filter(
            EnvFilter::try_from_default_env().unwrap_or_else(|_| EnvFilter::new("warn")),
        )
        .init();

    let cli = Cli::parse();

    if let Some(Commands::Integration { action }) = &cli.command {
        return handle_integration(*action);
    }

    let (op, sources, destination, verify, conflict) = match cli.command {
        Some(Commands::Copy {
            sources,
            to,
            verify,
            conflict,
        }) => (
            Some(Operation::Copy),
            sources,
            to,
            verify,
            conflict.map(ConflictPolicy::from),
        ),
        Some(Commands::Move {
            sources,
            to,
            verify,
            conflict,
        }) => (
            Some(Operation::Move),
            sources,
            to,
            verify,
            conflict.map(ConflictPolicy::from),
        ),
        _ => (None, Vec::new(), None, None, None),
    };

    let power_action = cli.on_complete.map(PowerAction::from);

    if cli.headless {
        let Some(operation) = op else {
            eprintln!("error: --headless requires a 'copy' or 'move' subcommand");
            return ExitCode::from(2);
        };
        let Some(dest) = destination else {
            eprintln!("error: --headless requires --to <DESTINATION>");
            return ExitCode::from(2);
        };
        if sources.is_empty() {
            eprintln!("error: provide at least one source path");
            return ExitCode::from(2);
        }
        return run_headless(operation, sources, dest, verify, conflict, power_action);
    }

    // Attempt single-instance handoff if an existing GUI window is running.
    if !cli.no_ipc {
        if let Some(operation) = op
            && !sources.is_empty()
        {
            let cmd = IpcCommand::Enqueue {
                operation,
                sources: sources.clone(),
                destination: destination.clone(),
                verify,
                conflict,
            };
            if ipc::try_send_command(&cmd) {
                return ExitCode::SUCCESS;
            }
        } else if ipc::try_send_command(&IpcCommand::Focus) {
            return ExitCode::SUCCESS;
        }
    }

    let ipc_server = if cli.no_ipc {
        None
    } else {
        ipc::start_server()
    };

    let opts = LaunchOptions {
        initial_operation: op,
        initial_sources: sources,
        initial_destination: destination,
        initial_verify: verify,
        initial_conflict: conflict,
        initial_power: power_action,
        ipc_server,
    };

    match ui::run_gui(opts) {
        Ok(()) => ExitCode::SUCCESS,
        Err(err) => {
            eprintln!("velox GUI error: {err}");
            ExitCode::FAILURE
        }
    }
}

fn handle_integration(action: IntegrationAction) -> ExitCode {
    let exe = std::env::current_exe().unwrap_or_else(|_| PathBuf::from("velox"));
    match action {
        IntegrationAction::Status => {
            for item in detect_integrations() {
                println!(
                    "- {:<28} detected={:<5} installed={:<5} ({})",
                    item.kind.label(),
                    item.detected,
                    item.installed,
                    item.location
                );
            }
            ExitCode::SUCCESS
        }
        IntegrationAction::Install => {
            let kinds = default_install_kinds();
            for kind in kinds {
                match install_integration(kind, &exe, Some(ICON_SVG), Some(ICON_256_PNG)) {
                    Ok(msg) => println!("[ok] {msg}"),
                    Err(e) => {
                        eprintln!("[err] {}: {e}", kind.label());
                        return ExitCode::FAILURE;
                    }
                }
            }
            ExitCode::SUCCESS
        }
        IntegrationAction::Uninstall => {
            let kinds = default_install_kinds();
            for kind in kinds {
                match uninstall_integration(kind) {
                    Ok(msg) => println!("[ok] {msg}"),
                    Err(e) => eprintln!("[warn] {}: {e}", kind.label()),
                }
            }
            ExitCode::SUCCESS
        }
    }
}

fn default_install_kinds() -> Vec<FileManagerKind> {
    #[cfg(target_os = "windows")]
    {
        vec![FileManagerKind::WindowsExplorer]
    }
    #[cfg(not(target_os = "windows"))]
    {
        vec![
            FileManagerKind::XdgDesktopEntry,
            FileManagerKind::KdeDolphin,
            FileManagerKind::GnomeNautilus,
        ]
    }
}

fn run_headless(
    operation: Operation,
    sources: Vec<PathBuf>,
    destination: PathBuf,
    verify: Option<bool>,
    conflict: Option<ConflictPolicy>,
    power_action: Option<PowerAction>,
) -> ExitCode {
    let cfg = EngineConfig::load();
    let mgr = QueueManager::new(cfg.clone());
    let caps = mgr.capabilities();
    let verify_b3 = verify.unwrap_or(cfg.default_verify_blake3);
    let policy = conflict.unwrap_or(ConflictPolicy::Overwrite);

    println!(
        "Velox {} [{}] | verify_blake3={verify_b3} | conflict={policy}",
        operation.label(),
        caps.summary_badge()
    );

    let id = mgr.enqueue(JobSpec {
        operation,
        sources,
        destination,
        verify_blake3: verify_b3,
        conflict_policy: policy,
    });

    loop {
        if let Some(snap) = mgr.snapshot(id) {
            let pct = (snap.progress_ratio() * 100.0).round() as u32;
            print!(
                "\r[{pct:>3}%] {} | {} / {} | {}/{} files | {}          ",
                snap.status.label(),
                format_bytes(snap.bytes_copied),
                format_bytes(snap.total_bytes),
                snap.files_done + snap.files_failed + snap.files_skipped,
                snap.total_files,
                format_speed(snap.current_speed_bps),
            );
            let _ = io::stdout().flush();

            if snap.status.is_finished() {
                println!();
                if let Some(err) = &snap.error {
                    eprintln!("Error: {err}");
                }
                println!(
                    "Result: {} ({} done, {} verified, {} skipped, {} failed)",
                    snap.status.label(),
                    snap.files_done,
                    snap.files_verified,
                    snap.files_skipped,
                    snap.files_failed
                );
                if snap.status == JobStatus::Completed
                    && let Some(action) = power_action
                    && !matches!(action, PowerAction::None | PowerAction::QuitApp)
                {
                    let mut pc = velox_core::AutoPowerController::system(5);
                    pc.arm(action);
                    if let Err(e) = pc.execute_now() {
                        eprintln!("Auto-power action failed: {e}");
                    }
                }
                return if snap.status == JobStatus::Completed {
                    ExitCode::SUCCESS
                } else {
                    ExitCode::FAILURE
                };
            }
        }
        thread::sleep(Duration::from_millis(80));
    }
}
