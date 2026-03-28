mod bot;
mod config;
mod db;
mod errors;
mod escrow;
mod lightning;

use bot::{
    admin::handle_admin_command,
    commands::{AdminCommand, Command},
    handlers::{handle_callback_query, handle_command},
};
use escrow::AppState;
use lightning::LndClient;
use std::sync::Arc;
use teloxide::prelude::*;
use tokio::sync::Mutex;
use tracing_subscriber::{fmt, EnvFilter};

#[tokio::main]
async fn main() -> anyhow::Result<()> {
    // Logging estructurado (nivel configurable con RUST_LOG=ln_bet_bot=info)
    fmt()
        .with_env_filter(
            EnvFilter::try_from_default_env()
                .unwrap_or_else(|_| EnvFilter::new("ln_bet_bot=info,warn")),
        )
        .init();

    // Instala el proveedor criptográfico ring para rustls (requerido antes de cualquier TLS)
    rustls::crypto::ring::default_provider()
        .install_default()
        .expect("No se pudo instalar el CryptoProvider de rustls");

    tracing::info!("⚡ Iniciando ln-bet-bot...");

    // Carga configuración desde variables de entorno / .env
    let config = config::Config::from_env()?;

    // Conecta a la base de datos y aplica migraciones
    let pool = db::connect(&config.database_url).await?;
    tracing::info!("✅ Base de datos lista");

    // Conecta al nodo LND
    let lnd = LndClient::connect(
        &config.lnd_address,
        &config.lnd_cert_path,
        &config.lnd_macaroon_path,
    )
    .await?;
    tracing::info!("✅ Nodo LND conectado");

    let lnd = Arc::new(Mutex::new(lnd));

    // ── Bot de Telegram ──────────────────────────────────────────────────────
    let bot = Bot::new(&config.telegram_token);

    let state = AppState {
        pool: pool.clone(),
        lnd: lnd.clone(),
        config: config.clone(),
        bot: bot.clone(),
    };

    // ── Job de limpieza de holds expirados (cada 10 minutos) ─────────────────
    {
        let state_cleanup = state.clone();
        tokio::spawn(async move {
            let mut interval = tokio::time::interval(tokio::time::Duration::from_secs(600));
            loop {
                interval.tick().await;
                if let Err(e) = escrow::cleanup_expired_bets(&state_cleanup).await {
                    tracing::error!("Error en cleanup: {}", e);
                }
            }
        });
    }

    tracing::info!("🤖 Bot de Telegram iniciado — esperando mensajes...");

    // Dispatcher con dos conjuntos de comandos: usuarios y admins
    let handler = dptree::entry()
        // Comandos de usuario
        .branch(
            Update::filter_message()
                .filter_command::<Command>()
                .endpoint({
                    let state = state.clone();
                    move |bot: Bot, msg: Message, cmd: Command| {
                        let state = state.clone();
                        async move { handle_command(bot, msg, cmd, state).await }
                    }
                }),
        )
        // Comandos de administrador
        .branch(
            Update::filter_message()
                .filter_command::<AdminCommand>()
                .endpoint({
                    let state = state.clone();
                    move |bot: Bot, msg: Message, cmd: AdminCommand| {
                        let state = state.clone();
                        async move { handle_admin_command(bot, msg, cmd, state).await }
                    }
                }),
        )
        // Callbacks de botones inline (winner, rating)
        .branch(
            Update::filter_callback_query().endpoint({
                let state = state.clone();
                move |bot: Bot, q: teloxide::types::CallbackQuery| {
                    let state = state.clone();
                    async move { handle_callback_query(bot, q, state).await }
                }
            }),
        );

    Dispatcher::builder(bot, handler)
        .enable_ctrlc_handler()
        .build()
        .dispatch()
        .await;

    Ok(())
}
