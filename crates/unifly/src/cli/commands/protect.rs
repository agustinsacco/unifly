//! `unifly protect`: cameras and other UniFi Protect devices.
//!
//! Talks to Protect directly instead of through `Controller`, so it works
//! while the Network application is down and spends no request on it.

mod clip;

use std::path::{Path, PathBuf};
use std::sync::Arc;

use reqwest::Method;
use serde_json::{Value, json};
use tabled::Tabled;
use unifly_api::{
    MacAddress, ProtectClient, ProtectDevice, ProtectDeviceKind, SnapshotOptions, VideoTrack,
};

use super::cloud::api_error;
use super::util::{self, lookup::Lookup};
use crate::cli::args::{
    ApiMethod, GlobalOpts, ListArgs, ProtectApiArgs, ProtectArgs, ProtectArmCommand,
    ProtectCamerasCommand, ProtectClipQuality, ProtectCommand, ProtectDevicesArgs,
    ProtectDevicesCommand, ProtectPatchArgs, ProtectPtzAction,
};
use crate::cli::error::CliError;
use crate::cli::json_error;
use crate::cli::output;
use crate::config::{ConnectionUsage, resolve};

pub async fn handle(args: ProtectArgs, global: &GlobalOpts) -> Result<(), CliError> {
    let cfg = resolve::load_config()?;
    let config = resolve::resolve_startup(&cfg, global, ConnectionUsage::Command).await?;
    util::require_http_url(config.url.as_str())?;
    if matches!(config.auth, unifly_api::AuthCredentials::Credentials { .. }) {
        return Err(CliError::Unsupported {
            operation: "protect".into(),
            required: "an API key (integration, hybrid, or cloud profile)".into(),
        });
    }
    let client = ProtectClient::from_config(&config).map_err(api_error)?;
    let result = run(&client, args.command, global).await;
    json_error::note_write_sent(client.write_sent());
    result
}

async fn run(
    client: &ProtectClient,
    command: ProtectCommand,
    global: &GlobalOpts,
) -> Result<(), CliError> {
    match command {
        ProtectCommand::Info => print_value(&client.info().await.map_err(api_error)?, global),
        ProtectCommand::Nvr => print_value(&client.nvr().await.map_err(api_error)?, global),
        ProtectCommand::Cameras(args) => cameras(client, args.command, global).await,
        ProtectCommand::Sensors(args) => {
            devices(client, ProtectDeviceKind::Sensor, args, global).await
        }
        ProtectCommand::Lights(args) => {
            devices(client, ProtectDeviceKind::Light, args, global).await
        }
        ProtectCommand::Chimes(args) => {
            devices(client, ProtectDeviceKind::Chime, args, global).await
        }
        ProtectCommand::Sirens(args) => {
            devices(client, ProtectDeviceKind::Siren, args, global).await
        }
        ProtectCommand::Speakers(args) => {
            devices(client, ProtectDeviceKind::Speaker, args, global).await
        }
        ProtectCommand::Relays(args) => {
            devices(client, ProtectDeviceKind::Relay, args, global).await
        }
        ProtectCommand::Viewers(args) => {
            devices(client, ProtectDeviceKind::Viewer, args, global).await
        }
        ProtectCommand::Liveviews(args) => {
            devices(client, ProtectDeviceKind::Liveview, args, global).await
        }
        ProtectCommand::Bridges(args) => {
            devices(client, ProtectDeviceKind::Bridge, args, global).await
        }
        ProtectCommand::Fobs(args) => devices(client, ProtectDeviceKind::Fob, args, global).await,
        ProtectCommand::LinkStations(args) => {
            devices(client, ProtectDeviceKind::LinkStation, args, global).await
        }
        ProtectCommand::AlarmHubs(args) => {
            devices(client, ProtectDeviceKind::AlarmHub, args, global).await
        }
        ProtectCommand::Arm(args) => arm(client, &args.command, global).await,
        ProtectCommand::Api(args) => raw(client, args, global).await,
    }
}

