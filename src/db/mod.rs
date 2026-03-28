pub mod models;
pub mod queries;

use crate::errors::BotResult;
use sqlx::{sqlite::SqlitePoolOptions, SqlitePool};

pub async fn connect(database_url: &str) -> BotResult<SqlitePool> {
    let pool = SqlitePoolOptions::new()
        .max_connections(10)
        .connect(database_url)
        .await?;

    // Ejecuta migraciones automáticamente al iniciar
    sqlx::migrate!("./migrations").run(&pool).await?;

    // WAL mode para mejor concurrencia en SQLite
    sqlx::query("PRAGMA journal_mode=WAL")
        .execute(&pool)
        .await?;
    sqlx::query("PRAGMA foreign_keys=ON")
        .execute(&pool)
        .await?;

    tracing::info!("Base de datos conectada y migraciones aplicadas");
    Ok(pool)
}
