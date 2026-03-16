use solana_sdk::signature::Signature;
use solana_sdk::pubkey::Pubkey;
use solana_sdk::signer::Signer;
use tracing::{info, warn};

use sol_trade_sdk::SolanaTrade;
use sol_trade_sdk::TradeTokenType;
use sol_trade_sdk::trading::core::params::{BonkParams, DexParamEnum, PumpFunParams, PumpSwapParams};
use sol_trade_sdk::trading::factory::DexType;
use sol_trade_sdk::common::GasFeeStrategy;
use sol_trade_sdk::instruction::utils::pumpswap as pumpswap_utils;

const MIN_BUY_BALANCE_LAMPORTS: u64 = 5_000_000;

async fn check_balance(client: &SolanaTrade, amount: u64) -> Result<(), anyhow::Error> {
    let balance = client.infrastructure.rpc.get_balance(&client.payer.pubkey()).await?;
    let required = amount + MIN_BUY_BALANCE_LAMPORTS;
    if balance < required {
        return Err(anyhow::anyhow!(
            "insufficient SOL: have {:.4}, need {:.4} (buy + fees)",
            balance as f64 / 1e9, required as f64 / 1e9,
        ));
    }
    Ok(())
}

fn extract_sig<E: std::fmt::Display>(
    success: bool,
    signatures: &[Signature],
    error: Option<E>,
) -> Result<Signature, String> {
    if !success {
        return Err(error.map(|e| e.to_string()).unwrap_or_else(|| "unknown error".into()));
    }
    signatures.first().copied().ok_or_else(|| "no signature returned".into())
}

fn make_gas_fee_strategy(tip: f64) -> GasFeeStrategy {
    let s = GasFeeStrategy::new();
    s.set_global_fee_strategy(150000, 150000, 500000, 500000, tip, tip);
    s
}

#[allow(clippy::too_many_arguments)]
fn make_buy_params(
    dex_type: DexType,
    mint: Pubkey,
    amount: u64,
    slippage_bps: u64,
    blockhash: solana_sdk::hash::Hash,
    extension_params: DexParamEnum,
    simulate: bool,
    tip: f64,
    create_mint_ata: bool,
) -> sol_trade_sdk::TradeBuyParams {
    sol_trade_sdk::TradeBuyParams {
        dex_type,
        input_token_type: TradeTokenType::SOL,
        mint,
        input_token_amount: amount,
        slippage_basis_points: Some(slippage_bps),
        recent_blockhash: Some(blockhash),
        extension_params,
        address_lookup_table_account: None,
        wait_transaction_confirmed: false,
        create_input_token_ata: true,
        close_input_token_ata: true,
        create_mint_ata,
        durable_nonce: None,
        fixed_output_token_amount: None,
        gas_fee_strategy: make_gas_fee_strategy(tip),
        simulate,
        use_exact_sol_amount: Some(true),
        grpc_recv_us: None,
    }
}

#[allow(clippy::too_many_arguments)]
fn make_sell_params(
    dex_type: DexType,
    mint: Pubkey,
    token_amount: u64,
    slippage_bps: u64,
    blockhash: solana_sdk::hash::Hash,
    extension_params: DexParamEnum,
    close_mint_ata: bool,
    simulate: bool,
    tip: f64,
) -> sol_trade_sdk::TradeSellParams {
    sol_trade_sdk::TradeSellParams {
        dex_type,
        output_token_type: TradeTokenType::SOL,
        mint,
        input_token_amount: token_amount,
        slippage_basis_points: Some(slippage_bps),
        recent_blockhash: Some(blockhash),
        with_tip: true,
        extension_params,
        address_lookup_table_account: None,
        wait_transaction_confirmed: false,
        create_output_token_ata: false,
        close_output_token_ata: false,
        close_mint_token_ata: close_mint_ata,
        durable_nonce: None,
        fixed_output_token_amount: None,
        gas_fee_strategy: make_gas_fee_strategy(tip),
        simulate,
        grpc_recv_us: None,
    }
}

