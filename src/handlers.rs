use std::sync::Arc;
use std::time::Duration;

use solana_client::nonblocking::rpc_client::RpcClient;
use solana_sdk::pubkey::Pubkey;
use solana_sdk::signer::Signer;
use solana_commitment_config::CommitmentConfig;
use tracing::{error, info, warn};

use crate::app::App;
use crate::helpers::*;
use crate::position::save_copy_bought_mints;
use crate::types::*;
use crate::trader;

impl App {
    pub fn buy_by_mint(&mut self, mint: Pubkey, amount_lamports: Option<u64>) {
        let symbol = self.symbol_for(&mint);
        self.status_message = format!("Buying {}...", symbol);

        let config = Arc::clone(&self.config);
        let action_tx = self.action_tx.clone();
        let buy_lamports = amount_lamports.unwrap_or_else(|| self.buy_strategy.resolve(None));

        tokio::spawn(async move {
            let rpc = RpcClient::new_with_commitment(config.rpc_url.clone(), CommitmentConfig::processed());
            let result = crate::jupiter::buy_via_jupiter(
                &rpc, &config.payer, &mint, buy_lamports,
                config.slippage_bps, &config.jup_api_key,
            ).await;

            match result {
                Ok((sig, actual_sol_cost)) => {
                    info!(%sig, %mint, "buy tx sent");
                    let sig_str = sig.to_string();
                    let _ = action_tx.send(Action::RecordTransaction(
                        make_tx_record(&sig_str, &mint, &symbol, "buy", actual_sol_cost),
                    ));
                    let _ = action_tx.send(Action::StatusMessage(format!("Buy {} sent: {}", symbol, &sig_str[..8])));

                    spawn_buy_poller(
                        config.rpc_url.clone(), sig, mint, symbol,
                        action_tx, config, None, None,
                    );
                }
                Err(e) => {
                    error!(error = %e, %mint, "buy failed");
                    notify(&action_tx, format!("\u{274c} <b>BUY FAILED</b> {}: {}", symbol, e));
                }
            }
        });
    }

    pub fn handle_copy_buy(&mut self, item: &FeedItem) {
        let mint = item.mint;
        let copied_wallet = item.user;
        let symbol = self.symbol_for(&mint);

        if self.copy_bought_mints.contains(&mint) {
            info!(%mint, %symbol, "copy trade: skipping duplicate buy");
            let _ = self.action_tx.send(Action::TelegramNotify(format!(
                "\u{26a0}\u{fe0f} <b>COPY SKIP</b> {} — already bought\nCopying: <code>{}</code>\nMint: <code>{}</code>",
                symbol, copied_wallet, mint
            )));
            return;
        }

        info!(%mint, %symbol, user = %item.user, "copy trade: auto-buying");
        self.status_message = format!("Copy buy {}...", symbol);
        self.copy_bought_mints.insert(mint);
        save_copy_bought_mints(&self.copy_bought_mints);

        let config = Arc::clone(&self.config);
        let trading_client = Arc::clone(&self.trading_client);
        let action_tx = self.action_tx.clone();
        let trader_sol = if item.sol_amount > 0.0 { Some(item.sol_amount) } else { None };
        let buy_lamports = self.buy_strategy.resolve(trader_sol);
        let pumpfun_params = build_pumpfun_params_from_item(item, None);
        let dex_source = item.dex_source.clone();
        let trader_tx_sig = item.tx_signature.clone();

        tokio::spawn(async move {
            let result = dispatch_buy(
                &trading_client, &mint, buy_lamports, config.slippage_bps,
                config.tip_amount, pumpfun_params, &dex_source, false,
            ).await;

            let dex_label = dex_source.to_string();
            match result {
                Ok((sig, actual_sol_cost)) => {
                    info!(%sig, %mint, "copy buy tx sent");
                    let sig_str = sig.to_string();
                    let _ = action_tx.send(Action::RecordTransaction(
                        make_tx_record(&sig_str, &mint, &symbol, "buy", actual_sol_cost),
                    ));
                    let buy_sol = actual_sol_cost as f64 / 1_000_000_000.0;
                    let _ = action_tx.send(Action::StatusMessage(format!("Copy buy {} sent: {}", symbol, &sig_str[..8])));

                    let trader_line = trader_tx_sig.as_ref()
                        .map(|ttx| format!("\nTrader Tx: <a href=\"https://solscan.io/tx/{}\">{}</a>", ttx, ttx))
                        .unwrap_or_default();
                    let _ = action_tx.send(Action::TelegramNotify(format!(
                        "\u{1f4e4} <b>COPY BUY</b> {} ({})\n\
                         Copying: <code>{}</code>\n\
                         Mint: <code>{}</code>\n\
                         Amount: {:.4} SOL\n\
                         My Tx: <a href=\"https://solscan.io/tx/{}\">{}</a>{}",
                        symbol, dex_label, copied_wallet, mint, buy_sol, sig_str, sig_str, trader_line
                    )));

                    spawn_buy_poller(
                        config.rpc_url.clone(), sig, mint, symbol,
                        action_tx, config, Some(copied_wallet), trader_tx_sig,
                    );
                }
                Err(e) => {
                    error!(error = %e, %mint, "copy buy failed");
                    let buy_sol = buy_lamports as f64 / 1_000_000_000.0;
                    notify_split(
                        &action_tx,
                        format!("Copy buy {} failed", symbol),
                        format!(
                            "\u{274c} <b>COPY BUY FAILED</b> {}\n\
                             Copying: <code>{}</code>\n\
                             Mint: <code>{}</code>\n\
                             Amount: {:.4} SOL\n\
                             Error: {}",
                            symbol, copied_wallet, mint, buy_sol, e
                        ),
                    );
                }
            }
        });
    }

