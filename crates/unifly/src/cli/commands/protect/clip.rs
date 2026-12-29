//! `unifly protect cameras clip`: save recorded video.
//!
//! The cloud connector drops an answer of more than about 7 MB, some 20
//! seconds in full quality. A longer clip is read in pieces sized to what the
//! camera produces, then joined.

mod join;
mod span;

use std::io::IsTerminal as _;
use std::path::{Path, PathBuf};

use futures::future::try_join_all;
use jiff::{SignedDuration, Timestamp};
use serde_json::json;
use tempfile::{TempDir, TempPath};
use unifly_api::{Error, ProtectClient, ProtectDevice, VideoTrack};

use super::{api_error, cannot_write, destination, write_private};
use crate::cli::args::GlobalOpts;
use crate::cli::error::CliError;
use crate::cli::output;

use span::Span;
pub(super) use span::Wanted;

/// The size to aim for. It leaves room for a busier scene.
const PIECE_BYTES: f64 = 5_000_000.0;
/// An answer this small says that the busy scene is over.
const QUIET_BYTES: usize = 2_000_000;
/// More at once does not arrive sooner, and makes the connector give up.
const AT_ONCE: usize = 3;
const SHORTEST: SignedDuration = SignedDuration::from_secs(2);
const LONGEST: SignedDuration = SignedDuration::from_hours(1);
/// Recorded time that is worth trying to get in one answer.
const PROMISING: f64 = 20.0;

pub(super) async fn save(
    client: &ProtectClient,
    camera: &ProtectDevice,
    wanted: Wanted,
    track: VideoTrack,
    out: Option<PathBuf>,
    global: &GlobalOpts,
) -> Result<(), CliError> {
    // Leaving through here instead of dying removes the unfinished download,
    // which shows people and places.
    tokio::select! {
        saved = Box::pin(save_all(client, camera, wanted, track, out, global)) => saved,
        () = stopped() => {
            Err(std::io::Error::new(std::io::ErrorKind::Interrupted, "stopped; nothing was saved").into())
        }
    }
}

/// Until someone wants this process to end.
async fn stopped() {
    #[cfg(unix)]
    {
        use tokio::signal::unix::{SignalKind, signal};

        let ended = [SignalKind::terminate(), SignalKind::hangup()].map(|kind| async move {
            match signal(kind) {
                Ok(mut signals) => drop(signals.recv().await),
                Err(_) => std::future::pending().await,
            }
        });
        let [terminated, hung_up] = ended;
        tokio::select! {
            () = terminated => {}
            () = hung_up => {}
            _ = tokio::signal::ctrl_c() => {}
        }
    }
    #[cfg(not(unix))]
    let _ = tokio::signal::ctrl_c().await;
}

