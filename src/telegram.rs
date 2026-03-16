use std::sync::Arc;

use solana_sdk::pubkey::Pubkey;
use teloxide::prelude::*;
use teloxide::types::{InlineKeyboardButton, InlineKeyboardMarkup, ParseMode};
use teloxide::utils::command::BotCommands;
use tokio::sync::mpsc;
use tracing::{error, warn};

use crate::app::SharedApp;
use crate::types::{Action, BuyAmountStrategy};
use crate::format;
use crate::position;
#[derive(BotCommands, Clone)]
#[command(rename_rule = "lowercase")]
enum Command {
    #[command(description = "Welcome message")]
    Start,
    #[command(description = "Show all commands")]
    Help,
    #[command(description = "gRPC status, wallet, balance, stats")]
    Status,
    #[command(description = "List positions with P&L")]
    Positions,
    #[command(description = "Recent transaction history")]
    Transactions,
    #[command(description = "Buy token: /buy {mint} [amount_sol]")]
    Buy(String),
    #[command(description = "Sell token: /sell {mint} [pct]")]
    Sell(String),
    #[command(description = "Sell all positions")]
    Sellall,
    #[command(description = "Sell ALL tokens in wallet (on-chain scan)")]
    Fireall,
    #[command(description = "Show SOL balance")]
    Balance,
    #[command(description = "Refresh and show all P&L")]
    Pnl,
    #[command(description = "Show current config")]
    Config,
    #[command(description = "Set buy strategy: /setbuy 0.05 | ratio 0.5 0.1 | trader 0.1")]
    Setbuy(String),
    #[command(description = "Copy-trade status")]
    Copy,
    #[command(description = "Add copy-trade wallet")]
    Addcopy(String),
    #[command(description = "Remove copy-trade wallet")]
    Rmcopy(String),
    #[command(description = "Add whitelisted creator")]
    Addwl(String),
    #[command(description = "Remove whitelisted creator")]
    Rmwl(String),
    #[command(description = "Pause auto-trading")]
    Pause,
    #[command(description = "Resume auto-trading")]
    Unpause,
}

fn main_menu_keyboard() -> InlineKeyboardMarkup {
    InlineKeyboardMarkup::new(vec![
        vec![
            InlineKeyboardButton::callback("Status", "status"),
            InlineKeyboardButton::callback("Balance", "balance"),
            InlineKeyboardButton::callback("Positions", "positions"),
        ],
        vec![
            InlineKeyboardButton::callback("Transactions", "transactions"),
            InlineKeyboardButton::callback("P&L", "pnl"),
            InlineKeyboardButton::callback("Config", "config"),
        ],
        vec![
            InlineKeyboardButton::callback("Copy Trade", "copy"),
            InlineKeyboardButton::callback("Sell All", "sellall"),
            InlineKeyboardButton::callback("Fire All", "fireall"),
        ],
        vec![
            InlineKeyboardButton::callback("Pause", "pause"),
            InlineKeyboardButton::callback("Unpause", "unpause"),
            InlineKeyboardButton::callback("Help", "help"),
        ],
    ])
}

fn back_keyboard() -> InlineKeyboardMarkup {
    InlineKeyboardMarkup::new(vec![vec![
        InlineKeyboardButton::callback("Refresh", "refresh"),
        InlineKeyboardButton::callback("Menu", "menu"),
    ]])
}

pub async fn start_bot(
    bot: Bot,
    chat_ids: Arc<Vec<ChatId>>,
    action_tx: mpsc::UnboundedSender<Action>,
    app: SharedApp,
) {
    if let Err(e) = bot.set_my_commands(Command::bot_commands()).await {
        error!(error = %e, "failed to register bot commands menu");
    }

    let chat_ids_for_msg = Arc::clone(&chat_ids);
    let chat_ids_for_cb = Arc::clone(&chat_ids);

    let cmd_handler = Update::filter_message()
        .filter(move |msg: Message| chat_ids_for_msg.contains(&msg.chat.id))
        .filter_command::<Command>()
        .endpoint(handle_command);

    let callback_handler = Update::filter_callback_query()
        .filter(move |q: CallbackQuery| {
            q.message
                .as_ref()
                .map(|m| chat_ids_for_cb.contains(&m.chat().id))
                .unwrap_or(false)
        })
        .endpoint(handle_callback);

    let handler = dptree::entry().branch(cmd_handler).branch(callback_handler);
    let deps = dptree::deps![action_tx, app];

    Dispatcher::builder(bot, handler)
        .dependencies(deps)
        .enable_ctrlc_handler()
        .build()
        .dispatch()
        .await;
}

