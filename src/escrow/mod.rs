/// Máquina de estados del escrow: orquesta Hold Invoices + DB + pagos
use crate::config::Config;
use crate::db::models::BetStatus;
use crate::db::queries;
use crate::errors::{BotError, BotResult};
use crate::lightning::client::LndClient;
use crate::lightning::invoice::{cancel_hold_invoice, create_hold_invoice, settle_hold_invoice};
use crate::lightning::payment::{send_payment, validate_invoice};
use sqlx::SqlitePool;
use std::sync::Arc;
use teloxide::prelude::Requester;
use teloxide::types::{ChatId, MessageId};
use teloxide::Bot;
use tokio::sync::Mutex;

/// Estado compartido del bot (thread-safe)
#[derive(Clone)]
pub struct AppState {
    pub pool: SqlitePool,
    pub lnd: Arc<Mutex<LndClient>>,
    pub config: Config,
    pub bot: Bot,
}

// ─────────────────────────────────────────────────────────────────────────────
// Paso 1: El creador inicia una apuesta
// ─────────────────────────────────────────────────────────────────────────────

pub struct NewBetResult {
    pub bet_id: String,
    pub invoice: String,
    pub payment_hash: String,
    pub preimage: String, // secreto para liquidar la hold invoice
    pub amount_sats: i64,
}

pub async fn initiate_bet(
    state: &AppState,
    creator_id: i64,
    amount_sats: i64,
    description: &str,
) -> BotResult<NewBetResult> {
    let config = &state.config;

    if amount_sats < config.min_bet_sats || amount_sats > config.max_bet_sats {
        return Err(BotError::InvalidAmount {
            amount: amount_sats,
            min: config.min_bet_sats,
        });
    }

    // Crea la apuesta en la DB
    let bet_id = queries::create_bet(
        &state.pool,
        creator_id,
        amount_sats,
        description,
        config.invoice_expiry_secs,
    )
    .await?;

    // Genera la hold invoice en LND
    let memo = format!("Apuesta #{} - Depósito creador", &bet_id[..8]);
    let mut lnd = state.lnd.lock().await;
    let hold =
        create_hold_invoice(&mut lnd, amount_sats, &memo, config.invoice_expiry_secs).await?;
    drop(lnd);

    // Guarda el invoice y hash en la DB
    queries::set_creator_invoice(
        &state.pool,
        &bet_id,
        &hold.payment_hash,
        &hold.payment_request,
    )
    .await?;

    // Registra la transacción pendiente
    queries::record_transaction(
        &state.pool,
        &bet_id,
        creator_id,
        crate::db::models::TxType::Deposit,
        amount_sats,
        Some(&hold.payment_hash),
    )
    .await?;

    tracing::info!(
        "Apuesta iniciada bet_id={} creator={} amount={}sats",
        bet_id,
        creator_id,
        amount_sats
    );

    Ok(NewBetResult {
        bet_id,
        invoice: hold.payment_request,
        payment_hash: hold.payment_hash,
        preimage: hold.preimage,
        amount_sats,
    })
}

// ─────────────────────────────────────────────────────────────────────────────
// Paso 2: Se confirma el depósito del creador (invoice ACCEPTED en LND)
// ─────────────────────────────────────────────────────────────────────────────

pub async fn on_creator_deposited(state: &AppState, bet_id: &str, preimage: &str) -> BotResult<()> {
    queries::confirm_creator_deposit(&state.pool, bet_id, preimage).await?;

    tracing::info!("Creador depositó para bet_id={}", bet_id);
    Ok(())
}

// ─────────────────────────────────────────────────────────────────────────────
// Paso 3: El oponente acepta la apuesta
// ─────────────────────────────────────────────────────────────────────────────