async fn devices(
    client: &ProtectClient,
    kind: ProtectDeviceKind,
    args: ProtectDevicesArgs,
    global: &GlobalOpts,
) -> Result<(), CliError> {
    match args.command {
        ProtectDevicesCommand::List(list) => print_list(client, kind, &list, global).await,
        ProtectDevicesCommand::Get { device } => {
            print_device(&find(client, kind, &device).await?, global)
        }
        ProtectDevicesCommand::Set { device, patch } => {
            update(client, kind, &device, &patch, global).await
        }
    }
}

async fn cameras(
    client: &ProtectClient,
    command: ProtectCamerasCommand,
    global: &GlobalOpts,
) -> Result<(), CliError> {
    let kind = ProtectDeviceKind::Camera;
    match command {
        ProtectCamerasCommand::List(list) => print_list(client, kind, &list, global).await,
        ProtectCamerasCommand::Get { camera } => {
            print_device(&find(client, kind, &camera).await?, global)
        }
        ProtectCamerasCommand::Set { camera, patch } => {
            update(client, kind, &camera, &patch, global).await
        }
        ProtectCamerasCommand::Snapshot {
            camera,
            out,
            high_quality,
            package,
        } => {
            let camera = find(client, kind, &camera).await?;
            if package {
                require_package_camera(&camera)?;
            }
            let options = SnapshotOptions {
                high_quality,
                package_camera: package,
            };
            let image = client
                .snapshot(&camera.id, options)
                .await
                .map_err(api_error)?;
            save_snapshot(&camera, &image, out, global)
        }
        ProtectCamerasCommand::Clip {
            camera,
            span,
            out,
            quality,
            package,
        } => {
            // A mistake in a time should not cost a request.
            let wanted = clip::Wanted::parse(&span, &jiff::ZonedDateTime::now())?;
            let camera = find(client, kind, &camera).await?;
            if package {
                require_package_camera(&camera)?;
            }
            let track = match (package, quality) {
                (true, _) => VideoTrack::Package,
                (false, ProtectClipQuality::High) => VideoTrack::High,
                (false, ProtectClipQuality::Low) => VideoTrack::Low,
            };
            clip::save(client, &camera, wanted, track, out, global).await
        }
        ProtectCamerasCommand::Ptz {
            camera,
            action,
            slot,
        } => {
            let camera = find(client, kind, &camera).await?;
            // Clap requires a slot for the two actions that use one.
            let slot = slot.unwrap_or_default();
            match action {
                ProtectPtzAction::Goto => client.ptz_goto(&camera.id, slot).await,
                ProtectPtzAction::PatrolStart => client.ptz_patrol_start(&camera.id, slot).await,
                ProtectPtzAction::PatrolStop => client.ptz_patrol_stop(&camera.id).await,
            }
            .map_err(api_error)?;
            done(
                &format!("PTZ command sent to {}", camera.display_name()),
                global,
            );
            Ok(())
        }
    }
}

fn require_package_camera(camera: &ProtectDevice) -> Result<(), CliError> {
    if camera.has_package_camera() {
        return Ok(());
    }
    Err(CliError::Validation {
        field: "package".into(),
        reason: format!("'{}' has no package camera", camera.display_name()),
    })
}

async fn arm(
    client: &ProtectClient,
    command: &ProtectArmCommand,
    global: &GlobalOpts,
) -> Result<(), CliError> {
    let armed = match command {
        ProtectArmCommand::List => {
            let profiles = client.list_arm_profiles().await.map_err(api_error)?;
            return print_value(&profiles, global);
        }
        ProtectArmCommand::Enable => true,
        ProtectArmCommand::Disable => false,
    };
    let question = if armed {
        "Arm the Protect alarm?"
    } else {
        "Disarm the Protect alarm?"
    };
    if !util::confirm(question, global.yes)? {
        return Ok(());
    }
    client.set_armed(armed).await.map_err(api_error)?;
    done(
        if armed {
            "Alarm armed"
        } else {
            "Alarm disarmed"
        },
        global,
    );
    Ok(())
}