async fn run_sim(client: &SolanaTrade, params: sol_trade_sdk::TradeSellParams) -> String {
    match client.sell(params).await {
        Ok((_s, _sigs, Some(err))) => format!("\n\n<b>Simulation:</b>\n<code>{}</code>", err),
        Ok(_) => "\n\n<b>Simulation:</b> no error (state may have changed)".to_string(),
        Err(e) => format!("\n\n<b>Simulation:</b>\n<code>{}</code>", e),
    }
}

async fn execute_sell(
    client: &SolanaTrade,
    dex_type: DexType,
    dex_label: &str,
    mint: &Pubkey,
    token_amount: u64,
    slippage_bps: u64,
    ext: DexParamEnum,
    sim_ext: DexParamEnum,
    tip: f64,
) -> Result<Signature, anyhow::Error> {
    let rpc = &client.infrastructure.rpc;
    let blockhash = rpc.get_latest_blockhash().await?;
    let params = make_sell_params(dex_type.clone(), *mint, token_amount, slippage_bps, blockhash, ext, true, false, tip);
    let (success, signatures, error) = client.sell(params).await?;

    match extract_sig(success, &signatures, error) {
        Ok(sig) => {
            info!(%sig, %mint, token_amount, "sell tx sent via {}", dex_label);
            Ok(sig)
        }
        Err(err_msg) => {
            let blockhash = rpc.get_latest_blockhash().await?;
            let sim_params = make_sell_params(dex_type, *mint, token_amount, slippage_bps, blockhash, sim_ext, true, true, tip);
            let sim = run_sim(client, sim_params).await;
            Err(anyhow::anyhow!("{}{}", err_msg, sim))
        }
    }
}

async fn execute_buy(
    client: &SolanaTrade,
    dex_type: DexType,
    dex_label: &str,
    mint: &Pubkey,
    amount: u64,
    slippage_bps: u64,
    ext: DexParamEnum,
    tip: f64,
    has_position: bool,
) -> Result<(Signature, u64), anyhow::Error> {
    check_balance(client, amount).await?;
    let rpc = &client.infrastructure.rpc;
    let blockhash = rpc.get_latest_blockhash().await?;
    let params = make_buy_params(dex_type, *mint, amount, slippage_bps, blockhash, ext, false, tip, !has_position);
    let (success, signatures, error) = client.buy(params).await?;

    extract_sig(success, &signatures, error)
        .map(|sig| {
            info!(%sig, %mint, amount, "buy tx sent via {}", dex_label);
            (sig, amount)
        })
        .map_err(|err_msg| anyhow::anyhow!("{} buy failed: {}", dex_label, err_msg))
}

pub async fn buy_token(
    client: &SolanaTrade,
    mint: &Pubkey,
    buy_amount_lamports: u64,
    slippage_bps: u64,
    pumpfun_params: PumpFunParams,
    tip: f64,
    has_position: bool,
) -> Result<(Signature, u64), anyhow::Error> {
    execute_buy(
        client, DexType::PumpFun, "PumpFun", mint, buy_amount_lamports,
        slippage_bps, DexParamEnum::PumpFun(pumpfun_params), tip, has_position,
    ).await
}

pub async fn buy_pumpswap(
    client: &SolanaTrade,
    mint: &Pubkey,
    buy_amount_lamports: u64,
    slippage_bps: u64,
    tip: f64,
    has_position: bool,
) -> Result<(Signature, u64), anyhow::Error> {
    let rpc = &client.infrastructure.rpc;
    let pumpswap_params = resolve_pumpswap_params(rpc, mint).await?;
    execute_buy(
        client, DexType::PumpSwap, "PumpSwap", mint, buy_amount_lamports,
        slippage_bps, DexParamEnum::PumpSwap(pumpswap_params), tip, has_position,
    ).await
}

pub async fn buy_bonk(
    client: &SolanaTrade,
    mint: &Pubkey,
    buy_amount_lamports: u64,
    slippage_bps: u64,
    tip: f64,
    has_position: bool,
) -> Result<(Signature, u64), anyhow::Error> {
    let rpc = &client.infrastructure.rpc;
    let bonk_params = resolve_bonk_params(rpc, mint).await?;
    execute_buy(
        client, DexType::Bonk, "Bonk", mint, buy_amount_lamports,
        slippage_bps, DexParamEnum::Bonk(bonk_params), tip, has_position,
    ).await
}

