use std::collections::{HashMap, HashSet};
use std::sync::Arc;

use solana_sdk::pubkey::Pubkey;
use solana_sdk::signature::Keypair;
use sol_trade_sdk::swqos::{SwqosConfig, SwqosRegion};
use tracing::{info, warn};

use crate::types::{BuyAmountStrategy, Config, CopyTradeSellMode, DexSource};

#[derive(serde::Deserialize, Clone, Debug)]
pub struct AddressEntry {
    pub address: String,
    #[serde(default)]
    pub platforms: Vec<String>,
}

impl From<String> for AddressEntry {
    fn from(s: String) -> Self {
        AddressEntry { address: s, platforms: Vec::new() }
    }
}

pub fn deserialize_address_entries<'de, D>(deserializer: D) -> Result<Vec<AddressEntry>, D::Error>
where
    D: serde::Deserializer<'de>,
{
    use serde::de;

    struct Visitor;
    impl<'de> de::Visitor<'de> for Visitor {
        type Value = Vec<AddressEntry>;
        fn expecting(&self, f: &mut std::fmt::Formatter) -> std::fmt::Result {
            f.write_str("a list of address strings or {address, platforms} objects")
        }
        fn visit_seq<A: de::SeqAccess<'de>>(self, mut seq: A) -> Result<Vec<AddressEntry>, A::Error> {
            let mut out = Vec::new();
            while let Some(val) = seq.next_element::<serde_yaml::Value>()? {
                match val {
                    serde_yaml::Value::String(s) => out.push(AddressEntry::from(s)),
                    serde_yaml::Value::Mapping(m) => {
                        let entry: AddressEntry = serde_yaml::from_value(
                            serde_yaml::Value::Mapping(m)
                        ).map_err(de::Error::custom)?;
                        out.push(entry);
                    }
                    _ => return Err(de::Error::custom("expected string or mapping")),
                }
            }
            Ok(out)
        }
    }
    deserializer.deserialize_seq(Visitor)
}

#[derive(serde::Deserialize)]
#[serde(default)]
pub struct YamlConfig {
    pub rpc_url: String,
    pub rpc_key: String,
    pub grpc_endpoint: String,
    pub grpc_x_token: String,
    pub private_key: String,
    pub buy_amount_sol: f64,
    pub buy_mode: String,
    pub buy_ratio: f64,
    pub buy_max_sol: f64,
    pub slippage_bps: u64,
    pub tip_amount: f64,
    #[serde(deserialize_with = "deserialize_address_entries")]
    pub copy_trade_addresses: Vec<AddressEntry>,
    pub copy_trade_sell_mode: String,
    #[serde(deserialize_with = "deserialize_address_entries")]
    pub whitelisted_creators: Vec<AddressEntry>,
    pub whitelisted_creator_sell_secs: u64,
    pub swqos_key: String,
    pub swqos_endpoint: String,
    pub jup_api_key: String,
    pub telegram_bot_token: String,
    pub telegram_chat_ids: Vec<i64>,
}

impl Default for YamlConfig {
    fn default() -> Self {
        Self {
            rpc_url: "https://ams.rpc.solami.fast/sol".into(),
            rpc_key: String::new(),
            grpc_endpoint: "https://grpc-ams.solami.fast".into(),
            grpc_x_token: String::new(),
            private_key: String::new(),
            buy_amount_sol: 0.01,
            buy_mode: String::new(),
            buy_ratio: 1.0,
            buy_max_sol: 0.0,
            slippage_bps: 500,
            tip_amount: 0.0001,
            copy_trade_addresses: Vec::new(),
            copy_trade_sell_mode: "copy_only".into(),
            whitelisted_creators: Vec::new(),
            whitelisted_creator_sell_secs: 30,
            swqos_key: String::new(),
            swqos_endpoint: String::new(),
            jup_api_key: String::new(),
            telegram_bot_token: String::new(),
            telegram_chat_ids: Vec::new(),
        }
    }
}

pub fn load_yaml_config() -> YamlConfig {
    let path = std::path::Path::new("config.yaml");
    if path.exists() {
        let data = std::fs::read_to_string(path).expect("failed to read config.yaml");
        serde_yaml::from_str(&data).expect("failed to parse config.yaml")
    } else {
        panic!("config.yaml not found");
    }
}

const MIN_TIP_SOL: f64 = 0.0001;