async fn raw(
    client: &ProtectClient,
    args: ProtectApiArgs,
    global: &GlobalOpts,
) -> Result<(), CliError> {
    let body = args
        .data
        .as_deref()
        .map(util::parse_json_flag)
        .transpose()?;
    let method = match args.method {
        ApiMethod::Get => Method::GET,
        ApiMethod::Post => Method::POST,
        ApiMethod::Put => Method::PUT,
        ApiMethod::Patch => Method::PATCH,
        ApiMethod::Delete => Method::DELETE,
    };
    let reads = method == Method::GET;
    if !reads
        && !util::confirm(
            &format!("Send {method} {} to Protect?", args.path),
            global.yes,
        )?
    {
        return Ok(());
    }
    let answer = client
        .request(method, &args.path, body.as_ref())
        .await
        .map_err(api_error)?;
    if reads {
        print_value(&answer, global)
    } else {
        output::print_after_write(&render_value(&answer, global), global.quiet);
        Ok(())
    }
}

// ── Reads ────────────────────────────────────────────────────────────

#[derive(Tabled)]
struct DeviceRow {
    #[tabled(rename = "ID")]
    id: String,
    #[tabled(rename = "Name")]
    name: String,
    #[tabled(rename = "Model")]
    model: String,
    #[tabled(rename = "State")]
    state: String,
}

async fn print_list(
    client: &ProtectClient,
    kind: ProtectDeviceKind,
    list: &ListArgs,
    global: &GlobalOpts,
) -> Result<(), CliError> {
    let found = client.list(kind).await.map_err(api_error)?;
    let found = util::apply_list_args(found, list, global.quiet);
    let painter = output::Painter::new(global);
    let rendered = output::render_list(
        &global.output,
        &found,
        |device| DeviceRow {
            id: painter.id(&device.id),
            name: painter.name(device.display_name()),
            model: painter.muted(device.model.as_deref().unwrap_or("-")),
            state: painter.state(device.state.as_deref().unwrap_or("-")),
        },
        |device| device.id.clone(),
    );
    output::print_output(&rendered, global.quiet)?;
    Ok(())
}

fn print_device(device: &ProtectDevice, global: &GlobalOpts) -> Result<(), CliError> {
    let rendered = output::render_single(
        &global.output,
        device,
        output::render_json_pretty,
        |found| found.id.clone(),
    );
    output::print_output(&rendered, global.quiet)?;
    Ok(())
}

fn render_value(value: &Value, global: &GlobalOpts) -> String {
    output::render_single(
        &global.output,
        value,
        output::render_json_pretty,
        output::render_json_compact,
    )
}

fn print_value(value: &Value, global: &GlobalOpts) -> Result<(), CliError> {
    output::print_output(&render_value(value, global), global.quiet)?;
    Ok(())
}

impl Lookup for ProtectDevice {
    const KIND: &'static str = "Protect device";
    const LIST: &'static str = "protect --help";

    fn has_id(&self, needle: &str) -> bool {
        self.id.eq_ignore_ascii_case(needle)
    }

    fn has_mac(&self, wanted: &MacAddress) -> bool {
        let own = self.mac.as_deref().and_then(|mac| mac.parse().ok());
        own.as_ref() == Some(wanted)
    }

    fn names(&self) -> Vec<&str> {
        self.name.as_deref().into_iter().collect()
    }

    fn describe(&self) -> String {
        format!("{} (id {})", self.display_name(), self.id)
    }
}

/// Find a device the way every other command does. The kind of device is
/// known only now, so the errors get its name here.
async fn find(
    client: &ProtectClient,
    kind: ProtectDeviceKind,
    wanted: &str,
) -> Result<ProtectDevice, CliError> {
    let all = client.list(kind).await.map_err(api_error)?;
    let all: Vec<_> = all.into_iter().map(Arc::new).collect();
    let this_list = format!("protect {} list", kind.collection());
    match util::lookup::resolve(&all, wanted) {
        Ok(found) => Ok(ProtectDevice::clone(found)),
        Err(CliError::NotFound { identifier, .. }) => Err(CliError::NotFound {
            resource_type: kind.label().into(),
            identifier,
            list_command: this_list,
        }),
        Err(CliError::Ambiguous {
            identifier,
            count,
            candidates,
            ..
        }) => Err(CliError::Ambiguous {
            resource_type: kind.label().into(),
            identifier,
            count,
            candidates,
            list_command: this_list,
        }),
        Err(other) => Err(other),
    }
}

// ── Writes ───────────────────────────────────────────────────────────

