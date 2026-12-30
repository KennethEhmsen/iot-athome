//! Durations, clock times and the sun, as rules write them.

use chrono::{DateTime, Datelike as _, Days, NaiveTime, TimeDelta, TimeZone, Utc, Weekday};
use serde::{Deserialize, Serialize};

/// A duration such as `30s`, `5m`, `2h` or `1h30m`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Deserialize, Serialize)]
#[serde(try_from = "String", into = "String")]
pub struct Span(pub TimeDelta);

/// Longest duration a rule may use. Also keeps date arithmetic in range.
const MAX_SPAN: TimeDelta = TimeDelta::days(366);

impl TryFrom<String> for Span {
    type Error = String;

    fn try_from(src: String) -> Result<Self, String> {
        parse_span(&src)
            .filter(|d| *d > TimeDelta::zero() && *d <= MAX_SPAN)
            .map(Self)
            .ok_or_else(|| {
                format!("`{src}` is not a duration; write for example 30s, 5m, 2h or 1h30m")
            })
    }
}

impl From<Span> for String {
    fn from(Span(d): Span) -> Self {
        let s = d.num_seconds();
        let parts = [(s / 3600, "h"), (s / 60 % 60, "m"), (s % 60, "s")];
        let mut text = Self::new();
        for (n, unit) in parts.into_iter().filter(|(n, _)| *n > 0) {
            text += &n.to_string();
            text += unit;
        }
        text
    }
}

fn parse_span(src: &str) -> Option<TimeDelta> {
    let mut total = TimeDelta::zero();
    let mut rest = src;
    if rest.is_empty() {
        return None;
    }
    while !rest.is_empty() {
        let digits = rest.find(|c: char| !c.is_ascii_digit())?;
        let n: i64 = rest[..digits].parse().ok()?;
        let part = match rest.as_bytes()[digits] {
            b's' => TimeDelta::try_seconds(n),
            b'm' => TimeDelta::try_minutes(n),
            b'h' => TimeDelta::try_hours(n),
            b'd' => TimeDelta::try_days(n),
            _ => None,
        }?;
        total = total.checked_add(&part)?;
        rest = &rest[digits + 1..];
    }
    Some(total)
}

/// A [`Span`] that may be negative: `-20m` is 20 minutes earlier.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize)]
#[serde(try_from = "String")]
pub struct Offset(pub TimeDelta);

impl Default for Offset {
    fn default() -> Self {
        Self(TimeDelta::zero())
    }
}

impl TryFrom<String> for Offset {
    type Error = String;

    fn try_from(src: String) -> Result<Self, String> {
        let (negative, digits) = src
            .strip_prefix('-')
            .map_or((false, src.as_str()), |r| (true, r));
        parse_span(digits)
            .filter(|d| *d <= TimeDelta::hours(12))
            .map(|d| Self(if negative { -d } else { d }))
            .ok_or_else(|| format!("`{src}` is not an offset of at most 12h, such as -20m"))
    }
}

/// `HH:MM` on the wall clock.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Deserialize, Serialize)]
#[serde(try_from = "String", into = "String")]
pub struct ClockTime(pub NaiveTime);

impl From<ClockTime> for String {
    fn from(time: ClockTime) -> Self {
        time.0.format("%H:%M").to_string()
    }
}

impl TryFrom<String> for ClockTime {
    type Error = String;

    fn try_from(src: String) -> Result<Self, String> {
        NaiveTime::parse_from_str(&src, "%H:%M")
            .map(Self)
            .map_err(|_| format!("`{src}` is not a time; write it as \"HH:MM\""))
    }
}

/// A day of the week, `mon` to `sun`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Day {
    Mon,
    Tue,
    Wed,
    Thu,
    Fri,
    Sat,
    Sun,
}

impl Day {
    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Mon => "mon",
            Self::Tue => "tue",
            Self::Wed => "wed",
            Self::Thu => "thu",
            Self::Fri => "fri",
            Self::Sat => "sat",
            Self::Sun => "sun",
        }
    }
}

impl From<Weekday> for Day {
    fn from(day: Weekday) -> Self {
        match day {
            Weekday::Mon => Self::Mon,
            Weekday::Tue => Self::Tue,
            Weekday::Wed => Self::Wed,
            Weekday::Thu => Self::Thu,
            Weekday::Fri => Self::Fri,
            Weekday::Sat => Self::Sat,
            Weekday::Sun => Self::Sun,
        }
    }
}

