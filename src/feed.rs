use std::sync::Arc;
use std::time::Duration;

use solana_sdk::pubkey::Pubkey;
use tokio::sync::mpsc;
use tracing::info;

use sol_parser_sdk::grpc::{
    AccountFilter, ClientConfig, EventType, EventTypeFilter, OrderMode, Protocol,
    TransactionFilter, YellowstoneGrpc,
};
use sol_parser_sdk::DexEvent;
use sol_parser_sdk::parser::{BonkTradeEvent, BonkPoolCreateEvent};

use crate::types::{Action, Config, DexSource, FeedItem, FeedKind};

type BonkCache = Arc<std::sync::Mutex<std::collections::HashMap<Pubkey, Pubkey>>>;

pub async fn subscribe_feed(
    config: &Arc<Config>,
    feed_tx: &mpsc::UnboundedSender<FeedItem>,
    action_tx: &mpsc::UnboundedSender<Action>,
) -> Result<(), Box<dyn std::error::Error>> {
    let endpoint = &config.grpc_endpoint;
    info!(%endpoint, "connecting to geyser backend via sol-parser-sdk");

    let grpc_config = ClientConfig {
        enable_metrics: false,
        connection_timeout_ms: 10000,
        request_timeout_ms: 30000,
        enable_tls: endpoint.starts_with("https"),
        order_mode: OrderMode::Unordered,
        ..Default::default()
    };

    let grpc = YellowstoneGrpc::new_with_config(
        endpoint.clone(),
        Some(config.grpc_x_token.clone()),
        grpc_config,
    )?;

    let protocols = vec![Protocol::PumpFun, Protocol::PumpSwap, Protocol::Bonk];
    let tx_filter = TransactionFilter::for_protocols(&protocols);
    let account_filter = AccountFilter::for_protocols(&protocols);
    let event_filter = EventTypeFilter::include_only(vec![
        EventType::PumpFunCreate,
        EventType::PumpFunBuy,
        EventType::PumpFunSell,
        EventType::PumpFunBuyExactSolIn,
        EventType::PumpFunTrade,
        EventType::PumpSwapBuy,
        EventType::PumpSwapSell,
        EventType::PumpSwapCreatePool,
        EventType::BonkTrade,
        EventType::BonkPoolCreate,
    ]);

    let queue = grpc
        .subscribe_dex_events(vec![tx_filter], vec![account_filter], Some(event_filter))
        .await?;

    let _ = action_tx.send(Action::GrpcConnected(true));
    let _ = action_tx.send(Action::StatusMessage("gRPC connected".into()));
    info!("subscribed to PumpFun + PumpSwap + Bonk feed, streaming events...");

    let bonk_cache: BonkCache = Arc::new(std::sync::Mutex::new(std::collections::HashMap::new()));

    loop {
        if let Some(event) = queue.pop() {
            let feed_item = match event {
                DexEvent::PumpFunCreate(c) => FeedItem {
                    timestamp: c.timestamp, kind: FeedKind::Create,
                    symbol: c.symbol.clone(), name: c.name.clone(),
                    mint: c.mint, creator: c.creator, user: c.user,
                    bonding_curve: c.bonding_curve,
                    token_supply: c.token_total_supply,
                    is_mayhem_mode: c.is_mayhem_mode,
                    virtual_token_reserves: c.virtual_token_reserves,
                    virtual_sol_reserves: c.virtual_sol_reserves,
                    real_token_reserves: c.real_token_reserves,
                    token_program: c.token_program,
                    is_cashback_coin: c.is_cashback_enabled,
                    dex_source: DexSource::PumpFun,
                    tx_signature: Some(c.metadata.signature.to_string()),
                    ..Default::default()
                },
                DexEvent::PumpFunBuy(t)
                | DexEvent::PumpFunSell(t)
                | DexEvent::PumpFunBuyExactSolIn(t)
                | DexEvent::PumpFunTrade(t) => FeedItem {
                    timestamp: t.timestamp,
                    kind: if t.is_buy { FeedKind::Buy } else { FeedKind::Sell },
                    mint: t.mint, creator: t.creator, user: t.user,
                    bonding_curve: t.bonding_curve,
                    associated_bonding_curve: t.associated_bonding_curve,
                    creator_vault: t.creator_vault,
                    sol_amount: t.sol_amount as f64 / 1e9,
                    is_mayhem_mode: t.mayhem_mode,
                    virtual_token_reserves: t.virtual_token_reserves,
                    virtual_sol_reserves: t.virtual_sol_reserves,
                    real_token_reserves: t.real_token_reserves,
                    real_sol_reserves: t.real_sol_reserves,
                    fee_recipient: t.fee_recipient,
                    token_program: t.token_program,
                    is_cashback_coin: t.is_cashback_coin,
                    dex_source: DexSource::PumpFun,
                    tx_signature: Some(t.metadata.signature.to_string()),
                    ..Default::default()
                },
                DexEvent::PumpSwapBuy(t) => FeedItem {
                    timestamp: t.timestamp, kind: FeedKind::Buy,
                    mint: t.base_mint, creator: t.coin_creator, user: t.user,
                    creator_vault: t.coin_creator_vault_ata,
                    sol_amount: t.quote_amount_in as f64 / 1e9,
                    virtual_token_reserves: t.pool_base_token_reserves,
                    virtual_sol_reserves: t.pool_quote_token_reserves,
                    real_token_reserves: t.pool_base_token_reserves,
                    real_sol_reserves: t.pool_quote_token_reserves,
                    fee_recipient: t.protocol_fee_recipient,
                    token_program: t.base_token_program,
                    is_cashback_coin: t.cashback_fee_basis_points > 0,
                    dex_source: DexSource::PumpSwap,
                    pool_address: Some(t.pool),
                    tx_signature: Some(t.metadata.signature.to_string()),
                    ..Default::default()
                },
                DexEvent::PumpSwapSell(t) => FeedItem {
                    timestamp: t.timestamp, kind: FeedKind::Sell,
                    mint: t.base_mint, creator: t.coin_creator, user: t.user,
                    creator_vault: t.coin_creator_vault_ata,
                    sol_amount: t.quote_amount_out as f64 / 1e9,
                    virtual_token_reserves: t.pool_base_token_reserves,
                    virtual_sol_reserves: t.pool_quote_token_reserves,
                    real_token_reserves: t.pool_base_token_reserves,
                    real_sol_reserves: t.pool_quote_token_reserves,
                    fee_recipient: t.protocol_fee_recipient,
                    token_program: t.base_token_program,
                    is_cashback_coin: t.cashback_fee_basis_points > 0,
                    dex_source: DexSource::PumpSwap,
                    pool_address: Some(t.pool),
                    tx_signature: Some(t.metadata.signature.to_string()),
                    ..Default::default()
                },
                DexEvent::PumpSwapCreatePool(c) => FeedItem {
                    timestamp: c.timestamp, kind: FeedKind::Create,
                    mint: c.base_mint, creator: c.creator, user: c.creator,
                    sol_amount: c.quote_amount_in as f64 / 1e9,
                    is_mayhem_mode: c.is_mayhem_mode,
                    virtual_token_reserves: c.pool_base_amount,
                    virtual_sol_reserves: c.pool_quote_amount,
                    real_token_reserves: c.pool_base_amount,
                    real_sol_reserves: c.pool_quote_amount,
                    dex_source: DexSource::PumpSwap,
                    pool_address: Some(c.pool),
                    tx_signature: Some(c.metadata.signature.to_string()),
                    ..Default::default()
                },
                DexEvent::BonkTrade(t) => {
                    handle_bonk_trade(t, &bonk_cache, feed_tx, config);
                    continue;
                }
                DexEvent::BonkPoolCreate(c) => {
                    handle_bonk_pool_create(c, &bonk_cache, feed_tx, config);
                    continue;
                }
                _ => continue,
            };
            let _ = feed_tx.send(feed_item);
        } else {
            tokio::time::sleep(Duration::from_millis(50)).await;
        }
    }
}