    pub fn handle_copy_sell(&mut self, item: &FeedItem) {
        let mint = item.mint;
        let symbol = self.symbol_for(&mint);
        let copied_wallet = item.user;

        if self.config.copy_trade_sell_mode == CopyTradeSellMode::CopyOnly
            && !self.copy_bought_mints.contains(&mint)
        {
            info!(%mint, %symbol, "copy trade: skipping sell (not copy-bought)");
            return;
        }

        info!(%mint, %symbol, user = %item.user, "copy trade: auto-selling");
        self.status_message = format!("Copy sell {}...", symbol);

        let config = Arc::clone(&self.config);
        let trading_client = Arc::clone(&self.trading_client);
        let action_tx = self.action_tx.clone();
        let pumpfun_params = build_pumpfun_params_from_item(item, Some(true));
        let dex_source = item.dex_source.clone();

        tokio::spawn(async move {
            let rpc = RpcClient::new_with_commitment(config.rpc_url.clone(), CommitmentConfig::processed());
            let token_amount = match fetch_token_balance(&rpc, &config.payer.pubkey(), &mint).await {
                Some(amount) if amount > 0 => amount,
                _ => {
                    notify_split(
                        &action_tx,
                        format!("Copy sell {} skipped: no tokens", symbol),
                        format!(
                            "\u{26a0}\u{fe0f} <b>COPY SELL SKIP</b> {} — no tokens found on-chain\nCopying: <code>{}</code>\nMint: <code>{}</code>",
                            symbol, copied_wallet, mint
                        ),
                    );
                    return;
                }
            };

            let result = dispatch_sell(
                &trading_client, &mint, token_amount, config.slippage_bps,
                config.tip_amount, pumpfun_params, &dex_source, &config.jup_api_key,
            ).await;

            match result {
                Ok(sig) => {
                    info!(%sig, %mint, "copy sell tx sent");
                    let sig_str = sig.to_string();
                    let _ = action_tx.send(Action::RecordTransaction(
                        make_tx_record(&sig_str, &mint, &symbol, "sell", 0),
                    ));
                    let _ = action_tx.send(Action::StatusMessage(format!("Copy sell {} sent: {}", symbol, &sig_str[..8])));

                    spawn_sell_poller(SellConfirmOpts {
                        rpc_url: config.rpc_url.clone(),
                        sig, sig_str, mint, symbol: symbol.clone(),
                        action_tx, config,
                        confirmed_label: "COPY SOLD",
                        failed_label: "COPY SELL",
                        extra_html: format!("Copying: <code>{}</code>\nMint: <code>{}</code>\n", copied_wallet, mint),
                        post_confirm_action: Some(Action::RemoveCopyBoughtMint(mint)),
                    });
                }
                Err(e) => {
                    error!(error = %e, %mint, "copy sell failed");
                    if is_migration_error(&e) {
                        notify_split(
                            &action_tx,
                            format!("{} migrated to pumpswap", symbol),
                            format!(
                                "\u{26a0}\u{fe0f} <b>MIGRATED</b> {}\n\
                                 Copying: <code>{}</code>\n\
                                 Mint: <code>{}</code>\n\
                                 Token migrated to pumpswap - sell manually",
                                symbol, copied_wallet, mint
                            ),
                        );
                    } else {
                        notify_split(
                            &action_tx,
                            format!("Copy sell {} failed", symbol),
                            format!(
                                "\u{274c} <b>COPY SELL FAILED</b> {}\n\
                                 Copying: <code>{}</code>\n\
                                 Mint: <code>{}</code>\n\
                                 Error: {}",
                                symbol, copied_wallet, mint, e
                            ),
                        );
                    }
                }
            }
        });
    }

