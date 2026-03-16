use std::sync::Arc;
use std::time::Duration;

use solana_client::nonblocking::rpc_client::RpcClient;
use solana_sdk::pubkey;
use solana_sdk::pubkey::Pubkey;
use solana_sdk::signer::Signer;
use solana_commitment_config::CommitmentConfig;
use sol_trade_sdk::trading::core::params::PumpFunParams;
use tracing::{info, warn};

use crate::position::TxRecord;
use crate::pumpfun;
use crate::types::{Action, ActionTx, Config, DexSource, FeedItem};
use crate::trader;

pub fn notify(tx: &ActionTx, msg: String) {
    let _ = tx.send(Action::StatusMessage(msg.clone()));
    let _ = tx.send(Action::TelegramNotify(msg));
}
pub fn notify_split(tx: &ActionTx, status: String, tg: String) {
    let _ = tx.send(Action::StatusMessage(status));
    let _ = tx.send(Action::TelegramNotify(tg));
}

pub fn make_tx_record(sig: &str, mint: &Pubkey, symbol: &str, kind: &str, sol_lamports: u64) -> TxRecord {
    TxRecord {
        signature: sig.to_string(),
        mint: mint.to_string(),
        symbol: symbol.to_string(),
        kind: kind.into(),
        sol_amount_lamports: sol_lamports,
        timestamp: chrono::Utc::now().timestamp(),
        status: "pending".into(),
    }
}

pub fn confirmation_status(e: &anyhow::Error) -> &'static str {
    if e.to_string().contains("failed:") { "failed" } else { "unconfirmed" }
}

pub async fn poll_confirmation(
    rpc_url: &str,
    sig: solana_sdk::signature::Signature,
    timeout: Duration,
) -> Result<(), anyhow::Error> {
    let rpc = RpcClient::new_with_commitment(rpc_url.to_string(), CommitmentConfig::confirmed());
    let start = std::time::Instant::now();
    loop {
        if start.elapsed() > timeout {
            return Err(anyhow::anyhow!("confirmation timeout"));
        }
        if let Ok(statuses) = rpc.get_signature_statuses(&[sig]).await
            && let Some(Some(status)) = statuses.value.first() {
                if let Some(ref err) = status.err {
                    return Err(anyhow::anyhow!("failed: {:?}", err));
                }
                if status.confirmations.is_none() || status.confirmations.unwrap_or(0) > 0 {
                    return Ok(());
                }
            }
        tokio::time::sleep(Duration::from_millis(500)).await;
    }
}

pub async fn refresh_sol_balance(config: &Arc<Config>, action_tx: &ActionTx) {
    let rpc = RpcClient::new_with_commitment(config.rpc_url.clone(), CommitmentConfig::processed());
    match rpc.get_balance(&config.payer.pubkey()).await {
        Ok(lamports) => {
            let _ = action_tx.send(Action::SolBalanceUpdate(lamports as f64 / 1_000_000_000.0));
        }
        Err(e) => warn!(error = %e, "failed to fetch SOL balance"),
    }
}

pub async fn dispatch_buy(
    client: &sol_trade_sdk::SolanaTrade,
    mint: &Pubkey,
    buy_lamports: u64,
    slippage_bps: u64,
    tip: f64,
    pumpfun_params: PumpFunParams,
    dex_source: &DexSource,
    has_position: bool,
) -> Result<(solana_sdk::signature::Signature, u64), anyhow::Error> {
    match dex_source {
        DexSource::PumpSwap => {
            trader::buy_pumpswap(client, mint, buy_lamports, slippage_bps, tip, has_position).await
        }
        DexSource::Bonk => {
            trader::buy_bonk(client, mint, buy_lamports, slippage_bps, tip, has_position).await
        }
        _ => {
            trader::buy_token(client, mint, buy_lamports, slippage_bps, pumpfun_params, tip, has_position).await
        }
    }
}

pub async fn dispatch_sell(
    client: &sol_trade_sdk::SolanaTrade,
    mint: &Pubkey,
    token_amount: u64,
    slippage_bps: u64,
    tip: f64,
    pumpfun_params: PumpFunParams,
    dex_source: &DexSource,
    jup_api_key: &str,
) -> Result<solana_sdk::signature::Signature, anyhow::Error> {
    match dex_source {
        DexSource::PumpSwap => {
            trader::sell_pumpswap(client, mint, token_amount, slippage_bps, tip).await
        }
        DexSource::Bonk => {
            trader::sell_bonk(client, mint, token_amount, slippage_bps, tip).await
        }
        _ => {
            trader::sell_token(client, mint, token_amount, slippage_bps, pumpfun_params, tip, jup_api_key).await
        }
    }
}
pub struct SellConfirmOpts {
    pub rpc_url: String,
    pub sig: solana_sdk::signature::Signature,
    pub sig_str: String,
    pub mint: Pubkey,
    pub symbol: String,
    pub action_tx: ActionTx,
    pub config: Arc<Config>,
    pub confirmed_label: &'static str,
    pub failed_label: &'static str,
    pub extra_html: String,
    pub post_confirm_action: Option<Action>,
}