pub async fn accept_bet(
    state: &AppState,
    bet_id: &str,
    opponent_id: i64,
) -> BotResult<NewBetResult> {
    let bet = queries::get_bet(&state.pool, bet_id).await?;

    // Validaciones
    // Si ya tiene oponente (doble-click en botón del canal), error claro
    if matches!(
        bet.status(),
        BetStatus::PendingOppDeposit | BetStatus::Active
    ) {
        return Err(BotError::BetAlreadyTaken {
            bet_id: bet_id.to_string(),
        });
    }
    if bet.status() != BetStatus::PendingOpponent {
        return Err(BotError::InvalidStateTransition {
            bet_id: bet_id.to_string(),
            from: bet.status,
            to: "PENDING_OPP_DEPOSIT".to_string(),
        });
    }
    if bet.creator_id == opponent_id {
        return Err(BotError::SelfBet);
    }
    if let Some(existing) = bet.opponent_id {
        if existing != opponent_id {
            return Err(BotError::BetAlreadyTaken {
                bet_id: bet_id.to_string(),
            });
        }
    }

    // Genera hold invoice para el oponente
    let memo = format!("Apuesta #{} - Depósito oponente", &bet_id[..8]);
    let mut lnd = state.lnd.lock().await;
    let hold = create_hold_invoice(
        &mut lnd,
        bet.amount_sats,
        &memo,
        state.config.invoice_expiry_secs,
    )
    .await?;
    drop(lnd);

    // Actualiza la DB
    queries::accept_bet(
        &state.pool,
        bet_id,
        opponent_id,
        &hold.payment_hash,
        &hold.payment_request,
    )
    .await?;

    queries::record_transaction(
        &state.pool,
        bet_id,
        opponent_id,
        crate::db::models::TxType::Deposit,
        bet.amount_sats,
        Some(&hold.payment_hash),
    )
    .await?;

    tracing::info!(
        "Oponente aceptó bet_id={} opponent={} invoice generado",
        bet_id,
        opponent_id
    );

    Ok(NewBetResult {
        bet_id: bet_id.to_string(),
        invoice: hold.payment_request,
        payment_hash: hold.payment_hash,
        preimage: hold.preimage,
        amount_sats: bet.amount_sats,
    })
}

// ─────────────────────────────────────────────────────────────────────────────
// Paso 4: Se confirma el depósito del oponente → Apuesta ACTIVA
// ─────────────────────────────────────────────────────────────────────────────

pub async fn on_opponent_deposited(
    state: &AppState,
    bet_id: &str,
    preimage: &str,
) -> BotResult<()> {
    queries::confirm_opponent_deposit(&state.pool, bet_id, preimage).await?;
    tracing::info!(
        "Apuesta ACTIVA bet_id={} — ambos depósitos confirmados",
        bet_id
    );
    Ok(())
}

// ─────────────────────────────────────────────────────────────────────────────
// Paso 5: Declarar ganador
// ─────────────────────────────────────────────────────────────────────────────

pub async fn declare_winner(
    state: &AppState,
    bet_id: &str,
    winner_id: i64,
    declared_by: i64,
) -> BotResult<()> {
    let bet = queries::get_bet(&state.pool, bet_id).await?;

    // Solo participantes o admin pueden declarar ganador
    let is_participant = bet.creator_id == declared_by || bet.opponent_id == Some(declared_by);
    let is_admin = state.config.is_admin(declared_by);

    if !is_participant && !is_admin {
        return Err(BotError::Unauthorized {
            user_id: declared_by,
            bet_id: bet_id.to_string(),
        });
    }

    if bet.status() != BetStatus::Active {
        return Err(BotError::InvalidStateTransition {
            bet_id: bet_id.to_string(),
            from: bet.status,
            to: "PENDING_RELEASE".to_string(),
        });
    }

    queries::declare_winner(
        &state.pool,
        bet_id,
        winner_id,
        declared_by,
        state.config.dispute_grace_period_secs,
    )
    .await?;

    tracing::info!(
        "Ganador declarado bet_id={} winner={} by={}",
        bet_id,
        winner_id,
        declared_by
    );
    Ok(())
}

// ─────────────────────────────────────────────────────────────────────────────
// Paso 6: /release — El perdedor libera los fondos al ganador
// ─────────────────────────────────────────────────────────────────────────────

