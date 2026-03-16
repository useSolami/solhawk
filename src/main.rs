mod app;
mod config;
mod feed;
mod format;
mod handlers;
mod helpers;
mod jupiter;
mod pumpfun;
mod position;
mod telegram;
mod trader;
mod types;

use std::sync::Arc;
use std::time::Duration;

use solana_sdk::signer::Signer;
use tokio::sync::mpsc;
use tracing::{error, info, warn};
use solana_commitment_config::CommitmentConfig;

use sol_trade_sdk::common::types::TradeConfig;
use sol_trade_sdk::SolanaTrade;

use crate::app::{App, SharedApp};
use crate::config::{build_swqos_configs, load_config, load_yaml_config, strip_html_tags};
use crate::types::{Action, FeedItem};

#[tokio::main]
async fn main() -> Result<(), Box<dyn std::error::Error>> {
    init_logging();

    rustls::crypto::ring::default_provider()
        .install_default()
        .ok();

    let yaml = load_yaml_config();

    assert!(!yaml.telegram_bot_token.is_empty(), "telegram_bot_token is required in config.yaml");
    let telegram_token = yaml.telegram_bot_token.clone();

    assert!(!yaml.telegram_chat_ids.is_empty(), "telegram_chat_ids is required in config.yaml");
    let telegram_chat_ids: Vec<teloxide::types::ChatId> =
        yaml.telegram_chat_ids.iter().map(|id| teloxide::types::ChatId(*id)).collect();

    let config = Arc::new(load_config(&yaml));
    log_config_summary(&config);

    let swqos_configs = build_swqos_configs(&yaml);
    let trade_config = TradeConfig::new(
        config.rpc_url.clone(),
        swqos_configs,
        CommitmentConfig::processed(),
    );
    let trading_client = Arc::new(SolanaTrade::new(Arc::clone(&config.payer), trade_config).await);
    info!("TradingClient initialized");

    let (action_tx, mut action_rx) = mpsc::unbounded_channel::<Action>();
    let (feed_tx, mut feed_rx) = mpsc::unbounded_channel::<FeedItem>();

    let shared_app: SharedApp = Arc::new(tokio::sync::Mutex::new(App::new(
        Arc::clone(&config),
        Arc::clone(&trading_client),
        action_tx.clone(),
    )));

    spawn_initial_balance(Arc::clone(&shared_app));
    spawn_grpc_loop(Arc::clone(&config), feed_tx, action_tx.clone());
    spawn_telegram_bot(&telegram_token, &yaml.telegram_chat_ids, action_tx.clone(), Arc::clone(&shared_app));
    send_startup_notification(&shared_app, &config, &action_tx).await;

    let bot = teloxide::Bot::new(&telegram_token);
    let chat_ids = Arc::new(telegram_chat_ids);
    let mut refresh_interval = tokio::time::interval(Duration::from_secs(10));
    refresh_interval.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);

    info!("Bot running. Telegram polling active.");

    loop {
        tokio::select! {
            Some(item) = feed_rx.recv() => {
                let mut app = shared_app.lock().await;
                app.push_feed_item(item);
            }
            Some(action) = action_rx.recv() => {
                if handle_action(action, &shared_app, &bot, &chat_ids).await {
                    break;
                }
            }
            _ = refresh_interval.tick() => {
                let app = shared_app.lock().await;
                app.refresh_sol_balance();
            }
            _ = tokio::signal::ctrl_c() => {
                info!("Ctrl+C received, shutting down...");
                let app = shared_app.lock().await;
                app.on_quit().await;
                break;
            }
        }
    }

    println!("Solhawk stopped. Positions saved.");
    Ok(())
}

async fn handle_action(
    action: Action,
    shared_app: &SharedApp,
    bot: &teloxide::Bot,
    chat_ids: &[teloxide::types::ChatId],
) -> bool {
    match action {
        Action::Quit => {
            let app = shared_app.lock().await;
            app.on_quit().await;
            true
        }
        Action::GrpcConnected(connected) => {
            shared_app.lock().await.stats.grpc_connected = connected;
            false
        }
        Action::StatusMessage(msg) => {
            shared_app.lock().await.status_message = strip_html_tags(&msg);
            false
        }
        Action::SolBalanceUpdate(sol) => {
            shared_app.lock().await.sol_balance = sol;
            false
        }
        Action::RecordTransaction(tx) => {
            shared_app.lock().await.record_transaction(tx);
            false
        }
        Action::UpdateTransactionStatus { signature, status } => {
            shared_app.lock().await.update_transaction_status(&signature, &status);
            false
        }
        Action::TelegramNotify(text) => {
            for cid in chat_ids {
                telegram::send_notification(bot, *cid, &text).await;
            }
            false
        }
        Action::BuyMint { mint, amount_lamports } => {
            shared_app.lock().await.buy_by_mint(mint, amount_lamports);
            false
        }
        Action::SellMint { mint, pct } => {
            shared_app.lock().await.sell_by_mint(mint, pct);
            false
        }
        Action::FireAll => {
            shared_app.lock().await.fire_all();
            false
        }
        Action::RemoveCopyBoughtMint(mint) => {
            let mut app = shared_app.lock().await;
            app.copy_bought_mints.remove(&mint);
            crate::position::save_copy_bought_mints(&app.copy_bought_mints);
            false
        }
    }
}

