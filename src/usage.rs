use serde::Deserialize;
use std::env;
use std::io::Read;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::{Mutex, OnceLock};
use std::thread;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

const COMMAND_TIMEOUT: Duration = Duration::from_secs(15);

static CACHED_AGY_BIN: OnceLock<Mutex<Option<PathBuf>>> = OnceLock::new();

#[inline]
pub fn unix_now() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs() as i64)
        .unwrap_or(0)
}

#[derive(Debug, Clone, PartialEq)]
pub enum QuotaWindow {
    FiveHour,
    Weekly,
    Other(String),
}

impl QuotaWindow {
    #[inline]
    pub fn label(&self) -> &str {
        match self {
            QuotaWindow::FiveHour => "5h",
            QuotaWindow::Weekly => "7d",
            QuotaWindow::Other(s) => s.as_str(),
        }
    }

    #[inline]
    fn sort_key(&self) -> u8 {
        match self {
            QuotaWindow::FiveHour => 0,
            QuotaWindow::Weekly => 1,
            QuotaWindow::Other(_) => 2,
        }
    }
}

#[derive(Debug, Clone)]
pub struct QuotaBucket {
    #[allow(dead_code)]
    pub id: String,
    pub window: QuotaWindow,
    /// Fraction remaining in `[0.0, 1.0]`.
    pub remaining_fraction: f64,
    /// Reset timestamp as UTC Unix seconds.
    pub reset_unix: Option<i64>,
}

impl QuotaBucket {
    #[inline]
    pub fn remaining_percent(&self) -> f64 {
        (self.remaining_fraction.clamp(0.0, 1.0) * 1000.0).round() / 10.0
    }

    #[inline]
    pub fn used_percent(&self) -> f64 {
        ((1.0 - self.remaining_fraction.clamp(0.0, 1.0)) * 1000.0).round() / 10.0
    }

    pub fn countdown_text(&self, now_unix: i64) -> String {
        let Some(reset) = self.reset_unix else {
            return "—".to_string();
        };
        let secs = reset - now_unix;
        if secs <= 0 {
            return "resetting…".to_string();
        }
        format_duration(secs)
    }

    /// Returns how many seconds until this bucket's displayed countdown text changes.
    #[inline]
    pub fn next_change_secs(&self, now_unix: i64) -> Option<u64> {
        let secs = self.reset_unix? - now_unix;
        if secs <= 0 {
            Some(5)
        } else if secs < 3_600 {
            // Shows seconds (`Xm XXs` or `Xs`), update every 1s.
            Some(1)
        } else {
            // Shows hours/minutes (`Xh XXm` or `Xd Xh`), align to next minute boundary.
            let rem = (secs % 60) as u64;
            Some(if rem == 0 { 60 } else { rem })
        }
    }
}

#[derive(Debug, Clone)]
pub struct ModelGroup {
    pub name: String,
    pub buckets: Vec<QuotaBucket>,
}

#[derive(Debug, Clone)]
pub struct UsageSnapshot {
    pub groups: Vec<ModelGroup>,
    pub fetched_at_unix: i64,
    pub source: &'static str,
}

impl UsageSnapshot {
    pub fn demo() -> Self {
        let now = unix_now();
        Self {
            groups: vec![
                ModelGroup {
                    name: "Gemini Models".to_string(),
                    buckets: vec![
                        QuotaBucket {
                            id: "gemini-5h".to_string(),
                            window: QuotaWindow::FiveHour,
                            remaining_fraction: 0.68,
                            reset_unix: Some(now + 142 * 60),
                        },
                        QuotaBucket {
                            id: "gemini-weekly".to_string(),
                            window: QuotaWindow::Weekly,
                            remaining_fraction: 0.44,
                            reset_unix: Some(now + 86 * 3_600),
                        },
                    ],
                },
                ModelGroup {
                    name: "Claude & GPT".to_string(),
                    buckets: vec![
                        QuotaBucket {
                            id: "claude-5h".to_string(),
                            window: QuotaWindow::FiveHour,
                            remaining_fraction: 0.92,
                            reset_unix: Some(now + 275 * 60),
                        },
                        QuotaBucket {
                            id: "claude-weekly".to_string(),
                            window: QuotaWindow::Weekly,
                            remaining_fraction: 0.19,
                            reset_unix: Some(now + 41 * 3_600),
                        },
                    ],
                },
            ],
            fetched_at_unix: now,
            source: "demo",
        }
    }

