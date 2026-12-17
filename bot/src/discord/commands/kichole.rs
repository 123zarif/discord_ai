use chrono::NaiveDate;
use poise::serenity_prelude as serenity;

use crate::discord::{Context, Error};
use crate::ticket_monitor::{
    build_http_client, fetch_matching_shows, format_pricing, is_show_available, recent_history,
    resolve_target_date, MonitorConfig, DEFAULT_INTERVAL_SECS, DEFAULT_TARGET_DATE,
    SETTING_CHANNEL_ID, SETTING_INTERVAL_SECS, SETTING_TARGET_DATE,
};

/// Check Kichole ticket availability or configure ticket alert notifications.
#[poise::command(
    slash_command,
    subcommands("check", "date", "interval", "history", "channel"),
    subcommand_required
)]
pub async fn kichole(_ctx: Context<'_>) -> Result<(), Error> {
    Ok(())
}

/// Immediately check Kichole ticket availability for the configured venue and date.
#[poise::command(slash_command)]
pub async fn check(
    ctx: Context<'_>,
    #[description = "Optional date override (YYYY-MM-DD)"] date: Option<String>,
) -> Result<(), Error> {
    ctx.defer().await?;

    let mut config = MonitorConfig::from_env();
    config.target_date = resolve_target_date(&ctx.data().db).await;

    if let Some(d) = date {
        let trimmed = d.trim();
        if !trimmed.is_empty() {
            if NaiveDate::parse_from_str(trimmed, "%Y-%m-%d").is_err() {
                ctx.say("❌ Invalid date format. Please use `YYYY-MM-DD` (e.g. `2026-12-20`).")
                    .await?;
                return Ok(());
            }
            config.target_date = trimmed.to_string();
        }
    }

    let client = build_http_client();
    let shows = fetch_matching_shows(&client, &config).await?;

    let mut lines = vec![
        "🎟️ **KICHOLE TICKET MONITOR**".to_string(),
        format!("📅 Date: `{}`", config.target_date),
        format!("📍 Venue: `{}`", config.target_venue),
        format!("🎬 Shows found: **{}**", shows.len()),
        String::new(),
    ];

    if shows.is_empty() {
        lines.push("No shows published for this venue and date yet.".to_string());
    } else {
        for show in &shows {
            let status_icon = if is_show_available(show) {
                "🟢 **TICKETS AVAILABLE**"
            } else {
                "🔴 Unavailable"
            };

            lines.push(format!(
                "{} | **{}** | {} | {}",
                status_icon, show.time, show.format, show.status
            ));
            lines.push(format!(
                "Seats: `{}/{}` | Price: {}",
                show.available_seats,
                show.total_seats,
                format_pricing(&show.pricing)
            ));
            lines.push(format!("Show ID: `{}`", show.id));
            lines.push("────────────────────".to_string());
        }
    }

    ctx.say(lines.join("\n")).await?;
    Ok(())
}

/// View or change the target date monitored for Kichole tickets.
#[poise::command(
    slash_command,
    subcommands("date_set", "date_get"),
    subcommand_required
)]
pub async fn date(_ctx: Context<'_>) -> Result<(), Error> {
    Ok(())
}

/// Change the target date monitored for Kichole tickets (YYYY-MM-DD).
#[poise::command(slash_command, rename = "set")]
pub async fn date_set(
    ctx: Context<'_>,
    #[description = "Target date in YYYY-MM-DD format (e.g. 2026-12-20)"] date: String,
) -> Result<(), Error> {
    ctx.defer_ephemeral().await?;

    let trimmed = date.trim();
    if NaiveDate::parse_from_str(trimmed, "%Y-%m-%d").is_err() {
        ctx.send(
            poise::CreateReply::default()
                .content("❌ Invalid date format. Please use `YYYY-MM-DD` (e.g. `2026-12-20`).")
                .ephemeral(true),
        )
        .await?;
        return Ok(());
    }

    ctx.data()
        .db
        .set_setting(SETTING_TARGET_DATE, trimmed)
        .await?;

    ctx.send(
        poise::CreateReply::default()
            .content(format!(
                "📅 Kichole target date updated to `{trimmed}` (takes effect on the next check cycle)."
            ))
            .ephemeral(true),
    )
    .await?;

    Ok(())
}

/// View the currently monitored target date for Kichole tickets.
#[poise::command(slash_command, rename = "get")]
pub async fn date_get(ctx: Context<'_>) -> Result<(), Error> {
    ctx.defer_ephemeral().await?;

    let db_val = ctx.data().db.get_setting(SETTING_TARGET_DATE).await?;
    let env_val = std::env::var("KICHOLE_TARGET_DATE").ok();

    let text = match (db_val, env_val) {
        (Some(d), _) => format!("📅 Target date: `{d}` (database)"),
        (None, Some(d)) => format!("📅 Target date: `{d}` (.env)"),
        (None, None) => format!("📅 Target date: `{DEFAULT_TARGET_DATE}` (default)"),
    };

    ctx.send(poise::CreateReply::default().content(text).ephemeral(true))
        .await?;

    Ok(())
}

/// View or change how often (in seconds) Kichole tickets are checked.
#[poise::command(
    slash_command,
    subcommands("interval_set", "interval_get"),
    subcommand_required
)]
pub async fn interval(_ctx: Context<'_>) -> Result<(), Error> {
    Ok(())
}