async fn save_all(
    client: &ProtectClient,
    camera: &ProtectDevice,
    wanted: Wanted,
    track: VideoTrack,
    out: Option<PathBuf>,
    global: &GlobalOpts,
) -> Result<(), CliError> {
    let (span, event) = match wanted {
        Wanted::Span(span) => (span, None),
        Wanted::LastEvent => {
            let event = client.last_event(&camera.id).await.map_err(api_error)?;
            let event = event.ok_or_else(|| CliError::NotFoundUnlisted {
                resource_type: "event".into(),
                identifier: camera.display_name().into(),
            })?;
            (Span::of_event(&event), Some(event.kind))
        }
    };
    let first = first_piece(span.length(), track);
    if first < span.length() {
        join::require_ffmpeg().await?;
    }

    let to_stdout = out.as_deref() == Some(Path::new("-"));
    let (file, named_by_us) = destination(camera, span.start, "mp4", out);
    let work = if to_stdout {
        work_dir(&std::env::temp_dir())?
    } else {
        check_target(&file, named_by_us)?;
        work_dir(file.parent().unwrap_or(Path::new("")))?
    };

    let pieces = download(client, camera, span, first, track, work.path(), global).await?;
    let (video, seconds) = match pieces.as_slice() {
        [] => {
            return Err(CliError::NotFoundUnlisted {
                resource_type: "recording".into(),
                identifier: format!("{}, {span}", camera.display_name()),
            });
        }
        [only] => (only.file.clone(), only.seconds),
        several => join::join(work.path(), several).await?,
    };

    let asked = span.length().as_secs_f64();
    if !global.quiet && seconds + 2.0 < asked {
        eprintln!("The camera recorded {seconds:.0} of the {asked:.0} seconds asked for.");
    }
    if to_stdout {
        let mut video = std::fs::File::open(video)?;
        // Elsewhere, so that a reader that stalls does not keep Ctrl-C out.
        let sent = tokio::task::spawn_blocking(move || output::copy_to_stdout(&mut video));
        return Ok(sent.await.map_err(std::io::Error::other)??);
    }
    let bytes = std::fs::metadata(&video)?.len();
    let finished = TempPath::try_from_path(video)?;
    // A name the user did not choose never replaces a file.
    let moved = if named_by_us {
        finished.persist_noclobber(&file)
    } else {
        finished.persist(&file)
    };
    moved.map_err(|error| cannot_write(&file, &error.error))?;

    let path = file.display().to_string();
    let saved = json!({
        "camera": camera.display_name(),
        "id": camera.id,
        "file": file,
        "bytes": bytes,
        "start": span.start,
        "end": span.end,
        "seconds": (seconds * 10.0).round() / 10.0,
        "event": event,
    });
    let rendered = output::render_single(
        &global.output,
        &saved,
        |_| format!("Saved {path} ({seconds:.0} seconds, {bytes} bytes)\n{span}"),
        |_| path.clone(),
    );
    output::print_output(&rendered, global.quiet)?;
    Ok(())
}

/// Find out before a long download that its file cannot be written.
fn check_target(file: &Path, named_by_us: bool) -> Result<(), CliError> {
    let problem = if named_by_us && file.exists() {
        std::io::ErrorKind::AlreadyExists.into()
    } else if file.exists() && !file.is_file() {
        std::io::Error::other("not a regular file")
    } else {
        return Ok(());
    };
    Err(cannot_write(file, &problem).into())
}

/// A private directory for the pieces, on the disk the clip goes to.
fn work_dir(parent: &Path) -> Result<TempDir, CliError> {
    let parent = if parent.as_os_str().is_empty() {
        Path::new(".")
    } else {
        parent
    };
    let mut builder = tempfile::Builder::new();
    builder.prefix(".unifly-clip-");
    #[cfg(unix)]
    builder.permissions(std::os::unix::fs::PermissionsExt::from_mode(0o700));
    builder
        .tempdir_in(parent)
        .map_err(|error| cannot_write(parent, &error).into())
}

// ── Download ─────────────────────────────────────────────────────────

/// One downloaded part of the clip.
#[derive(Debug)]
struct Piece {
    file: PathBuf,
    seconds: f64,
}

impl Piece {
    /// The name is the place in the clip, which no other piece shares.
    fn write(
        video: &[u8],
        part: Span,
        clip_start: Timestamp,
        work: &Path,
    ) -> Result<Self, CliError> {
        let place = part.start.duration_since(clip_start).as_millis();
        let file = work.join(format!("{place:09}.mp4"));
        write_private(&file, video, true).map_err(|error| cannot_write(&file, &error))?;
        let seconds = mp4_seconds(video).unwrap_or(part.length().as_secs_f64());
        Ok(Self { file, seconds })
    }
}

/// The whole clip when it likely fits in one answer, else a careful start.
fn first_piece(length: SignedDuration, track: VideoTrack) -> SignedDuration {
    let (fits, start) = match track {
        VideoTrack::Low => (180, 60),
        VideoTrack::High | VideoTrack::Package => (10, 5),
    };
    if length <= SignedDuration::from_secs(fits) {
        length
    } else {
        SignedDuration::from_secs(start)
    }
}

