use std::{
    collections::{HashSet, VecDeque},
    sync::{Mutex, OnceLock},
    time::Duration,
};

use chrono::Local;
use serde::Deserialize;
use serenity::{
    http::Http,
    model::id::{ChannelId, UserId},
};
use tokio::sync::Notify;
use tracing::{debug, error, info, warn};

use crate::db::Database;

pub const DEFAULT_API_BASE: &str = "https://api.kichole.com/inventory/api/shows";
pub const DEFAULT_MOVIE_ID: &str = "644a3bb9-0dca-4b45-87b4-f86c90936dc5";
pub const DEFAULT_TARGET_DATE: &str = "2026-12-20";
pub const DEFAULT_VENUE_ID: &str = "9dfeb55a-5db5-48a1-b54b-312b94be94b6";
pub const DEFAULT_INTERVAL_SECS: u64 = 30;

pub const SETTING_CHANNEL_ID: &str = "kichole_discord_channel_id";
pub const SETTING_TARGET_DATE: &str = "kichole_target_date";
pub const SETTING_INTERVAL_SECS: &str = "kichole_check_interval_secs";
pub const SETTING_MOVIE_ID: &str = "kichole_movie_id";
pub const SETTING_VENUE_ID: &str = "kichole_venue_id";
pub const SETTING_ENABLED: &str = "kichole_monitor_enabled";
const MAX_HISTORY_ENTRIES: usize = 20;

static CHECK_HISTORY: OnceLock<Mutex<VecDeque<CheckLogEntry>>> = OnceLock::new();
static MONITOR_WAKEUP: OnceLock<Notify> = OnceLock::new();

fn wakeup_notify() -> &'static Notify {
    MONITOR_WAKEUP.get_or_init(Notify::new)
}

pub fn notify_monitor_wakeup() {
    wakeup_notify().notify_one();
}

#[derive(Debug, Clone)]
pub struct CheckLogEntry {
    pub timestamp: String,
    pub target_date: String,
    pub ok: bool,
    pub summary: String,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Show {
    pub id: String,
    pub venue_id: String,
    pub date: String,
    pub time: String,
    pub format: String,
    pub status: String,
    pub total_seats: u32,
    pub available_seats: u32,
    #[serde(default)]
    pub pricing: Vec<Pricing>,
}

#[derive(Debug, Clone, Deserialize)]
pub struct Pricing {
    pub category: String,
    pub price: u64,
}

#[derive(Debug, Clone)]
pub struct MonitorConfig {
    pub movie_id: String,
    pub target_date: String,
    pub target_venue: String,
    pub interval_secs: u64,
}

impl MonitorConfig {
    pub fn from_env() -> Self {
        let movie_id =
            std::env::var("KICHOLE_MOVIE_ID").unwrap_or_else(|_| DEFAULT_MOVIE_ID.to_string());
        let target_date =
            std::env::var("KICHOLE_TARGET_DATE").unwrap_or_else(|_| DEFAULT_TARGET_DATE.to_string());
        let target_venue =
            std::env::var("KICHOLE_VENUE_ID").unwrap_or_else(|_| DEFAULT_VENUE_ID.to_string());
        let interval_secs = std::env::var("KICHOLE_CHECK_INTERVAL_SECS")
            .ok()
            .and_then(|value| value.parse::<u64>().ok())
            .filter(|value| *value > 0)
            .unwrap_or(DEFAULT_INTERVAL_SECS);

        Self {
            movie_id,
            target_date,
            target_venue,
            interval_secs,
        }
    }

    pub fn api_url(&self) -> String {
        format!("{DEFAULT_API_BASE}?movieId={}", self.movie_id)
    }
}

fn history_store() -> &'static Mutex<VecDeque<CheckLogEntry>> {
    CHECK_HISTORY.get_or_init(|| Mutex::new(VecDeque::with_capacity(MAX_HISTORY_ENTRIES)))
}

pub fn record_history(target_date: &str, ok: bool, summary: String) {
    let entry = CheckLogEntry {
        timestamp: Local::now().format("%Y-%m-%d %H:%M:%S").to_string(),
        target_date: target_date.to_string(),
        ok,
        summary,
    };

    if let Ok(mut guard) = history_store().lock() {
        if guard.len() >= MAX_HISTORY_ENTRIES {
            guard.pop_front();
        }
        guard.push_back(entry);
    }
}

pub fn recent_history(limit: usize) -> Vec<CheckLogEntry> {
    let count = limit.clamp(1, MAX_HISTORY_ENTRIES);
    match history_store().lock() {
        Ok(guard) => guard.iter().rev().take(count).cloned().collect(),
        Err(_) => Vec::new(),
    }
}

pub fn build_http_client() -> reqwest::Client {
    reqwest::Client::builder()
        .user_agent("Mozilla/5.0")
        .build()
        .unwrap_or_default()
}

pub fn is_show_available(show: &Show) -> bool {
    show.status == "Selling" && show.available_seats > 0
}