async fn send_html(bot: &Bot, chat_id: ChatId, text: &str, keyboard: InlineKeyboardMarkup) {
    let mut req = bot.send_message(chat_id, text);
    req = req.parse_mode(ParseMode::Html);
    req = req.reply_markup(keyboard);
    if let Err(e) = req.await {
        error!(error = %e, "failed to send telegram message");
    }
}

async fn handle_command(
    bot: Bot,
    msg: Message,
    cmd: Command,
    action_tx: mpsc::UnboundedSender<Action>,
    app: SharedApp,
) -> Result<(), teloxide::RequestError> {
    let chat_id = msg.chat.id;

    match cmd {
        Command::Start => {
            send_html(
                &bot,
                chat_id,
                "Welcome to Solhawk Bot!\n\nTap a button or use /help for commands.",
                main_menu_keyboard(),
            )
            .await;
        }
        Command::Help => {
            send_html(&bot, chat_id, &Command::descriptions().to_string(), main_menu_keyboard()).await;
        }
        Command::Status => {
            let app = app.lock().await;
            send_html(&bot, chat_id, &format::format_status(&app), back_keyboard()).await;
        }
        Command::Positions => {
            send_html(&bot, chat_id, "Position tracking removed. Use /fireall to sell all tokens.", back_keyboard()).await;
        }
        Command::Transactions => {
            let app = app.lock().await;
            send_html(&bot, chat_id, &format::format_transactions(&app), back_keyboard()).await;
        }
        Command::Buy(mint_str) => {
            let text = handle_buy(&action_tx, &mint_str).await;
            send_html(&bot, chat_id, &text, back_keyboard()).await;
        }
        Command::Sell(mint_str) => {
            let text = handle_sell(&action_tx, &mint_str).await;
            send_html(&bot, chat_id, &text, back_keyboard()).await;
        }
        Command::Sellall => {
            let _ = action_tx.send(Action::FireAll);
            send_html(&bot, chat_id, "Selling all tokens...", back_keyboard()).await;
        }
        Command::Fireall => {
            let _ = action_tx.send(Action::FireAll);
            send_html(
                &bot,
                chat_id,
                "<b>FIRE ALL</b> — scanning wallet for all token accounts...\n\n\
                 <i>This sells EVERY token in your wallet, not just tracked positions. \
                 P&amp;L will be unavailable for tokens discovered on-chain (no entry price).</i>",
                back_keyboard(),
            ).await;
        }
        Command::Balance => {
            let app = app.lock().await;
            let text = format!("SOL Balance: <b>{:.4}</b>", app.sol_balance);
            send_html(&bot, chat_id, &text, back_keyboard()).await;
        }
        Command::Pnl => {
            send_html(&bot, chat_id, "P&amp;L tracking removed. Use /fireall to sell all tokens.", back_keyboard()).await;
        }
        Command::Config => {
            let app = app.lock().await;
            send_html(&bot, chat_id, &format::format_config(&app), back_keyboard()).await;
        }
        Command::Setbuy(args_str) => {
            let text = parse_setbuy_args(&args_str, &app).await;
            send_html(&bot, chat_id, &text, back_keyboard()).await;
        }
        Command::Copy => {
            let app = app.lock().await;
            send_html(&bot, chat_id, &format::format_copy_status(&app), back_keyboard()).await;
        }
        Command::Addcopy(addr_str) => {
            let text = handle_add_copy(&app, &addr_str).await;
            send_html(&bot, chat_id, &text, back_keyboard()).await;
        }
        Command::Rmcopy(addr_str) => {
            let text = handle_rm_copy(&app, &addr_str).await;
            send_html(&bot, chat_id, &text, back_keyboard()).await;
        }
        Command::Addwl(addr_str) => {
            let text = handle_add_wl(&app, &addr_str).await;
            send_html(&bot, chat_id, &text, back_keyboard()).await;
        }
        Command::Rmwl(addr_str) => {
            let text = handle_rm_wl(&app, &addr_str).await;
            send_html(&bot, chat_id, &text, back_keyboard()).await;
        }
        Command::Pause => {
            let mut app = app.lock().await;
            app.paused = true;
            send_html(&bot, chat_id, "Bot <b>paused</b> — auto-trading disabled. Manual /buy and /sell still work.", back_keyboard()).await;
        }
        Command::Unpause => {
            let mut app = app.lock().await;
            app.paused = false;
            send_html(&bot, chat_id, "Bot <b>unpaused</b> — auto-trading resumed.", back_keyboard()).await;
        }
    }

    Ok(())
}

