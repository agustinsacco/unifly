//! Join downloaded pieces with ffmpeg, without re-encoding.
//!
//! Each piece starts at the last full frame before the moment asked for, so it
//! repeats the end of the piece before it, byte for byte. Finding that frame in
//! the earlier piece gives the exact place to cut.

use std::collections::BTreeMap;
use std::fmt::Write as _;
use std::path::{Path, PathBuf};
use std::process::Stdio;

use tokio::process::Command;

use super::{Piece, write_private};
use crate::cli::error::CliError;

const VIDEO: usize = 0;
const AUDIO: usize = 1;

pub(super) async fn require_ffmpeg() -> Result<(), CliError> {
    match ffmpeg(Path::new("."), &["-version"]).await {
        Err(CliError::Io(error)) if error.kind() == std::io::ErrorKind::NotFound => {
            Err(CliError::Validation {
                field: "duration".into(),
                reason: "a clip this long arrives in pieces, and joining them needs ffmpeg, \
                         which is not installed. Install it, or ask for a shorter clip or \
                         --quality low"
                    .into(),
            })
        }
        other => other.map(drop),
    }
}

/// Join `pieces`, which are files in `work`. Returns the file and its length.
pub(super) async fn join(work: &Path, pieces: &[Piece]) -> Result<(PathBuf, f64), CliError> {
    require_ffmpeg().await?;
    let mut list = String::from("ffconcat version 1.0\n");
    let mut seconds = 0.0;
    let mut earlier: Option<(&Piece, Index)> = None;
    for piece in pieces {
        let index = Index::read(work, &piece.file).await?;
        if let Some((before, packets)) = earlier.replace((piece, index)) {
            let (_, now) = earlier.as_ref().expect("just set");
            if packets.format != now.format {
                return Err(CliError::Validation {
                    field: "time".into(),
                    reason: "the camera's video settings changed during this time; save the \
                             parts before and after as separate clips"
                        .into(),
                });
            }
            seconds += add(&mut list, before, packets.cut_before(now));
        }
    }
    if let Some((last, _)) = earlier {
        seconds += add(&mut list, last, None);
    }
    write_private(&work.join("list.txt"), list.as_bytes(), true)?;
    // Made here so that it is private from the start.
    let joined = work.join("joined.mp4");
    write_private(&joined, b"", true)?;
    let args = "-f concat -i list.txt -map 0:v:0 -map 0:a:0? -c copy -movflags +faststart \
                -y joined.mp4";
    ffmpeg(work, &args.split_whitespace().collect::<Vec<_>>()).await?;
    Ok((joined, seconds))
}

/// Add one piece to the list, up to `cut`, and return its length.
fn add(list: &mut String, piece: &Piece, cut: Option<Cut>) -> f64 {
    let name = piece.file.file_name().unwrap_or_default().display();
    match cut {
        // The next piece starts at the same frame and holds all of this one.
        Some(cut) if cut.length <= 0.0 => 0.0,
        Some(Cut { length, last }) => {
            let _ = writeln!(
                list,
                "file {name}\nduration {length:.6}\noutpoint {last:.6}"
            );
            length
        }
        None => {
            let _ = writeln!(list, "file {name}");
            piece.seconds
        }
    }
}

/// Where a piece gives way to the next one, in seconds from its start.
#[derive(Debug, Clone, Copy, PartialEq)]
struct Cut {
    /// Where the first frame of the next piece belongs.
    length: f64,
    /// Packets from here on are left out. Sound does not split at the same
    /// moment as the picture, so this can be slightly before `length`.
    last: f64,
}

/// ffmpeg compares in whole microseconds, so a cut exactly at a packet can
/// keep it. Cutting this many seconds earlier cannot, and loses no frame.
const MARGIN: f64 = 0.001;