    /// Optimal seconds until the next UI repaint is needed for any countdown label.
    pub fn next_repaint_secs(&self, now_unix: i64) -> u64 {
        self.groups
            .iter()
            .flat_map(|g| g.buckets.iter())
            .filter_map(|b| b.next_change_secs(now_unix))
            .min()
            .unwrap_or(60)
            .clamp(1, 60)
    }
}

#[derive(Debug, Clone)]
pub struct UsageError {
    pub message: String,
    pub detail: Option<String>,
}

pub fn format_duration(total_secs: i64) -> String {
    let secs = total_secs.max(0);
    let days = secs / 86_400;
    let hours = (secs % 86_400) / 3_600;
    let mins = (secs % 3_600) / 60;
    let rem_secs = secs % 60;

    if days > 0 {
        format!("{days}d {hours}h")
    } else if hours > 0 {
        format!("{hours}h {mins:02}m")
    } else if mins > 0 {
        format!("{mins}m {rem_secs:02}s")
    } else {
        format!("{rem_secs}s")
    }
}

/// Zero-dependency RFC 3339 UTC/offset timestamp parser returning Unix seconds.
/// Supports `YYYY-MM-DDTHH:MM:SS(.frac)?(Z|[+-]HH:MM)`.
pub fn parse_rfc3339_unix(s: &str) -> Option<i64> {
    let b = s.trim().as_bytes();
    if b.len() < 20 || b[4] != b'-' || b[7] != b'-' || (b[10] != b'T' && b[10] != b't' && b[10] != b' ') {
        return None;
    }
    if b[13] != b':' || b[16] != b':' {
        return None;
    }

    let year = parse_digits(&b[0..4])? as i64;
    let month = parse_digits(&b[5..7])? as i64;
    let day = parse_digits(&b[8..10])? as i64;
    let hour = parse_digits(&b[11..13])? as i64;
    let min = parse_digits(&b[14..16])? as i64;
    let sec = parse_digits(&b[17..19])? as i64;

    if !(1..=12).contains(&month)
        || day < 1
        || day > days_in_month(year, month)
        || hour > 23
        || min > 59
        || sec > 60
    {
        return None;
    }

    // Skip optional fractional seconds.
    let mut i = 19;
    if i < b.len() && b[i] == b'.' {
        i += 1;
        while i < b.len() && b[i].is_ascii_digit() {
            i += 1;
        }
    }

    // Parse timezone offset (`Z` or `+HH:MM` / `-HH:MM`).
    let offset_secs: i64 = if i < b.len() && (b[i] == b'Z' || b[i] == b'z') {
        0
    } else if i + 6 <= b.len() && (b[i] == b'+' || b[i] == b'-') && b[i + 3] == b':' {
        let sign = if b[i] == b'+' { 1_i64 } else { -1_i64 };
        let tz_h = parse_digits(&b[i + 1..i + 3])? as i64;
        let tz_m = parse_digits(&b[i + 4..i + 6])? as i64;
        if tz_h > 23 || tz_m > 59 {
            return None;
        }
        sign * (tz_h * 3_600 + tz_m * 60)
    } else {
        return None;
    };

    let days = days_from_civil(year, month, day);
    Some(days * 86_400 + hour * 3_600 + min * 60 + sec - offset_secs)
}

#[inline]
fn days_in_month(year: i64, month: i64) -> i64 {
    match month {
        1 | 3 | 5 | 7 | 8 | 10 | 12 => 31,
        4 | 6 | 9 | 11 => 30,
        2 => {
            let leap = (year % 4 == 0 && year % 100 != 0) || year % 400 == 0;
            if leap { 29 } else { 28 }
        }
        _ => 0,
    }
}

#[inline]
fn parse_digits(bytes: &[u8]) -> Option<u32> {
    let mut val = 0u32;
    for &c in bytes {
        if !c.is_ascii_digit() {
            return None;
        }
        val = val * 10 + (c - b'0') as u32;
    }
    Some(val)
}

