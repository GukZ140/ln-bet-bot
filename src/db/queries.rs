use crate::db::models::{Bet, TxType, UserStats};
use crate::errors::{BotError, BotResult};
use chrono::Utc;
use sqlx::SqlitePool;
use uuid::Uuid;

// ─────────────────────────────────────────────────────────────────────────────
// Apuestas
// ─────────────────────────────────────────────────────────────────────────────

pub async fn create_bet(
    pool: &SqlitePool,
    creator_id: i64,
    amount_sats: i64,
    description: &str,
    invoice_expiry_secs: u64,
) -> BotResult<String> {
    let bet_id = Uuid::new_v4().to_string();
    let now = Utc::now().to_rfc3339();
    let expires_at = (Utc::now() + chrono::Duration::seconds(invoice_expiry_secs as i64))
        .to_rfc3339();

    sqlx::query!(
        r#"
        INSERT INTO bets (id, creator_id, amount_sats, description, status, created_at, updated_at, expires_at)
        VALUES (?1, ?2, ?3, ?4, 'PENDING_CREATOR', ?5, ?5, ?6)
        "#,
        bet_id,
        creator_id,
        amount_sats,
        description,
        now,
        expires_at,
    )
    .execute(pool)
    .await?;

    Ok(bet_id)
}

pub async fn get_bet(pool: &SqlitePool, bet_id: &str) -> BotResult<Bet> {
    sqlx::query_as!(
        Bet,
        "SELECT * FROM bets WHERE id = ?1",
        bet_id
    )
    .fetch_optional(pool)
    .await?
    .ok_or_else(|| BotError::BetNotFound { bet_id: bet_id.to_string() })
}

pub async fn get_active_bets_for_user(pool: &SqlitePool, user_id: i64) -> BotResult<Vec<Bet>> {
    Ok(sqlx::query_as!(
        Bet,
        r#"
        SELECT * FROM bets
        WHERE (creator_id = ?1 OR opponent_id = ?1)
          AND status NOT IN ('SETTLED', 'CANCELLED')
        ORDER BY created_at DESC
        "#,
        user_id
    )
    .fetch_all(pool)
    .await?)
}

pub async fn get_open_bets(pool: &SqlitePool) -> BotResult<Vec<Bet>> {
    Ok(sqlx::query_as!(
        Bet,
        r#"
        SELECT * FROM bets
        WHERE status = 'PENDING_OPPONENT'
          AND expires_at > datetime('now')
        ORDER BY created_at DESC
        LIMIT 20
        "#
    )
    .fetch_all(pool)
    .await?)
}

/// Actualiza el invoice del creador y el payment_hash tras generarlo en LND
pub async fn set_creator_invoice(
    pool: &SqlitePool,
    bet_id: &str,
    payment_hash: &str,
    invoice: &str,
) -> BotResult<()> {
    let now = Utc::now().to_rfc3339();
    sqlx::query!(
        r#"
        UPDATE bets
        SET creator_payment_hash = ?1,
            invoice_creator = ?2,
            updated_at = ?3
        WHERE id = ?4
        "#,
        payment_hash,
        invoice,
        now,
        bet_id
    )
    .execute(pool)
    .await?;
    Ok(())
}

/// Marca que el creador pagó la hold invoice y avanza a PENDING_OPPONENT
pub async fn confirm_creator_deposit(
    pool: &SqlitePool,
    bet_id: &str,
    preimage: &str,
) -> BotResult<()> {
    let now = Utc::now().to_rfc3339();
    sqlx::query!(
        r#"
        UPDATE bets
        SET status = 'PENDING_OPPONENT',
            creator_preimage = ?1,
            updated_at = ?2
        WHERE id = ?3 AND status = 'PENDING_CREATOR'
        "#,
        preimage,
        now,
        bet_id
    )
    .execute(pool)
    .await?;
    Ok(())
}

/// El oponente acepta la apuesta y se le asigna
pub async fn accept_bet(
    pool: &SqlitePool,
    bet_id: &str,
    opponent_id: i64,
    payment_hash: &str,
    invoice: &str,
) -> BotResult<()> {
    let now = Utc::now().to_rfc3339();
    sqlx::query!(
        r#"
        UPDATE bets
        SET opponent_id = ?1,
            opponent_payment_hash = ?2,
            invoice_opponent = ?3,
            status = 'PENDING_OPP_DEPOSIT',
            updated_at = ?4
        WHERE id = ?5 AND status = 'PENDING_OPPONENT'
        "#,
        opponent_id,
        payment_hash,
        invoice,
        now,
        bet_id
    )
    .execute(pool)
    .await?;
    Ok(())
}

