use base64::Engine;
use solana_sdk::pubkey::Pubkey;
use solana_sdk::signature::{Keypair, Signature};
use solana_sdk::signer::Signer;
use solana_sdk::transaction::VersionedTransaction;
use tracing::info;

const WSOL: &str = "So11111111111111111111111111111111111111112";
const JUPITER_ULTRA_URL: &str = "https://api.jup.ag/ultra/v1/order";

#[derive(serde::Deserialize, Debug)]
#[serde(rename_all = "camelCase")]
struct JupiterOrderResponse {
    transaction: String,
    request_id: String,
    #[serde(default)]
    out_amount: String,
}

pub async fn buy_via_jupiter(
    rpc: &solana_client::nonblocking::rpc_client::RpcClient,
    payer: &Keypair,
    mint: &Pubkey,
    amount_lamports: u64,
    slippage_bps: u64,
    api_key: &str,
) -> Result<(Signature, u64), anyhow::Error> {
    let url = format!(
        "{}?inputMint={}&outputMint={}&amount={}&taker={}&slippageBps={}",
        JUPITER_ULTRA_URL, WSOL, mint, amount_lamports, payer.pubkey(), slippage_bps,
    );

    let client = reqwest::Client::new();
    let mut req = client.get(&url);
    if !api_key.is_empty() {
        req = req.header("x-api-key", api_key);
    }

    let resp = req.send().await?;
    if !resp.status().is_success() {
        let status = resp.status();
        let body = resp.text().await.unwrap_or_default();
        return Err(anyhow::anyhow!("Jupiter API {}: {}", status, body));
    }

    let order: JupiterOrderResponse = resp.json().await?;

    let tx_bytes = base64::engine::general_purpose::STANDARD.decode(&order.transaction)?;
    let mut tx: VersionedTransaction = bincode::deserialize(&tx_bytes)?;

    let message_data = tx.message.serialize();
    let sig = payer.sign_message(&message_data);

    for (i, key) in tx.message.static_account_keys().iter().enumerate() {
        if key == &payer.pubkey() && i < tx.signatures.len() {
            tx.signatures[i] = sig;
            break;
        }
    }

    let sent_sig = rpc.send_transaction(&tx).await?;
    info!(
        %sent_sig, %mint, request_id = %order.request_id,
        out_amount = %order.out_amount, "Jupiter buy tx sent"
    );
    Ok((sent_sig, amount_lamports))
}

pub async fn sell_via_jupiter(
    rpc: &solana_client::nonblocking::rpc_client::RpcClient,
    payer: &Keypair,
    mint: &Pubkey,
    token_amount: u64,
    slippage_bps: u64,
    api_key: &str,
) -> Result<Signature, anyhow::Error> {
    let url = format!(
        "{}?inputMint={}&outputMint={}&amount={}&taker={}&slippageBps={}",
        JUPITER_ULTRA_URL, mint, WSOL, token_amount, payer.pubkey(), slippage_bps,
    );

    let client = reqwest::Client::new();
    let mut req = client.get(&url);
    if !api_key.is_empty() {
        req = req.header("x-api-key", api_key);
    }

    let resp = req.send().await?;
    if !resp.status().is_success() {
        let status = resp.status();
        let body = resp.text().await.unwrap_or_default();
        return Err(anyhow::anyhow!("Jupiter API {}: {}", status, body));
    }

    let order: JupiterOrderResponse = resp.json().await?;

    let tx_bytes = base64::engine::general_purpose::STANDARD.decode(&order.transaction)?;
    let mut tx: VersionedTransaction = bincode::deserialize(&tx_bytes)?;

    let message_data = tx.message.serialize();
    let sig = payer.sign_message(&message_data);

    for (i, key) in tx.message.static_account_keys().iter().enumerate() {
        if key == &payer.pubkey() && i < tx.signatures.len() {
            tx.signatures[i] = sig;
            break;
        }
    }

    let sent_sig = rpc.send_transaction(&tx).await?;
    info!(
        %sent_sig, %mint, request_id = %order.request_id,
        out_amount = %order.out_amount, "Jupiter sell tx sent"
    );
    Ok(sent_sig)
}
