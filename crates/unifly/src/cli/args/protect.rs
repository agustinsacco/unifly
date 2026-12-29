use std::path::PathBuf;

use clap::{Args, Subcommand, ValueEnum};

use super::{ApiMethod, ListArgs};

#[derive(Debug, Args)]
pub struct ProtectArgs {
    #[command(subcommand)]
    pub command: ProtectCommand,
}

#[derive(Debug, Subcommand)]
pub enum ProtectCommand {
    /// Show the Protect application version
    Info,

    /// Show the recorder and its settings
    Nvr,

    /// Manage cameras, take snapshots, and save recordings
    #[command(visible_alias = "cam")]
    Cameras(ProtectCamerasArgs),

    /// Manage sensors
    Sensors(ProtectDevicesArgs),

    /// Manage floodlights
    Lights(ProtectDevicesArgs),

    /// Manage chimes
    Chimes(ProtectDevicesArgs),

    /// Manage sirens
    Sirens(ProtectDevicesArgs),

    /// Manage speakers
    Speakers(ProtectDevicesArgs),

    /// Manage relays
    Relays(ProtectDevicesArgs),

    /// Manage viewers
    Viewers(ProtectDevicesArgs),

    /// Manage live views
    Liveviews(ProtectDevicesArgs),

    /// Manage bridges
    Bridges(ProtectDevicesArgs),

    /// Manage fobs
    Fobs(ProtectDevicesArgs),

    /// Manage link stations
    LinkStations(ProtectDevicesArgs),

    /// Manage alarm hubs
    AlarmHubs(ProtectDevicesArgs),

    /// List arm profiles, or arm and disarm the alarm
    Arm(ProtectArmArgs),

    /// Send a raw request to the Protect Integration API
    Api(ProtectApiArgs),
}

#[derive(Debug, Args)]
pub struct ProtectDevicesArgs {
    #[command(subcommand)]
    pub command: ProtectDevicesCommand,
}

#[derive(Debug, Subcommand)]
pub enum ProtectDevicesCommand {
    /// List them
    #[command(visible_alias = "ls")]
    List(ListArgs),

    /// Show one
    Get {
        /// ID, MAC address, or name
        device: String,
    },

    /// Change settings
    Set {
        /// ID, MAC address, or name
        device: String,

        #[command(flatten)]
        patch: ProtectPatchArgs,
    },
}

/// The fields to change, as one JSON object.
#[derive(Debug, Args)]
#[group(required = true, multiple = false)]
pub struct ProtectPatchArgs {
    /// JSON object holding only the fields to change
    #[arg(long, short = 'd')]
    pub data: Option<String>,

    /// Read the JSON object from a file
    #[arg(long, short = 'F', value_name = "FILE", conflicts_with = "data")]
    pub from_file: Option<PathBuf>,
}

#[derive(Debug, Args)]
pub struct ProtectCamerasArgs {
    #[command(subcommand)]
    pub command: ProtectCamerasCommand,
}

#[derive(Debug, Subcommand)]
pub enum ProtectCamerasCommand {
    /// List cameras
    #[command(visible_alias = "ls")]
    List(ListArgs),

    /// Show one camera
    Get {
        /// Camera ID, MAC address, or name
        camera: String,
    },

    /// Save a still image from a camera
    #[command(visible_alias = "snap")]
    Snapshot {
        /// Camera ID, MAC address, or name
        camera: String,

        /// File to write, or - for stdout (default: <camera>-<time>.jpg here)
        #[arg(long, value_name = "FILE")]
        out: Option<PathBuf>,

        /// Ask for 1080p or better, on cameras that support it
        #[arg(long)]
        high_quality: bool,

        /// Use the package camera of a doorbell that has one
        #[arg(long)]
        package: bool,
    },

    /// Save recorded video from a camera
    #[command(after_help = CLIP_HELP)]
    Clip {
        /// Camera ID, MAC address, or name
        camera: String,

        #[command(flatten)]
        span: ProtectClipSpan,

        /// File to write, or - for stdout (default: <camera>-<start>.mp4 here)
        #[arg(long, value_name = "FILE")]
        out: Option<PathBuf>,

        /// Full resolution, or a small copy about a tenth of the size
        #[arg(long, value_enum, default_value_t = ProtectClipQuality::High)]
        quality: ProtectClipQuality,

        /// Use the package camera of a doorbell that has one
        #[arg(long, conflicts_with = "quality")]
        package: bool,
    },

    /// Change camera settings
    Set {
        /// Camera ID, MAC address, or name
        camera: String,

        #[command(flatten)]
        patch: ProtectPatchArgs,
    },

    /// Move a PTZ camera
    Ptz {
        /// Camera ID, MAC address, or name
        camera: String,

        /// What to do
        action: ProtectPtzAction,

        /// Preset for goto, patrol for patrol-start
        #[arg(required_if_eq_any([("action", "goto"), ("action", "patrol-start")]))]
        slot: Option<i32>,
    },
}

const CLIP_HELP: &str = "\
Times are in this computer's time zone:
  09:20, 9:20pm, 'yesterday 21:00', '2026-12-28 09:20', '2h ago', now,
  or RFC 3339 such as 2026-12-28T14:20:00Z

Examples:
  unifly protect cameras clip Yard --last-event
  unifly protect cameras clip Yard --duration 10m
  unifly protect cameras clip Yard --start 09:20 --duration 90s
  unifly protect cameras clip Yard --start 'yesterday 21:00' --end 'yesterday 23:30'

A long clip is downloaded in pieces and joined without re-encoding, which needs
ffmpeg. A clip can start a few seconds early, at the nearest full frame.";

/// Which part of the recording to save.
#[derive(Debug, Args)]
pub struct ProtectClipSpan {
    /// When the clip starts; add --end or --duration
    #[arg(long, value_name = "TIME")]
    pub start: Option<String>,

    /// When the clip ends
    #[arg(long, value_name = "TIME", conflicts_with = "duration")]
    pub end: Option<String>,

    /// Length, such as 90s, 10m, or 1h30m; without --start, the latest part
    #[arg(long, value_name = "LENGTH")]
    pub duration: Option<String>,

    /// The latest motion, detection, or doorbell ring
    #[arg(long, conflicts_with_all = ["start", "end", "duration"])]
    pub last_event: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, ValueEnum)]
pub enum ProtectClipQuality {
    High,
    Low,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, ValueEnum)]
pub enum ProtectPtzAction {
    /// Move to a preset
    Goto,
    /// Start a patrol
    PatrolStart,
    /// Stop the running patrol
    PatrolStop,
}

#[derive(Debug, Args)]
pub struct ProtectArmArgs {
    #[command(subcommand)]
    pub command: ProtectArmCommand,
}

#[derive(Debug, Subcommand)]
pub enum ProtectArmCommand {
    /// List arm profiles
    #[command(visible_alias = "ls")]
    List,

    /// Arm with the selected profile
    Enable,

    /// Disarm
    Disable,
}

#[derive(Debug, Args)]
pub struct ProtectApiArgs {
    /// Path below the Protect Integration API, such as v1/cameras
    pub path: String,

    /// HTTP method; anything but GET asks for confirmation
    #[arg(long, short, value_enum, default_value_t = ApiMethod::Get)]
    pub method: ApiMethod,

    /// JSON request body
    #[arg(long, short)]
    pub data: Option<String>,
}