async fn handle_callback(
    bot: Bot,
    q: CallbackQuery,
    action_tx: mpsc::UnboundedSender<Action>,
    app: SharedApp,
) -> Result<(), teloxide::RequestError> {
    bot.answer_callback_query(&q.id).await?;

    let chat_id = match q.message {
        Some(ref m) => m.chat().id,
        None => return Ok(()),
    };

    let data = q.data.unwrap_or_default();

    if let Some(mint_str) = data.strip_prefix("sell:") {
        let text = handle_sell(&action_tx, mint_str).await;
        send_html(&bot, chat_id, &text, back_keyboard()).await;
    } else {
        match data.as_str() {
            "menu" => {
                send_html(
                    &bot,
                    chat_id,
                    "Tap a button:",
                    main_menu_keyboard(),
                )
                .await;
            }
            "status" | "refresh" => {
                let app = app.lock().await;
                send_html(&bot, chat_id, &format::format_status(&app), back_keyboard()).await;
            }
            "balance" => {
                let app = app.lock().await;
                let text = format!("SOL Balance: <b>{:.4}</b>", app.sol_balance);
                send_html(&bot, chat_id, &text, back_keyboard()).await;
            }
            "positions" => {
                send_html(&bot, chat_id, "Position tracking removed. Use /fireall to sell all tokens.", back_keyboard()).await;
            }
            "transactions" => {
                let app = app.lock().await;
                send_html(&bot, chat_id, &format::format_transactions(&app), back_keyboard()).await;
            }
            "pnl" => {
                send_html(&bot, chat_id, "P&amp;L tracking removed. Use /fireall to sell all tokens.", back_keyboard()).await;
            }
            "config" => {
                let app = app.lock().await;
                send_html(&bot, chat_id, &format::format_config(&app), back_keyboard()).await;
            }
            "copy" => {
                let app = app.lock().await;
                send_html(&bot, chat_id, &format::format_copy_status(&app), back_keyboard()).await;
            }
            "sellall" => {
                let _ = action_tx.send(Action::FireAll);
                send_html(&bot, chat_id, "Selling all tokens...", back_keyboard()).await;
            }
            "fireall" => {
                let _ = action_tx.send(Action::FireAll);
                send_html(
                    &bot,
                    chat_id,
                    "<b>FIRE ALL</b> — scanning wallet for all token accounts...\n\n\
                     <i>This sells EVERY token in your wallet, not just tracked positions. \
                     P&amp;L will be unavailable for tokens discovered on-chain (no entry price).</i>",
                    back_keyboard(),
                ).await;
            }
            "help" => {
                send_html(&bot, chat_id, &Command::descriptions().to_string(), main_menu_keyboard()).await;
            }
            "pause" => {
                let mut app = app.lock().await;
                app.paused = true;
                send_html(&bot, chat_id, "Bot <b>paused</b> — auto-trading disabled. Manual /buy and /sell still work.", back_keyboard()).await;
            }
            "unpause" => {
                let mut app = app.lock().await;
                app.paused = false;
                send_html(&bot, chat_id, "Bot <b>unpaused</b> — auto-trading resumed.", back_keyboard()).await;
            }
            _ => {}
        }
    }

    Ok(())
}