/// Howard Hinnant's `days_from_civil`: days since 1970-01-01.
#[inline]
fn days_from_civil(y: i64, m: i64, d: i64) -> i64 {
    let y = y - i64::from(m <= 2);
    let era = y.div_euclid(400);
    let yoe = y - era * 400;
    let mp = m + if m > 2 { -3 } else { 9 };
    let doy = (153 * mp + 2) / 5 + d - 1;
    let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
    era * 146_097 + doe - 719_468
}

/// Discover `agy` even when launched from Finder on macOS with a minimal PATH,
/// caching the resolved path to avoid repeated `stat()` syscalls.
pub fn find_agy_binary() -> Option<PathBuf> {
    let cell = CACHED_AGY_BIN.get_or_init(|| Mutex::new(None));
    if let Ok(guard) = cell.lock() {
        if let Some(ref cached) = *guard {
            if cached.is_file() {
                return Some(cached.clone());
            }
        }
    }

    let found = probe_agy_binary();
    if let Some(ref p) = found {
        if let Ok(mut guard) = cell.lock() {
            *guard = Some(p.clone());
        }
    }
    found
}

fn probe_agy_binary() -> Option<PathBuf> {
    if let Ok(explicit) = env::var("AGY_BIN") {
        let p = PathBuf::from(explicit);
        if p.is_file() {
            return Some(p);
        }
    }

    if let Some(path_var) = env::var_os("PATH") {
        for dir in env::split_paths(&path_var) {
            let candidate = dir.join("agy");
            if candidate.is_file() {
                return Some(candidate);
            }
        }
    }

    let mut extra_dirs = vec![
        PathBuf::from("/opt/homebrew/bin"),
        PathBuf::from("/usr/local/bin"),
        PathBuf::from("/usr/bin"),
    ];
    if let Some(home) = env::var_os("HOME") {
        let h = PathBuf::from(home);
        extra_dirs.push(h.join(".local/bin"));
        extra_dirs.push(h.join(".antigravity/bin"));
        extra_dirs.push(h.join(".agy/bin"));
        extra_dirs.push(h.join(".cargo/bin"));
    }

    extra_dirs
        .into_iter()
        .map(|d| d.join("agy"))
        .find(|p| p.is_file())
}

fn looks_like_unknown_subcommand(err: &UsageError) -> bool {
    let text = err.detail.as_deref().unwrap_or("").to_ascii_lowercase();
    text.contains("unknown")
        || text.contains("unrecognized")
        || text.contains("invalid subcommand")
        || text.contains("unexpected argument")
}

const AUTH_TIMEOUT: Duration = Duration::from_secs(120);

/// Run the official `agy login` flow (opens browser OAuth directly; app never sees credentials).
pub fn login_with_agy() -> Result<(), UsageError> {
    let agy_path = find_agy_binary().ok_or_else(|| UsageError {
        message: "agy CLI not found".to_string(),
        detail: Some("Install Antigravity CLI or set AGY_BIN".to_string()),
    })?;
    run_command(&agy_path, &["login"], AUTH_TIMEOUT).map(|_| ())
}

/// Run the official `agy logout` command to clear saved credentials from the system keyring.
pub fn logout_with_agy() -> Result<(), UsageError> {
    let agy_path = find_agy_binary().ok_or_else(|| UsageError {
        message: "agy CLI not found".to_string(),
        detail: Some("Install Antigravity CLI or set AGY_BIN".to_string()),
    })?;
    run_command(&agy_path, &["logout"], COMMAND_TIMEOUT).map(|_| ())
}

/// Execute `agy usage --json` (falling back to `agy -p /usage --output-format json`
/// only when the installed `agy` CLI is too old to support the `usage` subcommand).
pub fn fetch_usage() -> Result<UsageSnapshot, UsageError> {
    let agy_path = find_agy_binary().ok_or_else(|| UsageError {
        message: "agy CLI not found".to_string(),
        detail: Some("Install Antigravity CLI or set AGY_BIN".to_string()),
    })?;

    match run_command(&agy_path, &["usage", "--json"], COMMAND_TIMEOUT) {
        Ok(stdout) => parse_usage_json(&stdout, unix_now()),
        Err(first_err) => {
            if looks_like_unknown_subcommand(&first_err) {
                if let Ok(fallback_out) = run_command(
                    &agy_path,
                    &["-p", "/usage", "--output-format", "json"],
                    COMMAND_TIMEOUT,
                ) {
                    return parse_usage_json(&fallback_out, unix_now());
                }
            }
            Err(first_err)
        }
    }
}