/// The packets of one piece: when each starts, and its checksum.
#[derive(Debug, Default)]
struct Index {
    /// What has to match for two pieces to fit in one file.
    format: Vec<String>,
    tracks: [Vec<(f64, String)>; 2],
}

impl Index {
    async fn read(work: &Path, file: &Path) -> Result<Self, CliError> {
        let name = file.file_name().unwrap_or_default().to_string_lossy();
        let args = format!("-i {name} -map 0:v:0 -map 0:a:0? -c copy -f framemd5 -");
        let text = ffmpeg(work, &args.split_whitespace().collect::<Vec<_>>()).await?;
        Ok(Self::parse(&text))
    }

    /// Lines are `stream, dts, pts, duration, size, hash`, in units that a
    /// `#tb` line gives for each stream.
    fn parse(text: &str) -> Self {
        let mut index = Self::default();
        let mut units = BTreeMap::new();
        for line in text.lines() {
            if let Some(unit) = line.strip_prefix("#tb ") {
                let parsed = unit.split_once(": ").and_then(|(stream, unit)| {
                    let (top, bottom) = unit.split_once('/')?;
                    let unit = top.parse::<f64>().ok()? / bottom.parse::<f64>().ok()?;
                    Some((stream.parse::<usize>().ok()?, unit))
                });
                units.extend(parsed);
            } else if line.starts_with("#codec_id") || line.starts_with("#dimensions") {
                index.format.push(line.to_owned());
            } else if !line.starts_with('#') {
                let fields: Vec<_> = line.split(',').map(str::trim).collect();
                if let [stream, dts, _, _, _, hash] = fields[..]
                    && let (Ok(stream), Ok(dts)) = (stream.parse::<usize>(), dts.parse::<f64>())
                    && let (Some(track), Some(unit)) =
                        (index.tracks.get_mut(stream), units.get(&stream))
                {
                    track.push((dts * unit, hash.to_owned()));
                }
            }
        }
        index
    }

    /// Where `next` starts in this piece. None when it does not, because the
    /// camera recorded nothing in between.
    fn cut_before(&self, next: &Self) -> Option<Cut> {
        // A still scene can repeat a frame exactly. From the right one on, the
        // two pieces agree to the end of the shorter. Of several such places
        // the last is taken: at worst that repeats a picture, and an earlier
        // one could lose some.
        let start = |track: usize| {
            let (mine, theirs) = (&self.tracks[track], &next.tracks[track]);
            let first = &theirs.first()?.1;
            let same = |at: usize| {
                mine[at..]
                    .iter()
                    .zip(theirs)
                    .all(|((_, one), (_, other))| one == other)
            };
            let places = || (0..mine.len()).rev().filter(|at| mine[*at].1 == *first);
            places().find(|at| same(*at)).or_else(|| places().next())
        };
        let frame = start(VIDEO)?;
        let (length, _) = self.tracks[VIDEO][frame];
        // Cut at the sound when that keeps every frame. Otherwise one packet
        // of sound, a few hundredths of a second, is heard twice.
        let last = start(AUDIO)
            .map(|packet| self.tracks[AUDIO][packet].0)
            .filter(|sound| frame > 0 && *sound - MARGIN > self.tracks[VIDEO][frame - 1].0)
            .map_or(length, |sound| sound.min(length));
        Some(Cut {
            length,
            last: last - MARGIN,
        })
    }
}

