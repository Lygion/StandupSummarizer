//! Turning "mon", "wed-fri", "2026-12-21 09:00..2026-12-23 17:00" etc. into a time window.

use anyhow::{Context, Result, anyhow, bail};
use chrono::{
    DateTime, Datelike, Duration, Local, NaiveDate, NaiveDateTime, NaiveTime, TimeZone, Utc,
    Weekday,
};

#[derive(Debug, Clone, Copy)]
pub struct Range {
    pub start: DateTime<Local>,
    pub end: DateTime<Local>,
}

impl Range {
    pub fn contains(&self, t: DateTime<Utc>) -> bool {
        let t = t.with_timezone(&Local);
        t >= self.start && t <= self.end
    }

    pub fn start_utc(&self) -> DateTime<Utc> {
        self.start.with_timezone(&Utc)
    }

    pub fn describe(&self) -> String {
        format!(
            "{} → {}",
            self.start.format("%a %d %b %Y %H:%M"),
            self.end.format("%a %d %b %Y %H:%M")
        )
    }
}

pub const DAY_START: NaiveTime = NaiveTime::MIN;
pub fn day_end() -> NaiveTime {
    NaiveTime::from_hms_opt(23, 59, 59).unwrap()
}

fn local(date: NaiveDate, time: NaiveTime) -> Result<DateTime<Local>> {
    Local
        .from_local_datetime(&date.and_time(time))
        .earliest()
        .ok_or_else(|| anyhow!("{date} {time} does not exist in your time zone"))
}

/// Build a range from a first and last day, each with an optional time of day.
pub fn from_days(
    first: NaiveDate,
    last: NaiveDate,
    from_time: Option<NaiveTime>,
    to_time: Option<NaiveTime>,
) -> Result<Range> {
    let start = local(first, from_time.unwrap_or(DAY_START))?;
    let end = local(last, to_time.unwrap_or_else(day_end))?;
    if end < start {
        bail!("the range ends before it starts ({} > {})", start, end);
    }
    Ok(Range { start, end })
}

pub fn parse_weekday(s: &str) -> Option<Weekday> {
    let s = s.trim().to_lowercase();
    if s.len() < 2 {
        return None;
    }
    [
        ("monday", Weekday::Mon),
        ("tuesday", Weekday::Tue),
        ("wednesday", Weekday::Wed),
        ("thursday", Weekday::Thu),
        ("friday", Weekday::Fri),
        ("saturday", Weekday::Sat),
        ("sunday", Weekday::Sun),
    ]
    .iter()
    .find(|(full, _)| full.starts_with(&s))
    .map(|(_, d)| *d)
}

/// The most recent date (today or earlier) that falls on `day`.
pub fn last_occurrence(today: NaiveDate, day: Weekday) -> NaiveDate {
    let back = (today.weekday().num_days_from_monday() + 7 - day.num_days_from_monday()) % 7;
    today - Duration::days(back as i64)
}

/// Resolve a weekday span such as Mon..Wed to concrete dates: the most recent span
/// whose last day is today or earlier.
pub fn weekday_span(today: NaiveDate, first: Weekday, last: Weekday) -> (NaiveDate, NaiveDate) {
    let end = last_occurrence(today, last);
    let len = (last.num_days_from_monday() + 7 - first.num_days_from_monday()) % 7;
    (end - Duration::days(len as i64), end)
}

pub fn monday_of(d: NaiveDate) -> NaiveDate {
    d - Duration::days(d.weekday().num_days_from_monday() as i64)
}

pub fn parse_time(s: &str) -> Result<NaiveTime> {
    let raw = s.trim().to_lowercase().replace(' ', "");
    let (body, pm) = if let Some(b) = raw.strip_suffix("pm") {
        (b, Some(true))
    } else if let Some(b) = raw.strip_suffix("am") {
        (b, Some(false))
    } else {
        (raw.as_str(), None)
    };
    let mut parts = body.split(':');
    let h: u32 = parts.next().unwrap_or("").parse().ok().context_time(s)?;
    let m: u32 = match parts.next() {
        Some(m) => m.parse().ok().context_time(s)?,
        None => 0,
    };
    let h = match pm {
        Some(true) if h < 12 => h + 12,
        Some(false) if h == 12 => 0,
        _ => h,
    };
    NaiveTime::from_hms_opt(h, m, 0).context_time(s)
}

trait TimeCtx<T> {
    fn context_time(self, s: &str) -> Result<T>;
}
impl<T> TimeCtx<T> for Option<T> {
    fn context_time(self, s: &str) -> Result<T> {
        self.ok_or_else(|| anyhow!("could not read time {s:?} (try 09:00, 17:30 or 9am)"))
    }
}

fn parse_date(s: &str) -> Result<NaiveDate> {
    let s = s.trim();
    for fmt in ["%Y-%m-%d", "%Y/%m/%d", "%d/%m/%Y"] {
        if let Ok(d) = NaiveDate::parse_from_str(s, fmt) {
            return Ok(d);
        }
    }
    bail!("could not read date {s:?} (use YYYY-MM-DD)")
}