/// First moment after `after` when the wall clock in `tz` shows `time` on one
/// of `days` (any day if empty).
///
/// A time the clock skips in spring happens at the next minute that exists. A
/// time it repeats in autumn happens the first time only.
pub fn next_clock_time<Z: TimeZone>(
    tz: &Z,
    time: NaiveTime,
    days: &[Day],
    after: DateTime<Utc>,
) -> Option<DateTime<Utc>> {
    let today = after.with_timezone(tz).date_naive();
    (0..=8)
        .filter_map(|n| today.checked_add_days(Days::new(n)))
        .filter(|date| days.is_empty() || days.contains(&date.weekday().into()))
        .filter_map(|date| {
            let wanted = date.and_time(time);
            // No zone skips more than a few hours.
            (0..=240).find_map(|m| {
                tz.from_local_datetime(&(wanted + TimeDelta::minutes(m)))
                    .earliest()
            })
        })
        .map(|t| t.with_timezone(&Utc))
        .find(|t| *t > after)
}

/// Where the house is.
#[derive(Debug, Clone, Copy, PartialEq, Deserialize)]
pub struct Location {
    pub latitude: f64,
    pub longitude: f64,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SunEvent {
    Sunrise,
    Sunset,
}

/// Degrees the sun's centre is above the horizon, within about 0.1°. Negative
/// after sunset. (Low-precision formulas from the Astronomical Almanac.)
#[must_use]
pub fn sun_elevation(at: Location, t: DateTime<Utc>) -> f64 {
    #[allow(clippy::cast_precision_loss)] // milliseconds fit in 53 bits
    let days = t.timestamp_millis() as f64 / 86_400_000.0 - 10_957.5; // since J2000
    let anomaly = 0.985_600_3f64.mul_add(days, 357.528).to_radians();
    let longitude = (0.985_647_4f64.mul_add(days, 280.460)
        + 1.915f64.mul_add(anomaly.sin(), 0.020 * (2.0 * anomaly).sin()))
    .to_radians();
    let tilt = 0.000_000_4f64.mul_add(-days, 23.439).to_radians();
    let ascension = (tilt.cos() * longitude.sin()).atan2(longitude.cos());
    let declination = (tilt.sin() * longitude.sin()).asin();
    let sidereal = 360.985_647_366_29f64.mul_add(days, 280.460_618_37);
    let hour_angle = (sidereal + at.longitude).to_radians() - ascension;
    let latitude = at.latitude.to_radians();
    latitude
        .sin()
        .mul_add(
            declination.sin(),
            latitude.cos() * declination.cos() * hour_angle.cos(),
        )
        .asin()
        .to_degrees()
}

/// The sun's centre at sunrise and sunset, allowing for refraction and the
/// sun's own size.
const HORIZON: f64 = -0.833;

/// First sunrise or sunset after `after`. `None` if there is none within two
/// days, as near the poles.
#[must_use]
pub fn next_sun_event(
    at: Location,
    event: SunEvent,
    after: DateTime<Utc>,
) -> Option<DateTime<Utc>> {
    const STEP: TimeDelta = TimeDelta::minutes(10);
    let up = |t| sun_elevation(at, t) > HORIZON;
    let rising = event == SunEvent::Sunrise;
    let mut from = after;
    while from < after + TimeDelta::hours(48) {
        let mut to = from + STEP;
        if up(from) != rising && up(to) == rising {
            while to - from > TimeDelta::seconds(1) {
                let mid = from + (to - from) / 2;
                if up(mid) == rising {
                    to = mid;
                } else {
                    from = mid;
                }
            }
            return Some(to);
        }
        from = to;
    }
    None
}

/// A time zone with summer time that doesn't depend on the machine.
#[cfg(test)]
#[allow(clippy::unwrap_used)]
pub mod copenhagen {
    use chrono::{
        Datelike as _, FixedOffset, MappedLocalTime, NaiveDate, NaiveDateTime, TimeDelta, TimeZone,
        Weekday,
    };

    #[derive(Clone, Copy, Debug)]
    pub struct Copenhagen;

    fn hours(h: i32) -> FixedOffset {
        FixedOffset::east_opt(h * 3600).unwrap()
    }

    /// Summer time changes at 01:00 UTC on the month's last Sunday.
    fn change(year: i32, month: u32) -> NaiveDateTime {
        let last = NaiveDate::from_ymd_opt(year, month, 31).unwrap();
        let sunday = last.week(Weekday::Sun).first_day();
        sunday.and_hms_opt(1, 0, 0).unwrap()
    }

    impl TimeZone for Copenhagen {
        type Offset = FixedOffset;

        fn from_offset(_: &FixedOffset) -> Self {
            Self
        }

        fn offset_from_local_date(&self, local: &NaiveDate) -> MappedLocalTime<FixedOffset> {
            self.offset_from_local_datetime(&local.and_hms_opt(12, 0, 0).unwrap())
        }

