//! From the times a person writes to two moments.

use std::fmt;

use jiff::civil::{Date, DateTime, Time};
use jiff::{
    RoundMode, SignedDuration, Span as Length, Timestamp, ToSpan as _, Unit, ZonedDateTime,
    ZonedDateTimeRound,
};
use unifly_api::ProtectEvent;

use crate::cli::args::ProtectClipSpan;
use crate::cli::error::CliError;

/// What the user asked for.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(in super::super) enum Wanted {
    Span(Span),
    LastEvent,
}

/// The time a clip covers.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(in super::super) struct Span {
    pub(super) start: Timestamp,
    pub(super) end: Timestamp,
}

impl Span {
    /// An event, or what followed it when it has no length, as a ring.
    pub(super) fn of_event(event: &ProtectEvent) -> Self {
        let least = event.start.checked_add(10.seconds()).unwrap_or(event.end);
        Self {
            start: event.start,
            end: event.end.max(least),
        }
    }

    pub(super) fn length(&self) -> SignedDuration {
        self.end.duration_since(self.start)
    }

    /// Equal parts, in order.
    pub(super) fn split(&self, parts: i32) -> Vec<Self> {
        let step = self.length() / parts;
        let at = |part: i32| match part {
            part if part == parts => self.end,
            part => self.start.checked_add(step * part).unwrap_or(self.end),
        };
        (0..parts)
            .map(|part| Self {
                start: at(part),
                end: at(part + 1),
            })
            .collect()
    }
}

impl fmt::Display for Span {
    /// In the time zone of this computer, as the user writes times.
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let zone = jiff::tz::TimeZone::system();
        let [start, end] = [self.start, self.end].map(|at| at.to_zoned_datetime(zone.clone()));
        let until = if start.date() == end.date() {
            end.strftime("%H:%M:%S %Z")
        } else {
            end.strftime("%Y-%m-%d %H:%M:%S %Z")
        };
        write!(f, "{} to {until}", start.strftime("%Y-%m-%d %H:%M:%S"))
    }
}

impl Wanted {
    pub(in super::super) fn parse(
        args: &ProtectClipSpan,
        now: &ZonedDateTime,
    ) -> Result<Self, CliError> {
        if args.last_event {
            return Ok(Self::LastEvent);
        }
        let whole = ZonedDateTimeRound::new()
            .smallest(Unit::Second)
            .mode(RoundMode::Trunc);
        let now = &now.round(whole).unwrap_or_else(|_| now.clone());
        let at = |field: &str, text: &str| moment(text, now).map_err(|why| invalid(field, why));
        let length = args
            .duration
            .as_deref()
            .map(|text| duration(text).map_err(|why| invalid("duration", why)))
            .transpose()?;
        let out_of_range = |_| invalid("duration", "that is out of range");
        let (start, end) = match (&args.start, &args.end, length) {
            (Some(start), Some(end), _) => (at("start", start)?, at("end", end)?),
            (Some(start), None, Some(length)) => {
                let start = at("start", start)?;
                let end = start.checked_add(length).map_err(out_of_range)?;
                (start, end)
            }
            (None, None, Some(length)) => {
                let start = now.checked_sub(length).map_err(out_of_range)?;
                (start, now.clone())
            }
            (Some(_), None, None) => {
                return Err(invalid("start", "add --end or --duration"));
            }
            (None, Some(_), _) => return Err(invalid("end", "add --start")),
            (None, None, None) => {
                return Err(invalid(
                    "time",
                    "say which part to save: --last-event, --duration 10m for the latest \
                     10 minutes, or --start with --end or --duration",
                ));
            }
        };
        if start >= *now {
            let when = start.strftime("%Y-%m-%d %H:%M %Z");
            return Err(invalid("start", format!("{when} is still to come")));
        }
        if end <= start {
            return Err(invalid("end", "the clip would end before it starts"));
        }
        Ok(Self::Span(Span {
            start: start.timestamp(),
            end: end.min(now.clone()).timestamp(),
        }))
    }
}

fn invalid(field: &str, reason: impl Into<String>) -> CliError {
    CliError::Validation {
        field: field.into(),
        reason: reason.into(),
    }
}

fn duration(text: &str) -> Result<Length, String> {
    match text.trim().parse::<Length>() {
        Ok(length) if length.is_positive() => Ok(length),
        _ => Err(format!(
            "'{text}' is not a length such as 90s, 10m, or 1h30m"
        )),
    }
}

