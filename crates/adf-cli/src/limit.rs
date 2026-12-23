//! Remembers rate limits between runs.
//!
//! Every command is a new process, so without this each one would ask again
//! while Atlassian has already said when to come back. The files hold a time
//! and a site name, no secrets.

use crate::config::{self, slot, Access, App};
use crate::error::{fail, Code, Res};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

/// The longest wait inside a command. Above it the command fails instead.
pub const PATIENCE: u64 = 30;
/// Limits reset every hour. A longer block means a wrong clock or a bad
/// header, and must not lock the user out.
const LONGEST: u64 = 24 * 3600;

fn now() -> Duration {
    SystemTime::now().duration_since(UNIX_EPOCH).unwrap_or_default()
}

fn name(app: App) -> &'static str {
    if app == App::Jira { "jira" } else { "confluence" }
}

/// Seconds to wait according to a 429 answer, if it says so.
pub fn reported(retry_after: Option<&str>, reset: Option<&str>) -> Option<u64> {
    let after = retry_after.and_then(|v| v.trim().parse().ok());
    // A reset time in the past says nothing about how long to wait.
    after.or_else(|| reset.and_then(utc_seconds)?.checked_sub(now().as_secs()).filter(|s| *s > 0))
}

/// Save a block. Best effort: the command reports the limit in any case.
pub fn block(site: &str, app: App, reason: Option<&str>, secs: u64) {
    // This limit is about writes to one issue. Reading still works.
    let one_issue = reason.is_some_and(|r| r.contains("per-issue-on-write"));
    let who = if one_issue { slot(app, Access::Write) } else { name(app) };
    let until = (now() + Duration::from_secs(secs.min(LONGEST))).as_millis();
    // Another command may have been told a later time.
    if secs > 0 && saved(site, who).is_none_or(|old| old.as_millis() < until) {
        let _ = config::replace(&file(who), &format!("{until} {site}\n"));
    }
}

fn file(who: &str) -> String {
    format!("blocked.{who}")
}

/// The end of a saved block that is still running, as time since 1970.
fn saved(site: &str, who: &str) -> Option<Duration> {
    let s = std::fs::read_to_string(config::dir().ok()?.join(file(who))).ok()?;
    let (until, of) = s.trim().split_once(' ')?;
    let until = Duration::from_millis(until.parse().ok()?);
    let now = now();
    (of == site && until > now && until <= now + Duration::from_secs(LONGEST)).then_some(until)
}

fn until(site: &str, app: App, access: Access) -> Option<Duration> {
    let all = saved(site, name(app));
    if access == Access::Write { all.max(saved(site, slot(app, access))) } else { all }
}

/// Call before every request. Waits for the end of a short block and fails on
/// a long one, so nothing is sent before the time Atlassian gave.
pub fn check(site: &str, app: App, access: Access) -> Res<()> {
    let Some(end) = until(site, app, access) else { return Ok(()) };
    let left = end.saturating_sub(now());
    // A write is compared with the current text right before it is sent.
    // Waiting here would give others time to change that text.
    if access == Access::Read && left <= Duration::from_secs(PATIENCE) {
        std::thread::sleep(left + jitter());
        return Ok(());
    }
    let secs = left.as_millis().div_ceil(1000);
    fail(Code::RateLimit, format!("rate limit of {app:?} until {}; nothing was sent. Try again in {secs} s", clock(end)))
}

/// One line per running block, for `adf status`.
pub fn describe(site: &str) -> Vec<String> {
    [(App::Jira, Access::Read), (App::Jira, Access::Write), (App::Confluence, Access::Read)]
        .into_iter()
        .filter_map(|(app, access)| {
            let who = if access == Access::Write { slot(app, access) } else { name(app) };
            let what = if access == Access::Write { ", write" } else { "" };
            Some(format!("{app:?}{what}: rate limit until {}", clock(saved(site, who)?)))
        })
        .collect()
}

/// Keeps commands that wait for the same moment from starting together.
pub fn jitter() -> Duration {
    Duration::from_millis(u64::from(crate::vault::random::<1>()[0]) * 2)
}

fn clock(t: Duration) -> String {
    // Round up: at the time shown, the block is over.
    let s = t.as_millis().div_ceil(1000);
    format!("{:02}:{:02}:{:02} UTC", s / 3600 % 24, s / 60 % 60, s % 60)
}

/// `2026-01-01T15:00:00Z` as seconds since 1970. Seconds may be missing or
/// have a fraction. Atlassian sends UTC; anything else is not understood.
fn utc_seconds(s: &str) -> Option<u64> {
    let (date, time) = s.trim().strip_suffix('Z')?.split_once('T')?;
    let numbers = |s: &str, sep| s.split(sep).map(|p| p.parse::<u64>().ok()).collect::<Option<Vec<_>>>();
    let [y, m, d] = numbers(date, '-')?[..] else { return None };
    let (h, min, sec) = match numbers(time.split('.').next()?, ':')?[..] {
        [h, min] => (h, min, 0),
        [h, min, sec] => (h, min, sec),
        _ => return None,
    };
    if !(1970..=9999).contains(&y) || !(1..=12).contains(&m) || !(1..=31).contains(&d) || h > 23 || min > 59 || sec > 60 {
        return None;
    }
    // Count years from March, so the leap day is the last day of a year.
    let (y, m) = if m > 2 { (y, m - 3) } else { (y - 1, m + 9) };
    let days = y * 365 + y / 4 - y / 100 + y / 400 + (m * 153 + 2) / 5 + d - 1 - 719_468;
    Some(days * 86_400 + h * 3600 + min * 60 + sec)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_reset_times() {
        assert_eq!(utc_seconds("1970-01-01T00:00:00Z"), Some(0));
        assert_eq!(utc_seconds("2000-02-29T12:00Z"), Some(951_825_600));
        assert_eq!(utc_seconds("2025-10-08T15:00:00.123Z"), Some(1_759_935_600));
        for s in ["", "soon", "2025-10-08", "2025-13-08T15:00:00Z", "2025-10-08T15:00:00+02:00", "1-1-1T1:1Z"] {
            assert_eq!(utc_seconds(s), None, "{s}");
        }
    }

    #[test]
    fn retry_after_goes_first() {
        assert_eq!(reported(Some("1847"), Some("2999-01-01T00:00:00Z")), Some(1847));
        assert!(reported(None, Some("2999-01-01T00:00:00Z")).is_some_and(|s| s > 1_000_000));
        assert_eq!(reported(None, Some("2020-01-01T00:00:00Z")), None);
        assert_eq!(reported(Some("later"), None), None);
    }

    #[test]
    fn clock_rounds_up() {
        assert_eq!(clock(Duration::from_millis(1_759_935_599_001)), "15:00:00 UTC");
    }
}