/// Run ffmpeg in `work` and return what it prints.
async fn ffmpeg(work: &Path, args: &[&str]) -> Result<String, CliError> {
    let output = Command::new("ffmpeg")
        .args(["-hide_banner", "-nostdin", "-loglevel", "error"])
        .args(args)
        .current_dir(work)
        .stdin(Stdio::null())
        .kill_on_drop(true)
        .output()
        .await?;
    if output.status.success() {
        return Ok(String::from_utf8_lossy(&output.stdout).into_owned());
    }
    let said = String::from_utf8_lossy(&output.stderr);
    let said: String = said.trim().chars().take(500).collect();
    Err(std::io::Error::other(format!("ffmpeg could not join the clip: {said}")).into())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn index(video: &[(u32, &str)], audio: &[(u32, &str)]) -> Index {
        let mut text = String::from("#tb 0: 1/10\n#codec_id 0: h264\n#tb 1: 1/100\n");
        for (stream, packets) in [(0, video), (1, audio)] {
            for (at, hash) in packets {
                let _ = writeln!(text, "{stream}, {at:>9}, {at:>9}, 1, 9, {hash}");
            }
        }
        Index::parse(&text)
    }

    fn close(cut: Option<Cut>, length: f64, last: f64) -> bool {
        cut.is_some_and(|cut| (cut.length - length).abs() < 1e-9 && (cut.last - last).abs() < 1e-9)
    }

    #[test]
    fn a_piece_ends_where_the_next_one_starts() {
        let earlier = index(
            &[(0, "a"), (1, "b"), (2, "c"), (3, "d")],
            &[(0, "s"), (8, "t"), (16, "u"), (24, "v")],
        );
        assert_eq!(earlier.format, ["#codec_id 0: h264"]);
        // Sound at 0.16 comes after the last frame kept, at 0.1.
        let next = index(&[(0, "c"), (1, "d")], &[(0, "u")]);
        assert!(close(earlier.cut_before(&next), 0.2, 0.159));
        // Sound at 0.08 does not: cutting there would lose a frame.
        let next = index(&[(0, "c")], &[(0, "t")]);
        assert!(close(earlier.cut_before(&next), 0.2, 0.199));
        let silent = index(&[(0, "c")], &[]);
        assert!(close(earlier.cut_before(&silent), 0.2, 0.199));
        let same_start = index(&[(0, "a")], &[(0, "s")]);
        assert!(close(earlier.cut_before(&same_start), 0.0, -MARGIN));
        // A frame that looks the same is not yet the same moment.
        let still = index(&[(0, "a"), (1, "p"), (2, "a"), (3, "q")], &[]);
        let next = index(&[(0, "a"), (1, "q"), (2, "a")], &[]);
        assert!(close(still.cut_before(&next), 0.2, 0.199));
        let after_a_gap = index(&[(0, "x")], &[(0, "y")]);
        assert_eq!(earlier.cut_before(&after_a_gap), None);
    }

    /// The real thing, where ffmpeg is installed.
    #[tokio::test]
    async fn overlapping_pieces_become_the_original_again() {
        if require_ffmpeg().await.is_err() {
            return;
        }
        let work = tempfile::tempdir().expect("dir");
        let dir = work.path();
        let run = async |args: &str| {
            let args: Vec<_> = args.split_whitespace().collect();
            ffmpeg(dir, &args).await.expect("ffmpeg")
        };
        // mpeg4 is built into every ffmpeg. A full frame every second.
        run("-f lavfi -i testsrc=size=64x48:rate=10:duration=9 -c:v mpeg4 -g 10 -bf 0 all.mp4")
            .await;
        for (at, length, name) in [(0, 4, "0"), (3, 3, "1"), (5, 4, "2")] {
            run(&format!(
                "-ss {at} -t {length} -i all.mp4 -c copy {name}.mp4"
            ))
            .await;
        }
        let pieces = [(4.0, "0"), (3.0, "1"), (4.0, "2")].map(|(seconds, name)| Piece {
            file: dir.join(format!("{name}.mp4")),
            seconds,
        });
        let (joined, seconds) = join(dir, &pieces).await.expect("joined");
        assert!((seconds - 9.0).abs() < 0.01, "{seconds}");
        let original = Index::read(dir, Path::new("all.mp4")).await.expect("index");
        let joined = Index::read(dir, &joined).await.expect("index");
        assert_eq!(joined.tracks[VIDEO], original.tracks[VIDEO]);
    }
}