        fn offset_from_local_datetime(
            &self,
            local: &NaiveDateTime,
        ) -> MappedLocalTime<FixedOffset> {
            // Right if reading `local` in that offset gives it back.
            let fits = |h: i32| {
                let utc = *local - TimeDelta::hours(h.into());
                self.offset_from_utc_datetime(&utc) == hours(h)
            };
            match (fits(2), fits(1)) {
                (true, true) => MappedLocalTime::Ambiguous(hours(2), hours(1)),
                (true, false) => MappedLocalTime::Single(hours(2)),
                (false, true) => MappedLocalTime::Single(hours(1)),
                (false, false) => MappedLocalTime::None,
            }
        }

        fn offset_from_utc_date(&self, utc: &NaiveDate) -> FixedOffset {
            self.offset_from_utc_datetime(&utc.and_hms_opt(12, 0, 0).unwrap())
        }

        fn offset_from_utc_datetime(&self, utc: &NaiveDateTime) -> FixedOffset {
            let summer = change(utc.year(), 3)..change(utc.year(), 10);
            hours(if summer.contains(utc) { 2 } else { 1 })
        }
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests {
    use super::copenhagen::Copenhagen;
    use super::*;

    fn utc(s: &str) -> DateTime<Utc> {
        s.parse().unwrap()
    }

    fn span(s: &str) -> Result<TimeDelta, String> {
        Span::try_from(s.to_owned()).map(|s| s.0)
    }

    #[test]
    fn durations() {
        assert_eq!(span("90s").unwrap(), TimeDelta::seconds(90));
        assert_eq!(span("1h30m").unwrap(), TimeDelta::minutes(90));
        assert_eq!(String::from(Span(TimeDelta::seconds(5405))), "1h30m5s");
        for bad in [
            "",
            "5",
            "m",
            "5 m",
            "-5m",
            "0s",
            "5x",
            "999d",
            "99999999999999999999s",
            "5é",
        ] {
            assert!(span(bad).is_err(), "{bad}");
        }
        assert_eq!(
            Offset::try_from("-20m".to_owned()).unwrap().0,
            TimeDelta::minutes(-20)
        );
    }

    #[test]
    fn clock_time_is_local_and_respects_days() {
        let time = NaiveTime::from_hms_opt(22, 30, 0).unwrap();
        // 2026-12-30 is a Wednesday; Denmark is UTC+1 in winter.
        let after = utc("2026-12-30T12:00:00Z");
        let next = |days: &[Day], after| next_clock_time(&Copenhagen, time, days, after).unwrap();
        assert_eq!(next(&[], after), utc("2026-12-30T21:30:00Z"));
        assert_eq!(next(&[Day::Tue], after), utc("2027-01-05T21:30:00Z"));
        let exactly = utc("2026-12-30T21:30:00Z");
        assert_eq!(next(&[], exactly), utc("2026-12-31T21:30:00Z"));
        assert_eq!(next(&[Day::Wed], exactly), utc("2027-01-06T21:30:00Z"));
    }

    #[test]
    fn clock_time_across_daylight_saving() {
        let time = NaiveTime::from_hms_opt(2, 30, 0).unwrap();
        let next = |after| next_clock_time(&Copenhagen, time, &[], utc(after)).unwrap();
        // 02:00-03:00 doesn't exist on 2027-03-28: runs at 03:00 local.
        assert_eq!(next("2027-03-27T12:00:00Z"), utc("2027-03-28T01:00:00Z"));
        // It happens twice on 2027-10-31: runs the first time, then next day.
        let first = next("2027-10-30T12:00:00Z");
        assert_eq!(first, utc("2027-10-31T00:30:00Z"));
        assert_eq!(
            next_clock_time(&Copenhagen, time, &[], first).unwrap(),
            utc("2027-11-01T01:30:00Z")
        );
    }

    #[test]
    fn sun_in_copenhagen() {
        let copenhagen = Location {
            latitude: 55.68,
            longitude: 12.57,
        };
        let near = |event, after, want| {
            let got = next_sun_event(copenhagen, event, utc(after)).unwrap();
            let off = (got - utc(want)).num_seconds().abs();
            assert!(off < 180, "{event:?} {got} is {off} s from {want}");
        };
        // Local summer time: up 04:25, down 21:57.
        near(
            SunEvent::Sunrise,
            "2026-06-20T22:00:00Z",
            "2026-06-21T02:25:00Z",
        );
        near(
            SunEvent::Sunset,
            "2026-06-20T22:00:00Z",
            "2026-06-21T19:57:00Z",
        );
        let noon = sun_elevation(copenhagen, utc("2026-06-21T11:12:00Z"));
        assert!((noon - 57.76).abs() < 0.1, "{noon}");
    }

    #[test]
    fn no_sunset_in_the_arctic_summer() {
        let tromso = Location {
            latitude: 69.65,
            longitude: 18.96,
        };
        assert_eq!(
            next_sun_event(tromso, SunEvent::Sunset, utc("2026-06-20T00:00:00Z")),
            None
        );
    }
}
