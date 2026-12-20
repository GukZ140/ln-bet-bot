use anyhow::{Context, Result};
use std::collections::HashSet;

#[derive(Debug, Clone)]
pub struct Config {
    pub telegram_token: String,
    pub admin_ids: HashSet<i64>,
    pub database_url: String,

    // LND
    pub lnd_address: String,
    pub lnd_cert_path: String,
    pub lnd_macaroon_path: String,

    // Canal público de apuestas (opcional)
    pub channel_id: Option<i64>, // e.g. -1001234567890
    pub bot_username: String,    // e.g. "ln_bet_bot" (sin @)

    // Parámetros del bot
    pub bot_fee_percent: f64,
    pub invoice_expiry_secs: u64,
    pub dispute_grace_period_secs: i64,
    pub min_bet_sats: i64,
    pub max_bet_sats: i64,
}

impl Config {
    pub fn from_env() -> Result<Self> {
        dotenvy::dotenv().ok();

        let admin_ids = std::env::var("ADMIN_IDS")
            .context("ADMIN_IDS no definido")?
            .split(',')
            .map(|s| {
                s.trim()
                    .parse::<i64>()
                    .context("ADMIN_IDS debe ser lista de enteros")
            })
            .collect::<Result<HashSet<_>>>()?;

        Ok(Config {
            telegram_token: std::env::var("TELOXIDE_TOKEN")
                .context("TELOXIDE_TOKEN no definido")?,
            admin_ids,
            database_url: std::env::var("DATABASE_URL")
                .unwrap_or_else(|_| "sqlite://./ln_bet_bot.db".to_string()),

            lnd_address: std::env::var("LND_ADDRESS").context("LND_ADDRESS no definido")?,
            lnd_cert_path: std::env::var("LND_CERT_PATH").context("LND_CERT_PATH no definido")?,
            lnd_macaroon_path: std::env::var("LND_MACAROON_PATH")
                .context("LND_MACAROON_PATH no definido")?,

            channel_id: std::env::var("CHANNEL_ID")
                .ok()
                .and_then(|s| s.parse::<i64>().ok()),
            bot_username: std::env::var("BOT_USERNAME")
                .unwrap_or_else(|_| "ln_bet_bot".to_string()),

            bot_fee_percent: std::env::var("BOT_FEE_PERCENT")
                .unwrap_or_else(|_| "1".to_string())
                .parse::<f64>()
                .context("BOT_FEE_PERCENT debe ser número")?,
            invoice_expiry_secs: std::env::var("INVOICE_EXPIRY_SECS")
                .unwrap_or_else(|_| "86400".to_string())
                .parse::<u64>()
                .context("INVOICE_EXPIRY_SECS debe ser entero")?,
            dispute_grace_period_secs: std::env::var("DISPUTE_GRACE_PERIOD_SECS")
                .unwrap_or_else(|_| "86400".to_string())
                .parse::<i64>()
                .context("DISPUTE_GRACE_PERIOD_SECS debe ser entero")?,
            min_bet_sats: 1_000,
            max_bet_sats: 1_000_000,
        })
    }

    pub fn is_admin(&self, user_id: i64) -> bool {
        self.admin_ids.contains(&user_id)
    }

    /// Calcula la comisión del bot en sats
    pub fn fee_sats(&self, amount_sats: i64) -> i64 {
        ((amount_sats as f64 * self.bot_fee_percent) / 100.0).ceil() as i64
    }
}
