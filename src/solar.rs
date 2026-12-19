//! Works out when each time of day starts, from the sun's real position at a location or from
//! fixed sunrise/sunset times.
//!
//! Everything is computed in UTC, so daylight saving changes need no special handling, and the
//! schedule is recomputed from the sun's position every day, so it follows the seasons.
//!
//! Phase starts (sun elevation in degrees). These are tunable guesses:
//!   morning twilight  sun rises past -12 (nautical dawn)
//!   sunrise           sun rises past -0.833 (official sunrise)
//!   early morning     sun rises past +6 (end of morning golden hour)
//!   late morning      halfway between early morning and noon
//!   noon              1 hour before solar noon
//!   afternoon         1 hour after solar noon
//!   late afternoon    halfway between afternoon and sunset
//!   sunset            sun sinks past +6 (start of evening golden hour)
//!   evening twilight  sun sinks past -0.833 (official sunset)
//!   night             sun sinks past -12 (nautical dusk)
//!   midnight          1 hour before solar midnight
//! Near the poles, events that don't happen on a given day (no sunrise, no real night) are
//! skipped and the previous time of day carries on.

use chrono::{DateTime, Duration, Local, NaiveTime, TimeZone, Utc};

use crate::config::Config;
use crate::phases::{self, PHASES};

pub const TWILIGHT: f64 = -12.0;
pub const HORIZON: f64 = -0.833;
pub const GOLDEN: f64 = 6.0;
const NOON_HALF_WIDTH: f64 = 3600.0;
const MIDNIGHT_LEAD: f64 = 3600.0;
const STEP: f64 = 120.0; // sample every 2 minutes

#[derive(Debug, Clone, PartialEq)]
pub struct Event {
    pub when: DateTime<Utc>,
    pub phase: &'static str,
}

/// Sun elevation in degrees (geometric, no refraction) at a UNIX timestamp. NOAA algorithm.
pub fn sun_elevation(lat: f64, lon: f64, ts: f64) -> f64 {
    let jd = ts / 86400.0 + 2440587.5;
    let t = (jd - 2451545.0) / 36525.0;
    let l0 = (280.46646 + t * (36000.76983 + t * 0.0003032)).rem_euclid(360.0);
    let m = (357.52911 + t * (35999.05029 - 0.0001537 * t)).to_radians();
    let e = 0.016708634 - t * (0.000042037 + 0.0000001267 * t);
    let c = m.sin() * (1.914602 - t * (0.004817 + 0.000014 * t))
        + (2.0 * m).sin() * (0.019993 - 0.000101 * t)
        + (3.0 * m).sin() * 0.000289;
    let omega = (125.04 - 1934.136 * t).to_radians();
    let app_long = (l0 + c - 0.00569 - 0.00478 * omega.sin()).to_radians();
    let eps0 = 23.0 + (26.0 + (21.448 - t * (46.815 + t * (0.00059 - t * 0.001813))) / 60.0) / 60.0;
    let eps = (eps0 + 0.00256 * omega.cos()).to_radians();
    let decl = (eps.sin() * app_long.sin()).asin();
    let y = (eps / 2.0).tan().powi(2);
    let l0r = l0.to_radians();
    let eot = 4.0
        * (y * (2.0 * l0r).sin() - 2.0 * e * m.sin() + 4.0 * e * y * m.sin() * (2.0 * l0r).cos()
            - 0.5 * y * y * (4.0 * l0r).sin()
            - 1.25 * e * e * (2.0 * m).sin())
        .to_degrees();
    let minutes_utc = ts.rem_euclid(86400.0) / 60.0;
    let true_solar = (minutes_utc + eot + 4.0 * lon).rem_euclid(1440.0);
    let hour_angle = (true_solar / 4.0 - 180.0).to_radians();
    let latr = lat.to_radians();
    let cos_zen = latr.sin() * decl.sin() + latr.cos() * decl.cos() * hour_angle.cos();
    90.0 - cos_zen.clamp(-1.0, 1.0).acos().to_degrees()
}

