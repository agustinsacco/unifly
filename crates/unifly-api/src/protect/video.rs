//! Recorded video and detection events.
//!
//! The Integration API offers neither, so these calls use the API of the
//! Protect web app. It is undocumented and can change with a Protect update.

use std::time::Duration;

use jiff::Timestamp;
use reqwest::{Method, StatusCode};
use serde::Deserialize;
use url::Url;

use super::client::{ProtectClient, decode};
use super::types::{ProtectEvent, VideoTrack};
use crate::error::{Error, body_preview};

const PREFIX: &str = "/proxy/protect/api/";

/// Preparing a video takes the console longer than any other answer. The
/// cloud connector gives up first, after about 25 seconds.
const EXPORT_TIMEOUT: Duration = Duration::from_secs(60);

/// What counts as something happening in front of a camera.
const EVENT_TYPES: [&str; 5] = [
    "motion",
    "ring",
    "smartDetectZone",
    "smartDetectLine",
    "smartAudioDetect",
];

impl ProtectClient {
    /// Recorded video between two moments as an MP4 file, or `None` when
    /// nothing was recorded.
    ///
    /// The file starts at the last full frame before `start`, up to a few
    /// seconds early, and leaves out the time that was not recorded. The cloud
    /// connector drops an answer of more than about 7 MB: that is
    /// [`Error::ConsoleOffline`], so ask for less at a time.
    pub async fn recorded_video(
        &self,
        camera: &str,
        start: Timestamp,
        end: Timestamp,
        track: VideoTrack,
    ) -> Result<Option<Vec<u8>>, Error> {
        let mut url = self.app_url("video/export")?;
        url.query_pairs_mut()
            .append_pair("camera", camera)
            .append_pair("start", &start.as_millisecond().to_string())
            .append_pair("end", &end.as_millisecond().to_string())
            .append_pair("channel", track.channel());
        let timeout = self.timeout.max(EXPORT_TIMEOUT);
        let answer = self.answer(Method::GET, url, None, timeout).await?;
        // Protect has no answer for a time without a recording. It fails with
        // an empty 500 outside the recordings and a 502 between two of them.
        // Only a Protect that still answers makes that "nothing recorded".
        let failed = match answer.status {
            StatusCode::INTERNAL_SERVER_ERROR => answer.body.is_empty(),
            StatusCode::BAD_GATEWAY => {
                matches!(answer.body.trim_ascii(), b"" | b"Bad Gateway")
            }
            _ => false,
        };
        if failed && self.info().await.is_ok() {
            return Ok(None);
        }
        let video = self.accepted(answer)?;
        if video.get(4..8) != Some(b"ftyp") {
            return Err(Error::Deserialization {
                message: "the console did not answer with an MP4 video".into(),
                body: body_preview(&video).into(),
            });
        }
        Ok(Some(video))
    }

    /// The latest finished event of a camera: motion, a detection, or a ring.
    pub async fn last_event(&self, camera: &str) -> Result<Option<ProtectEvent>, Error> {
        #[derive(Deserialize)]
        struct Record {
            #[serde(rename = "type")]
            kind: String,
            camera: Option<String>,
            start: Option<i64>,
            end: Option<i64>,
        }

        let mut url = self.app_url("events")?;
        url.query_pairs_mut()
            .append_pair("cameras", camera)
            .append_pair("orderDirection", "DESC")
            .append_pair("limit", "10")
            .extend_pairs(EVENT_TYPES.map(|kind| ("types", kind)));
        let answer = self.answer(Method::GET, url, None, self.timeout).await?;
        let events: Vec<Record> = decode(&self.accepted(answer)?)?;
        Ok(events
            .into_iter()
            .filter(|event| event.camera.as_deref() == Some(camera))
            .find_map(|event| {
                Some(ProtectEvent {
                    start: Timestamp::from_millisecond(event.start?).ok()?,
                    end: Timestamp::from_millisecond(event.end?).ok()?,
                    kind: event.kind,
                })
            }))
    }

    fn app_url(&self, path: &str) -> Result<Url, Error> {
        let integration = self.base_url.as_str();
        let root = integration
            .strip_suffix(super::client::PREFIX)
            .unwrap_or(integration);
        Ok(Url::parse(&format!("{root}{PREFIX}{path}"))?)
    }
}