pub async fn release_funds(
    state: &AppState,
    bet_id: &str,
    caller_id: i64,
    winner_invoice: &str,
) -> BotResult<()> {
    let bet = queries::get_bet(&state.pool, bet_id).await?;

    if bet.status() != BetStatus::PendingRelease {
        return Err(BotError::InvalidStateTransition {
            bet_id: bet_id.to_string(),
            from: bet.status,
            to: "SETTLED".to_string(),
        });
    }

    let winner_id = bet
        .winner_id
        .ok_or_else(|| anyhow::anyhow!("Sin winner_id"))?;

    // Verificar que quien llama es el perdedor
    let loser_id = if bet.creator_id == winner_id {
        bet.opponent_id.unwrap()
    } else {
        bet.creator_id
    };

    if caller_id != loser_id && !state.config.is_admin(caller_id) {
        return Err(BotError::Unauthorized {
            user_id: caller_id,
            bet_id: bet_id.to_string(),
        });
    }

    let total = bet.escrow_total();
    let bot_commission = state.config.fee_sats(total);
    let winner_amount = total - bot_commission;

    // 1. Valida la invoice BOLT11 antes de liquidar el escrow
    //    (decodifica, verifica expiración y monto — evita checksum errors tardíos)
    {
        let mut lnd = state.lnd.lock().await;
        validate_invoice(&mut lnd, winner_invoice, 0).await?;
        // 0 = acepta amountless; el ganador puede pedir exactamente winner_amount
        // o dejar la invoice sin monto para mayor flexibilidad
    }

    // 2. Liquida ambas hold invoices (fondos van al balance del bot)
    let mut lnd = state.lnd.lock().await;

    if let Some(creator_preimage) = &bet.creator_preimage {
        settle_hold_invoice(&mut lnd, creator_preimage).await?;
    }
    if let Some(opp_preimage) = &bet.opponent_preimage {
        settle_hold_invoice(&mut lnd, opp_preimage).await?;
    }

    // 3. Envía los fondos al ganador via invoice BOLT11
    //    routing_fee_limit: 1% del monto o mínimo 10 sats
    //    (separado de bot_commission — son conceptos distintos)
    let routing_fee_limit = (winner_amount / 100).max(10);
    let payment = send_payment(
        &mut lnd,
        winner_invoice,
        routing_fee_limit,
        120, // 2 min timeout (mainnet puede tardar más que regtest)
    )
    .await?;
    drop(lnd);

    // 4. Registra la transacción de pago al ganador
    let tx_id = queries::record_transaction(
        &state.pool,
        bet_id,
        winner_id,
        crate::db::models::TxType::Withdrawal,
        winner_amount,
        Some(&payment.payment_hash),
    )
    .await?;

    queries::settle_transaction(&state.pool, &tx_id, Some(&payment.preimage)).await?;

    // 5. Marca la apuesta como SETTLED
    queries::mark_as_settled(&state.pool, bet_id).await?;

    // 6. Actualiza estadísticas
    queries::increment_wins(&state.pool, winner_id, bet.amount_sats).await?;
    queries::increment_losses(&state.pool, loser_id, bet.amount_sats).await?;

    tracing::info!(
        "Apuesta SETTLED bet_id={} winner={} amount={}sats commission={}sats",
        bet_id,
        winner_id,
        winner_amount,
        bot_commission
    );
    Ok(())
}

// ─────────────────────────────────────────────────────────────────────────────
// Paso 7: /dispute — El ganador abre disputa si el perdedor no libera
// ─────────────────────────────────────────────────────────────────────────────

pub async fn open_dispute(state: &AppState, bet_id: &str, filed_by: i64) -> BotResult<()> {
    let bet = queries::get_bet(&state.pool, bet_id).await?;

    if bet.status() != BetStatus::PendingRelease {
        return Err(BotError::InvalidStateTransition {
            bet_id: bet_id.to_string(),
            from: bet.status,
            to: "UNDER_REVIEW".to_string(),
        });
    }

    // Verifica que el período de gracia haya expirado
    if let Some(deadline_str) = &bet.release_deadline {
        let deadline = chrono::DateTime::parse_from_rfc3339(deadline_str)
            .map_err(|e| anyhow::anyhow!("Fecha inválida: {}", e))?
            .with_timezone(&chrono::Utc);
        let now = chrono::Utc::now();
        if now < deadline {
            let remaining = (deadline - now).num_seconds();
            return Err(BotError::DisputeNotYetAvailable {
                remaining_secs: remaining,
            });
        }
    }

    queries::open_dispute(&state.pool, bet_id, filed_by).await?;

    tracing::info!("Disputa abierta bet_id={} by={}", bet_id, filed_by);
    Ok(())
}

