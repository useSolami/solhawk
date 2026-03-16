use std::collections::{HashMap, HashSet};
use std::sync::Arc;

use solana_client::nonblocking::rpc_client::RpcClient;
use solana_sdk::pubkey::Pubkey;
use solana_sdk::signer::Signer;
use solana_commitment_config::CommitmentConfig;
use sol_trade_sdk::SolanaTrade;
use tokio::sync::mpsc;
use tracing::warn;
use crate::pumpfun::TokenMeta;
use crate::position::{
    TxRecord, save_copy_bought_mints, save_copy_trades, save_transactions,
    load_runtime_copy_addresses, load_runtime_wl_addresses,
    load_whitelisted_bought_mints, save_whitelisted_bought_mints,
};
pub use crate::types::*;

const MAX_FEED_ITEMS: usize = 500;
const MAX_TRANSACTIONS: usize = 500;
const MAX_META_CACHE: usize = 5000;

pub type SharedApp = Arc<tokio::sync::Mutex<App>>;

pub struct App {
    pub launches: Vec<FeedItem>,
    pub trades: Vec<FeedItem>,
    pub status_message: String,
    pub stats: Stats,
    pub sol_balance: f64,
    pub config: Arc<Config>,
    pub trading_client: Arc<SolanaTrade>,
    pub action_tx: mpsc::UnboundedSender<Action>,
    pub transactions: Vec<TxRecord>,
    pub meta_cache: HashMap<Pubkey, TokenMeta>,
    pub buy_strategy: BuyAmountStrategy,
    pub copy_trades: Vec<FeedItem>,
    pub copy_bought_mints: HashSet<Pubkey>,
    pub whitelisted_buys: Vec<FeedItem>,
    pub whitelisted_bought_mints: HashSet<Pubkey>,
    pub extra_copy_addresses: HashSet<Pubkey>,
    pub extra_whitelisted_creators: HashSet<Pubkey>,
    pub paused: bool,
}

impl App {
    pub fn new(
        config: Arc<Config>,
        trading_client: Arc<SolanaTrade>,
        action_tx: mpsc::UnboundedSender<Action>,
    ) -> Self {
        let buy_strategy = config.buy_strategy.clone();
        Self {
            launches: Vec::with_capacity(MAX_FEED_ITEMS),
            trades: Vec::with_capacity(MAX_FEED_ITEMS),
            status_message: "Ready".into(),
            stats: Stats { tokens_seen: 0, trades_seen: 0, grpc_connected: false },
            sol_balance: 0.0,
            config,
            trading_client,
            action_tx,
            transactions: crate::position::load_transactions(),
            meta_cache: HashMap::new(),
            buy_strategy,
            copy_trades: crate::position::load_copy_trades(),
            copy_bought_mints: crate::position::load_copy_bought_mints(),
            whitelisted_buys: crate::position::load_whitelisted_buys(),
            whitelisted_bought_mints: load_whitelisted_bought_mints(),
            extra_copy_addresses: load_runtime_copy_addresses(),
            extra_whitelisted_creators: load_runtime_wl_addresses(),
            paused: false,
        }
    }

    pub fn symbol_for(&self, mint: &Pubkey) -> String {
        if let Some(meta) = self.meta_cache.get(mint)
            && !meta.symbol.is_empty() {
                return meta.symbol.clone();
            }
        let s = mint.to_string();
        format!("{}...{}", &s[..4], &s[s.len() - 2..])
    }

    fn cache_meta_from_item(&mut self, item: &FeedItem) {
        if !item.symbol.is_empty() || !item.name.is_empty() {
            if self.meta_cache.len() >= MAX_META_CACHE && !self.meta_cache.contains_key(&item.mint) {
                let keys: Vec<Pubkey> = self.meta_cache.keys().take(MAX_META_CACHE / 2).cloned().collect();
                for k in keys { self.meta_cache.remove(&k); }
            }
            self.meta_cache.insert(
                item.mint,
                TokenMeta { name: item.name.clone(), symbol: item.symbol.clone() },
            );
        }
    }

