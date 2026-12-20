use crate::bot::commands::AdminCommand;
use crate::escrow::{self, AppState};
use teloxide::prelude::*;
use teloxide::types::ParseMode;

pub async fn handle_admin_command(
    bot: Bot,
    msg: Message,
    cmd: AdminCommand,
    state: AppState,
) -> ResponseResult<()> {
    let user_id = match msg.from().map(|u| u.id.0 as i64) {
        Some(id) => id,
        None => return Ok(()),
    };

    // Verificación de admin en todos los comandos
    if !state.config.is_admin(user_id) {
        let _ = bot
            .send_message(msg.chat.id, "⛔ No tienes permisos de administrador.")
            .await;
        return Ok(());
    }

    match cmd {
        AdminCommand::SettleWinner(args) => {
            handle_settle_winner(&bot, &msg, &state, user_id, &args).await;
        }
        AdminCommand::ForceCancel(bet_id) => {
            handle_force_cancel(&bot, &msg, &state, user_id, bet_id.trim()).await;
        }
        AdminCommand::Disputes => {
            handle_list_disputes(&bot, &msg, &state).await;
        }
        AdminCommand::AdminLog => {
            handle_admin_log(&bot, &msg, &state).await;
        }
        AdminCommand::NodeStatus => {
            handle_node_status(&bot, &msg, &state).await;
        }
    }

    Ok(())
}

async fn handle_settle_winner(
    bot: &Bot,
    msg: &Message,
    state: &AppState,
    admin_id: i64,
    args: &str,
) {
    // Formato: <bet_id> <user_id_ganador> <invoice_ganador>
    let parts: Vec<&str> = args.splitn(3, ' ').collect();
    if parts.len() < 3 {
        let _ = bot
            .send_message(
                msg.chat.id,
                "❌ Uso: `/settle_winner <bet_id> <user_id> <invoice_ganador>`",
            )
            .parse_mode(ParseMode::Markdown)
            .await;
        return;
    }

    let bet_id = parts[0];
    let winner_id = match parts[1].parse::<i64>() {
        Ok(id) => id,
        Err(_) => {
            let _ = bot.send_message(msg.chat.id, "❌ user_id inválido").await;
            return;
        }
    };
    let winner_invoice = parts[2];

    // Resuelve ID corto
    let full_id = match sqlx::query_scalar!(
        "SELECT id FROM bets WHERE id LIKE ?1 || '%' LIMIT 1",
        bet_id
    )
    .fetch_optional(&state.pool)
    .await
    .ok()
    .flatten()
    {
        Some(id) => id,
        None => {
            let _ = bot
                .send_message(msg.chat.id, "❌ Apuesta no encontrada.")
                .await;
            return;
        }
    };

    let _ = bot
        .send_message(
            msg.chat.id,
            format!(
                "⏳ Procesando resolución de disputa para `{}`...",
                &full_id[..8]
            ),
        )
        .parse_mode(ParseMode::Markdown)
        .await;

    match escrow::admin_settle(state, &full_id, winner_id, admin_id, winner_invoice).await {
        Ok(()) => {
            let _ = bot
                .send_message(
                    msg.chat.id,
                    format!(
                        "✅ *Disputa resuelta*\n\n\
                        Apuesta: `{}`\n\
                        Ganador: {}\n\
                        Fondos enviados. ✔️",
                        &full_id[..8],
                        winner_id
                    ),
                )
                .parse_mode(ParseMode::Markdown)
                .await;
        }
        Err(e) => {
            tracing::error!("Admin settle falló: {}", e);
            let _ = bot
                .send_message(msg.chat.id, format!("❌ Error al resolver disputa: {}", e))
                .await;
        }
    }
}

async fn handle_force_cancel(
    bot: &Bot,
    msg: &Message,
    state: &AppState,
    admin_id: i64,
    bet_id: &str,
) {
    match escrow::cancel_and_refund(state, bet_id, admin_id).await {
        Ok(()) => {
            crate::db::queries::log_admin_action(
                &state.pool,
                admin_id,
                Some(bet_id),
                "force_cancel",
                None,
            )
            .await
            .ok();
            let _ = bot
                .send_message(
                    msg.chat.id,
                    format!(
                        "✅ Apuesta `{}` cancelada y fondos devueltos.",
                        &bet_id[..8.min(bet_id.len())]
                    ),
                )
                .parse_mode(ParseMode::Markdown)
                .await;
        }
        Err(e) => {
            let _ = bot.send_message(msg.chat.id, format!("❌ {}", e)).await;
        }
    }
}

async fn handle_list_disputes(bot: &Bot, msg: &Message, state: &AppState) {
    match sqlx::query_as!(
        crate::db::models::Bet,
        "SELECT * FROM bets WHERE status = 'UNDER_REVIEW' ORDER BY dispute_filed_at DESC LIMIT 20"
    )
    .fetch_all(&state.pool)
    .await
    {
        Ok(bets) if bets.is_empty() => {
            let _ = bot
                .send_message(msg.chat.id, "✅ No hay disputas activas.")
                .await;
        }
        Ok(bets) => {
            let mut text = "⚠️ *Disputas bajo revisión:*\n\n".to_string();
            for bet in &bets {
                text.push_str(&format!(
                    "• `{}` | {} sats | by: {} | {}\n",
                    &bet.id[..8],
                    bet.amount_sats,
                    bet.dispute_filed_by
                        .map(|id| id.to_string())
                        .unwrap_or_default(),
                    &bet.dispute_filed_at.as_deref().unwrap_or("?")[..10]
                ));
            }
            text.push_str("\n`/settle_winner <id> <user_id> <invoice>`");
            let _ = bot
                .send_message(msg.chat.id, text)
                .parse_mode(ParseMode::Markdown)
                .await;
        }
        Err(e) => {
            let _ = bot.send_message(msg.chat.id, format!("❌ {}", e)).await;
        }
    }
}

async fn handle_admin_log(bot: &Bot, msg: &Message, state: &AppState) {
    match sqlx::query!(
        "SELECT admin_id, action, bet_id, details, created_at FROM admin_actions ORDER BY created_at DESC LIMIT 10"
    )
    .fetch_all(&state.pool)
    .await
    {
        Ok(rows) if rows.is_empty() => {
            let _ = bot
                .send_message(msg.chat.id, "📭 Sin acciones de admin registradas.")
                .await;
        }
        Ok(rows) => {
            let mut text = "📋 *Últimas acciones admin:*\n\n".to_string();
            for row in &rows {
                text.push_str(&format!(
                    "• {} `{}` bet={} {}\n",
                    &row.created_at[..16],
                    row.action,
                    row.bet_id.as_deref().unwrap_or("-"),
                    row.details.as_deref().unwrap_or("")
                ));
            }
            let _ = bot
                .send_message(msg.chat.id, text)
                .parse_mode(ParseMode::Markdown)
                .await;
        }
        Err(e) => {
            let _ = bot.send_message(msg.chat.id, format!("❌ {}", e)).await;
        }
    }
}

async fn handle_node_status(bot: &Bot, msg: &Message, state: &AppState) {
    let mut lnd = state.lnd.lock().await;
    match lnd.health_check().await {
        Ok(info) => {
            let _ = bot
                .send_message(msg.chat.id, format!("⚡ *Nodo LND activo*\n`{}`", info))
                .parse_mode(ParseMode::Markdown)
                .await;
        }
        Err(e) => {
            let _ = bot
                .send_message(msg.chat.id, format!("❌ Nodo LND no disponible: {}", e))
                .await;
        }
    }
}