// ─────────────────────────────────────────────────────────────────────────────
// Paso 8: Admin resuelve la disputa
// ─────────────────────────────────────────────────────────────────────────────

pub async fn admin_settle(
    state: &AppState,
    bet_id: &str,
    winner_id: i64,
    admin_id: i64,
    winner_invoice: &str,
) -> BotResult<()> {
    if !state.config.is_admin(admin_id) {
        return Err(BotError::NotAdmin { user_id: admin_id });
    }

    let bet = queries::get_bet(&state.pool, bet_id).await?;

    if bet.status() != BetStatus::UnderReview {
        return Err(BotError::InvalidStateTransition {
            bet_id: bet_id.to_string(),
            from: bet.status,
            to: "SETTLED".to_string(),
        });
    }

    // Liquida holds y paga al ganador determinado por el admin
    let mut lnd = state.lnd.lock().await;

    if let Some(p) = &bet.creator_preimage {
        settle_hold_invoice(&mut lnd, p).await?;
    }
    if let Some(p) = &bet.opponent_preimage {
        settle_hold_invoice(&mut lnd, p).await?;
    }

    let total = bet.escrow_total();
    let bot_commission = state.config.fee_sats(total);
    let winner_amount = total - bot_commission;

    {
        let mut lnd = state.lnd.lock().await;
        validate_invoice(&mut lnd, winner_invoice, 0).await?;
    }

    let routing_fee_limit = (winner_amount / 100).max(10);
    send_payment(&mut lnd, winner_invoice, routing_fee_limit, 120).await?;
    drop(lnd);

    queries::admin_settle_winner(&state.pool, bet_id, winner_id, admin_id).await?;

    // Audit log
    queries::log_admin_action(
        &state.pool,
        admin_id,
        Some(bet_id),
        "settle_winner",
        Some(&format!(
            "winner_id={} amount={}sats",
            winner_id, winner_amount
        )),
    )
    .await?;

    tracing::info!(
        "Admin SETTLED bet_id={} winner={} by_admin={}",
        bet_id,
        winner_id,
        admin_id
    );
    Ok(())
}

// ─────────────────────────────────────────────────────────────────────────────
// Cancelación: devuelve fondos (cancela hold invoices)
// ─────────────────────────────────────────────────────────────────────────────

pub async fn cancel_and_refund(state: &AppState, bet_id: &str, cancelled_by: i64) -> BotResult<()> {
    let bet = queries::get_bet(&state.pool, bet_id).await?;

    // Solo el creador (antes de tener oponente) o admin puede cancelar
    let can_cancel = (bet.creator_id == cancelled_by && bet.opponent_id.is_none())
        || state.config.is_admin(cancelled_by);

    if !can_cancel {
        return Err(BotError::Unauthorized {
            user_id: cancelled_by,
            bet_id: bet_id.to_string(),
        });
    }

    let mut lnd = state.lnd.lock().await;

    // Cancela las hold invoices (los fondos vuelven automáticamente a los pagadores)
    if let Some(hash) = &bet.creator_payment_hash {
        let _ = cancel_hold_invoice(&mut lnd, hash).await;
    }
    if let Some(hash) = &bet.opponent_payment_hash {
        let _ = cancel_hold_invoice(&mut lnd, hash).await;
    }
    drop(lnd);

    queries::cancel_bet(&state.pool, bet_id).await?;

    tracing::info!("Apuesta CANCELLED bet_id={} by={}", bet_id, cancelled_by);
    Ok(())
}

// ─────────────────────────────────────────────────────────────────────────────
// Job periódico: limpia holds expirados
// ─────────────────────────────────────────────────────────────────────────────

pub async fn cleanup_expired_bets(state: &AppState) -> BotResult<()> {
    let expired = queries::get_expired_pending_bets(&state.pool).await?;

    for bet in expired {
        tracing::info!("Cancelando apuesta expirada bet_id={}", bet.id);

        // Elimina del canal público si fue publicada
        if let (Some(msg_id), Some(ch_id)) = (bet.channel_message_id, state.config.channel_id) {
            let _ = state
                .bot
                .delete_message(ChatId(ch_id), MessageId(msg_id as i32))
                .await;
        }

        let _ = cancel_and_refund(state, &bet.id, bet.creator_id).await;
    }

    Ok(())
}