fn to_dt(ts: f64) -> DateTime<Utc> {
    Utc.timestamp_opt(ts.floor() as i64, 0).single().unwrap_or_else(Utc::now)
}

/// Phase-start events from `days` days (+12 h) before to `days` days (+12 h) after `around`.
pub fn solar_events(lat: f64, lon: f64, around: DateTime<Utc>, days: i64) -> Vec<Event> {
    let start = around.timestamp() as f64 - (days as f64 * 86400.0 + 43200.0);
    let end = around.timestamp() as f64 + (days as f64 * 86400.0 + 43200.0);
    let n = ((end - start) / STEP) as usize;
    let ts: Vec<f64> = (0..n).map(|i| start + i as f64 * STEP).collect();
    let elev: Vec<f64> = ts.iter().map(|&t| sun_elevation(lat, lon, t)).collect();

    let mut raw: Vec<(f64, &'static str)> = Vec::new();
    for (level, up, down) in [
        (TWILIGHT, "morning_twilight", "night"),
        (HORIZON, "sunrise", "evening_twilight"),
        (GOLDEN, "early_morning", "sunset"),
    ] {
        for i in 0..n.saturating_sub(1) {
            let (e0, e1) = (elev[i], elev[i + 1]);
            if (e0 >= level) != (e1 >= level) {
                let frac = if e1 != e0 { (level - e0) / (e1 - e0) } else { 0.0 };
                let when = ts[i] + frac * STEP;
                raw.push((when, if e1 > e0 { up } else { down }));
            }
        }
    }
    // Solar noons (maxima) and solar midnights (minima).
    for i in 1..n.saturating_sub(1) {
        let (a, b, c) = (elev[i - 1], elev[i], elev[i + 1]);
        if b > a && b >= c {
            if b > HORIZON {
                raw.push((ts[i] - NOON_HALF_WIDTH, "noon"));
                raw.push((ts[i] + NOON_HALF_WIDTH, "afternoon"));
            }
        } else if b < a && b <= c && b < TWILIGHT {
            raw.push((ts[i] - MIDNIGHT_LEAD, "midnight"));
        }
    }
    raw.sort_by(|a, b| a.0.total_cmp(&b.0));

    // Late morning / late afternoon sit halfway between their neighbours.
    let mut extra = Vec::new();
    for (i, &(when, phase)) in raw.iter().enumerate() {
        if phase == "noon" {
            if let Some(&(prev, _)) =
                raw[..i].iter().rev().find(|(_, p)| *p == "early_morning" || *p == "sunrise")
            {
                if when - prev < 14.0 * 3600.0 {
                    extra.push(((prev + when) / 2.0, "late_morning"));
                }
            }
        } else if phase == "afternoon" {
            if let Some(&(next, _)) =
                raw[i + 1..].iter().find(|(_, p)| *p == "sunset" || *p == "evening_twilight")
            {
                if next - when < 14.0 * 3600.0 {
                    extra.push(((when + next) / 2.0, "late_afternoon"));
                }
            }
        }
    }
    raw.extend(extra);
    raw.sort_by(|a, b| a.0.total_cmp(&b.0));
    clean(raw)
}

/// Drop events that would make time run backwards (overlapping windows on extreme days).
fn clean(raw: Vec<(f64, &'static str)>) -> Vec<Event> {
    let count = PHASES.len();
    let mut out: Vec<Event> = Vec::new();
    for (when, phase) in raw {
        if let Some(last) = out.last() {
            if last.phase == phase {
                continue;
            }
            let prev = phases::index_of(last.phase).unwrap();
            let cur = phases::index_of(phase).unwrap();
            let back = (prev + count - cur) % count;
            // A step back of 1-3 phases means windows overlap (e.g. the noon window starting before
            // the golden hour ends). Going straight from morning to evening twilight/night is a real
            // short polar day, so it stays.
            let short_day = matches!(last.phase, "morning_twilight" | "sunrise")
                && matches!(phase, "evening_twilight" | "night");
            if (1..=3).contains(&back) && !short_day {
                continue;
            }
        }
        out.push(Event { when: to_dt(when), phase });
    }
    out
}

pub fn parse_hhmm(text: &str) -> Option<NaiveTime> {
    NaiveTime::parse_from_str(text.trim(), "%H:%M").ok()
}

/// Events for fixed local sunrise/sunset times, laid out like the solar ones.
pub fn manual_events(sunrise: &str, sunset: &str, around: DateTime<Utc>, days: i64) -> Vec<Event> {
    let sr_t = parse_hhmm(sunrise).unwrap_or(NaiveTime::from_hms_opt(7, 0, 0).unwrap());
    let ss_t = parse_hhmm(sunset).unwrap_or(NaiveTime::from_hms_opt(17, 30, 0).unwrap());
    let local_around = around.with_timezone(&Local);
    let mut raw: Vec<(f64, &'static str)> = Vec::new();
    for offset in -(days + 1)..=(days + 1) {
        let day = (local_around + Duration::days(offset)).date_naive();
        let to_ts = |t: NaiveTime| -> Option<f64> {
            Local.from_local_datetime(&day.and_time(t)).earliest().map(|d| d.timestamp() as f64)
        };
        let (Some(sr), Some(mut ss)) = (to_ts(sr_t), to_ts(ss_t)) else { continue };
        if ss <= sr {
            ss += 86400.0;
        }
        let noon = (sr + ss) / 2.0;
        let early = sr + 3600.0;
        let afternoon = noon + NOON_HALF_WIDTH;
        let sunset_start = ss - 3600.0;
        for (when, phase) in [
            (sr - 45.0 * 60.0, "morning_twilight"),
            (sr, "sunrise"),
            (early, "early_morning"),
            ((early + noon - NOON_HALF_WIDTH) / 2.0, "late_morning"),
            (noon - NOON_HALF_WIDTH, "noon"),
            (afternoon, "afternoon"),
            ((afternoon + sunset_start) / 2.0, "late_afternoon"),
            (sunset_start, "sunset"),
            (ss, "evening_twilight"),
            (ss + 45.0 * 60.0, "night"),
            (noon + 43200.0 - MIDNIGHT_LEAD, "midnight"),
        ] {
            raw.push((when, phase));
        }
    }
    raw.sort_by(|a, b| a.0.total_cmp(&b.0));
    let span = days as f64 * 86400.0 + 43200.0;
    let c = around.timestamp() as f64;
    clean(raw.into_iter().filter(|(w, _)| (c - span..=c + span).contains(w)).collect())
}

pub fn events_for(cfg: &Config, around: DateTime<Utc>, days: i64) -> Vec<Event> {
    match (cfg.latitude, cfg.longitude) {
        (Some(lat), Some(lon)) => solar_events(lat, lon, around, days),
        // No location yet: a typical mid-latitude day until the user enters a ZIP code.
        _ => manual_events("07:00", "17:30", around, days),
    }
}

// ---------------------------------------------------------------------------------------------
// The timeline: one local day as 11 boundaries, in minutes after local midnight.
//   b[0] = morning twilight starts (midnight ends) ... b[9] = night starts,
//   b[10] = midnight starts (it wraps round: 00:00..b[0] and b[10]..24:00).
// ---------------------------------------------------------------------------------------------

pub type Bounds = [u32; 11];

fn local_minute(t: DateTime<Local>) -> u32 {
    use chrono::Timelike;
    t.hour() * 60 + t.minute()
}

/// Where the sun puts each time of day today (local calendar day of `now`).
pub fn sun_bounds(cfg: &Config, now: DateTime<Utc>) -> Bounds {
    let evs = today(cfg, now);
    let mut found: [Option<u32>; 11] = [None; 11];
    for ev in &evs {
        let Some(i) = phases::index_of(ev.phase) else { continue };
        let m = local_minute(ev.when.with_timezone(&Local));
        if i == 0 {
            // midnight: the start late in the evening (an early-morning one means it began
            // before 00:00 or straddles it; treat as starting at 24:00).
            if m >= 12 * 60 {
                found[10] = Some(m);
            }
        } else if found[i - 1].is_none() {
            found[i - 1] = Some(m);
        }
    }
    let mut b = [0u32; 11];
    b[10] = found[10].unwrap_or(1440);
    for k in (0..10).rev() {
        b[k] = found[k].unwrap_or(b[k + 1]);
    }
    for k in 1..11 {
        b[k] = b[k].max(b[k - 1]);
    }
    b
}

/// Close up the removed times of day so they keep no width. A run of removed neighbours closes
/// up as one, at its middle (closing them up one by one would bring one back). Midnight wraps
/// round the day, so a run that includes it closes up at 00:00 and 24:00. If every time of day
/// is removed, the removals are ignored. `ui/app.js` (collapseAll) does the same; keep them in step.
pub fn collapse_removed(b: &mut Bounds, removed: &[usize]) {
    let mut gone = [false; 11];
    for &j in removed {
        if j < 11 {
            gone[j] = true;
        }
    }
    if gone.iter().all(|&g| g) || !gone.iter().any(|&g| g) {
        return;
    }
    if gone[0] {
        b[0] = 0;
        b[10] = 1440;
        // Removed times right after midnight start (and end) at 00:00...
        let mut j = 1;
        while j <= 10 && gone[j] {
            b[j] = 0;
            j += 1;
        }
        // ...and the ones right before it at 24:00.
        let mut j = 10;
        while j >= 1 && gone[j] {
            b[j - 1] = 1440;
            j -= 1;
        }
    }
    let mut s = 1;
    while s <= 10 {
        if !gone[s] {
            s += 1;
            continue;
        }
        let mut e = s;
        while e < 10 && gone[e + 1] {
            e += 1;
        }
        // A run touching midnight was closed up above.
        if !(gone[0] && (s == 1 || e == 10)) {
            let mid = (b[s - 1] + b[e]) / 2;
            for k in s - 1..=e {
                b[k] = mid;
            }
        }
        s = e + 1;
    }
}

/// The timeline in use today: hand-set times or the sun's, with removed times closed up.
pub fn bounds(cfg: &Config, now: DateTime<Utc>) -> Bounds {
    let mut b = match <[u32; 11]>::try_from(cfg.custom_times.as_slice()) {
        Ok(c) => c,
        Err(_) => sun_bounds(cfg, now),
    };
    b[0] = b[0].min(1440);
    for k in 1..11 {
        b[k] = b[k].clamp(b[k - 1], 1440);
    }
    collapse_removed(&mut b, &cfg.removed);
    b
}

/// The sun's timeline with the user's removals applied ("Match the sun again").
pub fn sun_bounds_with_removed(cfg: &Config, now: DateTime<Utc>) -> Bounds {
    let mut b = sun_bounds(cfg, now);
    collapse_removed(&mut b, &cfg.removed);
    b
}

/// Start and end minute of time of day `j` (for midnight, the evening part when it is the
/// bigger one).
pub fn span(b: &Bounds, j: usize) -> (u32, u32) {
    match j {
        0 => (0, b[0]),
        10 => (b[9], b[10]),
        _ => (b[j - 1], b[j]),
    }
}

#[allow(dead_code)] // kept for the tray and tests
pub fn width_of(b: &Bounds, j: usize) -> u32 {
    if j == 0 {
        b[0] + (1440 - b[10])
    } else {
        b[j] - b[j - 1]
    }
}

#[allow(dead_code)] // kept for the tray and tests
pub fn center_of(b: &Bounds, j: usize) -> f32 {
    if j == 0 {
        if b[0] >= 1440 - b[10] {
            b[0] as f32 / 2.0
        } else {
            (b[10] + 1440) as f32 / 2.0
        }
    } else {
        (b[j - 1] + b[j]) as f32 / 2.0
    }
}

/// Which time of day is showing at a minute of the day.
pub fn phase_at(b: &Bounds, minute: f32) -> usize {
    let t = minute.rem_euclid(1440.0);
    if t >= b[10] as f32 || t < b[0] as f32 {
        return 0;
    }
    for j in 1..11 {
        let (s, e) = span(b, j);
        if t >= s as f32 && t < e as f32 {
            return j;
        }
    }
    0
}

fn local_at(date: chrono::NaiveDate, minute: u32) -> Option<DateTime<Utc>> {
    let base = date.and_hms_opt(0, 0, 0)?;
    let dt = base + Duration::minutes(minute as i64);
    Local.from_local_datetime(&dt).earliest().map(|d| d.with_timezone(&Utc))
}

/// (phase now, time of the next change).
pub fn current(cfg: &Config, now: DateTime<Utc>) -> (&'static str, Option<DateTime<Utc>>) {
    let local = now.with_timezone(&Local);
    let m = local_minute(local);
    let b = bounds(cfg, now);
    let idx = phase_at(&b, m as f32 + 0.5);
    let mut next = None;
    'outer: for offset in 0..2i64 {
        let date = (local + Duration::days(offset)).date_naive();
        let day_b = if offset == 0 { b } else { bounds(cfg, now + Duration::days(1)) };
        let mut cands: Vec<u32> = day_b.to_vec();
        cands.push(1440);
        cands.sort_unstable();
        for c in cands {
            if (offset == 0 && c <= m) || c >= 1440 {
                continue;
            }
            if phase_at(&day_b, c as f32 + 0.5) != idx {
                next = local_at(date, c);
                break 'outer;
            }
        }
    }
    (PHASES[idx].key, next)
}

/// Phase starts during today's local calendar day, led by the phase running at 00:00.
pub fn today(cfg: &Config, now: DateTime<Utc>) -> Vec<Event> {
    let local = now.with_timezone(&Local);
    let day_start = Local
        .from_local_datetime(&local.date_naive().and_hms_opt(0, 0, 0).unwrap())
        .earliest()
        .map(|d| d.with_timezone(&Utc))
        .unwrap_or(now);
    let day_end = day_start + Duration::days(1);
    let evs = events_for(cfg, now, 1);
    let mut out: Vec<Event> = Vec::new();
    if let Some(before) = evs.iter().filter(|e| e.when < day_start).last() {
        out.push(Event { when: day_start, phase: before.phase });
    }
    out.extend(evs.into_iter().filter(|e| e.when >= day_start && e.when < day_end));
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn at(s: &str) -> DateTime<Utc> {
        DateTime::parse_from_rfc3339(s).unwrap().with_timezone(&Utc)
    }

    fn find(evs: &[Event], phase: &str) -> DateTime<Utc> {
        evs.iter().find(|e| e.phase == phase).unwrap().when
    }

    #[test]
    fn new_york_winter_matches_published_times() {
        // NOAA: 2026-12-18 New York sunrise 07:14 EST (12:14Z), sunset 16:30 EST (21:30Z).
        let evs = solar_events(40.7128, -74.006, at("2026-12-18T17:00:00Z"), 0);
        let sr = find(&evs, "sunrise");
        let ss = find(&evs, "evening_twilight");
        assert!((sr - at("2026-12-18T12:14:00Z")).num_minutes().abs() <= 2, "{sr}");
        assert!((ss - at("2026-12-18T21:30:00Z")).num_minutes().abs() <= 2, "{ss}");
    }

    #[test]
    fn all_eleven_phases_in_order_mid_latitude() {
        let evs = solar_events(40.7128, -74.006, at("2026-12-18T12:00:00Z"), 1);
        let order: Vec<&str> = evs.iter().map(|e| e.phase).collect();
        let start = order.iter().position(|p| *p == "midnight").unwrap();
        let day: Vec<&str> = order[start..start + 11].to_vec();
        let expected: Vec<&str> = PHASES.iter().map(|p| p.key).collect();
        assert_eq!(day, expected);
    }

    #[test]
    fn polar_night_skips_daytime() {
        let evs = solar_events(71.29, -156.79, at("2026-12-21T22:00:00Z"), 0);
        assert!(evs.iter().all(|e| !matches!(e.phase, "sunrise" | "noon" | "sunset")));
        assert!(evs.iter().any(|e| e.phase == "morning_twilight"));
        assert!(evs.iter().any(|e| e.phase == "night"));
    }

    #[test]
    fn midnight_sun_has_no_midnight_phase() {
        let evs = solar_events(69.65, 18.96, at("2026-06-21T10:00:00Z"), 1);
        assert!(evs.iter().all(|e| e.phase != "midnight" && e.phase != "night"));
    }

    #[test]
    fn default_day_lays_out_all_phases() {
        let evs = manual_events("07:00", "17:30", Utc::now(), 1);
        for p in PHASES.iter() {
            assert!(evs.iter().any(|e| e.phase == p.key), "missing {}", p.key);
        }
        assert!(evs.windows(2).all(|w| w[0].when < w[1].when));
    }

    #[test]
    fn current_reports_next_change_in_future() {
        let cfg = Config { latitude: Some(40.7), longitude: Some(-74.0), ..Config::default() };
        let now = at("2026-12-18T17:00:00Z");
        let (_, next) = current(&cfg, now);
        assert!(next.unwrap() > now);
    }

    #[test]
    fn bounds_are_ordered_and_removal_skips_a_phase() {
        let mut cfg = Config { latitude: Some(40.7), longitude: Some(-74.0), ..Config::default() };
        let now = at("2026-12-18T17:00:00Z");
        let b = bounds(&cfg, now);
        assert!(b.windows(2).all(|w| w[0] <= w[1]), "{b:?}");
        let noon = phases::index_of("noon").unwrap();
        cfg.removed = vec![noon];
        let b = bounds(&cfg, now);
        assert_eq!(width_of(&b, noon), 0);
        for m in (0..1440).step_by(5) {
            assert_ne!(phase_at(&b, m as f32), noon);
        }
        cfg.removed = vec![0];
        let b = bounds(&cfg, now);
        assert_eq!((b[0], b[10]), (0, 1440));
        assert_ne!(phase_at(&b, 0.0), 0);
    }

    /// The times of day that show at some minute of the day.
    fn live_phases(b: &Bounds) -> Vec<usize> {
        let mut seen: Vec<usize> = (0..1440).map(|m| phase_at(b, m as f32 + 0.5)).collect();
        seen.sort_unstable();
        seen.dedup();
        seen
    }

    /// The removed times never show, and every other time that showed still does (a neighbour
    /// takes over a removed time's minutes, so it can only grow).
    fn check_removed(before: &[usize], after: &[usize], removed: &[usize]) {
        for j in removed {
            assert!(!after.contains(j), "{j} still shows: {after:?}");
        }
        for j in before.iter().filter(|j| !removed.contains(j)) {
            assert!(after.contains(j), "{j} vanished: {after:?}");
        }
    }

    #[test]
    fn adjacent_removals_stay_removed() {
        let mut cfg = Config { latitude: Some(40.7), longitude: Some(-74.0), ..Config::default() };
        let now = at("2026-12-18T17:00:00Z");
        let sun = sun_bounds(&cfg, now);
        let plain = live_phases(&bounds(&cfg, now));
        let lm = phases::index_of("late_morning").unwrap();
        let noon = phases::index_of("noon").unwrap();
        for removed in [vec![lm, noon], vec![noon, lm]] {
            cfg.removed = removed.clone();
            let b = bounds(&cfg, now);
            assert!(b.windows(2).all(|w| w[0] <= w[1]), "{b:?}");
            assert_eq!((width_of(&b, lm), width_of(&b, noon)), (0, 0), "{b:?}");
            check_removed(&plain, &live_phases(&b), &removed);
            // Early morning and afternoon meet halfway across the gap.
            assert_eq!(b[lm - 1], (sun[lm - 1] + sun[noon]) / 2);
        }
    }

    #[test]
    fn removals_round_midnight_close_up_at_the_ends_of_the_day() {
        let mut cfg = Config { latitude: Some(40.7), longitude: Some(-74.0), ..Config::default() };
        let now = at("2026-12-18T17:00:00Z");
        let night = phases::index_of("night").unwrap();
        let dawn = phases::index_of("morning_twilight").unwrap();
        let plain = live_phases(&bounds(&cfg, now));
        cfg.removed = vec![night, 0, dawn];
        let b = bounds(&cfg, now);
        assert!(b.windows(2).all(|w| w[0] <= w[1]), "{b:?}");
        check_removed(&plain, &live_phases(&b), &cfg.removed);
        assert_eq!((b[0], b[1], b[9], b[10]), (0, 0, 1440, 1440), "{b:?}");
        // Midnight and night, in either order: night must not come back.
        for removed in [vec![night, 0], vec![0, night]] {
            cfg.removed = removed.clone();
            check_removed(&plain, &live_phases(&bounds(&cfg, now)), &removed);
        }
    }

    #[test]
    fn removing_all_but_one_leaves_that_one_all_day() {
        let mut cfg = Config { latitude: Some(40.7), longitude: Some(-74.0), ..Config::default() };
        let now = at("2026-12-18T17:00:00Z");
        for keep in 0..11 {
            cfg.removed = (0..11).filter(|&j| j != keep).collect();
            let b = bounds(&cfg, now);
            assert!(b.windows(2).all(|w| w[0] <= w[1]), "{keep}: {b:?}");
            assert_eq!(live_phases(&b), vec![keep], "{keep}: {b:?}");
        }
    }

    #[test]
    fn removing_every_time_is_ignored() {
        let mut cfg = Config { latitude: Some(40.7), longitude: Some(-74.0), ..Config::default() };
        let now = at("2026-12-18T17:00:00Z");
        let plain = bounds(&cfg, now);
        cfg.removed = (0..11).collect();
        assert_eq!(bounds(&cfg, now), plain);
    }

    #[test]
    fn closing_up_again_changes_nothing() {
        // The window saves closed-up times as custom times, and they're closed up again on load.
        let cfg = Config { latitude: Some(40.7), longitude: Some(-74.0), ..Config::default() };
        let now = at("2026-12-18T17:00:00Z");
        for removed in [vec![4, 5], vec![10, 0, 1], vec![0, 3], vec![1, 2, 3, 7], vec![9, 10]] {
            let mut b = sun_bounds(&cfg, now);
            collapse_removed(&mut b, &removed);
            let once = b;
            collapse_removed(&mut b, &removed);
            assert_eq!(b, once, "{removed:?}");
        }
    }

    #[test]
    fn bad_custom_times_dont_panic() {
        let cfg = Config { custom_times: vec![5000, 10, 20, 30, 40, 50, 60, 70, 80, 90, 100], ..Config::default() };
        let b = bounds(&cfg, Utc::now());
        assert!(b.windows(2).all(|w| w[0] <= w[1]) && b[10] <= 1440, "{b:?}");
    }

    #[test]
    fn custom_times_are_used() {
        let mut cfg = Config::default();
        cfg.custom_times = vec![360, 420, 480, 600, 660, 720, 840, 960, 1020, 1080, 1380];
        let b = bounds(&cfg, Utc::now());
        assert_eq!(phase_at(&b, 365.0), 1);
        assert_eq!(phase_at(&b, 1390.0), 0);
        assert_eq!(phase_at(&b, 100.0), 0);
        assert_eq!(phase_at(&b, 1100.0), 10);
    }
}