pub fn spawn_sell_poller(opts: SellConfirmOpts) {
    tokio::spawn(async move {
        let SellConfirmOpts {
            rpc_url, sig, sig_str, mint, symbol, action_tx, config,
            confirmed_label, failed_label, extra_html, post_confirm_action,
        } = opts;
        match poll_confirmation(&rpc_url, sig, Duration::from_secs(30)).await {
            Ok(()) => {
                info!(%sig, %mint, "{} confirmed", confirmed_label);
                let _ = action_tx.send(Action::UpdateTransactionStatus {
                    signature: sig_str.clone(),
                    status: "confirmed".into(),
                });
                let msg = format!(
                    "\u{2705} <b>{}</b> {}\n{}\
                     Tx: <a href=\"https://solscan.io/tx/{}\">{}</a>",
                    confirmed_label, symbol, extra_html, sig_str, sig_str
                );
                let _ = action_tx.send(Action::StatusMessage(format!("{} {} confirmed", confirmed_label, symbol)));
                let _ = action_tx.send(Action::TelegramNotify(msg));
                if let Some(action) = post_confirm_action {
                    let _ = action_tx.send(action);
                }
                refresh_sol_balance(&config, &action_tx).await;
            }
            Err(e) => {
                warn!(error = %e, %sig, %mint, "{} confirmation failed", failed_label);
                let status = confirmation_status(&e);
                let _ = action_tx.send(Action::UpdateTransactionStatus {
                    signature: sig_str,
                    status: status.into(),
                });
                let msg = format!("\u{274c} <b>{}</b> {} {}: {}", failed_label, symbol, status, e);
                notify(&action_tx, msg);
                refresh_sol_balance(&config, &action_tx).await;
            }
        }
    });
}

#[allow(clippy::too_many_arguments)]
pub fn spawn_buy_poller(
    rpc_url: String,
    sig: solana_sdk::signature::Signature,
    mint: Pubkey,
    symbol: String,
    action_tx: ActionTx,
    config: Arc<Config>,
    copied_wallet: Option<Pubkey>,
    trader_tx_sig: Option<String>,
) {
    tokio::spawn(async move {
        match poll_confirmation(&rpc_url, sig, Duration::from_secs(30)).await {
            Ok(()) => {
                info!(%sig, %mint, "buy confirmed");
                let _ = action_tx.send(Action::UpdateTransactionStatus {
                    signature: sig.to_string(),
                    status: "confirmed".into(),
                });

                let label = if copied_wallet.is_some() { "COPY BUY CONFIRMED" } else { "BUY" };
                let msg = if let Some(cw) = copied_wallet {
                    let trader_line = trader_tx_sig.as_ref()
                        .map(|ttx| format!("\nTrader Tx: <a href=\"https://solscan.io/tx/{}\">{}</a>", ttx, ttx))
                        .unwrap_or_default();
                    format!(
                        "\u{2705} <b>{}</b> {}\n\
                         Copying: <code>{}</code>\n\
                         Mint: <code>{}</code>\n\
                         My Tx: <a href=\"https://solscan.io/tx/{}\">{}</a>{}",
                        label, symbol, cw, mint, sig, sig, trader_line
                    )
                } else {
                    format!(
                        "\u{2705} <b>{}</b> {} confirmed!\n\
                         Mint: <code>{}</code>\n\
                         Tx: <a href=\"https://solscan.io/tx/{}\">{}</a>",
                        label, symbol, mint, sig, sig
                    )
                };
                notify(&action_tx, msg);
                refresh_sol_balance(&config, &action_tx).await;
            }
            Err(e) => {
                warn!(error = %e, %sig, %mint, "buy confirmation failed");
                let status = confirmation_status(&e);
                let _ = action_tx.send(Action::UpdateTransactionStatus {
                    signature: sig.to_string(),
                    status: status.into(),
                });
                let label = if copied_wallet.is_some() { "COPY BUY" } else { "BUY" };
                let msg = format!("\u{274c} <b>{}</b> {} {}: {}", label, symbol, status, e);
                notify(&action_tx, msg);
                refresh_sol_balance(&config, &action_tx).await;
            }
        }
    });
}
pub async fn fetch_token_balance(
    rpc: &RpcClient,
    owner: &Pubkey,
    mint: &Pubkey,
) -> Option<u64> {
    let filter = solana_client::rpc_request::TokenAccountsFilter::Mint(*mint);
    let accounts = rpc.get_token_accounts_by_owner(owner, filter).await.ok()?;
    for keyed in &accounts {
        if let Some((m, amount)) = parse_token_account_data(&keyed.account.data) {
            if m == *mint && amount > 0 {
                return Some(amount);
            }
        }
    }
    None
}

