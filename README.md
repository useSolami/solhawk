# Solhawk

A Solana trading bot that watches PumpFun, PumpSwap, and Bonk in real time. It streams every token launch and trade, executes buys and sells, copy-trades other wallets, and auto-buys from whitelisted creators — all controlled through Telegram.

![Solhawk Telegram Bot](images/s1.png)
![Solhawk Status](images/s2.png)

## Prerequisites

1. **RPC & gRPC access** — Sign up at [solami.fast](https://solami.fast) for the cheapest and fastest Solana RPC/gRPC. gRPC is $6/day or $100/month (vs $999+/month on Helius). Grab your **RPC key** and optionally a **SWQoS key** (copy it right away, it's only shown once).

2. **SWQoS (optional)** — Enables 0-slot transaction landing. Minimum tip: 0.0001 SOL. Higher tips may land better.

3. **VPS** — A co-located VPS is recommended over running locally. Deploy on [DigitalOcean Amsterdam](https://m.do.co/c/bea3f51df666) for the lowest latency to solami's Amsterdam endpoints.

4. **Telegram bot** — Create one via [@BotFather](https://t.me/BotFather) and note the bot token. Message [@userinfobot](https://t.me/userinfobot) to get your chat ID.

## Getting started

### Docker

1. Copy `config.yaml.example` to `config.yaml` and fill in your details:

```yaml
rpc_url: "https://ams.rpc.solami.fast/sol"
rpc_key: "your-rpc-key"
grpc_endpoint: "https://ams.grpc.solami.fast"
grpc_x_token: "your-rpc-key"
private_key: "your-wallet-base58-keypair"
telegram_bot_token: "your-telegram-bot-token"
telegram_chat_ids:
  - 123456789
```

2. Run it:

```
docker run -d --name solhawk \
  -v $(pwd)/config.yaml:/config.yaml \
  -v $(pwd)/runtime:/root/.solhawk/starter \
  rg.nl-ams.scw.cloud/public-space/solhawk:latest
```

The `runtime` mount persists positions, transactions, and copy-trade state across container restarts.

### From source

```
git clone github.com/useSolami/solhawk
cd solhawk
cp config.yaml.example config.yaml
# edit config.yaml with your keys
cargo run
```

## Telegram commands

Once the bot is running, you control everything from Telegram:

| Command | What it does |
|---------|--------------|
| `/status` | gRPC connection status, wallet address, SOL balance, trade stats |
| `/positions` | List open positions with current P&L |
| `/buy <mint> [amount]` | Buy a token (uses default buy amount if omitted) |
| `/sell <mint> [pct]` | Sell a position (100% if omitted) |
| `/sellall` | Sell every open position |
| `/fireall` | Scan the wallet on-chain and sell everything it finds |
| `/balance` | Check your SOL balance |
| `/pnl` | Refresh all positions and show P&L |
| `/transactions` | Recent transaction history |
| `/setbuy <amount>` | Change the default buy amount |
| `/config` | Show current configuration |
| `/pause` / `/unpause` | Pause or resume auto-trading (manual buys/sells still work) |
| `/copy` | Show copy-trade status |
| `/addcopy <wallet>` | Start copy-trading a wallet |
| `/rmcopy <wallet>` | Stop copy-trading a wallet |
| `/addwl <creator>` | Add a whitelisted creator (auto-buys their launches) |
| `/rmwl <creator>` | Remove a whitelisted creator |

## Configuration

All settings live in `config.yaml`. Environment variables override the file if set.

```yaml
# Connection
rpc_url: "https://ams.rpc.solami.fast/sol"
rpc_key: "your-rpc-key"
grpc_endpoint: "https://ams.grpc.solami.fast"
grpc_x_token: "your-rpc-key"

# Wallet
private_key: "your-wallet-base58-keypair"

# Trading defaults
buy_amount_sol: 0.02
slippage_bps: 3000          # 30%
tip_amount: 0.0002          # priority fee in SOL

# Telegram
telegram_bot_token: "your-bot-token"
telegram_chat_ids:
  - 123456789          # message @userinfobot to get yours
  # - 987654321        # add more chat IDs for multi-user control

# Copy trading — wallets to mirror, can also filter by platform:
#   - "WalletPubkey1"
#   - address: "WalletPubkey2"
#     platforms: ["pumpfun"]
copy_trade_addresses: []
copy_trade_sell_mode: "copy_only"   # "copy_only" = sell only copy-bought tokens, "all" = sell any held position

# Whitelisted creators — auto-buy their launches, auto-sell after N seconds
whitelisted_creators: []
whitelisted_creator_sell_secs: 30

# SWQoS (optional, 0-slot transaction landing via solami)
# Minimum tip: 0.0001 SOL, higher tips may land better
swqos_key: ""
```

Copy-trade wallets and whitelisted creators can also be managed at runtime via Telegram (`/addcopy`, `/rmcopy`, `/addwl`, `/rmwl`).

## Good to know

- Positions, transactions, and copy-trade state are saved to `~/.solhawk/starter/` and restored on restart. Set `NO_SAVE=true` to disable this.
- Logs go to `solhawk.log` in the working directory. Control verbosity with `RUST_LOG`.
- SWQoS is optional but recommended — without it, transactions go through regular RPC.
- When selling, the bot tries PumpFun first, then falls back to PumpSwap, then Bonk, then Jupiter (if `jup_api_key` is set).
- If a token migrates to PumpSwap, positions are tagged accordingly.
- The bot needs at least 0.005 SOL plus your buy amount to trade.
- gRPC disconnects are handled automatically with exponential backoff.