use std::collections::HashSet;

use solana_sdk::pubkey::Pubkey;
use solana_sdk::signer::Signer;

use crate::app::App;
use crate::types::{DexSource, FeedKind};

pub fn short_pubkey(pk: &Pubkey) -> String {
    let s = pk.to_string();
    if s.len() > 8 {
        format!("{}..{}", &s[..4], &s[s.len() - 4..])
    } else {
        s
    }
}

fn format_age(secs: i64) -> String {
    if secs < 0 {
        "0s".into()
    } else if secs < 60 {
        format!("{}s", secs)
    } else if secs < 3600 {
        format!("{}m", secs / 60)
    } else {
        format!("{}h", secs / 3600)
    }
}

fn html_escape(s: &str) -> String {
    s.replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
}

fn fmt_addr_platforms(addr: &Pubkey, platforms: &HashSet<DexSource>) -> String {
    if platforms.is_empty() {
        format!("<code>{}</code> [all]", addr)
    } else {
        let mut names: Vec<String> = platforms.iter().map(|p| p.to_string()).collect();
        names.sort();
        format!("<code>{}</code> [{}]", addr, names.join(", "))
    }
}

pub fn format_status(app: &App) -> String {
    let wallet = app.config.payer.pubkey().to_string();
    let grpc = if app.stats.grpc_connected {
        "connected"
    } else {
        "disconnected"
    };
    let buy_sol = app.buy_strategy.to_string();
    let mut out = format!(
        "<b>Status</b>\n\
         Wallet: <code>{}</code>\n\
         SOL: <b>{:.4}</b>\n\
         gRPC: {}\n\
         Launches seen: {}\n\
         Trades seen: {}\n\
         Buy: {}\n\
         Status: {}",
        html_escape(&wallet),
        app.sol_balance,
        grpc,
        app.stats.tokens_seen,
        app.stats.trades_seen,
        buy_sol,
        html_escape(&app.status_message),
    );

    let total_copy = app.config.copy_trade_addresses.len() + app.extra_copy_addresses.len();
    if total_copy == 0 {
        out.push_str("\n\n<b>Copy Trade:</b> off");
    } else {
        out.push_str(&format!(
            "\n\n<b>Copy Trade:</b> {} ({} addresses)",
            app.config.copy_trade_sell_mode,
            total_copy,
        ));
        for (addr, platforms) in &app.config.copy_trade_addresses {
            out.push_str(&format!("\n  {}", fmt_addr_platforms(addr, platforms)));
        }
        for addr in &app.extra_copy_addresses {
            out.push_str(&format!("\n  <code>{}</code> [all] (added via /addcopy)", addr));
        }
    }

    let total_wl = app.config.whitelisted_creators.len() + app.extra_whitelisted_creators.len();
    if total_wl == 0 {
        out.push_str("\n\n<b>WL Creators:</b> off");
    } else {
        out.push_str(&format!(
            "\n\n<b>WL Creators:</b> {} (auto-sell {}s)",
            total_wl,
            app.config.whitelisted_creator_sell_secs,
        ));
        for (addr, platforms) in &app.config.whitelisted_creators {
            out.push_str(&format!("\n  {}", fmt_addr_platforms(addr, platforms)));
        }
        for addr in &app.extra_whitelisted_creators {
            out.push_str(&format!("\n  <code>{}</code> (session)", addr));
        }
    }

    out
}

pub fn format_transactions(app: &App) -> String {
    if app.transactions.is_empty() {
        return "No transactions.".into();
    }
    let now = chrono::Utc::now().timestamp();
    let mut out = format!("<b>Transactions ({})</b>\n", app.transactions.len());
    for (i, tx) in app.transactions.iter().take(20).enumerate() {
        let kind = tx.kind.to_uppercase();
        let sol = tx.sol_amount_lamports as f64 / 1_000_000_000.0;
        let age = format_age(now - tx.timestamp);
        let status = match tx.status.as_str() {
            "confirmed" => "\u{2713}",
            "failed" => "\u{2717} FAIL",
            "unconfirmed" => "? UNCONF",
            _ => "...",
        };
        out.push_str(&format!(
            "\n{}. {} <b>{}</b> {:.3} SOL {} ({})",
            i + 1,
            kind,
            html_escape(&tx.symbol),
            sol,
            status,
            age,
        ));
    }
    if app.transactions.len() > 20 {
        out.push_str(&format!("\n...and {} more", app.transactions.len() - 20));
    }
    out
}

pub fn format_config(app: &App) -> String {
    let buy_sol = app.buy_strategy.to_string();
    let slip = app.config.slippage_bps;
    let tip = app.config.tip_amount;

    let mut out = format!(
        "<b>Config</b>\n\
         Buy: {}\n\
         Slippage: {} bps\n\
         Tip: {:.4} SOL",
        buy_sol, slip, tip,
    );

    if app.config.copy_trade_addresses.is_empty() {
        out.push_str("\n\n<b>Copy Trade:</b> off");
    } else {
        out.push_str(&format!(
            "\n\n<b>Copy Trade:</b> {} addresses ({})",
            app.config.copy_trade_addresses.len(),
            app.config.copy_trade_sell_mode,
        ));
        for (addr, platforms) in &app.config.copy_trade_addresses {
            out.push_str(&format!("\n  {}", fmt_addr_platforms(addr, platforms)));
        }
    }

    if app.config.whitelisted_creators.is_empty() {
        out.push_str("\n\n<b>WL Creators:</b> off");
    } else {
        out.push_str(&format!(
            "\n\n<b>WL Creators:</b> {} (auto-sell {}s)",
            app.config.whitelisted_creators.len(),
            app.config.whitelisted_creator_sell_secs,
        ));
        for (addr, platforms) in &app.config.whitelisted_creators {
            out.push_str(&format!("\n  {}", fmt_addr_platforms(addr, platforms)));
        }
    }

    out
}

pub fn format_copy_status(app: &App) -> String {
    let mut out = String::new();
    if app.config.copy_trade_addresses.is_empty() {
        out.push_str("Copy trading: <b>off</b>");
    } else {
        out.push_str(&format!(
            "<b>Copy Trade ({} addresses, {})</b>\n",
            app.config.copy_trade_addresses.len(),
            app.config.copy_trade_sell_mode
        ));
        for (addr, platforms) in &app.config.copy_trade_addresses {
            out.push_str(&format!("  {}\n", fmt_addr_platforms(addr, platforms)));
        }
    }
    if !app.copy_trades.is_empty() {
        let now = chrono::Utc::now().timestamp();
        out.push_str(&format!(
            "\n<b>Recent copy trades ({})</b>",
            app.copy_trades.len()
        ));
        for (i, item) in app.copy_trades.iter().take(10).enumerate() {
            let side = match item.kind {
                FeedKind::Buy => "BUY",
                FeedKind::Sell => "SELL",
                _ => "?",
            };
            let label = if !item.symbol.is_empty() {
                item.symbol.clone()
            } else {
                short_pubkey(&item.mint)
            };
            let age = format_age(now - item.timestamp);
            out.push_str(&format!(
                "\n{}. {} <b>{}</b> {:.3} SOL ({})",
                i + 1,
                side,
                html_escape(&label),
                item.sol_amount,
                age,
            ));
        }
    }
    out
}
