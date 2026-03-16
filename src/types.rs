use std::collections::{HashMap, HashSet};
use std::sync::Arc;

use solana_sdk::pubkey::Pubkey;
use solana_sdk::signature::Keypair;
use tokio::sync::mpsc;

use crate::position::TxRecord;

#[derive(Clone, Debug, Default, serde::Serialize, serde::Deserialize, PartialEq, Eq, Hash)]
pub enum DexSource {
    #[default]
    PumpFun,
    PumpSwap,
    Bonk,
}

impl std::fmt::Display for DexSource {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            DexSource::PumpFun => write!(f, "PumpFun"),
            DexSource::PumpSwap => write!(f, "PumpSwap"),
            DexSource::Bonk => write!(f, "Bonk"),
        }
    }
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub enum CopyTradeSellMode {
    #[default]
    CopyOnly,
    All,
}

impl std::fmt::Display for CopyTradeSellMode {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            CopyTradeSellMode::CopyOnly => write!(f, "copy_only"),
            CopyTradeSellMode::All => write!(f, "all"),
        }
    }
}

impl CopyTradeSellMode {
    pub fn from_str(s: &str) -> Self {
        match s.to_lowercase().as_str() {
            "all" => CopyTradeSellMode::All,
            _ => CopyTradeSellMode::CopyOnly,
        }
    }
}

#[derive(Clone, Debug, Default, serde::Serialize, serde::Deserialize)]
pub enum FeedKind {
    #[default]
    Create,
    Buy,
    Sell,
}

#[derive(Clone, Debug, Default, serde::Serialize, serde::Deserialize)]
pub struct FeedItem {
    pub timestamp: i64,
    pub kind: FeedKind,
    pub symbol: String,
    pub name: String,
    pub mint: Pubkey,
    pub creator: Pubkey,
    pub bonding_curve: Pubkey,
    #[serde(default)]
    pub associated_bonding_curve: Pubkey,
    #[serde(default)]
    pub creator_vault: Pubkey,
    pub sol_amount: f64,
    pub user: Pubkey,
    pub token_supply: u64,
    pub is_mayhem_mode: bool,
    #[serde(default)]
    pub virtual_token_reserves: u64,
    #[serde(default)]
    pub virtual_sol_reserves: u64,
    #[serde(default)]
    pub real_token_reserves: u64,
    #[serde(default)]
    pub real_sol_reserves: u64,
    #[serde(default)]
    pub fee_recipient: Pubkey,
    #[serde(default)]
    pub token_program: Pubkey,
    #[serde(default)]
    pub is_cashback_coin: bool,
    #[serde(default)]
    pub dex_source: DexSource,
    #[serde(default)]
    pub pool_address: Option<Pubkey>,
    #[serde(default)]
    pub tx_signature: Option<String>,
}

pub enum Action {
    GrpcConnected(bool),
    StatusMessage(String),
    SolBalanceUpdate(f64),
    RecordTransaction(TxRecord),
    UpdateTransactionStatus { signature: String, status: String },
    Quit,
    TelegramNotify(String),
    BuyMint { mint: Pubkey, amount_lamports: Option<u64> },
    SellMint { mint: Pubkey, pct: Option<u8> },
    FireAll,
    RemoveCopyBoughtMint(Pubkey),
}

#[derive(Clone, Debug)]
pub enum BuyAmountStrategy {
    FixedAmount(u64),
    Ratio { ratio: f64, max: u64 },
    TraderValue { max: u64 },
}

impl Default for BuyAmountStrategy {
    fn default() -> Self {
        BuyAmountStrategy::FixedAmount(10_000_000)
    }
}

impl BuyAmountStrategy {
    pub fn resolve(&self, trader_sol: Option<f64>) -> u64 {
        match self {
            BuyAmountStrategy::FixedAmount(amount) => *amount,
            BuyAmountStrategy::Ratio { ratio, max } => {
                if let Some(sol) = trader_sol && sol > 0.0 {
                    let amount = (sol * ratio * 1_000_000_000.0) as u64;
                    amount.min(*max)
                } else {
                    *max
                }
            }
            BuyAmountStrategy::TraderValue { max } => {
                if let Some(sol) = trader_sol && sol > 0.0 {
                    let amount = (sol * 1_000_000_000.0) as u64;
                    amount.min(*max)
                } else {
                    *max
                }
            }
        }
    }
}

impl std::fmt::Display for BuyAmountStrategy {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            BuyAmountStrategy::FixedAmount(lam) => {
                write!(f, "fixed {:.4} SOL", *lam as f64 / 1_000_000_000.0)
            }
            BuyAmountStrategy::Ratio { ratio, max } => {
                write!(
                    f,
                    "ratio {:.0}% (max {:.4} SOL)",
                    ratio * 100.0,
                    *max as f64 / 1_000_000_000.0,
                )
            }
            BuyAmountStrategy::TraderValue { max } => {
                write!(f, "trader value (max {:.4} SOL)", *max as f64 / 1_000_000_000.0)
            }
        }
    }
}

pub struct Stats {
    pub tokens_seen: usize,
    pub trades_seen: usize,
    pub grpc_connected: bool,
}

pub struct Config {
    pub grpc_endpoint: String,
    pub grpc_x_token: String,
    pub rpc_url: String,
    pub payer: Arc<Keypair>,
    pub buy_strategy: BuyAmountStrategy,
    pub slippage_bps: u64,
    pub tip_amount: f64,
    pub copy_trade_addresses: HashMap<Pubkey, HashSet<DexSource>>,
    pub copy_trade_sell_mode: CopyTradeSellMode,
    pub whitelisted_creators: HashMap<Pubkey, HashSet<DexSource>>,
    pub whitelisted_creator_sell_secs: u64,
    pub jup_api_key: String,
}

impl Config {
    pub fn is_copy_trade(&self, addr: &Pubkey, dex: &DexSource) -> bool {
        match self.copy_trade_addresses.get(addr) {
            Some(platforms) => platforms.is_empty() || platforms.contains(dex),
            None => false,
        }
    }
    pub fn is_whitelisted_creator(&self, addr: &Pubkey, dex: &DexSource) -> bool {
        match self.whitelisted_creators.get(addr) {
            Some(platforms) => platforms.is_empty() || platforms.contains(dex),
            None => false,
        }
    }
}

pub type ActionTx = mpsc::UnboundedSender<Action>;