async fn update(
    client: &ProtectClient,
    kind: ProtectDeviceKind,
    wanted: &str,
    patch: &ProtectPatchArgs,
    global: &GlobalOpts,
) -> Result<(), CliError> {
    let body = match (&patch.data, &patch.from_file) {
        (Some(data), _) => util::parse_json_flag(data)?,
        (None, Some(file)) => util::read_json_file(file)?,
        (None, None) => Value::Null,
    };
    if body.as_object().is_none_or(serde_json::Map::is_empty) {
        return Err(CliError::Validation {
            field: "data".into(),
            reason: "expected a JSON object with at least one field to change".into(),
        });
    }
    let device = find(client, kind, wanted).await?;
    let updated = client
        .update(kind, &device.id, &body)
        .await
        .map_err(api_error)?;
    output::print_after_write(&render_value(&updated, global), global.quiet);
    Ok(())
}

fn save_snapshot(
    camera: &ProtectDevice,
    image: &[u8],
    out: Option<PathBuf>,
    global: &GlobalOpts,
) -> Result<(), CliError> {
    if out.as_deref() == Some(Path::new("-")) {
        output::write_stdout_bytes(image)?;
        return Ok(());
    }
    let (file, named_by_us) = destination(camera, jiff::Timestamp::now(), "jpg", out);
    write_private(&file, image, named_by_us).map_err(|error| cannot_write(&file, &error))?;
    let saved = json!({
        "camera": camera.display_name(),
        "id": camera.id,
        "file": file,
        "bytes": image.len(),
    });
    let path = file.display().to_string();
    let rendered = output::render_single(
        &global.output,
        &saved,
        |_| format!("Saved {path} ({} bytes)", image.len()),
        |_| path.clone(),
    );
    output::print_output(&rendered, global.quiet)?;
    Ok(())
}

/// The file to write, and whether unifly chose its name.
fn destination(
    camera: &ProtectDevice,
    taken: jiff::Timestamp,
    extension: &str,
    out: Option<PathBuf>,
) -> (PathBuf, bool) {
    match out {
        Some(file) if !file.is_dir() => (file, false),
        directory => {
            let stem = file_stem(camera.display_name());
            let taken = taken.strftime("%Y%m%dT%H%M%SZ");
            let name = format!("{stem}-{taken}.{extension}");
            (directory.unwrap_or_default().join(name), true)
        }
    }
}

fn cannot_write(file: &Path, error: &std::io::Error) -> std::io::Error {
    std::io::Error::new(
        error.kind(),
        format!("cannot write {}: {error}", file.display()),
    )
}

/// Write a file that only the current user can open. A name the user did
/// not choose never replaces a file.
fn write_private(file: &Path, image: &[u8], new_only: bool) -> std::io::Result<()> {
    use std::io::Write as _;

    let mut options = std::fs::File::options();
    options.write(true);
    if new_only {
        options.create_new(true);
    } else {
        options.create(true).truncate(true);
    }
    #[cfg(unix)]
    std::os::unix::fs::OpenOptionsExt::mode(&mut options, 0o600);
    options.open(file)?.write_all(image)
}

/// A camera name as a file name: whatever could be a separator or needs
/// quoting becomes a dash.
fn file_stem(name: &str) -> String {
    let dashed: String = name
        .chars()
        .map(|c| {
            if c.is_alphanumeric() {
                c.to_ascii_lowercase()
            } else {
                '-'
            }
        })
        .collect();
    let stem = dashed
        .split('-')
        .filter(|part| !part.is_empty())
        .collect::<Vec<_>>()
        .join("-");
    if stem.is_empty() {
        "camera".into()
    } else {
        stem
    }
}

fn done(message: &str, global: &GlobalOpts) {
    if !global.quiet {
        eprintln!("✓ {message}");
    }
}

#[cfg(test)]
mod tests {
    use super::file_stem;

    #[test]
    fn camera_names_become_safe_file_names() {
        assert_eq!(file_stem("G4 Doorbell Pro"), "g4-doorbell-pro");
        assert_eq!(file_stem("../../etc/passwd"), "etc-passwd");
        assert_eq!(file_stem("  /  "), "camera");
    }
}
