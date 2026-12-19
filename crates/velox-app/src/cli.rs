use clap::{Parser, Subcommand, ValueEnum};
use std::path::PathBuf;
use velox_core::{ConflictPolicy, PowerAction};

#[derive(Debug, Parser)]
#[command(
    name = "velox",
    version,
    about = "Fast, OS-aware cross-platform GUI file transfer utility powered by Rust"
)]
pub struct Cli {
    #[command(subcommand)]
    pub command: Option<Commands>,

    /// Run transfer in terminal headless mode without launching the GUI
    #[arg(long, global = true)]
    pub headless: bool,

    /// Automatically perform a power action when all transfers complete
    #[arg(long, value_enum, global = true)]
    pub on_complete: Option<OnCompleteArg>,

    /// Disable single-instance IPC handoff and launch a standalone instance
    #[arg(long, global = true)]
    pub no_ipc: bool,
}

#[derive(Debug, Subcommand)]
pub enum Commands {
    /// Copy files or directories with Velox
    Copy {
        /// Source files or directories
        sources: Vec<PathBuf>,

        /// Destination directory
        #[arg(short, long)]
        to: Option<PathBuf>,

        /// Enable or disable BLAKE3 checksum verification after copy
        #[arg(long)]
        verify: Option<bool>,

        /// Conflict policy when destination files already exist
        #[arg(long, value_enum)]
        conflict: Option<ConflictArg>,
    },

    /// Move files or directories with Velox
    Move {
        /// Source files or directories
        sources: Vec<PathBuf>,

        /// Destination directory
        #[arg(short, long)]
        to: Option<PathBuf>,

        /// Enable or disable BLAKE3 checksum verification before removing sources
        #[arg(long)]
        verify: Option<bool>,

        /// Conflict policy when destination files already exist
        #[arg(long, value_enum)]
        conflict: Option<ConflictArg>,
    },

    /// Manage file-manager context-menu integration (Dolphin, Nautilus, Explorer)
    Integration {
        #[arg(value_enum)]
        action: IntegrationAction,
    },
}

#[derive(Debug, Clone, Copy, ValueEnum)]
pub enum IntegrationAction {
    Install,
    Uninstall,
    Status,
}

#[derive(Debug, Clone, Copy, ValueEnum)]
pub enum ConflictArg {
    Ask,
    Overwrite,
    Newer,
    Skip,
    Rename,
}

impl From<ConflictArg> for ConflictPolicy {
    fn from(value: ConflictArg) -> Self {
        match value {
            ConflictArg::Ask => Self::Ask,
            ConflictArg::Overwrite => Self::Overwrite,
            ConflictArg::Newer => Self::OverwriteIfNewer,
            ConflictArg::Skip => Self::Skip,
            ConflictArg::Rename => Self::AutoRename,
        }
    }
}

#[derive(Debug, Clone, Copy, ValueEnum)]
pub enum OnCompleteArg {
    Shutdown,
    Sleep,
    Hibernate,
    Quit,
}

impl From<OnCompleteArg> for PowerAction {
    fn from(value: OnCompleteArg) -> Self {
        match value {
            OnCompleteArg::Shutdown => Self::Shutdown,
            OnCompleteArg::Sleep => Self::Sleep,
            OnCompleteArg::Hibernate => Self::Hibernate,
            OnCompleteArg::Quit => Self::QuitApp,
        }
    }
}
