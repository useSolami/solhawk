use serde::{de::DeserializeOwned, Deserialize, Serialize};
use solana_sdk::pubkey::Pubkey;
use std::collections::HashSet;
use std::path::PathBuf;
use tracing::{info, warn};

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct TxRecord {
    pub signature: String,
    pub mint: String,
    pub symbol: String,
    pub kind: String,
    pub sol_amount_lamports: u64,
    pub timestamp: i64,
    #[serde(default = "default_pending")]
    pub status: String,
}

fn default_pending() -> String {
    "pending".into()
}

fn data_path(filename: &str) -> PathBuf {
    let mut path = dirs::home_dir().expect("cannot determine home directory");
    path.push(".solhawk");
    path.push("starter");
    path.push(filename);
    path
}

fn load_json<T: DeserializeOwned + Default>(filename: &str) -> T {
    let path = data_path(filename);
    match std::fs::read_to_string(&path) {
        Ok(data) => match serde_json::from_str(&data) {
            Ok(val) => {
                info!(path = %path.display(), "loaded {filename}");
                val
            }
            Err(e) => {
                warn!(error = %e, path = %path.display(), "failed to parse {filename}");
                T::default()
            }
        },
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => T::default(),
        Err(e) => {
            warn!(error = %e, path = %path.display(), "failed to read {filename}");
            T::default()
        }
    }
}

fn save_json<T: Serialize>(filename: &str, data: &T) {
    let path = data_path(filename);
    if let Some(parent) = path.parent()
        && let Err(e) = std::fs::create_dir_all(parent) {
            warn!(error = %e, "failed to create directory for {filename}");
            return;
        }
    match serde_json::to_string_pretty(data) {
        Ok(json) => {
            let tmp = path.with_extension("json.tmp");
            if let Err(e) = std::fs::write(&tmp, &json) {
                warn!(error = %e, "failed to write {filename}");
                return;
            }
            if let Err(e) = std::fs::rename(&tmp, &path) {
                warn!(error = %e, "failed to rename {filename}");
            }
        }
        Err(e) => warn!(error = %e, "failed to serialize {filename}"),
    }
}

fn load_pubkey_set(filename: &str) -> HashSet<Pubkey> {
    let strs: Vec<String> = load_json(filename);
    strs.iter().filter_map(|s| s.parse().ok()).collect()
}

fn save_pubkey_set(filename: &str, mints: &HashSet<Pubkey>) {
    let strs: Vec<String> = mints.iter().map(|pk| pk.to_string()).collect();
    save_json(filename, &strs);
}

pub fn load_transactions() -> Vec<TxRecord> { load_json("transactions.json") }
pub fn save_transactions(txs: &[TxRecord]) { save_json("transactions.json", &txs); }

pub fn load_copy_trades() -> Vec<crate::types::FeedItem> { load_json("copy_trades.json") }
pub fn save_copy_trades(items: &[crate::types::FeedItem]) { save_json("copy_trades.json", &items); }

pub fn load_whitelisted_buys() -> Vec<crate::types::FeedItem> { load_json("whitelisted_buys.json") }
pub fn save_whitelisted_buys(items: &[crate::types::FeedItem]) { save_json("whitelisted_buys.json", &items); }

pub fn load_copy_bought_mints() -> HashSet<Pubkey> { load_pubkey_set("copy_bought_mints.json") }
pub fn save_copy_bought_mints(mints: &HashSet<Pubkey>) { save_pubkey_set("copy_bought_mints.json", mints); }

pub fn load_whitelisted_bought_mints() -> HashSet<Pubkey> { load_pubkey_set("whitelisted_bought_mints.json") }
pub fn save_whitelisted_bought_mints(mints: &HashSet<Pubkey>) { save_pubkey_set("whitelisted_bought_mints.json", mints); }

fn runtime_dir(sub: &str) -> PathBuf {
    let mut path = dirs::home_dir().expect("cannot determine home directory");
    path.push(".solhawk");
    path.push("starter");
    path.push("runtime");
    path.push(sub);
    path
}

fn load_runtime_addresses(sub: &str) -> HashSet<Pubkey> {
    let dir = runtime_dir(sub);
    let entries = match std::fs::read_dir(&dir) {
        Ok(e) => e,
        Err(_) => return HashSet::new(),
    };
    let set: HashSet<Pubkey> = entries
        .flatten()
        .filter_map(|entry| {
            let path = entry.path();
            if path.extension()?.to_str()? != "json" { return None; }
            path.file_stem()?.to_str()?.parse().ok()
        })
        .collect();
    if !set.is_empty() {
        info!(count = set.len(), dir = sub, "loaded runtime addresses");
    }
    set
}

fn save_runtime_address(sub: &str, pubkey: &Pubkey) {
    let dir = runtime_dir(sub);
    if let Err(e) = std::fs::create_dir_all(&dir) {
        warn!(error = %e, "failed to create runtime dir");
        return;
    }
    if let Err(e) = std::fs::write(dir.join(format!("{pubkey}.json")), "{}") {
        warn!(error = %e, "failed to write runtime address file");
    }
}

fn remove_runtime_address(sub: &str, pubkey: &Pubkey) -> bool {
    std::fs::remove_file(runtime_dir(sub).join(format!("{pubkey}.json"))).is_ok()
}

pub fn load_runtime_copy_addresses() -> HashSet<Pubkey> { load_runtime_addresses("copy") }
pub fn save_runtime_copy_address(pubkey: &Pubkey) { save_runtime_address("copy", pubkey); }
pub fn remove_runtime_copy_address(pubkey: &Pubkey) -> bool { remove_runtime_address("copy", pubkey) }

pub fn load_runtime_wl_addresses() -> HashSet<Pubkey> { load_runtime_addresses("whitelisted-creator") }
pub fn save_runtime_wl_address(pubkey: &Pubkey) { save_runtime_address("whitelisted-creator", pubkey); }
pub fn remove_runtime_wl_address(pubkey: &Pubkey) -> bool { remove_runtime_address("whitelisted-creator", pubkey) }