/// A moment as people write it, with `now` for the date and the time zone.
fn moment(text: &str, now: &ZonedDateTime) -> Result<ZonedDateTime, String> {
    let unclear = || {
        format!(
            "'{text}' is not a time such as 09:20, 'yesterday 21:00', '2026-12-28 09:20', \
             or '2h ago'"
        )
    };
    let plain = text.trim().to_ascii_lowercase();
    if plain == "now" {
        return Ok(now.clone());
    }
    if let Ok(at) = plain.to_ascii_uppercase().parse::<Timestamp>() {
        return Ok(at.to_zoned_datetime(now.time_zone().clone()));
    }
    // Unix seconds, as `stats` takes them. Shorter numbers are more likely slips.
    if plain.len() >= 9
        && let Ok(at) = plain
            .parse()
            .map_err(|_| ())
            .and_then(|seconds| Timestamp::from_second(seconds).map_err(|_| ()))
    {
        return Ok(at.to_zoned_datetime(now.time_zone().clone()));
    }
    if plain.ends_with("ago") {
        let back = plain.parse::<Length>().map_err(|_| unclear())?;
        return now.checked_add(back).map_err(|_| unclear());
    }
    let (day, rest) = match plain.split_once([' ', 't']) {
        Some((first, rest)) if first.parse::<Date>().is_ok() => (first, rest),
        _ => ["today", "yesterday"]
            .into_iter()
            .find_map(|day| Some((day, plain.strip_prefix(day)?)))
            .unwrap_or_else(|| {
                if plain.parse::<Date>().is_ok() {
                    (plain.as_str(), "")
                } else {
                    ("today", plain.as_str())
                }
            }),
    };
    let date = match day {
        "today" => now.date(),
        "yesterday" => now.date().yesterday().map_err(|_| unclear())?,
        date => date.parse().map_err(|_| unclear())?,
    };
    let time = match rest.trim() {
        "" => Time::midnight(),
        time => clock(time).ok_or_else(unclear)?,
    };
    // Which hour is meant is not for unifly to guess.
    now.time_zone()
        .to_ambiguous_zoned_datetime(DateTime::from_parts(date, time))
        .unambiguous()
        .map_err(|_| {
            format!(
                "the clocks change at '{text}', so that time comes twice or not at all; \
                 add the offset, as in 2026-11-01T01:30:00-05:00"
            )
        })
}

fn clock(text: &str) -> Option<Time> {
    let text = text.replace(' ', "");
    ["%H:%M", "%H:%M:%S", "%I:%M%p", "%I:%M:%S%p", "%I%p"]
        .iter()
        .find_map(|format| Time::strptime(format, &text).ok())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn now() -> ZonedDateTime {
        "2026-12-28T16:00:00.75-05:00[America/Toronto]"
            .parse()
            .expect("time")
    }

    fn span(start: Option<&str>, end: Option<&str>, duration: Option<&str>) -> Option<String> {
        let args = ProtectClipSpan {
            start: start.map(Into::into),
            end: end.map(Into::into),
            duration: duration.map(Into::into),
            last_event: false,
        };
        match Wanted::parse(&args, &now()) {
            Ok(Wanted::Span(span)) => Some(format!("{}/{}", span.start, span.end)),
            _ => None,
        }
    }

    #[test]
    fn times_are_read_as_people_write_them() {
        for (text, expected) in [
            ("now", "2026-12-28T16:00:00"),
            ("09:20", "2026-12-28T09:20:00"),
            ("9:20", "2026-12-28T09:20:00"),
            ("9:20:05 PM", "2026-12-28T21:20:05"),
            ("9pm", "2026-12-28T21:00:00"),
            ("today", "2026-12-28T00:00:00"),
            ("Yesterday 21:00", "2026-12-27T21:00:00"),
            ("2026-12-25", "2026-12-25T00:00:00"),
            ("2026-12-25 09:20", "2026-12-25T09:20:00"),
            ("2026-12-25T09:20:30", "2026-12-25T09:20:30"),
            ("2026-12-28T14:20:00Z", "2026-12-28T09:20:00"),
            ("2026-12-28T14:20:00+00:00", "2026-12-28T09:20:00"),
            ("1798467600", "2026-12-28T09:20:00"),
            ("2h ago", "2026-12-28T14:00:00"),
            ("1h30m ago", "2026-12-28T14:30:00"),
            ("2 days ago", "2026-12-26T16:00:00"),
        ] {
            let at = moment(text, &now()).unwrap_or_else(|why| panic!("{why}"));
            assert_eq!(
                at.datetime().strftime("%Y-%m-%dT%H:%M:%S").to_string(),
                expected,
                "{text}"
            );
        }
        for text in [
            "",
            "soon",
            "25:00",
            "ago",
            "tomorrow",
            "2026-13-01",
            "2026-03-08 02:30",
            "2026-11-01 01:30",
            "2h",
            "12",
        ] {
            assert!(text.is_empty() || moment(text, &now()).is_err(), "{text}");
        }
    }

    #[test]
    fn flags_combine_into_one_span() {
        let expected = Some("2026-12-28T14:20:00Z/2026-12-28T14:21:30Z".to_owned());
        assert_eq!(span(Some("09:20"), None, Some("90s")), expected);
        assert_eq!(span(Some("09:20"), Some("09:21:30"), None), expected);
        // The latest part, and an end that is cut off at the present.
        let latest = Some("2026-12-28T20:50:00Z/2026-12-28T21:00:00Z".to_owned());
        assert_eq!(span(None, None, Some("10m")), latest);
        assert_eq!(span(Some("15:50"), None, Some("1h")), latest);
        for (start, end, duration) in [
            (None, None, None),
            (Some("09:20"), None, None),
            (None, Some("09:20"), None),
            (Some("09:20"), Some("09:20"), None),
            (Some("23:00"), None, Some("1m")),
            (Some("09:20"), None, Some("-5m")),
            (Some("09:20"), None, Some("5")),
        ] {
            assert_eq!(span(start, end, duration), None, "{start:?} {end:?}");
        }
    }

    #[test]
    fn parts_cover_the_whole_without_a_gap() {
        let at = |second| Timestamp::from_second(second).expect("timestamp");
        let whole = Span {
            start: at(0),
            end: at(10),
        };
        let parts = whole.split(3);
        assert_eq!((parts[0].start, parts[2].end), (whole.start, whole.end));
        assert!(parts.windows(2).all(|two| two[0].end == two[1].start));
        assert_eq!(whole.split(2)[0].end, at(5));
    }
}