async fn handle_buy(
    action_tx: &mpsc::UnboundedSender<Action>,
    input: &str,
) -> String {
    let parts: Vec<&str> = input.split_whitespace().collect();
    if parts.is_empty() {
        return "Usage: /buy &lt;mint_address&gt; [amount_sol]".to_string();
    }

    let mint: Pubkey = match parts[0].parse() {
        Ok(pk) => pk,
        Err(_) => return format!("Invalid mint address: {}", parts[0]),
    };

    let amount_lamports: Option<u64> = if parts.len() > 1 {
        match parts[1].parse::<f64>() {
            Ok(sol) if sol > 0.0 => Some((sol * 1_000_000_000.0) as u64),
            _ => return format!("Invalid amount: {}. Usage: /buy &lt;mint&gt; [amount_sol]", parts[1]),
        }
    } else {
        None
    };

    let _ = action_tx.send(Action::BuyMint {
        mint,
        amount_lamports,
    });
    let sol_str = match amount_lamports {
        Some(lam) => format!("{:.4} SOL", lam as f64 / 1_000_000_000.0),
        None => "default amount".to_string(),
    };
    format!("Buying <code>{}</code> for {}...", mint, sol_str)
}

async fn handle_sell(
    action_tx: &mpsc::UnboundedSender<Action>,
    input: &str,
) -> String {
    let parts: Vec<&str> = input.split_whitespace().collect();
    if parts.is_empty() {
        return "Usage: /sell &lt;mint_address&gt; [percentage]".to_string();
    }

    let mint: Pubkey = match parts[0].parse() {
        Ok(pk) => pk,
        Err(_) => return format!("Invalid mint address: {}", parts[0]),
    };

    let pct: Option<u8> = if parts.len() > 1 {
        match parts[1].trim_end_matches('%').parse::<u8>() {
            Ok(p) if p > 0 && p <= 100 => Some(p),
            _ => return format!("Invalid percentage: {}. Use 1-100.", parts[1]),
        }
    } else {
        None
    };

    let _ = action_tx.send(Action::SellMint { mint, pct });
    let pct_str = match pct {
        Some(p) => format!("{}%", p),
        None => "100%".to_string(),
    };
    format!("Selling {} of <code>{}</code>...", pct_str, mint)
}

async fn handle_add_copy(app: &SharedApp, addr_str: &str) -> String {
    let addr_str = addr_str.trim();
    if addr_str.is_empty() {
        return "Usage: /addcopy &lt;wallet_address&gt;".to_string();
    }
    let pk: Pubkey = match addr_str.parse() {
        Ok(pk) => pk,
        Err(_) => return format!("Invalid address: {}", addr_str),
    };
    let mut app = app.lock().await;
    if app.config.copy_trade_addresses.contains_key(&pk) {
        return format!("<code>{}</code> already in config copy list", pk);
    }
    if !app.extra_copy_addresses.insert(pk) {
        return format!("<code>{}</code> already in copy list", pk);
    }
    position::save_runtime_copy_address(&pk);
    format!("Added <code>{}</code> to copy trade [all platforms]", pk)
}

async fn handle_rm_copy(app: &SharedApp, addr_str: &str) -> String {
    let addr_str = addr_str.trim();
    if addr_str.is_empty() {
        return "Usage: /rmcopy &lt;wallet_address&gt;".to_string();
    }
    let pk: Pubkey = match addr_str.parse() {
        Ok(pk) => pk,
        Err(_) => return format!("Invalid address: {}", addr_str),
    };
    let mut app = app.lock().await;
    if app.extra_copy_addresses.remove(&pk) {
        position::remove_runtime_copy_address(&pk);
        format!("Removed <code>{}</code> from copy list", pk)
    } else {
        format!("<code>{}</code> not found in copy list", pk)
    }
}