    fn push_to_list(list: &mut Vec<FeedItem>, item: FeedItem) {
        list.insert(0, item);
        if list.len() > MAX_FEED_ITEMS {
            list.pop();
        }
    }

    pub fn push_feed_item(&mut self, item: FeedItem) {
        self.cache_meta_from_item(&item);
        match item.kind {
            FeedKind::Create => {
                self.stats.tokens_seen += 1;

                if (self.config.is_whitelisted_creator(&item.creator, &item.dex_source)
                    || self.extra_whitelisted_creators.contains(&item.creator))
                    && !self.whitelisted_bought_mints.contains(&item.mint)
                {
                    Self::push_to_list(&mut self.whitelisted_buys, item.clone());
                    crate::position::save_whitelisted_buys(&self.whitelisted_buys);
                    if !self.paused {
                        self.handle_whitelisted_buy(&item);
                    }
                }

                Self::push_to_list(&mut self.launches, item);
            }
            FeedKind::Buy | FeedKind::Sell => {
                self.stats.trades_seen += 1;
                let mint = item.mint;
                let mut item = item;
                if item.symbol.is_empty()
                    && let Some(meta) = self.meta_cache.get(&mint) {
                        item.symbol = meta.symbol.clone();
                        item.name = meta.name.clone();
                    }

                if self.config.is_copy_trade(&item.user, &item.dex_source)
                    || self.extra_copy_addresses.contains(&item.user)
                {
                    let dominated_sell = matches!(item.kind, FeedKind::Sell)
                        && !self.copy_bought_mints.contains(&mint)
                        && (self.config.copy_trade_sell_mode == CopyTradeSellMode::CopyOnly);

                    if !dominated_sell {
                        Self::push_to_list(&mut self.copy_trades, item.clone());
                        save_copy_trades(&self.copy_trades);
                        if !self.paused {
                            match item.kind {
                                FeedKind::Buy => self.handle_copy_buy(&item),
                                FeedKind::Sell => self.handle_copy_sell(&item),
                                _ => {}
                            }
                        }
                    }
                }

                Self::push_to_list(&mut self.trades, item);
            }
        }
    }

    pub fn set_buy_strategy(&mut self, strategy: BuyAmountStrategy) {
        self.buy_strategy = strategy;
        self.status_message = format!("Buy strategy set to {}", self.buy_strategy);
    }

    pub fn refresh_sol_balance(&self) {
        let config = Arc::clone(&self.config);
        let action_tx = self.action_tx.clone();
        tokio::spawn(async move {
            let rpc = RpcClient::new_with_commitment(config.rpc_url.clone(), CommitmentConfig::processed());
            match rpc.get_balance(&config.payer.pubkey()).await {
                Ok(lamports) => {
                    let _ = action_tx.send(Action::SolBalanceUpdate(lamports as f64 / 1_000_000_000.0));
                }
                Err(e) => warn!(error = %e, "failed to fetch SOL balance"),
            }
        });
    }

    pub fn record_transaction(&mut self, tx: TxRecord) {
        self.transactions.insert(0, tx);
        if self.transactions.len() > MAX_TRANSACTIONS {
            self.transactions.truncate(MAX_TRANSACTIONS);
        }
        save_transactions(&self.transactions);
    }

    pub fn update_transaction_status(&mut self, signature: &str, status: &str) {
        if let Some(tx) = self.transactions.iter_mut().find(|t| t.signature == signature) {
            tx.status = status.to_string();
            save_transactions(&self.transactions);
        }
    }

    pub async fn on_quit(&self) {
        save_transactions(&self.transactions);
        save_copy_trades(&self.copy_trades);
        save_copy_bought_mints(&self.copy_bought_mints);
        save_whitelisted_bought_mints(&self.whitelisted_bought_mints);
        crate::position::save_whitelisted_buys(&self.whitelisted_buys);
    }
}