pub async fn sell_token(
    client: &SolanaTrade,
    mint: &Pubkey,
    token_amount: u64,
    slippage_bps: u64,
    pumpfun_params: PumpFunParams,
    tip: f64,
    jup_api_key: &str,
) -> Result<Signature, anyhow::Error> {
    let ext = DexParamEnum::PumpFun(pumpfun_params.clone());
    let sim_ext = DexParamEnum::PumpFun(pumpfun_params);
    match execute_sell(client, DexType::PumpFun, "PumpFun", mint, token_amount, slippage_bps, ext, sim_ext, tip).await {
        Ok(sig) => return Ok(sig),
        Err(pumpfun_err) => {
            warn!(%mint, error = %pumpfun_err, "PumpFun sell failed, trying PumpSwap fallback");
            match sell_pumpswap(client, mint, token_amount, slippage_bps, tip).await {
                Ok(sig) => return Ok(sig),
                Err(pumpswap_err) => {
                    warn!(%mint, error = %pumpswap_err, "PumpSwap sell failed, trying Jupiter fallback");
                    let rpc = &client.infrastructure.rpc;
                    crate::jupiter::sell_via_jupiter(rpc, &client.payer, mint, token_amount, slippage_bps, jup_api_key)
                        .await
                        .map_err(|jup_err| anyhow::anyhow!(
                            "PumpFun: {}. PumpSwap: {}. Jupiter: {}",
                            pumpfun_err, pumpswap_err, jup_err
                        ))
                }
            }
        }
    }
}

pub async fn sell_pumpswap(
    client: &SolanaTrade,
    mint: &Pubkey,
    token_amount: u64,
    slippage_bps: u64,
    tip: f64,
) -> Result<Signature, anyhow::Error> {
    let rpc = &client.infrastructure.rpc;
    let pumpswap_params = resolve_pumpswap_params(rpc, mint).await?;
    let ext = DexParamEnum::PumpSwap(pumpswap_params.clone());
    let sim_ext = DexParamEnum::PumpSwap(pumpswap_params);
    execute_sell(client, DexType::PumpSwap, "PumpSwap", mint, token_amount, slippage_bps, ext, sim_ext, tip).await
}

pub async fn sell_bonk(
    client: &SolanaTrade,
    mint: &Pubkey,
    token_amount: u64,
    slippage_bps: u64,
    tip: f64,
) -> Result<Signature, anyhow::Error> {
    let rpc = &client.infrastructure.rpc;
    let bonk_params = resolve_bonk_params(rpc, mint).await?;
    let ext = DexParamEnum::Bonk(bonk_params.clone());
    let sim_ext = DexParamEnum::Bonk(bonk_params);
    execute_sell(client, DexType::Bonk, "Bonk", mint, token_amount, slippage_bps, ext, sim_ext, tip).await
}

async fn try_sim_sell(
    client: &SolanaTrade,
    dex_type: DexType,
    dex_label: &'static str,
    mint: &Pubkey,
    token_amount: u64,
    slippage_bps: u64,
    ext: DexParamEnum,
    close_mint_ata: bool,
    tip: f64,
) -> Result<(&'static str, Signature), String> {
    let rpc = &client.infrastructure.rpc;
    let blockhash = rpc.get_latest_blockhash().await.map_err(|e| format!("blockhash: {}", e))?;
    let sim_params = make_sell_params(dex_type.clone(), *mint, token_amount, slippage_bps, blockhash, ext.clone(), close_mint_ata, true, tip);

    match client.sell(sim_params).await {
        Ok((true, _, _)) => {
            let blockhash = rpc.get_latest_blockhash().await.map_err(|e| format!("blockhash: {}", e))?;
            let real_params = make_sell_params(dex_type, *mint, token_amount, slippage_bps, blockhash, ext, close_mint_ata, false, tip);
            let (success, sigs, error) = client.sell(real_params).await.map_err(|e| format!("sell error: {}", e))?;
            if success {
                let sig = *sigs.first().ok_or_else(|| "no signature".to_string())?;
                info!(%sig, %mint, "sell via {} (sim passed)", dex_label);
                return Ok((dex_label, sig));
            }
            let err = error.map(|e| e.to_string()).unwrap_or_else(|| "unknown".into());
            Err(format!("sim passed but tx failed: {}", err))
        }
        Ok((false, _, err)) => {
            Err(format!("sim failed: {}", err.map(|e| e.to_string()).unwrap_or_else(|| "unknown".into())))
        }
        Err(e) => Err(format!("sim error: {}", e)),
    }
}