pub fn format_pricing(pricing: &[Pricing]) -> String {
    if pricing.is_empty() {
        return "Not provided".to_string();
    }

    pricing
        .iter()
        .map(|p| format!("{}: ৳{:.0}", p.category, p.price as f64 / 100.0))
        .collect::<Vec<_>>()
        .join(", ")
}

pub async fn fetch_matching_shows(
    client: &reqwest::Client,
    config: &MonitorConfig,
) -> anyhow::Result<Vec<Show>> {
    let response = client
        .get(config.api_url())
        .header("Accept", "application/json")
        .send()
        .await?
        .error_for_status()?;

    let data: Vec<Show> = response.json().await?;

    Ok(data
        .into_iter()
        .filter(|show| show.date == config.target_date && show.venue_id == config.target_venue)
        .collect())
}

pub async fn resolve_target_channel(db: &Database) -> Option<ChannelId> {
    if let Ok(Some(raw)) = db.get_setting(SETTING_CHANNEL_ID).await {
        if let Ok(id) = raw.trim().parse::<u64>() {
            return Some(ChannelId::new(id));
        }
    }

    std::env::var("KICHOLE_DISCORD_CHANNEL_ID")
        .ok()
        .and_then(|value| value.trim().parse::<u64>().ok())
        .map(ChannelId::new)
}

pub async fn resolve_target_date(db: &Database) -> String {
    if let Ok(Some(raw)) = db.get_setting(SETTING_TARGET_DATE).await {
        let trimmed = raw.trim();
        if !trimmed.is_empty() {
            return trimmed.to_string();
        }
    }

    std::env::var("KICHOLE_TARGET_DATE")
        .ok()
        .map(|v| v.trim().to_string())
        .filter(|v| !v.is_empty())
        .unwrap_or_else(|| DEFAULT_TARGET_DATE.to_string())
}

pub async fn resolve_interval_secs(db: &Database) -> u64 {
    if let Ok(Some(raw)) = db.get_setting(SETTING_INTERVAL_SECS).await {
        if let Ok(secs) = raw.trim().parse::<u64>() {
            if secs > 0 {
                return secs;
            }
        }
    }

    std::env::var("KICHOLE_CHECK_INTERVAL_SECS")
        .ok()
        .and_then(|value| value.trim().parse::<u64>().ok())
        .filter(|value| *value > 0)
        .unwrap_or(DEFAULT_INTERVAL_SECS)
}

pub async fn resolve_movie_id(db: &Database) -> String {
    if let Ok(Some(raw)) = db.get_setting(SETTING_MOVIE_ID).await {
        let trimmed = raw.trim();
        if !trimmed.is_empty() {
            return trimmed.to_string();
        }
    }

    std::env::var("KICHOLE_MOVIE_ID")
        .ok()
        .map(|v| v.trim().to_string())
        .filter(|v| !v.is_empty())
        .unwrap_or_else(|| DEFAULT_MOVIE_ID.to_string())
}

pub async fn resolve_venue_id(db: &Database) -> String {
    if let Ok(Some(raw)) = db.get_setting(SETTING_VENUE_ID).await {
        let trimmed = raw.trim();
        if !trimmed.is_empty() {
            return trimmed.to_string();
        }
    }

    std::env::var("KICHOLE_VENUE_ID")
        .ok()
        .map(|v| v.trim().to_string())
        .filter(|v| !v.is_empty())
        .unwrap_or_else(|| DEFAULT_VENUE_ID.to_string())
}

pub async fn is_monitor_enabled(db: &Database) -> bool {
    match db.get_setting(SETTING_ENABLED).await {
        Ok(Some(raw)) => !matches!(raw.trim().to_lowercase().as_str(), "false" | "0" | "off"),
        _ => true,
    }
}