pub fn parse_token_account_data(data: &solana_client::rpc_response::UiAccountData) -> Option<(Pubkey, u64)> {
    use solana_client::rpc_response::UiAccountData;
    match data {
        UiAccountData::Json(parsed) => {
            let info = parsed.parsed.get("info")?;
            let mint_str = info.get("mint")?.as_str()?;
            let amount_str = info.get("tokenAmount")?.get("amount")?.as_str()?;
            let mint: Pubkey = mint_str.parse().ok()?;
            let amount: u64 = amount_str.parse().ok()?;
            Some((mint, amount))
        }
        _ => {
            let raw = data.decode()?;
            if raw.len() < 72 { return None; }
            let mint = Pubkey::try_from(&raw[0..32]).ok()?;
            let amount = u64::from_le_bytes(raw[64..72].try_into().ok()?);
            Some((mint, amount))
        }
    }
}

pub fn build_pumpfun_params_from_item(item: &FeedItem, close_token_account_when_sell: Option<bool>) -> PumpFunParams {
    let token_program = if item.token_program == Pubkey::default() {
        pubkey!("TokenkegQfeZyiNwAJbNbGKPFXCWuBvf9Ss623VQ5DA")
    } else {
        item.token_program
    };

    let associated_bonding_curve = if item.associated_bonding_curve != Pubkey::default() {
        item.associated_bonding_curve
    } else {
        let associated_token_program = pubkey!("ATokenGPvbdGVxr1b2hvZbsiqW5xWH25efTNsLJA8knL");
        let (ata, _) = Pubkey::find_program_address(
            &[
                item.bonding_curve.as_ref(),
                token_program.as_ref(),
                item.mint.as_ref(),
            ],
            &associated_token_program,
        );
        ata
    };

    let creator_vault = if item.creator_vault != Pubkey::default() {
        item.creator_vault
    } else {
        pumpfun::derive_creator_vault(&item.bonding_curve)
    };

    PumpFunParams::from_trade(
        item.bonding_curve,
        associated_bonding_curve,
        item.mint,
        item.creator,
        creator_vault,
        item.virtual_token_reserves,
        item.virtual_sol_reserves,
        item.real_token_reserves,
        item.real_sol_reserves,
        close_token_account_when_sell,
        item.fee_recipient,
        token_program,
        item.is_cashback_coin,
    )
}

pub async fn fetch_pumpfun_params(
    rpc: &RpcClient,
    mint: &Pubkey,
    close_token_account_when_sell: Option<bool>,
) -> Result<PumpFunParams, anyhow::Error> {
    let mut curve_result = None;
    for attempt in 0..3 {
        match pumpfun::fetch_bonding_curve_account(rpc, mint).await {
            Ok(r) => { curve_result = Some(r); break; }
            Err(e) => {
                warn!(attempt, error = %e, "fetch bonding curve failed, retrying");
                tokio::time::sleep(Duration::from_millis(100)).await;
            }
        }
    }
    let (bonding_curve, bonding_curve_pda) =
        curve_result.ok_or_else(|| anyhow::anyhow!("failed to fetch bonding curve after 3 retries"))?;

    let mint_account = rpc.get_account(mint).await?;
    let token_program = mint_account.owner;
    let associated_token_program = pubkey!("ATokenGPvbdGVxr1b2hvZbsiqW5xWH25efTNsLJA8knL");
    let (associated_bonding_curve, _) = Pubkey::find_program_address(
        &[
            bonding_curve_pda.as_ref(),
            token_program.as_ref(),
            mint.as_ref(),
        ],
        &associated_token_program,
    );
    let creator_vault = bonding_curve.get_creator_vault_pda();

    Ok(PumpFunParams {
        bonding_curve,
        associated_bonding_curve,
        creator_vault,
        token_program,
        close_token_account_when_sell,
    })
}

pub fn is_migration_error(e: &anyhow::Error) -> bool {
    let s = e.to_string();
    s.contains("curve is complete") || s.contains("CurveComplete")
}
