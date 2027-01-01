use std::collections::HashSet;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::time::Duration;

use chrono::{DateTime, Datelike, Local, NaiveDate, NaiveDateTime, NaiveTime, TimeZone, Timelike, Utc};
use serde::{Deserialize, Serialize};
use tauri::Manager;
use tokio::sync::Mutex;

use crate::error::AppError;

pub const SETTING_SCHEDULER_ENABLED: &str = "scheduler.enabled";
pub const MIN_INTERVAL_SECS: i64 = 30;
pub const MAX_INTERVAL_SECS: i64 = 2_592_000; // 30 days
const MAX_CRON_SEARCH_DAYS: i64 = 366;
const TICK_INTERVAL_SECS: u64 = 15;

pub fn validate_pipeline_steps(
    profile_id: &str,
    step_ids: &[String],
) -> Result<Vec<String>, AppError> {
    if step_ids.is_empty() {
        return Err(AppError::InvalidInput(
            "Pipeline must contain at least one step".into(),
        ));
    }
    if step_ids.len() > 32 {
        return Err(AppError::InvalidInput(
            "Pipeline cannot contain more than 32 steps".into(),
        ));
    }
    let mut cleaned = Vec::with_capacity(step_ids.len());
    for raw in step_ids {
        let id = raw.trim();
        if id.is_empty() {
            return Err(AppError::InvalidInput(
                "Pipeline step profile ID cannot be empty".into(),
            ));
        }
        if id == profile_id {
            return Err(AppError::InvalidInput(
                "Pipeline cannot reference itself as a step".into(),
            ));
        }
        cleaned.push(id.to_string());
    }
    Ok(cleaned)
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct TaskRunEvent {
    pub profile_id: String,
    pub profile_name: String,
    pub status: String,
    pub summary: String,
    pub error_message: Option<String>,
    pub duration_ms: i64,
    pub scheduled: bool,
    pub notify_on_failure: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SchedulerStatus {
    pub enabled: bool,
    pub active_schedules: usize,
    pub running_profiles: Vec<String>,
}

/// Parsed 5-field cron expression (`min hour dom month dow`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CronSpec {
    minutes: [bool; 60],
    hours: [bool; 24],
    days_of_month: [bool; 32], // 1..=31
    months: [bool; 13],        // 1..=12
    days_of_week: [bool; 7],   // 0=Sun..=6=Sat
    dom_is_wildcard: bool,
    dow_is_wildcard: bool,
}

fn parse_cron_field(
    raw: &str,
    min_val: usize,
    max_val: usize,
    is_dow: bool,
) -> Result<(Vec<usize>, bool), AppError> {
    let field = raw.trim();
    if field.is_empty() {
        return Err(AppError::InvalidInput("Cron field cannot be empty".into()));
    }
    let is_wildcard = field == "*";
    let mut values = Vec::new();

    for part in field.split(',') {
        let token = part.trim();
        if token.is_empty() {
            return Err(AppError::InvalidInput(format!(
                "Invalid empty list item in cron field: {raw}"
            )));
        }
        let (range_part, step) = if let Some((lhs, rhs)) = token.split_once('/') {
            let s = rhs.trim().parse::<usize>().map_err(|_| {
                AppError::InvalidInput(format!("Invalid cron step in '{token}'"))
            })?;
            if s == 0 {
                return Err(AppError::InvalidInput(format!(
                    "Cron step must be >= 1 in '{token}'"
                )));
            }
            (lhs.trim(), s)
        } else {
            (token, 1)
        };

        let (start, end) = if range_part == "*" {
            (min_val, max_val)
        } else if let Some((a, b)) = range_part.split_once('-') {
            let s = a.trim().parse::<usize>().map_err(|_| {
                AppError::InvalidInput(format!("Invalid cron range start in '{token}'"))
            })?;
            let e = b.trim().parse::<usize>().map_err(|_| {
                AppError::InvalidInput(format!("Invalid cron range end in '{token}'"))
            })?;
            if s < min_val || e > max_val || s > e {
                return Err(AppError::InvalidInput(format!(
                    "Cron range out of bounds ({min_val}..={max_val}) in '{token}'"
                )));
            }
            (s, e)
        } else {
            let n = range_part.parse::<usize>().map_err(|_| {
                AppError::InvalidInput(format!("Invalid cron number in '{token}'"))
            })?;
            if n < min_val || n > max_val {
                return Err(AppError::InvalidInput(format!(
                    "Cron value {n} out of bounds ({min_val}..={max_val})"
                )));
            }
            (n, n)
        };

        let mut v = start;
        while v <= end {
            values.push(if is_dow && v == 7 { 0 } else { v });
            match v.checked_add(step) {
                Some(next) => v = next,
                None => break,
            }
        }
    }

    if values.is_empty() {
        return Err(AppError::InvalidInput(format!(
            "Cron field '{raw}' matched no values"
        )));
    }
    Ok((values, is_wildcard))
}

pub fn parse_cron_expr(expr: &str) -> Result<CronSpec, AppError> {
    let trimmed = expr.trim();
    if trimmed.is_empty() || trimmed.chars().any(|c| c.is_control()) {
        return Err(AppError::InvalidInput(
            "Cron expression cannot be empty or contain control characters".into(),
        ));
    }

    let expanded = match trimmed.to_ascii_lowercase().as_str() {
        "@hourly" => "0 * * * *",
        "@daily" | "@midnight" => "0 0 * * *",
        "@weekly" => "0 0 * * 0",
        _ => trimmed,
    };

    let parts: Vec<&str> = expanded.split_whitespace().collect();
    if parts.len() != 5 {
        return Err(AppError::InvalidInput(
            "Cron expression must have exactly 5 fields: min hour dom month dow".into(),
        ));
    }

    let (mins, _) = parse_cron_field(parts[0], 0, 59, false)?;
    let (hrs, _) = parse_cron_field(parts[1], 0, 23, false)?;
    let (doms, dom_is_wildcard) = parse_cron_field(parts[2], 1, 31, false)?;
    let (mons, _) = parse_cron_field(parts[3], 1, 12, false)?;
    let (dows, dow_is_wildcard) = parse_cron_field(parts[4], 0, 7, true)?;

    let mut spec = CronSpec {
        minutes: [false; 60],
        hours: [false; 24],
        days_of_month: [false; 32],
        months: [false; 13],
        days_of_week: [false; 7],
        dom_is_wildcard,
        dow_is_wildcard,
    };
    for m in mins {
        spec.minutes[m] = true;
    }
    for h in hrs {
        spec.hours[h] = true;
    }
    for d in doms {
        spec.days_of_month[d] = true;
    }
    for mo in mons {
        spec.months[mo] = true;
    }
    for dw in dows {
        spec.days_of_week[dw] = true;
    }
    Ok(spec)
}

fn day_matches(spec: &CronSpec, date: NaiveDate) -> bool {
    let dom = date.day() as usize;
    let dow = date.weekday().num_days_from_sunday() as usize;
    let dom_ok = spec.days_of_month[dom];
    let dow_ok = spec.days_of_week[dow];
    if spec.dom_is_wildcard && spec.dow_is_wildcard {
        true
    } else if spec.dom_is_wildcard {
        dow_ok
    } else if spec.dow_is_wildcard {
        dom_ok
    } else {
        dom_ok || dow_ok
    }
}

/// Finds the next local timestamp matching `spec` strictly after `after_local`,
/// searching up to `MAX_CRON_SEARCH_DAYS` days ahead.
pub fn next_cron_after(spec: &CronSpec, after_local: DateTime<Local>) -> Option<DateTime<Local>> {
    let start_naive = (after_local.naive_local() + chrono::Duration::minutes(1))
        .with_second(0)?
        .with_nanosecond(0)?;
    let max_date = start_naive.date() + chrono::Duration::days(MAX_CRON_SEARCH_DAYS);

    let mut date = start_naive.date();
    let mut start_hour = start_naive.hour() as usize;
    let mut start_min = start_naive.minute() as usize;

    while date <= max_date {
        let month = date.month() as usize;
        if !spec.months[month] || !day_matches(spec, date) {
            date = date.succ_opt()?;
            start_hour = 0;
            start_min = 0;
            continue;
        }
        for hour in start_hour..24 {
            if !spec.hours[hour] {
                start_min = 0;
                continue;
            }
            for (min, &min_match) in spec.minutes.iter().enumerate().skip(start_min) {
                if !min_match {
                    continue;
                }
                let time = NaiveTime::from_hms_opt(hour as u32, min as u32, 0)?;
                let candidate = NaiveDateTime::new(date, time);
                if let Some(dt) = Local.from_local_datetime(&candidate).earliest() {
                    return Some(dt);
                }
            }
            start_min = 0;
        }
        date = date.succ_opt()?;
        start_hour = 0;
        start_min = 0;
    }

    None
}

pub fn preview_cron_triggers(expr: &str, count: usize) -> Result<Vec<String>, AppError> {
    let spec = parse_cron_expr(expr)?;
    let n = count.clamp(1, 10);
    let mut cursor = Local::now();
    let mut out = Vec::with_capacity(n);
    for _ in 0..n {
        let Some(next) = next_cron_after(&spec, cursor) else {
            if out.is_empty() {
                return Err(AppError::InvalidInput(
                    "Cron expression produces no trigger within the next 366 days".into(),
                ));
            }
            break;
        };
        out.push(next.to_rfc3339());
        cursor = next;
    }
    Ok(out)
}

pub fn compute_next_run_rfc3339(
    schedule_kind: &str,
    interval_secs: Option<i64>,
    cron_expr: Option<&str>,
    from_utc: DateTime<Utc>,
) -> Result<String, AppError> {
    match schedule_kind.trim().to_ascii_lowercase().as_str() {
        "interval" => {
            let secs = interval_secs.unwrap_or(0);
            if !(MIN_INTERVAL_SECS..=MAX_INTERVAL_SECS).contains(&secs) {
                return Err(AppError::InvalidInput(format!(
                    "Interval must be between {MIN_INTERVAL_SECS} and {MAX_INTERVAL_SECS} seconds"
                )));
            }
            Ok((from_utc + chrono::Duration::seconds(secs)).to_rfc3339())
        }
        "cron" => {
            let expr = cron_expr
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .ok_or_else(|| AppError::InvalidInput("Cron expression is required".into()))?;
            let spec = parse_cron_expr(expr)?;
            let from_local = from_utc.with_timezone(&Local);
            let next = next_cron_after(&spec, from_local).ok_or_else(|| {
                AppError::InvalidInput(
                    "Cron expression produces no trigger within the next 366 days".into(),
                )
            })?;
            Ok(next.with_timezone(&Utc).to_rfc3339())
        }
        other => Err(AppError::InvalidInput(format!(
            "Unsupported schedule kind: {other}"
        ))),
    }
}

#[derive(Clone)]
pub struct TaskScheduler {
    enabled: Arc<AtomicBool>,
    in_flight: Arc<Mutex<HashSet<String>>>,
}

impl TaskScheduler {
    pub fn new(initial_enabled: bool) -> Self {
        Self {
            enabled: Arc::new(AtomicBool::new(initial_enabled)),
            in_flight: Arc::new(Mutex::new(HashSet::new())),
        }
    }

    pub fn is_enabled(&self) -> bool {
        self.enabled.load(Ordering::Relaxed)
    }

    pub fn set_enabled(&self, enabled: bool) {
        self.enabled.store(enabled, Ordering::Relaxed);
    }

    pub async fn try_acquire(&self, profile_id: &str) -> bool {
        let mut guard = self.in_flight.lock().await;
        guard.insert(profile_id.to_string())
    }

    pub async fn release(&self, profile_id: &str) {
        let mut guard = self.in_flight.lock().await;
        guard.remove(profile_id);
    }

    pub async fn running_profiles(&self) -> Vec<String> {
        let guard = self.in_flight.lock().await;
        let mut out: Vec<String> = guard.iter().cloned().collect();
        out.sort();
        out
    }

    pub fn spawn_loop(app: tauri::AppHandle) {
        tauri::async_runtime::spawn(async move {
            let mut ticker = tokio::time::interval(Duration::from_secs(TICK_INTERVAL_SECS));
            // Skip immediate startup tick so restored workspace finishes loading first.
            ticker.tick().await;
            loop {
                ticker.tick().await;
                let state = app.state::<crate::AppState>();
                if state.vault.status().is_locked || !state.scheduler.is_enabled() {
                    continue;
                }
                let schedules = match state.storage.list_task_schedules() {
                    Ok(s) => s,
                    Err(err) => {
                        tracing::warn!(error = %err, "Failed to read task schedules");
                        continue;
                    }
                };
                let now_utc = Utc::now();
                let now_str = now_utc.to_rfc3339();
                for sched in schedules {
                    if !sched.enabled {
                        continue;
                    }
                    let due = match sched
                        .next_run_at
                        .as_deref()
                        .and_then(|s| DateTime::parse_from_rfc3339(s).ok())
                    {
                        Some(dt) => dt.with_timezone(&Utc) <= now_utc,
                        None => {
                            if let Ok(next_str) = compute_next_run_rfc3339(
                                &sched.schedule_kind,
                                sched.interval_secs,
                                sched.cron_expr.as_deref(),
                                now_utc,
                            ) {
                                let _ = state.storage.update_task_schedule_times(
                                    &sched.profile_id,
                                    None,
                                    Some(&next_str),
                                );
                            }
                            false
                        }
                    };
                    if !due {
                        continue;
                    }
                    if !state.scheduler.try_acquire(&sched.profile_id).await {
                        continue;
                    }
                    let next_str = compute_next_run_rfc3339(
                        &sched.schedule_kind,
                        sched.interval_secs,
                        sched.cron_expr.as_deref(),
                        now_utc,
                    )
                    .ok();
                    let _ = state.storage.update_task_schedule_times(
                        &sched.profile_id,
                        Some(&now_str),
                        next_str.as_deref(),
                    );
                    let app_clone = app.clone();
                    let pid = sched.profile_id.clone();
                    let max_runs = sched.retention_max_runs.max(1) as usize;
                    let max_days = sched.retention_max_days.max(0) as u32;
                    let notify = sched.notify_on_failure;
                    tauri::async_runtime::spawn(async move {
                        crate::commands::execute_scheduled_profile(
                            app_clone, pid, max_runs, max_days, notify,
                        )
                        .await;
                    });
                }
            }
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_valid_cron_expressions_and_macros() {
        assert!(parse_cron_expr("* * * * *").is_ok());
        assert!(parse_cron_expr("*/15 9-17 * * 1-5").is_ok());
        assert!(parse_cron_expr("0 0 1 * *").is_ok());
        assert!(parse_cron_expr("0 3 * * 7").unwrap().days_of_week[0]);
        assert!(parse_cron_expr("@hourly").unwrap().minutes[0]);
        assert!(parse_cron_expr("@daily").unwrap().hours[0]);
        assert!(parse_cron_expr("@weekly").unwrap().days_of_week[0]);
    }

    #[test]
    fn rejects_invalid_cron_expressions() {
        assert!(parse_cron_expr("").is_err());
        assert!(parse_cron_expr("* * *").is_err());
        assert!(parse_cron_expr("60 * * * *").is_err());
        assert!(parse_cron_expr("0 24 * * *").is_err());
        assert!(parse_cron_expr("0 0 0 * *").is_err());
        assert!(parse_cron_expr("0 0 * 13 *").is_err());
        assert!(parse_cron_expr("*/0 * * * *").is_err());
        assert!(parse_cron_expr("10-5 * * * *").is_err());
    }

    #[test]
    fn next_cron_after_advances_and_handles_impossible_dates() {
        let spec = parse_cron_expr("*/15 * * * *").unwrap();
        let base = Local
            .with_ymd_and_hms(2027, 1, 2, 10, 7, 30)
            .earliest()
            .unwrap();
        let next = next_cron_after(&spec, base).unwrap();
        assert_eq!(next.hour(), 10);
        assert_eq!(next.minute(), 15);
        assert_eq!(next.second(), 0);

        let next2 = next_cron_after(&spec, next).unwrap();
        assert_eq!(next2.hour(), 10);
        assert_eq!(next2.minute(), 30);

        let impossible = parse_cron_expr("0 0 31 2 *").unwrap();
        assert!(next_cron_after(&impossible, base).is_none());
    }

    #[test]
    fn compute_next_run_validates_interval_and_cron() {
        let now = Utc::now();
        assert!(compute_next_run_rfc3339("interval", Some(5), None, now).is_err());
        let ok_iv = compute_next_run_rfc3339("interval", Some(60), None, now).unwrap();
        assert!(DateTime::parse_from_rfc3339(&ok_iv).unwrap().with_timezone(&Utc) > now);

        let ok_cron = compute_next_run_rfc3339("cron", None, Some("0 * * * *"), now).unwrap();
        assert!(DateTime::parse_from_rfc3339(&ok_cron).unwrap().with_timezone(&Utc) > now);
        assert!(compute_next_run_rfc3339("cron", None, Some("0 0 31 2 *"), now).is_err());
        assert!(compute_next_run_rfc3339("unknown", None, None, now).is_err());
    }

    #[test]
    fn validates_pipeline_steps_and_rejects_self_reference() {
        assert!(validate_pipeline_steps("p1", &[]).is_err());
        assert!(validate_pipeline_steps("p1", &["".into()]).is_err());
        assert!(validate_pipeline_steps("p1", &["p1".into()]).is_err());
        let too_many: Vec<String> = (0..33).map(|i| format!("s{i}")).collect();
        assert!(validate_pipeline_steps("p1", &too_many).is_err());
        let ok = validate_pipeline_steps("p1", &[" s1 ".into(), "s2".into()]).unwrap();
        assert_eq!(ok, vec!["s1", "s2"]);
    }
}