pub async fn run(discord_http: std::sync::Arc<Http>, db: Database, owner_id: UserId) {
    let mut config = MonitorConfig::from_env();
    let client = build_http_client();
    let mut previously_available = HashSet::<String>::new();
    let mut warned_missing_channel = false;
    let mut logged_paused = false;
    let mut last_error_message: Option<String> = None;

    config.movie_id = resolve_movie_id(&db).await;
    config.target_venue = resolve_venue_id(&db).await;
    config.target_date = resolve_target_date(&db).await;
    config.interval_secs = resolve_interval_secs(&db).await;

    info!(
        "Starting Kichole monitor for movie={} date={} venue={} interval={}s",
        config.movie_id, config.target_date, config.target_venue, config.interval_secs
    );

    loop {
        let current_movie = resolve_movie_id(&db).await;
        if current_movie != config.movie_id {
            info!(
                "Kichole movie ID changed: {} -> {}",
                config.movie_id, current_movie
            );
            config.movie_id = current_movie;
            previously_available.clear();
            last_error_message = None;
        }

        let current_venue = resolve_venue_id(&db).await;
        if current_venue != config.target_venue {
            info!(
                "Kichole venue ID changed: {} -> {}",
                config.target_venue, current_venue
            );
            config.target_venue = current_venue;
            previously_available.clear();
            last_error_message = None;
        }

        let current_date = resolve_target_date(&db).await;
        if current_date != config.target_date {
            info!(
                "Kichole target date changed: {} -> {}",
                config.target_date, current_date
            );
            config.target_date = current_date;
            previously_available.clear();
            last_error_message = None;
        }

        let current_interval = resolve_interval_secs(&db).await;
        if current_interval != config.interval_secs {
            info!(
                "Kichole check interval changed: {}s -> {}s",
                config.interval_secs, current_interval
            );
            config.interval_secs = current_interval;
        }

        if !is_monitor_enabled(&db).await {
            if !logged_paused {
                info!("Kichole monitor is paused (/kichole stop)");
                logged_paused = true;
            }
            tokio::select! {
                _ = wakeup_notify().notified() => {}
                _ = tokio::time::sleep(Duration::from_secs(config.interval_secs)) => {}
            }
            continue;
        }
        logged_paused = false;

        match resolve_target_channel(&db).await {
            Some(channel_id) => {
                warned_missing_channel = false;
                match check_tickets(
                    &client,
                    &discord_http,
                    channel_id,
                    &config,
                    &mut previously_available,
                )
                .await
                {
                    Ok(()) => {
                        if let Some(prev_err) = last_error_message.take() {
                            let recovery_msg = format!(
                                "<@{owner_id}> ✅ **KICHOLE MONITOR RECOVERED**\n\
                                Monitor checks are succeeding again for date `{}`.\n\
                                Previous error: `{}`",
                                config.target_date, prev_err
                            );
                            if let Err(send_err) = channel_id.say(&discord_http, recovery_msg).await {
                                warn!("Failed to send Kichole recovery notification: {send_err}");
                            }
                        }
                    }
                    Err(error) => {
                        let err_str = error.to_string();
                        error!("Kichole monitor check failed: {err_str}");
                        record_history(&config.target_date, false, format!("API error: {err_str}"));

                        if last_error_message.as_deref() != Some(&err_str) {
                            let alert_msg = format!(
                                "<@{owner_id}> ⚠️ **KICHOLE MONITOR ERROR**\n\
                                📅 Date: `{}`\n\
                                ❌ Error: `{}`\n\
                                Will notify when recovered.",
                                config.target_date, err_str
                            );
                            if let Err(send_err) = channel_id.say(&discord_http, alert_msg).await {
                                warn!("Failed to send Kichole error notification: {send_err}");
                            }
                            last_error_message = Some(err_str);
                        }
                    }
                }
            }
            None => {
                if !warned_missing_channel {
                    warn!(
                        "Kichole monitor waiting for channel: set KICHOLE_DISCORD_CHANNEL_ID or run /kichole channel set"
                    );
                    warned_missing_channel = true;
                }
            }
        }

        tokio::select! {
            _ = wakeup_notify().notified() => {}
            _ = tokio::time::sleep(Duration::from_secs(config.interval_secs)) => {}
        }
    }
}

fn summarize_shows(shows: &[Show]) -> String {
    if shows.is_empty() {
        return "0 shows published".to_string();
    }

    let available_count = shows.iter().filter(|s| is_show_available(s)).count();
    let per_show = shows
        .iter()
        .map(|s| {
            format!(
                "{} ({}, {}, {}/{})",
                s.time, s.format, s.status, s.available_seats, s.total_seats
            )
        })
        .collect::<Vec<_>>()
        .join("; ");

    format!(
        "{} show(s), {} available — {}",
        shows.len(),
        available_count,
        per_show
    )
}

async fn check_tickets(
    client: &reqwest::Client,
    discord_http: &Http,
    channel_id: ChannelId,
    config: &MonitorConfig,
    previously_available: &mut HashSet<String>,
) -> anyhow::Result<()> {
    let shows = fetch_matching_shows(client, config).await?;
    debug!("Kichole check completed: {} matching shows", shows.len());

    record_history(&config.target_date, true, summarize_shows(&shows));

    let mut currently_available = HashSet::new();

    for show in &shows {
        if !is_show_available(show) {
            continue;
        }

        currently_available.insert(show.id.clone());

        if previously_available.contains(&show.id) {
            continue;
        }

        let message = format!(
            "@here 🎟️ **KICHOLE TICKET ALERT**\n\n\
            **Tickets are now available!**\n\
            📅 Date: {}\n\
            🕒 Time: {}\n\
            🎬 Format: {}\n\
            💺 Available seats: {}/{}\n\
            💰 Prices: {}\n\
            🆔 Show ID: `{}`",
            show.date,
            show.time,
            show.format,
            show.available_seats,
            show.total_seats,
            format_pricing(&show.pricing),
            show.id
        );

        match channel_id.say(discord_http, message).await {
            Ok(_) => {
                info!(
                    "Kichole availability notification sent for show {}",
                    show.id
                );
            }
            Err(error) => {
                warn!(
                    "Failed to send Kichole notification for {}: {}",
                    show.id, error
                );
            }
        }
    }

    *previously_available = currently_available;

    Ok(())
}