pub fn load_config(yaml: &YamlConfig) -> Config {
    assert!(!yaml.rpc_key.is_empty(), "rpc_key is required in config.yaml");
    let rpc_url = format!("{}?api_key={}", yaml.rpc_url, yaml.rpc_key);

    assert!(!yaml.private_key.is_empty(), "private_key is required in config.yaml");
    let pk_bytes = bs58::decode(&yaml.private_key)
        .into_vec()
        .expect("invalid base58 private_key");
    let payer = Keypair::try_from(pk_bytes.as_slice()).expect("invalid keypair bytes");

    assert!(!yaml.grpc_x_token.is_empty(), "grpc_x_token is required in config.yaml");

    let tip_amount = if yaml.tip_amount < MIN_TIP_SOL {
        warn!("tip_amount {:.6} below minimum {:.4}, using minimum", yaml.tip_amount, MIN_TIP_SOL);
        MIN_TIP_SOL
    } else {
        yaml.tip_amount
    };

    let parse_platform = |s: &str| -> Option<DexSource> {
        match s.to_lowercase().as_str() {
            "pumpfun" | "pump" => Some(DexSource::PumpFun),
            "pumpswap" => Some(DexSource::PumpSwap),
            "bonk" => Some(DexSource::Bonk),
            other => { eprintln!("Warning: unknown platform '{}', ignoring", other); None }
        }
    };

    let parse_address_entries = |entries: &[AddressEntry], label: &str| -> HashMap<Pubkey, HashSet<DexSource>> {
        let mut map: HashMap<Pubkey, HashSet<DexSource>> = HashMap::new();
        for entry in entries {
            let addr = entry.address.trim();
            if addr.is_empty() { continue; }
            let pubkey = match addr.parse::<Pubkey>() {
                Ok(pk) => pk,
                Err(_) => { eprintln!("Warning: invalid {} address: {}", label, addr); continue; }
            };
            let platforms: HashSet<DexSource> = if entry.platforms.is_empty() {
                HashSet::new()
            } else {
                entry.platforms.iter().filter_map(|s| parse_platform(s)).collect()
            };
            map.entry(pubkey)
                .and_modify(|existing| {
                    if existing.is_empty() || platforms.is_empty() {
                        existing.clear();
                    } else {
                        existing.extend(platforms.iter().cloned());
                    }
                })
                .or_insert(platforms);
        }
        map
    };

    let buy_strategy = match yaml.buy_mode.to_lowercase().as_str() {
        "ratio" => {
            let max = if yaml.buy_max_sol > 0.0 {
                (yaml.buy_max_sol * 1_000_000_000.0) as u64
            } else {
                (yaml.buy_amount_sol * 1_000_000_000.0) as u64
            };
            BuyAmountStrategy::Ratio { ratio: yaml.buy_ratio, max }
        }
        "trader_value" | "trader" => {
            let max = if yaml.buy_max_sol > 0.0 {
                (yaml.buy_max_sol * 1_000_000_000.0) as u64
            } else {
                (yaml.buy_amount_sol * 1_000_000_000.0) as u64
            };
            BuyAmountStrategy::TraderValue { max }
        }
        "fixed" | _ => {
            let sol = if yaml.buy_amount_sol > 0.0 {
                yaml.buy_amount_sol
            } else if yaml.buy_max_sol > 0.0 {
                yaml.buy_max_sol
            } else {
                0.01
            };
            BuyAmountStrategy::FixedAmount((sol * 1_000_000_000.0) as u64)
        }
    };

    Config {
        grpc_endpoint: yaml.grpc_endpoint.clone(),
        grpc_x_token: yaml.grpc_x_token.clone(),
        rpc_url,
        payer: Arc::new(payer),
        buy_strategy,
        slippage_bps: yaml.slippage_bps,
        tip_amount,
        copy_trade_addresses: parse_address_entries(&yaml.copy_trade_addresses, "copy_trade"),
        copy_trade_sell_mode: CopyTradeSellMode::from_str(&yaml.copy_trade_sell_mode),
        whitelisted_creators: parse_address_entries(&yaml.whitelisted_creators, "whitelisted_creator"),
        whitelisted_creator_sell_secs: yaml.whitelisted_creator_sell_secs,
        jup_api_key: yaml.jup_api_key.clone(),
    }
}

pub fn build_swqos_configs(yaml: &YamlConfig) -> Vec<SwqosConfig> {
    let mut configs = Vec::new();

    if !yaml.swqos_key.is_empty() {
        let endpoint = if yaml.swqos_endpoint.is_empty() { None } else { Some(yaml.swqos_endpoint.clone()) };
        configs.push(SwqosConfig::Solami(yaml.swqos_key.clone(), SwqosRegion::Amsterdam, endpoint));
        info!("SWQOS: Solami configured");
    }

    if configs.is_empty() {
        let rpc_url = format!("{}?api_key={}", yaml.rpc_url, yaml.rpc_key);
        configs.push(SwqosConfig::Default(rpc_url));
        info!("SWQOS: using default RPC");
    }

    configs
}

pub fn strip_html_tags(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    let mut inside = false;
    for c in s.chars() {
        if c == '<' { inside = true; }
        else if c == '>' { inside = false; }
        else if !inside { out.push(c); }
    }
    out
}