async fn handle_add_wl(app: &SharedApp, addr_str: &str) -> String {
    let addr_str = addr_str.trim();
    if addr_str.is_empty() {
        return "Usage: /addwl &lt;creator_address&gt;".to_string();
    }
    let pk: Pubkey = match addr_str.parse() {
        Ok(pk) => pk,
        Err(_) => return format!("Invalid address: {}", addr_str),
    };
    let mut app = app.lock().await;
    if app.config.whitelisted_creators.contains_key(&pk) {
        return format!("<code>{}</code> already in config WL", pk);
    }
    if !app.extra_whitelisted_creators.insert(pk) {
        return format!("<code>{}</code> already in WL", pk);
    }
    position::save_runtime_wl_address(&pk);
    format!("Added <code>{}</code> to whitelisted creators (saved)", pk)
}

async fn handle_rm_wl(app: &SharedApp, addr_str: &str) -> String {
    let addr_str = addr_str.trim();
    if addr_str.is_empty() {
        return "Usage: /rmwl &lt;creator_address&gt;".to_string();
    }
    let pk: Pubkey = match addr_str.parse() {
        Ok(pk) => pk,
        Err(_) => return format!("Invalid address: {}", addr_str),
    };
    let mut app = app.lock().await;
    if app.extra_whitelisted_creators.remove(&pk) {
        position::remove_runtime_wl_address(&pk);
        format!("Removed <code>{}</code> from WL", pk)
    } else {
        format!("<code>{}</code> not found in WL list", pk)
    }
}

async fn parse_setbuy_args(args: &str, app: &SharedApp) -> String {
    let parts: Vec<&str> = args.split_whitespace().collect();
    if parts.is_empty() {
        return "Usage:\n\
                /setbuy 0.05 — fixed amount\n\
                /setbuy ratio 0.5 0.1 — 50% of trader, max 0.1 SOL\n\
                /setbuy trader 0.1 — match trader, max 0.1 SOL"
            .to_string();
    }

    let strategy = match parts[0].to_lowercase().as_str() {
        "ratio" => {
            if parts.len() < 3 {
                return "Usage: /setbuy ratio &lt;ratio&gt; &lt;max_sol&gt;\nExample: /setbuy ratio 0.5 0.1".to_string();
            }
            let ratio: f64 = match parts[1].parse() {
                Ok(r) if r > 0.0 => r,
                _ => return format!("Invalid ratio: {}", parts[1]),
            };
            let max: f64 = match parts[2].parse() {
                Ok(m) if m > 0.0 => m,
                _ => return format!("Invalid max: {}", parts[2]),
            };
            BuyAmountStrategy::Ratio {
                ratio,
                max: (max * 1_000_000_000.0) as u64,
            }
        }
        "trader" | "trader_value" => {
            if parts.len() < 2 {
                return "Usage: /setbuy trader &lt;max_sol&gt;\nExample: /setbuy trader 0.1".to_string();
            }
            let max: f64 = match parts[1].parse() {
                Ok(m) if m > 0.0 => m,
                _ => return format!("Invalid max: {}", parts[1]),
            };
            BuyAmountStrategy::TraderValue {
                max: (max * 1_000_000_000.0) as u64,
            }
        }
        _ => {
            let sol: f64 = match parts[0].parse() {
                Ok(s) if s > 0.0 => s,
                _ => return format!("Invalid amount: {}. Usage: /setbuy 0.05", parts[0]),
            };
            let lamports = (sol * 1_000_000_000.0) as u64;
            BuyAmountStrategy::FixedAmount(lamports.max(1_000_000))
        }
    };

    let mut app = app.lock().await;
    app.set_buy_strategy(strategy);
    format!("Buy strategy set to <b>{}</b>", app.buy_strategy)
}

pub async fn send_notification(bot: &Bot, chat_id: ChatId, text: &str) {
    let mut req = bot.send_message(chat_id, text);
    req = req.parse_mode(ParseMode::Html);
    if let Err(e) = req.await {
        warn!(error = %e, "failed to send telegram notification");
    }
}