/// Confirma el depósito del oponente y activa la apuesta
pub async fn confirm_opponent_deposit(
    pool: &SqlitePool,
    bet_id: &str,
    preimage: &str,
) -> BotResult<()> {
    let now = Utc::now().to_rfc3339();
    sqlx::query!(
        r#"
        UPDATE bets
        SET status = 'ACTIVE',
            opponent_preimage = ?1,
            updated_at = ?2
        WHERE id = ?3 AND status = 'PENDING_OPP_DEPOSIT'
        "#,
        preimage,
        now,
        bet_id
    )
    .execute(pool)
    .await?;
    Ok(())
}

/// Declara un ganador y establece el deadline para /release
pub async fn declare_winner(
    pool: &SqlitePool,
    bet_id: &str,
    winner_id: i64,
    declared_by: i64,
    grace_period_secs: i64,
) -> BotResult<()> {
    let now = Utc::now().to_rfc3339();
    let deadline = (Utc::now() + chrono::Duration::seconds(grace_period_secs)).to_rfc3339();
    sqlx::query!(
        r#"
        UPDATE bets
        SET status = 'PENDING_RELEASE',
            winner_id = ?1,
            declared_winner_by = ?2,
            release_deadline = ?3,
            updated_at = ?4
        WHERE id = ?5 AND status = 'ACTIVE'
        "#,
        winner_id,
        declared_by,
        deadline,
        now,
        bet_id
    )
    .execute(pool)
    .await?;
    Ok(())
}

/// El perdedor ejecuta /release
pub async fn mark_as_settled(pool: &SqlitePool, bet_id: &str) -> BotResult<()> {
    let now = Utc::now().to_rfc3339();
    sqlx::query!(
        "UPDATE bets SET status = 'SETTLED', updated_at = ?1 WHERE id = ?2",
        now,
        bet_id
    )
    .execute(pool)
    .await?;
    Ok(())
}

/// Abre una disputa
pub async fn open_dispute(
    pool: &SqlitePool,
    bet_id: &str,
    filed_by: i64,
) -> BotResult<()> {
    let now = Utc::now().to_rfc3339();
    sqlx::query!(
        r#"
        UPDATE bets
        SET status = 'UNDER_REVIEW',
            dispute_filed_at = ?1,
            dispute_filed_by = ?2,
            updated_at = ?1
        WHERE id = ?3 AND status = 'PENDING_RELEASE'
        "#,
        now,
        filed_by,
        bet_id
    )
    .execute(pool)
    .await?;
    Ok(())
}

pub async fn admin_settle_winner(
    pool: &SqlitePool,
    bet_id: &str,
    winner_id: i64,
    admin_id: i64,
) -> BotResult<()> {
    let now = Utc::now().to_rfc3339();
    sqlx::query!(
        r#"
        UPDATE bets
        SET status = 'SETTLED',
            winner_id = ?1,
            declared_winner_by = ?2,
            updated_at = ?3
        WHERE id = ?4 AND status = 'UNDER_REVIEW'
        "#,
        winner_id,
        admin_id,
        now,
        bet_id
    )
    .execute(pool)
    .await?;
    Ok(())
}

pub async fn cancel_bet(pool: &SqlitePool, bet_id: &str) -> BotResult<()> {
    let now = Utc::now().to_rfc3339();
    sqlx::query!(
        "UPDATE bets SET status = 'CANCELLED', updated_at = ?1 WHERE id = ?2",
        now,
        bet_id
    )
    .execute(pool)
    .await?;
    Ok(())
}

// ─────────────────────────────────────────────────────────────────────────────
// Transacciones
// ─────────────────────────────────────────────────────────────────────────────

pub async fn record_transaction(
    pool: &SqlitePool,
    bet_id: &str,
    user_id: i64,
    tx_type: TxType,
    amount_sats: i64,
    payment_hash: Option<&str>,
) -> BotResult<String> {
    let tx_id = Uuid::new_v4().to_string();
    let now = Utc::now().to_rfc3339();
    let type_str = tx_type.as_str();

    sqlx::query!(
        r#"
        INSERT INTO transactions (id, bet_id, user_id, tx_type, amount_sats, payment_hash, status, created_at)
        VALUES (?1, ?2, ?3, ?4, ?5, ?6, 'PENDING', ?7)
        "#,
        tx_id,
        bet_id,
        user_id,
        type_str,
        amount_sats,
        payment_hash,
        now
    )
    .execute(pool)
    .await?;

    Ok(tx_id)
}

pub async fn settle_transaction(
    pool: &SqlitePool,
    tx_id: &str,
    preimage: Option<&str>,
) -> BotResult<()> {
    let now = Utc::now().to_rfc3339();
    sqlx::query!(
        r#"
        UPDATE transactions
        SET status = 'SETTLED', preimage = ?1, settled_at = ?2
        WHERE id = ?3
        "#,
        preimage,
        now,
        tx_id
    )
    .execute(pool)
    .await?;
    Ok(())
}