async fn download(
    client: &ProtectClient,
    camera: &ProtectDevice,
    span: Span,
    first: SignedDuration,
    track: VideoTrack,
    work: &Path,
    global: &GlobalOpts,
) -> Result<Vec<Piece>, CliError> {
    let progress = !global.quiet && first < span.length() && std::io::stderr().is_terminal();
    let mut pieces = Vec::new();
    let mut length = first;
    let mut next = span.start;
    while next < span.end {
        let mut batch = Vec::with_capacity(AT_ONCE);
        while batch.len() < AT_ONCE && next < span.end {
            let mut end = next.checked_add(length).unwrap_or(span.end);
            // No crumb at the end.
            if span.end.duration_since(end) < SHORTEST {
                end = span.end;
            }
            batch.push(Span { start: next, end });
            next = end;
        }
        let reads = batch
            .into_iter()
            .map(|part| read(client, camera, part, track, span.start, work));
        let mut sizes = Vec::new();
        for (length, bytes, piece) in try_join_all(reads).await?.into_iter().flatten() {
            sizes.push((length, bytes));
            pieces.extend(piece);
        }
        length = next_length(length, &sizes);
        if progress {
            let done = next.duration_since(span.start).as_secs_f64();
            let percent = 100.0 * done / span.length().as_secs_f64();
            eprint!("\rDownloading: {percent:.0}%");
        }
    }
    if progress {
        eprintln!();
    }
    Ok(pieces)
}

/// Read one part, in smaller ones when the console cannot deliver it at once.
/// Returns the length and size of each. A part can hold an hour of video, so
/// each piece goes to disk as it arrives.
async fn read(
    client: &ProtectClient,
    camera: &ProtectDevice,
    part: Span,
    track: VideoTrack,
    clip_start: Timestamp,
    work: &Path,
) -> Result<Vec<(SignedDuration, usize, Option<Piece>)>, CliError> {
    let mut todo = vec![part];
    let mut done = Vec::new();
    let mut retried = false;
    // What failed in a busy scene fails again a moment later, and each time
    // costs 25 seconds.
    let mut limit = LONGEST;
    while let Some(part) = todo.pop() {
        if part.length() > limit {
            todo.extend(part.split(2).into_iter().rev());
            continue;
        }
        let get = |track| client.recorded_video(&camera.id, part.start, part.end, track);
        let long = part.length() > SignedDuration::from_mins(1);
        // A long part follows a gap, and may hold anything. The small copy
        // tells in a second or two; a refusal takes 25. A second attempt asks
        // for the real thing, in case only the small copy is missing.
        let probe = long && track == VideoTrack::High && !retried;
        let mut answer = if probe {
            get(VideoTrack::Low).await
        } else {
            get(track).await
        };
        let mut too_much = answer.as_ref().is_err_and(is_too_much);
        if probe && let Ok(Some(small)) = &answer {
            too_much = mp4_seconds(small).is_none_or(|seconds| seconds > PROMISING);
            if !too_much {
                answer = get(track).await;
                too_much = answer.as_ref().is_err_and(is_too_much);
            }
        }
        match answer {
            _ if too_much && part.length() > SHORTEST => {
                if !long {
                    limit = part.length() / 2 + SignedDuration::from_millis(1);
                }
                retried = false;
                todo.extend(part.split(if long { 4 } else { 2 }).into_iter().rev());
            }
            // One hiccup must not cost a long download, or leave a hole.
            Ok(None) | Err(Error::Transport(_) | Error::Integration { status: 500.., .. })
                if !retried =>
            {
                retried = true;
                tokio::time::sleep(std::time::Duration::from_secs(1)).await;
                todo.push(part);
            }
            Ok(video) => {
                retried = false;
                if video.as_ref().is_none_or(|video| video.len() < QUIET_BYTES) {
                    limit = LONGEST;
                }
                let bytes = video.as_ref().map_or(0, Vec::len);
                let piece = video
                    .map(|video| Piece::write(&video, part, clip_start, work))
                    .transpose()?;
                done.push((part.length(), bytes, piece));
            }
            // The connector reports an answer that is too large as a console
            // that is offline. One that still answers is not.
            Err(_) if too_much && track != VideoTrack::Low && client.info().await.is_ok() => {
                return Err(CliError::Validation {
                    field: "quality".into(),
                    reason: format!(
                        "the console could not deliver {part} in full quality; \
                         use --quality low, or connect to it directly"
                    ),
                });
            }
            Err(error) => return Err(api_error(error)),
        }
    }
    Ok(done)
}