fn run_command(bin: &Path, args: &[&str], timeout: Duration) -> Result<String, UsageError> {
    let mut child = Command::new(bin)
        .args(args)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .map_err(|e| UsageError {
            message: "Failed to run agy".to_string(),
            detail: Some(e.to_string()),
        })?;

    let deadline = Instant::now() + timeout;
    let status = loop {
        match child.try_wait() {
            Ok(Some(status)) => break status,
            Ok(None) => {
                if Instant::now() >= deadline {
                    let _ = child.kill();
                    let _ = child.wait();
                    return Err(UsageError {
                        message: "agy usage timed out".to_string(),
                        detail: Some(format!("Exceeded {}s limit", timeout.as_secs())),
                    });
                }
                thread::sleep(Duration::from_millis(50));
            }
            Err(e) => {
                let _ = child.kill();
                let _ = child.wait();
                return Err(UsageError {
                    message: "Failed waiting on agy".to_string(),
                    detail: Some(e.to_string()),
                });
            }
        }
    };

    let mut stdout_buf = Vec::new();
    let mut stderr_buf = Vec::new();
    if let Some(mut out) = child.stdout.take() {
        let _ = out.read_to_end(&mut stdout_buf);
    }
    if let Some(mut err) = child.stderr.take() {
        let _ = err.read_to_end(&mut stderr_buf);
    }

    if !status.success() {
        let stderr = String::from_utf8_lossy(&stderr_buf);
        let stdout = String::from_utf8_lossy(&stdout_buf);
        let detail = if !stderr.trim().is_empty() {
            Some(truncate(stderr.trim(), 160))
        } else if !stdout.trim().is_empty() {
            Some(truncate(stdout.trim(), 160))
        } else {
            status.code().map(|c| format!("exit code {c}"))
        };
        return Err(UsageError {
            message: "agy usage returned an error".to_string(),
            detail,
        });
    }

    Ok(String::from_utf8_lossy(&stdout_buf).into_owned())
}

fn truncate(s: &str, max_chars: usize) -> String {
    let first_line = s.lines().next().unwrap_or(s);
    if first_line.chars().count() <= max_chars {
        first_line.to_string()
    } else {
        let mut out: String = first_line.chars().take(max_chars.saturating_sub(1)).collect();
        out.push('…');
        out
    }
}

// --- Serde schema matching `agy usage --json` ---

#[derive(Deserialize)]
struct RawEnvelope {
    status: Option<String>,
    command: Option<RawCommand>,
    data: Option<RawUsageData>,
    groups: Option<Vec<RawGroup>>,
}

#[derive(Deserialize)]
struct RawCommand {
    data: Option<RawUsageData>,
}

#[derive(Deserialize)]
struct RawUsageData {
    groups: Option<Vec<RawGroup>>,
}

#[derive(Deserialize)]
struct RawGroup {
    name: String,
    buckets: Vec<RawBucket>,
}

#[derive(Deserialize)]
struct RawBucket {
    id: Option<String>,
    window: Option<String>,
    remaining_fraction: Option<f64>,
    remaining_percent: Option<f64>,
    reset_time: Option<String>,
}