// ─────────────────────────────────────────────────────────────────────────────
// Estadísticas de usuario
// ─────────────────────────────────────────────────────────────────────────────

pub async fn upsert_user_stats(
    pool: &SqlitePool,
    user_id: i64,
    username: Option<&str>,
) -> BotResult<()> {
    let now = Utc::now().to_rfc3339();
    sqlx::query!(
        r#"
        INSERT INTO user_stats (user_id, username, wins, losses, disputes_filed, disputes_lost,
                                total_volume_sats, created_at, updated_at)
        VALUES (?1, ?2, 0, 0, 0, 0, 0, ?3, ?3)
        ON CONFLICT(user_id) DO UPDATE SET
            username = excluded.username,
            updated_at = excluded.updated_at
        "#,
        user_id,
        username,
        now
    )
    .execute(pool)
    .await?;
    Ok(())
}

pub async fn increment_wins(pool: &SqlitePool, user_id: i64, volume: i64) -> BotResult<()> {
    let now = Utc::now().to_rfc3339();
    sqlx::query!(
        r#"
        UPDATE user_stats
        SET wins = wins + 1,
            total_volume_sats = total_volume_sats + ?1,
            updated_at = ?2
        WHERE user_id = ?3
        "#,
        volume,
        now,
        user_id
    )
    .execute(pool)
    .await?;
    Ok(())
}

pub async fn increment_losses(pool: &SqlitePool, user_id: i64, volume: i64) -> BotResult<()> {
    let now = Utc::now().to_rfc3339();
    sqlx::query!(
        r#"
        UPDATE user_stats
        SET losses = losses + 1,
            total_volume_sats = total_volume_sats + ?1,
            updated_at = ?2
        WHERE user_id = ?3
        "#,
        volume,
        now,
        user_id
    )
    .execute(pool)
    .await?;
    Ok(())
}

pub async fn get_user_stats(pool: &SqlitePool, user_id: i64) -> BotResult<Option<UserStats>> {
    Ok(sqlx::query_as!(
        UserStats,
        "SELECT * FROM user_stats WHERE user_id = ?1",
        user_id
    )
    .fetch_optional(pool)
    .await?)
}

// ─────────────────────────────────────────────────────────────────────────────
// Admin audit log
// ─────────────────────────────────────────────────────────────────────────────

pub async fn log_admin_action(
    pool: &SqlitePool,
    admin_id: i64,
    bet_id: Option<&str>,
    action: &str,
    details: Option<&str>,
) -> BotResult<()> {
    let id = Uuid::new_v4().to_string();
    let now = Utc::now().to_rfc3339();
    sqlx::query!(
        r#"
        INSERT INTO admin_actions (id, admin_id, bet_id, action, details, created_at)
        VALUES (?1, ?2, ?3, ?4, ?5, ?6)
        "#,
        id,
        admin_id,
        bet_id,
        action,
        details,
        now
    )
    .execute(pool)
    .await?;
    Ok(())
}

/// Actualiza el rating promedio de un usuario con una nueva valoración (media incremental)
pub async fn add_rating(pool: &SqlitePool, user_id: i64, score: f64) -> BotResult<()> {
    let now = Utc::now().to_rfc3339();
    sqlx::query!(
        r#"
        UPDATE user_stats
        SET rating = (rating * total_reviews + ?1) / (total_reviews + 1),
            total_reviews = total_reviews + 1,
            updated_at = ?2
        WHERE user_id = ?3
        "#,
        score,
        now,
        user_id
    )
    .execute(pool)
    .await?;
    Ok(())
}

/// Guarda el ID del mensaje del canal público para poder borrarlo después
pub async fn set_channel_message_id(
    pool: &SqlitePool,
    bet_id: &str,
    msg_id: i64,
) -> BotResult<()> {
    sqlx::query!(
        "UPDATE bets SET channel_message_id = ?1 WHERE id = ?2",
        msg_id,
        bet_id
    )
    .execute(pool)
    .await?;
    Ok(())
}

/// Busca apuestas expiradas para limpiar holds pendientes (job periódico)
pub async fn get_expired_pending_bets(pool: &SqlitePool) -> BotResult<Vec<Bet>> {
    Ok(sqlx::query_as!(
        Bet,
        r#"
        SELECT * FROM bets
        WHERE status IN ('PENDING_CREATOR', 'PENDING_OPP_DEPOSIT')
          AND expires_at < datetime('now')
        "#
    )
    .fetch_all(pool)
    .await?)
}
