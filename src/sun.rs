//! Sunrise and sunset times (replacing the Python `ephem` dependency).
//!
//! Uses the classic "Almanac for Computers" algorithm with the standard
//! zenith of 90.833° (sun's upper limb plus atmospheric refraction), which is
//! within a minute or two of PyEphem's default for the latitudes shutters are
//! used at — the scheduler only works with whole minutes anyway.

use chrono::{DateTime, Datelike, Duration, Local, NaiveDate, NaiveTime, TimeZone, Utc};

const ZENITH: f64 = 90.833;

fn sin_d(x: f64) -> f64 {
    x.to_radians().sin()
}
fn cos_d(x: f64) -> f64 {
    x.to_radians().cos()
}
fn normalize(x: f64, range: f64) -> f64 {
    x.rem_euclid(range)
}

/// UTC time of sunrise (`rising`) or sunset on `date`, or `None` when the sun
/// does not rise / set that day (polar day or night).
pub fn sun_event_utc(date: NaiveDate, latitude: f64, longitude: f64, rising: bool) -> Option<DateTime<Utc>> {
    let n = date.ordinal() as f64;
    let lng_hour = longitude / 15.0;
    let t = if rising { n + (6.0 - lng_hour) / 24.0 } else { n + (18.0 - lng_hour) / 24.0 };
    let m = 0.9856 * t - 3.289; // mean anomaly
    let l = normalize(m + 1.916 * sin_d(m) + 0.020 * sin_d(2.0 * m) + 282.634, 360.0); // true longitude
    let mut ra = normalize((0.91764 * l.to_radians().tan()).atan().to_degrees(), 360.0);
    ra += (l / 90.0).floor() * 90.0 - (ra / 90.0).floor() * 90.0; // same quadrant as L
    ra /= 15.0;
    let sin_dec = 0.39782 * sin_d(l);
    let cos_dec = sin_dec.asin().cos();
    let cos_h = (cos_d(ZENITH) - sin_dec * sin_d(latitude)) / (cos_dec * cos_d(latitude));
    if !(-1.0..=1.0).contains(&cos_h) {
        return None;
    }
    let h = if rising { 360.0 - cos_h.acos().to_degrees() } else { cos_h.acos().to_degrees() } / 15.0;
    let local_mean_time = h + ra - 0.06571 * t - 6.622;
    let ut = normalize(local_mean_time - lng_hour, 24.0);
    let midnight = Utc.from_utc_datetime(&date.and_time(NaiveTime::MIN));
    Some(midnight + Duration::milliseconds((ut * 3_600_000.0).round() as i64))
}

/// Local time of day of sunrise and sunset on `date`.
pub fn sunrise_sunset(date: NaiveDate, latitude: f64, longitude: f64) -> (Option<NaiveTime>, Option<NaiveTime>) {
    let to_local = |t: DateTime<Utc>| t.with_timezone(&Local).time();
    (
        sun_event_utc(date, latitude, longitude, true).map(to_local),
        sun_event_utc(date, latitude, longitude, false).map(to_local),
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use chrono::Timelike;

    fn minutes(t: DateTime<Utc>) -> i64 {
        (t.hour() * 60 + t.minute()) as i64
    }

    #[test]
    fn greenwich_equinox_and_solstice() {
        // Greenwich, 2024-06-21: sunrise 03:43 UTC, sunset 20:21 UTC.
        let d = NaiveDate::from_ymd_opt(2024, 6, 21).unwrap();
        let rise = sun_event_utc(d, 51.4769, 0.0, true).unwrap();
        let set = sun_event_utc(d, 51.4769, 0.0, false).unwrap();
        assert!((minutes(rise) - (3 * 60 + 43)).abs() <= 3, "{rise}");
        assert!((minutes(set) - (20 * 60 + 21)).abs() <= 3, "{set}");
        // Amsterdam, 2024-12-21: sunrise 07:48 UTC, sunset 15:29 UTC.
        let d = NaiveDate::from_ymd_opt(2024, 12, 21).unwrap();
        let rise = sun_event_utc(d, 52.37, 4.90, true).unwrap();
        let set = sun_event_utc(d, 52.37, 4.90, false).unwrap();
        assert!((minutes(rise) - (7 * 60 + 48)).abs() <= 3, "{rise}");
        assert!((minutes(set) - (15 * 60 + 29)).abs() <= 3, "{set}");
    }

    #[test]
    fn polar_night_has_no_sunrise() {
        let d = NaiveDate::from_ymd_opt(2024, 12, 21).unwrap();
        assert!(sun_event_utc(d, 78.2, 15.6, true).is_none());
    }
}
