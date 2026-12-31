//! Words: the UI's strings, times and sizes said in words, ids made of names.

use gargouille_model::Timestamp;
use gpui_kit::SharedString;

/// A UI string from `locales/ui.yml`.
pub(crate) fn text(key: &str) -> SharedString {
    rust_i18n::t!(key).into_owned().into()
}

/// How long ago `at` was, short: "now", "5m", "3h", "2d", "4mo", "1y".
pub(crate) fn short_time(at: Timestamp, now: Timestamp) -> SharedString {
    let minutes = (now.0 - at.0).max(0) / 60_000;
    let (key, count) = match minutes {
        0 => return text("time.now"),
        1..=59 => ("time.minutes", minutes),
        60..=1439 => ("time.hours", minutes / 60),
        1440..=43_199 => ("time.days", minutes / 1440),
        43_200..=525_599 => ("time.months", minutes / 43_200),
        _ => ("time.years", minutes / 525_600),
    };
    rust_i18n::t!(key, count = count).into_owned().into()
}

/// `at` in full, in UTC: "2026-11-24 12:13 UTC".
pub(crate) fn full_time(at: Timestamp) -> SharedString {
    let rfc = at.to_rfc3339();
    match rfc.split_once('T') {
        Some((date, time)) => format!("{date} {} UTC", time.get(..5).unwrap_or(time)).into(),
        None => rfc.into(),
    }
}

/// `bytes`, for the user: "19 B", "2.4 KB", "240 KB", "1.2 MB".
pub(crate) fn bytes_said(bytes: u64) -> String {
    const UNITS: [&str; 3] = ["KB", "MB", "GB"];
    if bytes < 1024 {
        return format!("{bytes} B");
    }
    #[allow(clippy::cast_precision_loss, reason = "a size shown to one decimal")]
    let mut value = bytes as f64 / 1024.0;
    let mut unit = 0;
    while value >= 1024.0 && unit < UNITS.len() - 1 {
        value /= 1024.0;
        unit += 1;
    }
    let said = if value < 10.0 {
        format!("{value:.1}")
    } else {
        format!("{value:.0}")
    };
    let said = said.strip_suffix(".0").unwrap_or(&said);
    format!("{said} {}", UNITS[unit])
}

/// An id made of `name`, or `fallback` when it has no letter or digit, not among `taken`:
/// `Team bugs` → `team-bugs`, `team-bugs-2`…
pub(crate) fn id_from(name: &str, fallback: &str, taken: &[String]) -> String {
    let mut base = String::new();
    for c in name.trim().chars() {
        if c.is_ascii_alphanumeric() {
            base.push(c.to_ascii_lowercase());
        } else if !base.is_empty() && !base.ends_with('-') {
            base.push('-');
        }
    }
    let base = match base.trim_end_matches('-') {
        "" => fallback.to_owned(),
        base => base.to_owned(),
    };
    let mut id = base.clone();
    let mut n = 2;
    while taken.contains(&id) {
        id = format!("{base}-{n}");
        n += 1;
    }
    id
}

/// How long something ran: "45s", "6m 03s", "1h 05m".
pub(crate) fn duration(millis: i64) -> SharedString {
    let seconds = millis.max(0) / 1000;
    let (hours, minutes, seconds) = (seconds / 3600, seconds / 60 % 60, seconds % 60);
    if hours > 0 {
        format!("{hours}h {minutes:02}m").into()
    } else if minutes > 0 {
        format!("{minutes}m {seconds:02}s").into()
    } else {
        format!("{seconds}s").into()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_id_comes_from_its_name_and_is_not_taken() {
        assert_eq!(id_from("Team bugs!", "feed", &[]), "team-bugs");
        assert_eq!(id_from("  ", "feed", &[]), "feed");
        let taken = vec!["team-bugs".to_owned(), "team-bugs-2".to_owned()];
        assert_eq!(id_from("Team bugs", "feed", &taken), "team-bugs-3");
    }

    #[test]
    fn times_are_short() {
        let now = Timestamp(400 * 24 * 3_600_000);
        let ago = |minutes: i64| short_time(Timestamp(now.0 - minutes * 60_000), now);
        assert_eq!(ago(0), "now");
        assert_eq!(ago(5), "5m");
        assert_eq!(ago(3 * 60), "3h");
        assert_eq!(ago(2 * 1440), "2d");
        assert_eq!(ago(65 * 1440), "2mo");
        assert_eq!(ago(399 * 1440), "1y");
        assert_eq!(
            short_time(Timestamp(now.0 + 60_000), now),
            "now",
            "a clock ahead is now"
        );
    }

    #[test]
    fn sizes_are_said_to_one_decimal_under_ten() {
        assert_eq!(bytes_said(19), "19 B");
        assert_eq!(bytes_said(2048), "2 KB");
        assert_eq!(bytes_said(2500), "2.4 KB");
        assert_eq!(bytes_said(240 * 1024), "240 KB");
        assert_eq!(bytes_said(1_258_291), "1.2 MB");
        assert_eq!(bytes_said(8 * 1024 * 1024), "8 MB");
    }

    #[test]
    fn how_long_is_said_in_its_two_largest_units() {
        assert_eq!(duration(45_000), "45s");
        assert_eq!(duration(363_000), "6m 03s");
        assert_eq!(duration(3_900_000), "1h 05m");
    }
}