    pub fn handle_whitelisted_buy(&mut self, item: &FeedItem) {
        let mint = item.mint;
        let creator = item.creator;
        let symbol = if item.symbol.is_empty() { self.symbol_for(&mint) } else { item.symbol.clone() };

        info!(%mint, %symbol, %creator, "whitelisted creator: auto-buying");
        self.status_message = format!("WL buy {}...", symbol);
        self.whitelisted_bought_mints.insert(mint);
        crate::position::save_whitelisted_bought_mints(&self.whitelisted_bought_mints);

        let config = Arc::clone(&self.config);
        let trading_client = Arc::clone(&self.trading_client);
        let action_tx = self.action_tx.clone();
        let buy_lamports = self.buy_strategy.resolve(None);
        let sell_secs = self.config.whitelisted_creator_sell_secs;
        let pumpfun_params = build_pumpfun_params_from_item(item, None);
        let dex_source = item.dex_source.clone();

        tokio::spawn(async move {
            let result = dispatch_buy(
                &trading_client, &mint, buy_lamports, config.slippage_bps,
                config.tip_amount, pumpfun_params, &dex_source, false,
            ).await;

            match result {
                Ok((sig, actual_sol_cost)) => {
                    info!(%sig, %mint, "whitelisted buy tx sent");
                    let sig_str = sig.to_string();
                    let _ = action_tx.send(Action::RecordTransaction(
                        make_tx_record(&sig_str, &mint, &symbol, "buy", actual_sol_cost),
                    ));
                    let _ = action_tx.send(Action::StatusMessage(format!("WL buy {} sent: {}", symbol, &sig_str[..8])));
                    let _ = action_tx.send(Action::TelegramNotify(format!(
                        "\u{1f4e4} <b>WL BUY</b> {} sent: {}", symbol, &sig_str[..8]
                    )));

                    let action_tx2 = action_tx.clone();
                    let config2 = Arc::clone(&config);
                    let trading_client2 = Arc::clone(&trading_client);
                    let sym2 = symbol.clone();
                    let dex2 = dex_source.clone();
                    tokio::spawn(async move {
                        match poll_confirmation(&config2.rpc_url, sig, Duration::from_secs(30)).await {
                            Ok(()) => {
                                info!(%sig, %mint, "whitelisted buy confirmed");
                                let _ = action_tx2.send(Action::UpdateTransactionStatus {
                                    signature: sig_str, status: "confirmed".into(),
                                });
                                let msg = format!("\u{2705} <b>WL BUY</b> {} confirmed! Auto-sell in {}s", sym2, sell_secs);
                                notify(&action_tx2, msg);
                                refresh_sol_balance(&config2, &action_tx2).await;

                                if sell_secs > 0 {
                                    schedule_wl_auto_sell(
                                        config2, trading_client2, action_tx2,
                                        mint, sym2, dex2, sell_secs,
                                    ).await;
                                }
                            }
                            Err(e) => {
                                warn!(error = %e, %sig, %mint, "whitelisted buy confirmation failed");
                                let status = confirmation_status(&e);
                                let _ = action_tx2.send(Action::UpdateTransactionStatus {
                                    signature: sig_str, status: status.into(),
                                });
                                notify(&action_tx2, format!("\u{274c} <b>WL BUY</b> {} {}: {}", sym2, status, e));
                                refresh_sol_balance(&config2, &action_tx2).await;
                            }
                        }
                    });
                }
                Err(e) => {
                    error!(error = %e, %mint, "whitelisted buy failed");
                    notify(&action_tx, format!("\u{274c} <b>WL BUY FAILED</b> {}: {}", symbol, e));
                }
            }
        });
    }

