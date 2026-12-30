use chrono::{DateTime, Utc};
use serde::Deserialize;
use std::env;
use std::path::PathBuf;
use std::process::Command;

#[derive(Debug, Clone, PartialEq)]
pub enum QuotaWindow {
    FiveHour,
    Weekly,
    Other(String),
}

impl QuotaWindow {
    pub fn label(&self) -> &str {
        match self {
            QuotaWindow::FiveHour => "5h",
            QuotaWindow::Weekly => "7d",
            QuotaWindow::Other(s) => s.as_str(),
        }
    }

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
    pub reset_time: Option<DateTime<Utc>>,
}

impl QuotaBucket {
    pub fn remaining_percent(&self) -> f64 {
        (self.remaining_fraction.clamp(0.0, 1.0) * 100.0 * 10.0).round() / 10.0
    }

    pub fn used_percent(&self) -> f64 {
        ((1.0 - self.remaining_fraction.clamp(0.0, 1.0)) * 100.0 * 10.0).round() / 10.0
    }

    pub fn countdown_text(&self, now: DateTime<Utc>) -> String {
        let Some(reset) = self.reset_time else {
            return "—".to_string();
        };
        let secs = (reset - now).num_seconds();
        if secs <= 0 {
            return "resetting…".to_string();
        }
        format_duration(secs)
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
    pub fetched_at: DateTime<Utc>,
    pub source: String,
}

impl UsageSnapshot {
    pub fn demo() -> Self {
        let now = Utc::now();
        Self {
            groups: vec![
                ModelGroup {
                    name: "Gemini Models".to_string(),
                    buckets: vec![
                        QuotaBucket {
                            id: "gemini-5h".to_string(),
                            window: QuotaWindow::FiveHour,
                            remaining_fraction: 0.68,
                            reset_time: Some(now + chrono::Duration::minutes(142)),
                        },
                        QuotaBucket {
                            id: "gemini-weekly".to_string(),
                            window: QuotaWindow::Weekly,
                            remaining_fraction: 0.44,
                            reset_time: Some(now + chrono::Duration::hours(86)),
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
                            reset_time: Some(now + chrono::Duration::minutes(275)),
                        },
                        QuotaBucket {
                            id: "claude-weekly".to_string(),
                            window: QuotaWindow::Weekly,
                            remaining_fraction: 0.19,
                            reset_time: Some(now + chrono::Duration::hours(41)),
                        },
                    ],
                },
            ],
            fetched_at: now,
            source: "demo".to_string(),
        }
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

/// Discover `agy` even when launched from Finder on macOS with a minimal PATH.
pub fn find_agy_binary() -> Option<PathBuf> {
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

    for dir in extra_dirs {
        let candidate = dir.join("agy");
        if candidate.is_file() {
            return Some(candidate);
        }
    }

    None
}

/// Execute `agy usage --json` (falling back to `agy -p /usage --output-format json`).
pub fn fetch_usage() -> Result<UsageSnapshot, UsageError> {
    let agy_path = find_agy_binary().ok_or_else(|| UsageError {
        message: "agy CLI not found".to_string(),
        detail: Some("Install Antigravity CLI or set AGY_BIN".to_string()),
    })?;

    // Primary command (agy >= 1.5.22)
    let first = run_command(&agy_path, &["usage", "--json"]);
    match first {
        Ok(stdout) => match parse_usage_json(&stdout, Utc::now()) {
            Ok(snap) => return Ok(snap),
            Err(parse_err) => {
                // Fall back to older print-mode command before giving up.
                if let Ok(fallback_out) =
                    run_command(&agy_path, &["-p", "/usage", "--output-format", "json"])
                {
                    if let Ok(snap) = parse_usage_json(&fallback_out, Utc::now()) {
                        return Ok(snap);
                    }
                }
                return Err(parse_err);
            }
        },
        Err(first_err) => {
            if let Ok(fallback_out) =
                run_command(&agy_path, &["-p", "/usage", "--output-format", "json"])
            {
                if let Ok(snap) = parse_usage_json(&fallback_out, Utc::now()) {
                    return Ok(snap);
                }
            }
            Err(first_err)
        }
    }
}

fn run_command(bin: &PathBuf, args: &[&str]) -> Result<String, UsageError> {
    let output = Command::new(bin).args(args).output().map_err(|e| UsageError {
        message: "Failed to run agy".to_string(),
        detail: Some(e.to_string()),
    })?;

    if !output.status.success() {
        let stderr = String::from_utf8_lossy(&output.stderr).trim().to_string();
        let stdout = String::from_utf8_lossy(&output.stdout).trim().to_string();
        let detail = if !stderr.is_empty() {
            Some(truncate(&stderr, 160))
        } else if !stdout.is_empty() {
            Some(truncate(&stdout, 160))
        } else {
            output.status.code().map(|c| format!("exit code {c}"))
        };
        return Err(UsageError {
            message: "agy usage returned an error".to_string(),
            detail,
        });
    }

    Ok(String::from_utf8_lossy(&output.stdout).into_owned())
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

pub fn parse_usage_json(raw: &str, fetched_at: DateTime<Utc>) -> Result<UsageSnapshot, UsageError> {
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

            let reset_time = b
                .reset_time
                .as_deref()
                .and_then(|s| DateTime::parse_from_rfc3339(s).ok())
                .map(|dt| dt.with_timezone(&Utc));

            buckets.push(QuotaBucket {
                id: id_raw,
                window,
                remaining_fraction,
                reset_time,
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
        fetched_at,
        source: "agy".to_string(),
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

        let now = DateTime::parse_from_rfc3339("2026-12-30T16:00:00Z")
            .unwrap()
            .with_timezone(&Utc);
        let snap = parse_usage_json(json, now).expect("should parse");
        assert_eq!(snap.groups.len(), 2);

        let gemini = &snap.groups[0];
        assert_eq!(gemini.name, "Gemini Models");
        // Sorted so 5h always appears before 7d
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
        let snap = parse_usage_json(json, Utc::now()).expect("should parse");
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
        let err = parse_usage_json(json, Utc::now()).unwrap_err();
        assert!(err.message.contains("ERROR"));
    }
}