pub fn parse_usage_json(raw: &str, fetched_at_unix: i64) -> Result<UsageSnapshot, UsageError> {
    let env: RawEnvelope = serde_json::from_str(raw.trim()).map_err(|e| UsageError {
        message: "Could not parse agy JSON".to_string(),
        detail: Some(truncate(&e.to_string(), 140)),
    })?;

    if let Some(status) = env.status.as_deref() {
        if !status.eq_ignore_ascii_case("SUCCESS") && !status.eq_ignore_ascii_case("OK") {
            return Err(UsageError {
                message: format!("agy status: {status}"),
                detail: Some("Sign in to Antigravity (not API key)".to_string()),
            });
        }
    }

    let raw_groups = env
        .command
        .and_then(|c| c.data)
        .and_then(|d| d.groups)
        .or_else(|| env.data.and_then(|d| d.groups))
        .or(env.groups)
        .ok_or_else(|| UsageError {
            message: "No quota groups in response".to_string(),
            detail: Some("Account may be on API key or Enterprise billing".to_string()),
        })?;

    let mut groups = Vec::with_capacity(raw_groups.len());
    for g in raw_groups {
        let mut buckets = Vec::with_capacity(g.buckets.len());
        for b in g.buckets {
            let remaining_fraction = if let Some(frac) = b.remaining_fraction {
                frac
            } else if let Some(pct) = b.remaining_percent {
                pct / 100.0
            } else {
                continue;
            };

            let window_raw = b.window.unwrap_or_default().to_ascii_lowercase();
            let id_raw = b.id.unwrap_or_default();
            let window = match window_raw.as_str() {
                "5h" | "5_hour" | "five_hour" | "five-hour" => QuotaWindow::FiveHour,
                "weekly" | "7d" | "week" | "1w" => QuotaWindow::Weekly,
                _ => {
                    let id_lower = id_raw.to_ascii_lowercase();
                    if id_lower.contains("5h") || id_lower.contains("five") {
                        QuotaWindow::FiveHour
                    } else if id_lower.contains("week") || id_lower.contains("7d") {
                        QuotaWindow::Weekly
                    } else if !window_raw.is_empty() {
                        QuotaWindow::Other(window_raw)
                    } else {
                        QuotaWindow::Other("quota".to_string())
                    }
                }
            };

            let reset_unix = b.reset_time.as_deref().and_then(parse_rfc3339_unix);

            buckets.push(QuotaBucket {
                id: id_raw,
                window,
                remaining_fraction,
                reset_unix,
            });
        }

        buckets.sort_by_key(|b| b.window.sort_key());
        if !buckets.is_empty() {
            groups.push(ModelGroup {
                name: shorten_group_name(&g.name),
                buckets,
            });
        }
    }

    if groups.is_empty() {
        return Err(UsageError {
            message: "No model quotas reported".to_string(),
            detail: None,
        });
    }

    Ok(UsageSnapshot {
        groups,
        fetched_at_unix,
        source: "agy",
    })
}