    pub fn sell_by_mint(&mut self, mint: Pubkey, pct: Option<u8>) {
        let symbol = self.symbol_for(&mint);
        self.status_message = format!("Selling {}...", symbol);

        let config = Arc::clone(&self.config);
        let trading_client = Arc::clone(&self.trading_client);
        let action_tx = self.action_tx.clone();

        tokio::spawn(async move {
            let rpc = RpcClient::new_with_commitment(config.rpc_url.clone(), CommitmentConfig::processed());
            let token_amount = match fetch_token_balance(&rpc, &config.payer.pubkey(), &mint).await {
                Some(amount) if amount > 0 => amount,
                _ => {
                    notify(&action_tx, format!(
                        "\u{26a0}\u{fe0f} <b>SELL</b> {} skipped: no tokens found on-chain", symbol
                    ));
                    return;
                }
            };

            let sell_amount = match pct {
                Some(p) => (token_amount as u128 * p as u128 / 100) as u64,
                None => token_amount,
            };
            let close_ata = pct.is_none() || pct == Some(100);
            let pumpfun_params = fetch_pumpfun_params(&rpc, &mint, Some(close_ata)).await.ok();

            let result = trader::simulate_then_sell(
                &trading_client, &mint, sell_amount, config.slippage_bps,
                pumpfun_params, config.tip_amount, &config.jup_api_key, close_ata,
            ).await;

            match result {
                Ok((_dex, sig)) => {
                    info!(%sig, %mint, "sell tx sent");
                    let sig_str = sig.to_string();
                    let _ = action_tx.send(Action::RecordTransaction(
                        make_tx_record(&sig_str, &mint, &symbol, "sell", 0),
                    ));
                    let _ = action_tx.send(Action::StatusMessage(format!("Sell {} sent: {}", symbol, &sig_str[..8])));

                    spawn_sell_poller(SellConfirmOpts {
                        rpc_url: config.rpc_url.clone(),
                        sig, sig_str, mint, symbol: symbol.clone(),
                        action_tx, config,
                        confirmed_label: "SOLD",
                        failed_label: "SELL",
                        extra_html: format!("Mint: <code>{}</code>\n", mint),
                        post_confirm_action: None,
                    });
                }
                Err(e) => {
                    error!(error = %e, %mint, "sell failed");
                    if is_migration_error(&e) {
                        notify(&action_tx, format!("\u{26a0}\u{fe0f} <b>MIGRATED</b> {} to pumpswap - sell manually", symbol));
                    } else {
                        notify(&action_tx, format!("\u{274c} <b>SELL FAILED</b> {}: {}", symbol, e));
                    }
                }
            }
        });
    }

    pub fn fire_all(&mut self) {
        self.status_message = "FIRE ALL — scanning wallet for token accounts...".into();
        let config = Arc::clone(&self.config);
        let trading_client = Arc::clone(&self.trading_client);
        let action_tx = self.action_tx.clone();

        tokio::spawn(async move {
            if let Err(e) = run_fire_all(&config, &trading_client, &action_tx).await {
                error!(error = %e, "fire_all failed");
                notify(&action_tx, format!("\u{274c} <b>FIRE ALL FAILED</b>: {}", e));
            }
        });
    }
}