/// Whether a smaller request may succeed.
fn is_too_much(error: &Error) -> bool {
    matches!(
        error,
        Error::ConsoleOffline { .. }
            | Error::Timeout { .. }
            | Error::Integration {
                status: 408 | 413 | 504,
                ..
            }
    )
}

/// How long the next pieces can be, from the sizes of the last ones. A quiet
/// stretch says little about the next one, so growth is gradual. Where nothing
/// was recorded, the next recording can be hours away.
fn next_length(current: SignedDuration, sizes: &[(SignedDuration, usize)]) -> SignedDuration {
    let empty = sizes.iter().all(|(_, bytes)| *bytes == 0);
    let most = current.as_secs_f64() * if empty { 16.0 } else { 4.0 };
    #[allow(clippy::cast_precision_loss, clippy::as_conversions)]
    let fitting = sizes
        .iter()
        .filter(|(_, bytes)| *bytes > 0)
        .map(|(length, bytes)| length.as_secs_f64() * PIECE_BYTES / *bytes as f64)
        .fold(most, f64::min);
    SignedDuration::from_secs_f64(fitting.min(LONGEST.as_secs_f64())).max(SHORTEST)
}

/// The length an MP4 file states in its `moov/mvhd` box.
fn mp4_seconds(video: &[u8]) -> Option<f64> {
    let header = mp4_box(mp4_box(video, *b"moov")?, *b"mvhd")?;
    let number = |at: usize, size: usize| {
        let digits = header.get(at..at + size)?;
        Some(digits.iter().fold(0_u64, |all, d| all << 8 | u64::from(*d)))
    };
    let (scale, length) = if header.first() == Some(&1) {
        (number(20, 4)?, number(24, 8)?)
    } else {
        (number(12, 4)?, number(16, 4)?)
    };
    #[allow(clippy::cast_precision_loss, clippy::as_conversions)]
    (scale > 0).then_some(length as f64 / scale as f64)
}

/// The content of the first box called `name`.
fn mp4_box(mut data: &[u8], name: [u8; 4]) -> Option<&[u8]> {
    loop {
        let short = u32::from_be_bytes(data.get(..4)?.try_into().ok()?);
        let (header, size) = match short {
            0 => (8, data.len()),
            1 => {
                let long = u64::from_be_bytes(data.get(8..16)?.try_into().ok()?);
                (16, usize::try_from(long).ok()?)
            }
            _ => (8, usize::try_from(short).ok()?),
        };
        if data.get(4..8)? == name {
            return data.get(header..size);
        }
        data = data.get(size.max(8)..)?;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn pieces_follow_the_size_of_the_last_ones() {
        let secs = SignedDuration::from_secs;
        assert_eq!(next_length(secs(10), &[(secs(10), 2_500_000)]), secs(20));
        assert_eq!(next_length(secs(20), &[(secs(20), 10_000_000)]), secs(10));
        // The largest one counts, and a gap is no reason to jump ahead.
        let mixed = [(secs(10), 0), (secs(10), 5_000_000)];
        assert_eq!(next_length(secs(10), &mixed), secs(10));
        assert_eq!(next_length(secs(10), &[(secs(10), 0)]), secs(160));
        assert_eq!(next_length(secs(10), &[(secs(10), 1)]), secs(40));
        assert_eq!(next_length(LONGEST, &[]), LONGEST);
        assert_eq!(next_length(secs(2), &[(secs(2), 90_000_000)]), SHORTEST);
    }

    #[test]
    fn the_length_is_read_from_the_file() {
        let mut video = b"\0\0\0\x08ftyp\0\0\0\x24moov\0\0\0\x1cmvhd".to_vec();
        video.extend([0; 12]);
        video.extend([0, 0, 3, 232, 0, 0, 48, 212]);
        assert_eq!(mp4_seconds(&video), Some(12.5));
        for end in 0..video.len() {
            assert_eq!(mp4_seconds(&video[..end]), None);
        }
        assert_eq!(mp4_seconds(&[0; 64]), None);
    }
}
