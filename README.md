# ⚡ ln-bet-bot

> P2P betting on Telegram, settled trustlessly via Lightning Network hold invoices.
> No custodian. No middleman. Just math and cryptography.

---

## What this is

A Telegram bot that lets two users lock funds in a **non-custodial escrow** using [BOLT11 hold invoices](https://github.com/lightning/bolts/blob/master/11-payment-encoding.md). Both parties deposit sats. Neither can touch the pot. The winner takes all — minus a 1% routing fee — the moment the loser signs off.

Built in Rust. Runs on LND. Designed for regtest (Polar) and mainnet.

---

## How it works

```
User A                    Bot (LND node)                 User B
  │                            │                            │
  │── /bet 5000 "Lakers win" ─►│                            │
  │◄─ hold invoice ────────────│                            │
  │── pays invoice ───────────►│ HTLC locked (5000 sats)   │
  │                            │◄─── /accept ───────────────│
  │                            │──── hold invoice ─────────►│
  │                            │◄─── pays invoice ──────────│
  │                            │ HTLC locked (5000 sats)    │
  │                       [ACTIVE - 10000 sats in escrow]   │
  │── /winner <id> <userId> ──►│                            │
  │                            │──── notify loser ─────────►│
  │                            │◄─── /release <invoice> ────│
  │                            │ settle both HTLCs          │
  │                            │──── pay 9900 sats ────────►│ (winner)
  │◄─── ⭐ rate opponent ───────│                            │
```

No funds ever sit in a hot wallet. The bot's LND node holds the HTLCs but cannot steal them — settling requires the preimage, which only gets revealed when both parties agree on the outcome.

---

## Stack

| Layer | Tech |
|-------|------|
| Bot framework | [teloxide](https://github.com/teloxide/teloxide) 0.12 |
| Lightning | LND gRPC via [tonic](https://github.com/hyperium/tonic) 0.12 |
| Database | SQLite via [sqlx](https://github.com/launchbadger/sqlx) 0.7 |
| Runtime | Tokio async |
| TLS | rustls 0.23 + hyper-rustls (custom cert verifier for LND self-signed certs) |
| Language | Rust 2021 |

---

## State machine

```
PENDING_CREATOR
    │ creator pays hold invoice
    ▼
PENDING_OPPONENT  ──── published to public Telegram channel
    │ opponent accepts + pays hold invoice
    ▼
ACTIVE  ──── both HTLCs locked in LND
    │ /winner declared
    ▼
PENDING_RELEASE  ──── loser has 24h to /release
    │                      │
    │ /release             │ /dispute (after grace period)
    ▼                      ▼
SETTLED              UNDER_REVIEW
                          │ admin /settle_winner
                          ▼
                       SETTLED
```

---

## Commands

### Users
| Command | Description |
|---------|-------------|
| `/bet <sats> <condition>` | Create a bet and get a hold invoice |
| `/accept <bet_id>` | Accept an open bet |
| `/status <bet_id>` | View bet state |
| `/my` | List your active bets |
| `/winner <bet_id> <user_id>` | Declare outcome |
| `/release <bet_id> <invoice>` | Loser releases funds to winner |
| `/dispute <bet_id>` | Open dispute after grace period |
| `/cancel <bet_id>` | Cancel (creator only, before opponent joins) |
| `/stats` | Your win/loss record and reputation |

### Admins
| Command | Description |
|---------|-------------|
| `/settle_winner <bet_id> <user_id> <invoice>` | Force-settle a disputed bet |
| `/force_cancel <bet_id>` | Cancel any bet and refund |
| `/disputes` | List bets under review |
| `/node_status` | LND node health check |

---

## Public channel

When a bet becomes active (creator deposited), the bot auto-posts to a configured Telegram channel with an inline deep-link button:

```
⚡️🎰⚡️
Nueva apuesta disponible

💰 5,000 sats en juego (10,000 en escrow)
📝 Lakers win the finals
👤 Creador: GukZ140 • 🏆 3V / 1D
🆔 cae5ef5f

[🎯 Aceptar esta apuesta]
```

Clicking the button opens the bot directly with `/start accept_<id>` pre-filled. When someone accepts, the message is deleted from the channel automatically.

---

## Setup

### Prerequisites

- Rust 1.75+
- LND node (or [Polar](https://lightningpolar.com/) for local dev)
- Telegram bot token from [@BotFather](https://t.me/BotFather)
- sqlx-cli: `cargo install sqlx-cli --no-default-features --features sqlite`

### Configure

```bash
cp .env.example .env
# Edit .env with your values
```

```env
TELOXIDE_TOKEN=your_bot_token
ADMIN_IDS=123456789
DATABASE_URL=sqlite://./ln_bet_bot.db
LND_ADDRESS=http://127.0.0.1:10001
LND_CERT_PATH=/path/to/tls.cert
LND_MACAROON_PATH=/path/to/admin.macaroon
CHANNEL_ID=-1001234567890
BOT_USERNAME=YourBotUsername
BOT_FEE_PERCENT=1
INVOICE_EXPIRY_SECS=86400
DISPUTE_GRACE_PERIOD_SECS=86400
BITCOIN_NETWORK=regtest
```

### Run

```bash
sqlx database create
sqlx migrate run
cargo run --release
```

---

## Development with Polar

1. Download [Polar](https://lightningpolar.com/) and create a network with at least 2 LND nodes
2. Start the network — make sure nodes are synced (`synced_to_chain: true`)
3. Open a channel between Alice and Bob with enough capacity
4. Point `LND_ADDRESS`, `LND_CERT_PATH`, and `LND_MACAROON_PATH` at Alice's node
5. Use Bob's node to pay invoices when testing the opponent side

---

## Architecture notes

**TLS with LND self-signed certs**
LND generates certificates with `basicConstraints: CA:TRUE`, which rustls rejects as end-entity certs by default. This repo uses a custom `LndCertVerifier` that bypasses verification for local dev. In production, pin the actual LND cert.

**ForceTlsConnector**
tonic's `connect_with_connector` is used with an HTTP URI to prevent tonic from adding its own TLS layer. The custom `ForceTlsConnector` tower service rewrites `http://` → `https://` internally before handing off to hyper-rustls, avoiding double-TLS.

**Hold invoice preimages**
Preimages are generated by the bot at invoice creation time and stored in the DB immediately. This means the bot controls settlement — trust the bot or run your own instance.

---

## License

MIT