async fn schedule_wl_auto_sell(
    config: Arc<Config>,
    trading_client: Arc<sol_trade_sdk::SolanaTrade>,
    action_tx: ActionTx,
    mint: Pubkey,
    symbol: String,
    dex_source: DexSource,
    sell_secs: u64,
) {
    info!(%mint, sell_secs, "scheduling whitelisted auto-sell");
    tokio::time::sleep(Duration::from_secs(sell_secs)).await;

    let rpc = RpcClient::new_with_commitment(config.rpc_url.clone(), CommitmentConfig::processed());
    let token_amount = match fetch_token_balance(&rpc, &config.payer.pubkey(), &mint).await {
        Some(amount) if amount > 0 => amount,
        _ => {
            info!(%mint, "whitelisted auto-sell: no tokens found on-chain");
            return;
        }
    };

    info!(%mint, %symbol, dex = %dex_source, "whitelisted auto-sell triggered");
    let _ = action_tx.send(Action::StatusMessage(format!("WL auto-sell {}...", symbol)));

    let sell_result = match &dex_source {
        DexSource::PumpSwap => {
            trader::sell_pumpswap(&trading_client, &mint, token_amount, config.slippage_bps, config.tip_amount).await
        }
        DexSource::Bonk => {
            trader::sell_bonk(&trading_client, &mint, token_amount, config.slippage_bps, config.tip_amount).await
        }
        _ => {
            let rpc2 = RpcClient::new_with_commitment(config.rpc_url.clone(), CommitmentConfig::processed());
            let pumpfun_params = match fetch_pumpfun_params(&rpc2, &mint, Some(true)).await {
                Ok(p) => p,
                Err(e) => {
                    notify(&action_tx, format!("\u{274c} <b>WL AUTO-SELL FAILED</b> {}: {}", symbol, e));
                    return;
                }
            };
            trader::sell_token(
                &trading_client, &mint, token_amount, config.slippage_bps,
                pumpfun_params, config.tip_amount, &config.jup_api_key,
            ).await
        }
    };

    match sell_result {
        Ok(sell_sig) => {
            info!(%sell_sig, %mint, dex = %dex_source, "whitelisted auto-sell tx sent");
            let sig_str = sell_sig.to_string();
            let _ = action_tx.send(Action::RecordTransaction(
                make_tx_record(&sig_str, &mint, &symbol, "sell", 0),
            ));
            let _ = action_tx.send(Action::StatusMessage(format!("WL auto-sell {} sent: {}", symbol, &sig_str[..8])));

            spawn_sell_poller(SellConfirmOpts {
                rpc_url: config.rpc_url.clone(),
                sig: sell_sig, sig_str, mint, symbol: symbol.clone(),
                action_tx, config,
                confirmed_label: "WL AUTO-SOLD",
                failed_label: "WL AUTO-SELL",
                extra_html: String::new(),
                post_confirm_action: None,
            });
        }
        Err(e) => {
            error!(error = %e, %mint, "whitelisted auto-sell failed");
            if is_migration_error(&e) {
                notify(&action_tx, format!("\u{26a0}\u{fe0f} <b>MIGRATED</b> {} to pumpswap - sell manually", symbol));
            } else {
                notify(&action_tx, format!("\u{274c} <b>WL AUTO-SELL FAILED</b> {}: {}", symbol, e));
            }
        }
    }
}