fn init_logging() {
    let log_file = std::fs::OpenOptions::new()
        .create(true)
        .append(true)
        .open("solhawk.log")
        .ok();

    if let Some(file) = log_file {
        tracing_subscriber::fmt()
            .with_env_filter(tracing_subscriber::EnvFilter::from_default_env())
            .with_writer(file)
            .with_ansi(false)
            .init();
    } else {
        tracing_subscriber::fmt()
            .with_env_filter(tracing_subscriber::EnvFilter::from_default_env())
            .init();
    }
}

fn log_config_summary(config: &crate::types::Config) {
    println!("Wallet: {}", config.payer.pubkey());
    info!(wallet = %config.payer.pubkey(), "solhawk starting");

    if config.copy_trade_addresses.is_empty() {
        info!("Copy trade disabled");
    } else {
        info!(
            count = config.copy_trade_addresses.len(),
            mode = %config.copy_trade_sell_mode,
            "Copy trading {} addresses", config.copy_trade_addresses.len()
        );
    }

    if config.whitelisted_creators.is_empty() {
        info!("Whitelisted creators disabled");
    } else {
        info!(
            count = config.whitelisted_creators.len(),
            sell_secs = config.whitelisted_creator_sell_secs,
            "Whitelisted {} creators, auto-sell after {}s",
            config.whitelisted_creators.len(), config.whitelisted_creator_sell_secs
        );
    }
}

fn spawn_initial_balance(shared_app: SharedApp) {
    tokio::spawn(async move {
        let app = shared_app.lock().await;
        app.refresh_sol_balance();
    });
}

fn spawn_grpc_loop(
    config: Arc<crate::types::Config>,
    feed_tx: mpsc::UnboundedSender<FeedItem>,
    action_tx: mpsc::UnboundedSender<Action>,
) {
    tokio::spawn(async move {
        let mut retry_count: u32 = 0;
        loop {
            let _ = action_tx.send(Action::GrpcConnected(false));
            let _ = action_tx.send(Action::StatusMessage("gRPC connecting...".into()));
            let err_str = feed::subscribe_feed(&config, &feed_tx, &action_tx)
                .await
                .err()
                .map(|e| e.to_string());

            if let Some(err_str) = err_str {
                error!(error = %err_str, retry_count, "gRPC connection failed");

                if err_str.contains("invalid api key")
                    || err_str.contains("not have valid authentication")
                {
                    let msg = "\u{274c} <b>gRPC auth failed</b>: invalid API key. Shutting down.".to_string();
                    let _ = action_tx.send(Action::TelegramNotify(msg));
                    let _ = action_tx.send(Action::StatusMessage("gRPC auth failed — shutting down".into()));
                    tokio::time::sleep(Duration::from_secs(2)).await;
                    let _ = action_tx.send(Action::Quit);
                    return;
                }

                let _ = action_tx.send(Action::StatusMessage(format!("gRPC failed: {}", err_str)));
            } else {
                warn!("gRPC stream ended, reconnecting...");
                let _ = action_tx.send(Action::StatusMessage("gRPC stream ended, reconnecting...".into()));
                retry_count = 0;
            }

            let _ = action_tx.send(Action::GrpcConnected(false));
            retry_count += 1;
            let delay = std::cmp::min(2u64.saturating_pow(retry_count), 60);
            warn!(delay_secs = delay, "gRPC retrying in {delay}s...");
            let _ = action_tx.send(Action::StatusMessage(format!("gRPC reconnecting in {}s...", delay)));
            tokio::time::sleep(Duration::from_secs(delay)).await;
        }
    });
}

fn spawn_telegram_bot(
    token: &str,
    chat_ids: &[i64],
    action_tx: mpsc::UnboundedSender<Action>,
    shared_app: SharedApp,
) {
    let bot = teloxide::Bot::new(token);
    let chat_ids: Arc<Vec<teloxide::types::ChatId>> =
        Arc::new(chat_ids.iter().map(|id| teloxide::types::ChatId(*id)).collect());
    tokio::spawn(async move {
        telegram::start_bot(bot, chat_ids, action_tx, shared_app).await;
    });
}

async fn send_startup_notification(
    shared_app: &SharedApp,
    config: &Arc<crate::types::Config>,
    action_tx: &mpsc::UnboundedSender<Action>,
) {
    let app = shared_app.lock().await;
    let now = chrono::Utc::now().format("%Y-%m-%d %H:%M:%S UTC");
    let wallet = config.payer.pubkey();
    let buy_str = app.buy_strategy.to_string();
    let copy_count = config.copy_trade_addresses.len() + app.extra_copy_addresses.len();
    let wl_count = config.whitelisted_creators.len() + app.extra_whitelisted_creators.len();

    let mut msg = format!(
        "\u{2705} <b>Bot session started</b>\n\
         {}\n\n\
         Wallet: <code>{}</code>\n\
         Buy: {}",
        now, wallet, buy_str,
    );
    if copy_count > 0 {
        msg.push_str(&format!("\nCopy trade: {} addresses ({})", copy_count, config.copy_trade_sell_mode));
    }
    if wl_count > 0 {
        msg.push_str(&format!("\nWL creators: {} (auto-sell {}s)", wl_count, config.whitelisted_creator_sell_secs));
    }
    let _ = action_tx.send(Action::TelegramNotify(msg));
}