/// One end of a range: a date, a weekday, or either followed by a time.
fn parse_point(s: &str, today: NaiveDate) -> Result<(NaiveDate, Option<NaiveTime>)> {
    let s = s.trim();
    if let Ok(dt) = NaiveDateTime::parse_from_str(s, "%Y-%m-%d %H:%M") {
        return Ok((dt.date(), Some(dt.time())));
    }
    if let Ok(dt) = NaiveDateTime::parse_from_str(s, "%Y-%m-%dT%H:%M") {
        return Ok((dt.date(), Some(dt.time())));
    }
    let mut parts = s.splitn(2, ' ');
    let day = parts.next().unwrap_or_default();
    let time = parts.next().map(parse_time).transpose()?;
    let date = match day.to_lowercase().as_str() {
        "today" => today,
        "yesterday" => today - Duration::days(1),
        other => match parse_weekday(other) {
            Some(wd) => last_occurrence(today, wd),
            None => parse_date(day)?,
        },
    };
    Ok((date, time))
}

/// Parse a `--range` value. Accepted forms:
///   today, yesterday, this-week, last-week,
///   mon, monday, mon-wed, wed-fri,
///   2026-12-21, 2026-12-21..2026-12-23,
///   "2026-12-21 09:00..2026-12-23 17:30", "mon 9am..wed 5pm"
pub fn parse_range(
    spec: &str,
    from_time: Option<NaiveTime>,
    to_time: Option<NaiveTime>,
) -> Result<Range> {
    let today = Local::now().date_naive();
    let s = spec.trim().to_lowercase();
    match s.as_str() {
        "today" => return from_days(today, today, from_time, to_time),
        "yesterday" => {
            let d = today - Duration::days(1);
            return from_days(d, d, from_time, to_time);
        }
        "this-week" | "thisweek" | "week" => {
            return from_days(monday_of(today), today, from_time, to_time);
        }
        "last-week" | "lastweek" => {
            let m = monday_of(today) - Duration::days(7);
            return from_days(m, m + Duration::days(6), from_time, to_time);
        }
        _ => {}
    }

    // Weekday spans like "mon-wed" / "wed to fri".
    let dash_parts: Vec<&str> = s
        .split(|c| c == '-' || c == '–')
        .flat_map(|p| p.split(" to "))
        .map(str::trim)
        .collect();
    if dash_parts.len() == 2 {
        if let (Some(a), Some(b)) = (parse_weekday(dash_parts[0]), parse_weekday(dash_parts[1])) {
            let (first, last) = weekday_span(today, a, b);
            return from_days(first, last, from_time, to_time);
        }
    }

    // Explicit start..end
    if let Some((a, b)) = s.split_once("..") {
        let (d1, t1) = parse_point(a, today).context("start of range")?;
        let (d2, t2) = parse_point(b, today).context("end of range")?;
        return from_days(d1, d2, t1.or(from_time), t2.or(to_time));
    }

    // A single day (weekday name, date, or date with a time window applied).
    let (d, t) = parse_point(&s, today)?;
    from_days(d, d, t.or(from_time), to_time)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn d(s: &str) -> NaiveDate {
        NaiveDate::parse_from_str(s, "%Y-%m-%d").unwrap()
    }

    #[test]
    fn weekday_spans() {
        // 2026-12-21 is a Monday.
        let mon = d("2026-12-21");
        assert_eq!(weekday_span(mon, Weekday::Mon, Weekday::Mon), (mon, mon));
        // Wed-Fri asked on a Monday means last week's.
        assert_eq!(
            weekday_span(mon, Weekday::Wed, Weekday::Fri),
            (d("2026-12-16"), d("2026-12-18"))
        );
        let thu = d("2026-12-24");
        assert_eq!(
            weekday_span(thu, Weekday::Mon, Weekday::Wed),
            (d("2026-12-21"), d("2026-12-23"))
        );
    }

    #[test]
    fn weekday_names() {
        assert_eq!(parse_weekday("Monday"), Some(Weekday::Mon));
        assert_eq!(parse_weekday("thu"), Some(Weekday::Thu));
        assert_eq!(parse_weekday("tues"), Some(Weekday::Tue));
        assert_eq!(parse_weekday("x"), None);
    }

    #[test]
    fn times() {
        assert_eq!(
            parse_time("9am").unwrap(),
            NaiveTime::from_hms_opt(9, 0, 0).unwrap()
        );
        assert_eq!(
            parse_time("17:30").unwrap(),
            NaiveTime::from_hms_opt(17, 30, 0).unwrap()
        );
        assert_eq!(
            parse_time("5:15pm").unwrap(),
            NaiveTime::from_hms_opt(17, 15, 0).unwrap()
        );
        assert_eq!(parse_time("12am").unwrap(), NaiveTime::MIN);
        assert!(parse_time("25:00").is_err());
    }

    #[test]
    fn explicit_range() {
        let r = parse_range("2026-12-21 09:00..2026-12-23 17:00", None, None).unwrap();
        assert_eq!(r.start.date_naive(), d("2026-12-21"));
        assert_eq!(r.end.time(), NaiveTime::from_hms_opt(17, 0, 0).unwrap());
    }
}