fn shorten_group_name(name: &str) -> String {
    let trimmed = name.trim();
    if trimmed.eq_ignore_ascii_case("Claude and GPT models")
        || trimmed.eq_ignore_ascii_case("Claude and GPT")
    {
        "Claude & GPT".to_string()
    } else if trimmed.eq_ignore_ascii_case("Gemini models") {
        "Gemini Models".to_string()
    } else {
        trimmed.to_string()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_verified_agy_usage_envelope() {
        let json = r#"{
            "conversation_id": "",
            "status": "SUCCESS",
            "duration_seconds": 0,
            "num_turns": 0,
            "command": {
                "name": "usage",
                "data": {
                    "groups": [
                        {
                            "name": "Gemini Models",
                            "buckets": [
                                {
                                    "id": "gemini-weekly",
                                    "window": "weekly",
                                    "remaining_fraction": 0.70,
                                    "reset_time": "2027-01-03T12:00:00Z"
                                },
                                {
                                    "id": "gemini-5h",
                                    "window": "5h",
                                    "remaining_fraction": 0.43,
                                    "reset_time": "2026-12-30T19:30:00Z"
                                }
                            ]
                        },
                        {
                            "name": "Claude and GPT models",
                            "buckets": [
                                {
                                    "id": "claude-weekly",
                                    "window": "weekly",
                                    "remaining_fraction": 0.15,
                                    "reset_time": "2027-01-02T00:00:00Z"
                                },
                                {
                                    "id": "claude-5h",
                                    "window": "5h",
                                    "remaining_fraction": 0.90,
                                    "reset_time": "2026-12-30T20:00:00Z"
                                }
                            ]
                        }
                    ]
                }
            }
        }"#;

        let now = parse_rfc3339_unix("2026-12-30T16:00:00Z").unwrap();
        let snap = parse_usage_json(json, now).expect("should parse");
        assert_eq!(snap.groups.len(), 2);

        let gemini = &snap.groups[0];
        assert_eq!(gemini.name, "Gemini Models");
        assert_eq!(gemini.buckets[0].window, QuotaWindow::FiveHour);
        assert_eq!(gemini.buckets[0].remaining_percent(), 43.0);
        assert_eq!(gemini.buckets[0].used_percent(), 57.0);
        assert_eq!(gemini.buckets[0].countdown_text(now), "3h 30m");
        assert_eq!(gemini.buckets[1].window, QuotaWindow::Weekly);
        assert_eq!(gemini.buckets[1].remaining_percent(), 70.0);
        assert_eq!(gemini.buckets[1].countdown_text(now), "3d 20h");

        let claude = &snap.groups[1];
        assert_eq!(claude.name, "Claude & GPT");
        assert_eq!(claude.buckets[0].remaining_percent(), 90.0);
        assert_eq!(claude.buckets[1].remaining_percent(), 15.0);
    }

    #[test]
    fn parses_rfc3339_with_fraction_and_offset() {
        let base = parse_rfc3339_unix("2026-12-30T16:00:00Z").unwrap();
        let with_offset = parse_rfc3339_unix("2026-12-30T18:00:00.123456+02:00").unwrap();
        assert_eq!(base, with_offset);
        assert_eq!(parse_rfc3339_unix("1970-01-01T00:00:00Z"), Some(0));
    }

    #[test]
    fn smart_repaint_interval_scales_with_countdown() {
        let now = 1_000_000;
        let b_far = QuotaBucket {
            id: "w".into(),
            window: QuotaWindow::Weekly,
            remaining_fraction: 0.5,
            reset_unix: Some(now + 7_200),
        };
        assert_eq!(b_far.next_change_secs(now), Some(60));

        let b_soon = QuotaBucket {
            id: "5h".into(),
            window: QuotaWindow::FiveHour,
            remaining_fraction: 0.5,
            reset_unix: Some(now + 125),
        };
        assert_eq!(b_soon.next_change_secs(now), Some(1));
    }

    #[test]
    fn handles_remaining_percent_fallback_and_direct_groups() {
        let json = r#"{
            "groups": [
                {
                    "name": "Gemini",
                    "buckets": [
                        { "id": "g-5h", "window": "five_hour", "remaining_percent": 82.5 }
                    ]
                }
            ]
        }"#;
        let snap = parse_usage_json(json, unix_now()).expect("should parse");
        assert_eq!(snap.groups[0].buckets[0].remaining_percent(), 82.5);
        assert_eq!(snap.groups[0].buckets[0].window, QuotaWindow::FiveHour);
    }

    #[test]
    fn formats_durations_compactly() {
        assert_eq!(format_duration(45), "45s");
        assert_eq!(format_duration(125), "2m 05s");
        assert_eq!(format_duration(7_380), "2h 03m");
        assert_eq!(format_duration(90_000), "1d 1h");
    }

    #[test]
    fn rejects_error_status() {
        let json = r#"{ "status": "ERROR" }"#;
        let err = parse_usage_json(json, unix_now()).unwrap_err();
        assert!(err.message.contains("ERROR"));
    }

    #[test]
    fn rejects_invalid_dates_and_offsets() {
        assert_eq!(parse_rfc3339_unix("2026-02-31T00:00:00Z"), None);
        assert_eq!(parse_rfc3339_unix("2026-02-29T00:00:00Z"), None);
        assert!(parse_rfc3339_unix("2024-02-29T00:00:00Z").is_some());
        assert_eq!(parse_rfc3339_unix("2026-12-30T16:00:00+24:00"), None);
        assert_eq!(parse_rfc3339_unix("2026-12-30T16:00:00+02:60"), None);
    }

    #[test]
    fn gates_fallback_on_unknown_subcommand() {
        let old_cli = UsageError {
            message: "agy usage returned an error".into(),
            detail: Some("error: unrecognized subcommand 'usage'".into()),
        };
        let auth_err = UsageError {
            message: "agy usage returned an error".into(),
            detail: Some("not signed in".into()),
        };
        assert!(looks_like_unknown_subcommand(&old_cli));
        assert!(!looks_like_unknown_subcommand(&auth_err));
    }
}
