pub mod action;
pub mod anime;
pub mod anime_ui;
pub mod claim;
pub mod individual_actions;
pub mod instagram;
pub mod kc;
pub mod kichole;
pub mod km;
pub mod movie;
pub mod movielist;
pub mod ping;
pub mod recommend;
pub mod status;
pub mod syncplay;
pub mod tv;
pub mod watchlist;

use crate::discord::{AppData, Error};

/// Collects and returns all registered slash commands.
pub fn all() -> Vec<poise::Command<AppData, Error>> {
    let mut cmds = vec![
        ping::ping(),
        status::status(),
        claim::claim(),
        action::action(),
        kc::kc(),
        kichole::kichole(),
        km::km(),
        anime::anime(),
        watchlist::watchlist(),
        recommend::recommend(),
        movie::movie(),
        tv::tv(),
        movielist::movielist(),
        syncplay::syncplay(),
        instagram::instagram(),
    ];
    cmds.extend(individual_actions::all_action_commands());
    cmds
}