async fn run_fire_all(
    config: &Arc<Config>,
    trading_client: &Arc<sol_trade_sdk::SolanaTrade>,
    action_tx: &ActionTx,
) -> Result<(), anyhow::Error> {
    let rpc = RpcClient::new_with_commitment(config.rpc_url.clone(), CommitmentConfig::processed());
    let owner = config.payer.pubkey();

    let token_program = solana_sdk::pubkey!("TokenkegQfeZyiNwAJbNbGKPFXCWuBvf9Ss623VQ5DA");
    let token_2022_program = sol_trade_sdk::constants::TOKEN_PROGRAM_2022;
    let wsol = solana_sdk::pubkey!("So11111111111111111111111111111111111111112");

    let mut to_sell: Vec<(Pubkey, u64)> = Vec::new();
    let mut empty_atas: Vec<(Pubkey, Pubkey)> = Vec::new();

    for program in [token_program, token_2022_program] {
        let accounts = match rpc.get_token_accounts_by_owner(
            &owner,
            solana_client::rpc_request::TokenAccountsFilter::ProgramId(program),
        ).await {
            Ok(a) => a,
            Err(e) => {
                warn!(error = %e, %program, "failed to fetch token accounts");
                continue;
            }
        };

        for keyed in &accounts {
            let (mint, amount) = match parse_token_account_data(&keyed.account.data) {
                Some(v) => v,
                None => continue,
            };
            if mint == wsol { continue; }
            if amount > 0 {
                to_sell.push((mint, amount));
            } else {
                let ata_pubkey: Pubkey = keyed.pubkey.parse().unwrap_or_default();
                if ata_pubkey != Pubkey::default() {
                    empty_atas.push((ata_pubkey, program));
                }
            }
        }
    }

    if to_sell.is_empty() && empty_atas.is_empty() {
        notify(action_tx, "FIRE ALL — no token accounts found in wallet".to_string());
        return Ok(());
    }

    let total = to_sell.len();
    let empty_count = empty_atas.len();
    let mut header = format!(
        "FIRE ALL — found {} token(s) to sell, {} empty account(s) to close",
        total, empty_count,
    );
    header.push_str("\n\nP&amp;L is unavailable for on-chain discovered tokens (no entry price tracked).");
    let _ = action_tx.send(Action::TelegramNotify(header));

    for (i, (mint, token_amount)) in to_sell.iter().enumerate() {
        let mint = *mint;
        let token_amount = *token_amount;
        let idx = i + 1;
        let mint_short = {
            let s = mint.to_string();
            format!("{}..{}", &s[..4], &s[s.len()-2..])
        };

        let pumpfun_params = fetch_pumpfun_params(&rpc, &mint, Some(true)).await.ok();

        match trader::simulate_then_sell(
            trading_client, &mint, token_amount, config.slippage_bps,
            pumpfun_params, config.tip_amount, &config.jup_api_key, true,
        ).await {
            Ok((dex, sig)) => {
                let sig_str = sig.to_string();
                let _ = action_tx.send(Action::RecordTransaction(
                    make_tx_record(&sig_str, &mint, &mint_short, "fire_sell", 0),
                ));
                let _ = action_tx.send(Action::TelegramNotify(format!(
                    "[{}/{}] <code>{}</code> — {} sell sent: <a href=\"https://solscan.io/tx/{}\">{}</a>",
                    idx, total, mint_short, dex, sig_str, sig_str
                )));

                let action_tx2 = action_tx.clone();
                let rpc_url = config.rpc_url.clone();
                let ms = mint_short.clone();
                tokio::spawn(async move {
                    match poll_confirmation(&rpc_url, sig, Duration::from_secs(30)).await {
                        Ok(()) => {
                            let _ = action_tx2.send(Action::UpdateTransactionStatus {
                                signature: sig_str, status: "confirmed".into(),
                            });
                            let _ = action_tx2.send(Action::TelegramNotify(format!("<code>{}</code> — confirmed!", ms)));
                        }
                        Err(e) => {
                            let status = if e.to_string().contains("failed:") { "failed" } else { "unconfirmed" };
                            let _ = action_tx2.send(Action::UpdateTransactionStatus {
                                signature: sig_str, status: status.into(),
                            });
                            let _ = action_tx2.send(Action::TelegramNotify(format!("<code>{}</code> — {}: {}", ms, status, e)));
                        }
                    }
                });
            }
            Err(e) => {
                let _ = action_tx.send(Action::TelegramNotify(format!(
                    "[{}/{}] <code>{}</code> — {}", idx, total, mint, e
                )));
            }
        }
    }

    if empty_count > 0 {
        let _ = action_tx.send(Action::StatusMessage(format!("Closing {} empty token account(s)...", empty_count)));
        let mut closed = 0u32;
        for (ata, token_prog) in &empty_atas {
            let close_ix = solana_sdk::instruction::Instruction {
                program_id: *token_prog,
                accounts: vec![
                    solana_sdk::instruction::AccountMeta::new(*ata, false),
                    solana_sdk::instruction::AccountMeta::new(owner, false),
                    solana_sdk::instruction::AccountMeta::new_readonly(owner, true),
                ],
                data: vec![9],
            };
            let blockhash = match rpc.get_latest_blockhash().await {
                Ok(bh) => bh,
                Err(e) => { warn!(error = %e, "failed to get blockhash for closing ATA"); continue; }
            };
            let tx = solana_sdk::transaction::Transaction::new_signed_with_payer(
                &[close_ix], Some(&owner), &[&*config.payer], blockhash,
            );
            match rpc.send_and_confirm_transaction(&tx).await {
                Ok(_) => { closed += 1; }
                Err(e) => { warn!(error = %e, %ata, "failed to close empty token account"); }
            }
        }
        let rent = closed as f64 * 0.00203928;
        let _ = action_tx.send(Action::TelegramNotify(format!(
            "Closed {}/{} empty token account(s), reclaimed ~{:.4} SOL", closed, empty_count, rent
        )));
    }

    let done_msg = format!("<b>FIRE ALL complete</b> — processed {} token(s)", total);
    notify(action_tx, done_msg);
    refresh_sol_balance(config, action_tx).await;
    Ok(())
}