#[allow(clippy::too_many_arguments)]
pub async fn simulate_then_sell(
    client: &SolanaTrade,
    mint: &Pubkey,
    token_amount: u64,
    slippage_bps: u64,
    pumpfun_params: Option<PumpFunParams>,
    tip: f64,
    jup_api_key: &str,
    close_mint_ata: bool,
) -> Result<(&'static str, Signature), anyhow::Error> {
    let rpc = &client.infrastructure.rpc;
    let mut reasons: Vec<(&str, String)> = Vec::new();

    if let Some(params) = pumpfun_params {
        let ext = DexParamEnum::PumpFun(params);
        match try_sim_sell(client, DexType::PumpFun, "PumpFun", mint, token_amount, slippage_bps, ext, close_mint_ata, tip).await {
            Ok(result) => return Ok(result),
            Err(reason) => reasons.push(("PumpFun", reason)),
        }
    } else {
        reasons.push(("PumpFun", "no bonding curve found".into()));
    }

    match resolve_pumpswap_params(rpc, mint).await {
        Ok(params) => {
            let ext = DexParamEnum::PumpSwap(params);
            match try_sim_sell(client, DexType::PumpSwap, "PumpSwap", mint, token_amount, slippage_bps, ext, close_mint_ata, tip).await {
                Ok(result) => return Ok(result),
                Err(reason) => reasons.push(("PumpSwap", reason)),
            }
        }
        Err(_) => reasons.push(("PumpSwap", "no pool found".into())),
    }

    match resolve_bonk_params(rpc, mint).await {
        Ok(params) => {
            let ext = DexParamEnum::Bonk(params);
            match try_sim_sell(client, DexType::Bonk, "Bonk", mint, token_amount, slippage_bps, ext, close_mint_ata, tip).await {
                Ok(result) => return Ok(result),
                Err(reason) => reasons.push(("Bonk", reason)),
            }
        }
        Err(_) => reasons.push(("Bonk", "no pool found".into())),
    }

    warn!(%mint, "all DEX sells failed, trying Jupiter");
    match crate::jupiter::sell_via_jupiter(rpc, &client.payer, mint, token_amount, slippage_bps, jup_api_key).await {
        Ok(sig) => Ok(("Jupiter", sig)),
        Err(jup_err) => {
            let detail: String = reasons.iter()
                .map(|(name, reason)| format!("{}: {}", name, reason))
                .chain(std::iter::once(format!("Jupiter: {}", jup_err)))
                .collect::<Vec<_>>()
                .join(". ");
            Err(anyhow::anyhow!("{}", detail))
        }
    }
}

async fn resolve_pumpswap_params(
    rpc: &solana_client::nonblocking::rpc_client::RpcClient,
    mint: &Pubkey,
) -> Result<PumpSwapParams, anyhow::Error> {
    let (pool_address, _pool) = pumpswap_utils::find_by_mint(rpc, mint).await?;
    PumpSwapParams::from_pool_address_by_rpc(rpc, &pool_address).await
}

async fn resolve_bonk_params(
    rpc: &solana_client::nonblocking::rpc_client::RpcClient,
    mint: &Pubkey,
) -> Result<BonkParams, anyhow::Error> {
    BonkParams::from_mint_by_rpc(rpc, mint, false).await
}