fn bonk_item(mint: Pubkey, user: Pubkey, is_buy: bool, sol: f64, pool: Pubkey, ts: i64, sig: String) -> FeedItem {
    FeedItem {
        timestamp: ts,
        kind: if is_buy { FeedKind::Buy } else { FeedKind::Sell },
        mint, user, sol_amount: sol,
        dex_source: DexSource::Bonk,
        pool_address: Some(pool),
        tx_signature: Some(sig),
        ..Default::default()
    }
}

fn cache_bonk_mint(cache: &std::sync::Mutex<std::collections::HashMap<Pubkey, Pubkey>>, pool: Pubkey, mint: Pubkey) {
    let mut c = cache.lock().unwrap();
    if c.len() < 10000 { c.insert(pool, mint); }
}

fn handle_bonk_trade(
    t: BonkTradeEvent,
    cache: &BonkCache,
    feed_tx: &mpsc::UnboundedSender<FeedItem>,
    config: &Arc<Config>,
) {
    let ts = t.metadata.block_time_us / 1_000_000;
    let sig = t.metadata.signature.to_string();
    let sol = if t.is_buy { t.amount_in } else { t.amount_out } as f64 / 1e9;

    if let Some(mint) = cache.lock().unwrap().get(&t.pool_state).copied() {
        let _ = feed_tx.send(bonk_item(mint, t.user, t.is_buy, sol, t.pool_state, ts, sig));
        return;
    }

    let cache = Arc::clone(cache);
    let feed_tx = feed_tx.clone();
    let rpc_url = config.rpc_url.clone();
    tokio::spawn(async move {
        let rpc = solana_client::nonblocking::rpc_client::RpcClient::new(rpc_url);
        let mint = match sol_trade_sdk::instruction::utils::bonk::fetch_pool_state(&rpc, &t.pool_state).await {
            Ok(pool) => pool.base_mint,
            Err(e) => { tracing::debug!(pool = %t.pool_state, error = %e, "bonk: failed to resolve pool mint"); return; }
        };
        cache_bonk_mint(&cache, t.pool_state, mint);
        let _ = feed_tx.send(bonk_item(mint, t.user, t.is_buy, sol, t.pool_state, ts, sig));
    });
}