/// Change the Kichole check interval in seconds (minimum 5s).
#[poise::command(slash_command, rename = "set")]
pub async fn interval_set(
    ctx: Context<'_>,
    #[description = "Check interval in seconds (minimum 5, default 30)"] seconds: u64,
) -> Result<(), Error> {
    ctx.defer_ephemeral().await?;

    if !(5..=86400).contains(&seconds) {
        ctx.send(
            poise::CreateReply::default()
                .content("❌ Interval must be between `5` and `86400` seconds.")
                .ephemeral(true),
        )
        .await?;
        return Ok(());
    }

    ctx.data()
        .db
        .set_setting(SETTING_INTERVAL_SECS, &seconds.to_string())
        .await?;

    ctx.send(
        poise::CreateReply::default()
            .content(format!(
                "⏱️ Kichole check interval updated to `{seconds}s` (takes effect on the next cycle)."
            ))
            .ephemeral(true),
    )
    .await?;

    Ok(())
}

/// View the currently configured Kichole check interval.
#[poise::command(slash_command, rename = "get")]
pub async fn interval_get(ctx: Context<'_>) -> Result<(), Error> {
    ctx.defer_ephemeral().await?;

    let db_val = ctx.data().db.get_setting(SETTING_INTERVAL_SECS).await?;
    let env_val = std::env::var("KICHOLE_CHECK_INTERVAL_SECS").ok();

    let text = match (db_val, env_val) {
        (Some(s), _) => format!("⏱️ Check interval: `{s}s` (database)"),
        (None, Some(s)) => format!("⏱️ Check interval: `{s}s` (.env)"),
        (None, None) => format!("⏱️ Check interval: `{DEFAULT_INTERVAL_SECS}s` (default)"),
    };

    ctx.send(poise::CreateReply::default().content(text).ephemeral(true))
        .await?;

    Ok(())
}

/// Show the last few Kichole API check responses recorded by the background monitor.
#[poise::command(slash_command)]
pub async fn history(
    ctx: Context<'_>,
    #[description = "Number of recent responses to show (1-20, default 5)"] limit: Option<usize>,
) -> Result<(), Error> {
    ctx.defer_ephemeral().await?;

    let count = limit.unwrap_or(5).clamp(1, 20);
    let entries = recent_history(count);

    if entries.is_empty() {
        ctx.send(
            poise::CreateReply::default()
                .content("No Kichole monitor checks have been recorded yet. Make sure a notification channel is set with `/kichole channel set`.")
                .ephemeral(true),
        )
        .await?;
        return Ok(());
    }

    let mut lines = vec![format!(
        "📜 **Last {} Kichole Monitor Response(s)** (newest first):",
        entries.len()
    )];

    for entry in entries {
        let icon = if entry.ok { "✅" } else { "❌" };
        lines.push(format!(
            "{} `[{}]` (`{}`) — {}",
            icon, entry.timestamp, entry.target_date, entry.summary
        ));
    }

    let mut output = lines.join("\n");
    if output.len() > 1900 {
        output.truncate(1900);
        output.push_str("\n…(truncated)");
    }

    ctx.send(
        poise::CreateReply::default()
            .content(output)
            .ephemeral(true),
    )
    .await?;

    Ok(())
}

/// Manage the Discord channel where Kichole ticket alerts are sent.
#[poise::command(
    slash_command,
    subcommands("channel_set", "channel_get"),
    subcommand_required
)]
pub async fn channel(_ctx: Context<'_>) -> Result<(), Error> {
    Ok(())
}

/// Set the Discord channel where Kichole ticket availability alerts will be posted.
#[poise::command(slash_command, rename = "set")]
pub async fn channel_set(
    ctx: Context<'_>,
    #[description = "Channel where ticket alerts will be posted"] target: serenity::Channel,
) -> Result<(), Error> {
    ctx.defer_ephemeral().await?;

    let db = &ctx.data().db;
    db.set_setting(SETTING_CHANNEL_ID, &target.id().to_string())
        .await?;

    ctx.send(
        poise::CreateReply::default()
            .content(format!(
                "Kichole ticket alerts will be sent to <#{}>.",
                target.id()
            ))
            .ephemeral(true),
    )
    .await?;

    Ok(())
}

/// View the currently configured Discord channel for Kichole ticket alerts.
#[poise::command(slash_command, rename = "get")]
pub async fn channel_get(ctx: Context<'_>) -> Result<(), Error> {
    ctx.defer_ephemeral().await?;

    let db = &ctx.data().db;
    let setting = db.get_setting(SETTING_CHANNEL_ID).await?;
    let env_fallback = std::env::var("KICHOLE_DISCORD_CHANNEL_ID").ok();

    let text = match (setting, env_fallback) {
        (Some(id), _) => format!("Kichole alert channel: <#{id}> (database)"),
        (None, Some(id)) => format!("Kichole alert channel: <#{id}> (.env)"),
        (None, None) => {
            "No Kichole alert channel configured. Set one with `/kichole channel set #channel`."
                .to_string()
        }
    };

    ctx.send(poise::CreateReply::default().content(text).ephemeral(true))
        .await?;

    Ok(())
}