fn handle_bonk_pool_create(
    c: BonkPoolCreateEvent,
    cache: &BonkCache,
    feed_tx: &mpsc::UnboundedSender<FeedItem>,
    config: &Arc<Config>,
) {
    let cache = Arc::clone(cache);
    let feed_tx = feed_tx.clone();
    let rpc_url = config.rpc_url.clone();
    let creator = c.creator;
    let symbol = c.base_mint_param.symbol.clone();
    let name = c.base_mint_param.name.clone();
    let pool_state = c.pool_state;
    let ts = c.metadata.block_time_us / 1_000_000;
    let sig = c.metadata.signature.to_string();

    tokio::spawn(async move {
        let rpc = solana_client::nonblocking::rpc_client::RpcClient::new(rpc_url);
        let mint = match sol_trade_sdk::instruction::utils::bonk::fetch_pool_state(&rpc, &pool_state).await {
            Ok(pool) => pool.base_mint,
            Err(e) => { tracing::debug!(pool = %pool_state, error = %e, "bonk: failed to resolve pool create mint"); return; }
        };
        cache_bonk_mint(&cache, pool_state, mint);
        let _ = feed_tx.send(FeedItem {
            timestamp: ts, kind: FeedKind::Create,
            symbol, name, mint, creator, user: creator,
            dex_source: DexSource::Bonk,
            pool_address: Some(pool_state),
            tx_signature: Some(sig),
            ..Default::default()
        });
    });
}
