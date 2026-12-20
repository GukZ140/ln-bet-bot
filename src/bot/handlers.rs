use crate::bot::commands::Command;
use crate::escrow::{self, AppState};
use teloxide::prelude::*;
use teloxide::types::{ChatId, InlineKeyboardButton, InlineKeyboardMarkup, MessageId, ParseMode};

// ─────────────────────────────────────────────────────────────────────────────
// Dispatcher principal
// ─────────────────────────────────────────────────────────────────────────────

pub async fn handle_command(
    bot: Bot,
    msg: Message,
    cmd: Command,
    state: AppState,
) -> ResponseResult<()> {
    let user = match msg.from() {
        Some(u) => u,
        None => return Ok(()),
    };
    let user_id = user.id.0 as i64;
    let username = user.username.clone();

    // Upsert de estadísticas del usuario
    let _ = crate::db::queries::upsert_user_stats(&state.pool, user_id, username.as_deref()).await;

    match cmd {
        Command::Start(args) => {
            // Deep link desde canal: /start accept_BETID
            if let Some(bet_id) = args.strip_prefix("accept_") {
                handle_accept(&bot, &msg, &state, user_id, bet_id).await;
            } else {
                let _ = bot
                    .send_message(
                        msg.chat.id,
                        "⚡ *Bienvenido al Bot de Apuestas P2P Lightning*\n\nUsa /help para ver los comandos disponibles.",
                    )
                    .parse_mode(ParseMode::Markdown)
                    .await;
            }
        }

        Command::Help => {
            bot.send_message(
                msg.chat.id,
                "⚡ *Bot de Apuestas P2P con Lightning Network*\n\n\
                `/bet <sats> <descripción>` — Crear apuesta\n\
                `/open` — Ver apuestas disponibles\n\
                `/accept <id>` — Aceptar apuesta\n\
                `/status <id>` — Estado de apuesta\n\
                `/my` — Mis apuestas activas\n\
                `/winner <id> <user_id>` — Declarar ganador\n\
                `/release <id> <invoice>` — Liberar fondos (perdedor)\n\
                `/dispute <id>` — Abrir disputa\n\
                `/cancel <id>` — Cancelar apuesta\n\
                `/stats` — Mis estadísticas",
            )
            .parse_mode(ParseMode::Markdown)
            .await?;
        }

        Command::Bet(args) => {
            handle_bet(&bot, &msg, &state, user_id, &args).await;
        }

        Command::Open => {
            handle_open(&bot, &msg, &state).await;
        }

        Command::Accept(bet_id) => {
            handle_accept(&bot, &msg, &state, user_id, bet_id.trim()).await;
        }

        Command::Status(bet_id) => {
            handle_status(&bot, &msg, &state, bet_id.trim()).await;
        }

        Command::My => {
            handle_my_bets(&bot, &msg, &state, user_id).await;
        }

        Command::Winner(args) => {
            handle_declare_winner(&bot, &msg, &state, user_id, &args).await;
        }

        Command::Release(args) => {
            handle_release(&bot, &msg, &state, user_id, &args).await;
        }

        Command::Dispute(bet_id) => {
            handle_dispute(&bot, &msg, &state, user_id, bet_id.trim()).await;
        }

        Command::Cancel(bet_id) => {
            handle_cancel(&bot, &msg, &state, user_id, bet_id.trim()).await;
        }

        Command::Stats => {
            handle_stats(&bot, &msg, &state, user_id).await;
        }
    }

    Ok(())
}

// ─────────────────────────────────────────────────────────────────────────────
// Handlers individuales
// ─────────────────────────────────────────────────────────────────────────────

async fn handle_bet(bot: &Bot, msg: &Message, state: &AppState, user_id: i64, args: &str) {
    let parts: Vec<&str> = args.splitn(2, ' ').collect();
    if parts.len() < 2 {
        let _ = bot
            .send_message(msg.chat.id, "❌ Uso: `/bet <sats> <descripción>`")
            .parse_mode(ParseMode::Markdown)
            .await;
        return;
    }

    let amount_sats = match parts[0].parse::<i64>() {
        Ok(a) => a,
        Err(_) => {
            let _ = bot
                .send_message(
                    msg.chat.id,
                    "❌ El monto debe ser un número entero de satoshis",
                )
                .await;
            return;
        }
    };

    let description = parts[1];

    match escrow::initiate_bet(state, user_id, amount_sats, description).await {
        Ok(result) => {
            let text = format!(
                "⚡ *Apuesta creada*\n\n\
                🆔 ID: `{}`\n\
                💰 Monto: {} sats\n\
                📝 Condición: {}\n\n\
                Paga esta invoice para depositar en escrow:\n\
                `{}`\n\n\
                _El bot retendrá los fondos hasta que haya un resultado._",
                &result.bet_id[..8],
                result.amount_sats,
                description,
                result.invoice
            );
            let _ = bot
                .send_message(msg.chat.id, text)
                .parse_mode(ParseMode::Markdown)
                .await;

            // Monitorea en background el depósito del creador
            let state_clone = state.clone();
            let bet_id = result.bet_id.clone();
            let hash = result.payment_hash.clone();
            let preimage = result.preimage.clone();
            let bot_clone = bot.clone();
            let chat_id = msg.chat.id;

            tokio::spawn(async move {
                monitor_creator_deposit(bot_clone, chat_id, state_clone, bet_id, hash, preimage)
                    .await;
            });
        }
        Err(e) => {
            tracing::error!("Error creando apuesta: {}", e);
            let _ = bot
                .send_message(msg.chat.id, format!("❌ Error: {}", e))
                .await;
        }
    }
}

/// Tarea en background: espera a que el creador pague la hold invoice
async fn monitor_creator_deposit(
    bot: Bot,
    chat_id: ChatId,
    state: AppState,
    bet_id: String,
    payment_hash: String,
    preimage: String,
) {
    use crate::lightning::invoice::{wait_for_invoice_accepted, InvoiceState};

    let mut lnd = state.lnd.lock().await;
    match wait_for_invoice_accepted(&mut lnd, &payment_hash).await {
        Ok(InvoiceState::Accepted) => {
            drop(lnd);
            let _ = escrow::on_creator_deposited(&state, &bet_id, &preimage).await;
            let _ = bot
                .send_message(
                    chat_id,
                    format!(
                        "✅ *Depósito recibido* para apuesta `{}`\\.\n\
                        La apuesta ya está publicada en el canal público\\.",
                        &bet_id[..8]
                    ),
                )
                .parse_mode(ParseMode::MarkdownV2)
                .await;
            // Publica en el canal público
            post_bet_to_channel(&bot, &state, &bet_id).await;
        }
        Ok(InvoiceState::Cancelled) => {
            drop(lnd);
            let _ = escrow::cancel_and_refund(&state, &bet_id, 0).await;
            let _ = bot
                .send_message(chat_id, "⏰ Invoice expirada. La apuesta fue cancelada.")
                .await;
        }
        Err(e) => {
            tracing::error!("Error monitoreando depósito creador: {}", e);
        }
        _ => {}
    }
}

async fn handle_open(bot: &Bot, msg: &Message, state: &AppState) {
    match crate::db::queries::get_open_bets(&state.pool).await {
        Ok(bets) if bets.is_empty() => {
            let _ = bot
                .send_message(msg.chat.id, "📭 No hay apuestas abiertas en este momento.")
                .await;
        }
        Ok(bets) => {
            let mut text = "⚡ *Apuestas abiertas:*\n\n".to_string();
            for bet in bets.iter().take(10) {
                text.push_str(&format!(
                    "🎯 ID: `{}` | {} sats | _{}_\n",
                    &bet.id[..8],
                    bet.amount_sats,
                    truncate(&bet.description, 40)
                ));
            }
            text.push_str("\nUsa `/accept <id>` para unirte a una apuesta.");
            let _ = bot
                .send_message(msg.chat.id, text)
                .parse_mode(ParseMode::Markdown)
                .await;
        }
        Err(e) => {
            let _ = bot
                .send_message(msg.chat.id, format!("❌ Error: {}", e))
                .await;
        }
    }
}

async fn handle_accept(bot: &Bot, msg: &Message, state: &AppState, user_id: i64, bet_id: &str) {
    // Resuelve el ID corto a ID completo si se proporcionó prefijo
    let full_id = match resolve_bet_id(&state.pool, bet_id).await {
        Some(id) => id,
        None => {
            let _ = bot
                .send_message(msg.chat.id, "❌ Apuesta no encontrada.")
                .await;
            return;
        }
    };

    // Obtiene el channel_message_id antes de aceptar (para borrarlo del canal)
    let channel_msg_id = crate::db::queries::get_bet(&state.pool, &full_id)
        .await
        .ok()
        .and_then(|b| b.channel_message_id);

    match escrow::accept_bet(state, &full_id, user_id).await {
        Ok(result) => {
            // Borra la apuesta del canal público
            if let (Some(msg_id), Some(ch_id)) = (channel_msg_id, state.config.channel_id) {
                let _ = bot
                    .delete_message(ChatId(ch_id), MessageId(msg_id as i32))
                    .await;
            }

            let text = format!(
                "⚡ *Apuesta aceptada*\n\n\
                Paga esta invoice para depositar en escrow:\n\
                `{}`\n\n\
                _Una vez confirmado tu depósito, la apuesta comenzará oficialmente._",
                result.invoice
            );
            let _ = bot
                .send_message(msg.chat.id, text)
                .parse_mode(ParseMode::Markdown)
                .await;

            // Monitorea el depósito del oponente en background
            let state_clone = state.clone();
            let bet_id_clone = full_id.clone();
            let hash = result.payment_hash.clone();
            let preimage = result.preimage.clone();
            let bot_clone = bot.clone();
            let chat_id = msg.chat.id;

            tokio::spawn(async move {
                monitor_opponent_deposit(
                    bot_clone,
                    chat_id,
                    state_clone,
                    bet_id_clone,
                    hash,
                    preimage,
                    user_id,
                )
                .await;
            });
        }
        Err(e) => {
            let _ = bot.send_message(msg.chat.id, format!("❌ {}", e)).await;
        }
    }
}

async fn monitor_opponent_deposit(
    bot: Bot,
    chat_id: ChatId,
    state: AppState,
    bet_id: String,
    payment_hash: String,
    preimage: String,
    opponent_id: i64,
) {
    use crate::lightning::invoice::{wait_for_invoice_accepted, InvoiceState};

    let mut lnd = state.lnd.lock().await;
    match wait_for_invoice_accepted(&mut lnd, &payment_hash).await {
        Ok(InvoiceState::Accepted) => {
            drop(lnd);
            let _ = escrow::on_opponent_deposited(&state, &bet_id, &preimage).await;

            // Obtiene el bet para notificar al creador
            let bet = crate::db::queries::get_bet(&state.pool, &bet_id).await.ok();
            let creator_id = bet.as_ref().map(|b| b.creator_id);
            let description = bet
                .as_ref()
                .map(|b| b.description.clone())
                .unwrap_or_default();

            // Botones inline para declarar ganador
            let keyboard = winner_buttons(&bet_id);

            // Notifica al oponente
            let _ = bot
                .send_message(
                    chat_id,
                    format!(
                        "🎮 *¡Apuesta `{}` ACTIVA\\!*\n📝 {}\n\n\
                        Ambos depósitos confirmados en escrow\\.\n\
                        Cuando acabe, pulsa el botón o usa `/winner {} <user_id>`",
                        &bet_id[..8],
                        escape_md(&description),
                        &bet_id[..8]
                    ),
                )
                .parse_mode(ParseMode::MarkdownV2)
                .reply_markup(keyboard.clone())
                .await;

            // Notifica al creador
            if let Some(cid) = creator_id {
                let _ = bot
                    .send_message(
                        ChatId(cid),
                        format!(
                            "🎮 *¡Tu apuesta `{}` está ACTIVA\\!*\n📝 {}\n\n\
                            El oponente depositó su escrow\\.\n\
                            Cuando acabe, pulsa el botón para declarar el resultado\\.",
                            &bet_id[..8],
                            escape_md(&description),
                        ),
                    )
                    .parse_mode(ParseMode::MarkdownV2)
                    .reply_markup(keyboard)
                    .await;
            }
        }
        Ok(InvoiceState::Cancelled) => {
            drop(lnd);
            let _ = escrow::cancel_and_refund(&state, &bet_id, opponent_id).await;
            let _ = bot
                .send_message(
                    chat_id,
                    "⏰ Invoice expirada. Apuesta cancelada, depósitos devueltos.",
                )
                .await;
        }
        Err(e) => tracing::error!("Error monitoreando oponente: {}", e),
        _ => {}
    }
}

async fn handle_status(bot: &Bot, msg: &Message, state: &AppState, bet_id: &str) {
    let full_id = match resolve_bet_id(&state.pool, bet_id).await {
        Some(id) => id,
        None => {
            let _ = bot
                .send_message(msg.chat.id, "❌ Apuesta no encontrada.")
                .await;
            return;
        }
    };

    match crate::db::queries::get_bet(&state.pool, &full_id).await {
        Ok(bet) => {
            let winner_info = bet
                .winner_id
                .map(|w| format!("🏆 Ganador declarado: {}\n", w))
                .unwrap_or_default();
            let dispute_info = bet
                .dispute_filed_at
                .as_deref()
                .map(|d| format!("⚠️ Disputa abierta: {}\n", d))
                .unwrap_or_default();

            let text = format!(
                "📊 *Apuesta `{}`*\n\n\
                💰 Monto: {} sats cada uno ({} en escrow)\n\
                📝 {}\n\
                🔄 Estado: `{}`\n\
                👤 Creador: {}\n\
                👤 Oponente: {}\n\
                {}{}\
                📅 Creada: {}",
                &bet.id[..8],
                bet.amount_sats,
                bet.escrow_total(),
                bet.description,
                bet.status,
                bet.creator_id,
                bet.opponent_id
                    .map(|id| id.to_string())
                    .unwrap_or_else(|| "Esperando...".to_string()),
                winner_info,
                dispute_info,
                &bet.created_at[..10]
            );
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

async fn handle_my_bets(bot: &Bot, msg: &Message, state: &AppState, user_id: i64) {
    match crate::db::queries::get_active_bets_for_user(&state.pool, user_id).await {
        Ok(bets) if bets.is_empty() => {
            let _ = bot
                .send_message(msg.chat.id, "📭 No tienes apuestas activas.")
                .await;
        }
        Ok(bets) => {
            let mut text = "📋 *Tus apuestas activas:*\n\n".to_string();
            for bet in &bets {
                text.push_str(&format!(
                    "• `{}` | {} sats | `{}`\n",
                    &bet.id[..8],
                    bet.amount_sats,
                    bet.status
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

async fn handle_declare_winner(
    bot: &Bot,
    msg: &Message,
    state: &AppState,
    user_id: i64,
    args: &str,
) {
    let parts: Vec<&str> = args.split_whitespace().collect();
    if parts.len() < 2 {
        let _ = bot
            .send_message(msg.chat.id, "❌ Uso: `/winner <bet_id> <user_id_ganador>`")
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

    let full_id = match resolve_bet_id(&state.pool, bet_id).await {
        Some(id) => id,
        None => {
            let _ = bot
                .send_message(msg.chat.id, "❌ Apuesta no encontrada.")
                .await;
            return;
        }
    };

    match escrow::declare_winner(state, &full_id, winner_id, user_id).await {
        Ok(()) => {
            let bet = crate::db::queries::get_bet(&state.pool, &full_id)
                .await
                .ok();
            let grace_h = state.config.dispute_grace_period_secs / 3600;

            // Determina quién es el perdedor
            let loser_id = bet.as_ref().and_then(|b| {
                if b.creator_id == winner_id {
                    b.opponent_id
                } else {
                    Some(b.creator_id)
                }
            });

            // Confirma al declarante
            let _ = bot
                .send_message(
                    msg.chat.id,
                    format!(
                        "🏆 *Ganador declarado*: {}\n\n\
                        El perdedor tiene {} horas para liberar los fondos\\.",
                        winner_id, grace_h
                    ),
                )
                .parse_mode(ParseMode::MarkdownV2)
                .await;

            // Notifica al perdedor con instrucciones claras
            if let Some(lid) = loser_id {
                let _ = bot
                    .send_message(
                        ChatId(lid),
                        format!(
                            "📢 *Resultado declarado en apuesta `{}`*\n\n\
                            🏆 Ganador: {}\n\n\
                            Tienes *{} horas* para liberar los fondos al ganador\\.\n\n\
                            *1\\.* Genera una invoice Lightning en tu wallet por {} sats\n\
                            *2\\.* Envía al bot:\n\
                            `/release {} <tu_invoice>`\n\n\
                            Si no estás de acuerdo, espera el período de gracia y usa:\n\
                            `/dispute {}`",
                            &full_id[..8],
                            winner_id,
                            grace_h,
                            bet.as_ref().map(|b| b.escrow_total()).unwrap_or(0),
                            &full_id[..8],
                            &full_id[..8]
                        ),
                    )
                    .parse_mode(ParseMode::MarkdownV2)
                    .await;
            }
        }
        Err(e) => {
            let _ = bot.send_message(msg.chat.id, format!("❌ {}", e)).await;
        }
    }
}

async fn handle_release(bot: &Bot, msg: &Message, state: &AppState, user_id: i64, args: &str) {
    let parts: Vec<&str> = args.splitn(2, ' ').collect();
    if parts.len() < 2 {
        let _ = bot
            .send_message(
                msg.chat.id,
                "❌ Uso: `/release <bet_id> <invoice_del_ganador>`",
            )
            .parse_mode(ParseMode::Markdown)
            .await;
        return;
    }

    let bet_id = parts[0];
    let winner_invoice = parts[1].trim();

    let full_id = match resolve_bet_id(&state.pool, bet_id).await {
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
            "⏳ Validando invoice y procesando pago Lightning...\n_Esto puede tardar hasta 2 minutos en mainnet._"
        )
        .parse_mode(ParseMode::Markdown)
        .await;

    match escrow::release_funds(state, &full_id, user_id, winner_invoice).await {
        Ok(()) => {
            let bet = crate::db::queries::get_bet(&state.pool, &full_id)
                .await
                .ok();
            let winner_id = bet.as_ref().and_then(|b| b.winner_id).unwrap_or(0);
            let loser_id = bet.as_ref().and_then(|b| {
                if b.creator_id == winner_id {
                    b.opponent_id
                } else {
                    Some(b.creator_id)
                }
            });

            let _ = bot
                .send_message(
                    msg.chat.id,
                    format!(
                        "✅ *¡Fondos enviados al ganador {}\\!*\n\
                        La apuesta `{}` ha sido liquidada\\.",
                        winner_id,
                        &full_id[..8]
                    ),
                )
                .parse_mode(ParseMode::MarkdownV2)
                .await;

            // Pide rating a ambos participantes
            send_rating_request(bot, ChatId(winner_id), &full_id, user_id).await;
            if let Some(lid) = loser_id {
                send_rating_request(bot, ChatId(lid), &full_id, winner_id).await;
            }
        }
        Err(e) => {
            let _ = bot.send_message(msg.chat.id, format!("❌ {}", e)).await;
        }
    }
}

async fn handle_dispute(bot: &Bot, msg: &Message, state: &AppState, user_id: i64, bet_id: &str) {
    let full_id = match resolve_bet_id(&state.pool, bet_id).await {
        Some(id) => id,
        None => {
            let _ = bot
                .send_message(msg.chat.id, "❌ Apuesta no encontrada.")
                .await;
            return;
        }
    };

    match escrow::open_dispute(state, &full_id, user_id).await {
        Ok(()) => {
            let _ = bot
                .send_message(
                    msg.chat.id,
                    format!(
                        "⚠️ *Disputa abierta* para apuesta `{}`\n\n\
                        Un administrador revisará las pruebas y resolverá el caso\\.\n\
                        Por favor proporciona evidencia en este chat\\.",
                        &full_id[..8]
                    ),
                )
                .parse_mode(ParseMode::MarkdownV2)
                .await;
        }
        Err(e) => {
            let _ = bot.send_message(msg.chat.id, format!("❌ {}", e)).await;
        }
    }
}

async fn handle_cancel(bot: &Bot, msg: &Message, state: &AppState, user_id: i64, bet_id: &str) {
    let full_id = match resolve_bet_id(&state.pool, bet_id).await {
        Some(id) => id,
        None => {
            let _ = bot
                .send_message(msg.chat.id, "❌ Apuesta no encontrada.")
                .await;
            return;
        }
    };

    // Obtiene channel_message_id antes de cancelar
    let channel_msg_id = crate::db::queries::get_bet(&state.pool, &full_id)
        .await
        .ok()
        .and_then(|b| b.channel_message_id);

    match escrow::cancel_and_refund(state, &full_id, user_id).await {
        Ok(()) => {
            // Borra del canal si fue publicada
            if let (Some(msg_id), Some(ch_id)) = (channel_msg_id, state.config.channel_id) {
                let _ = bot
                    .delete_message(ChatId(ch_id), MessageId(msg_id as i32))
                    .await;
            }
            let _ = bot
                .send_message(
                    msg.chat.id,
                    "✅ Apuesta cancelada. Los fondos serán devueltos automáticamente.",
                )
                .await;
        }
        Err(e) => {
            let _ = bot.send_message(msg.chat.id, format!("❌ {}", e)).await;
        }
    }
}

async fn handle_stats(bot: &Bot, msg: &Message, state: &AppState, user_id: i64) {
    match crate::db::queries::get_user_stats(&state.pool, user_id).await {
        Ok(Some(stats)) => {
            let winrate = if stats.wins + stats.losses > 0 {
                (stats.wins as f64 / (stats.wins + stats.losses) as f64 * 100.0) as u64
            } else {
                0
            };
            let _ = bot
                .send_message(
                    msg.chat.id,
                    format!(
                        "📊 *Tus estadísticas*\n\n\
                        🏆 Victorias: {}\n\
                        💀 Derrotas: {}\n\
                        📈 Win rate: {}%\n\
                        ⚠️ Disputas: {}\n\
                        💰 Volumen total: {} sats",
                        stats.wins,
                        stats.losses,
                        winrate,
                        stats.disputes_filed,
                        stats.total_volume_sats
                    ),
                )
                .parse_mode(ParseMode::Markdown)
                .await;
        }
        Ok(None) => {
            let _ = bot
                .send_message(
                    msg.chat.id,
                    "📭 Sin estadísticas aún. ¡Crea tu primera apuesta!",
                )
                .await;
        }
        Err(e) => {
            let _ = bot.send_message(msg.chat.id, format!("❌ {}", e)).await;
        }
    }
}

// ─────────────────────────────────────────────────────────────────────────────
// Utilidades
// ─────────────────────────────────────────────────────────────────────────────

/// Resuelve prefijo de 8 chars al UUID completo
async fn resolve_bet_id(pool: &sqlx::SqlitePool, prefix: &str) -> Option<String> {
    if prefix.len() == 36 {
        return Some(prefix.to_string());
    }
    sqlx::query_scalar!(
        "SELECT id FROM bets WHERE id LIKE ?1 || '%' LIMIT 1",
        prefix
    )
    .fetch_optional(pool)
    .await
    .ok()
    .flatten()
}

fn truncate(s: &str, max: usize) -> &str {
    if s.len() <= max {
        s
    } else {
        &s[..max]
    }
}

// ─────────────────────────────────────────────────────────────────────────────
// Canal público de apuestas
// ─────────────────────────────────────────────────────────────────────────────

/// Publica una apuesta en el canal público con botón de deep link para aceptarla
pub async fn post_bet_to_channel(bot: &Bot, state: &AppState, bet_id: &str) {
    let channel_id = match state.config.channel_id {
        Some(id) => id,
        None => return, // Canal no configurado
    };

    let bet = match crate::db::queries::get_bet(&state.pool, bet_id).await {
        Ok(b) => b,
        Err(e) => {
            tracing::error!("post_bet_to_channel: no se pudo obtener apuesta: {}", e);
            return;
        }
    };

    // Obtiene reputación del creador
    let creator_rep = crate::db::queries::get_user_stats(&state.pool, bet.creator_id)
        .await
        .ok()
        .flatten();

    let rep_str = match creator_rep {
        Some(s) if s.wins + s.losses > 0 => format!(" • 🏆 {}V / {}D", s.wins, s.losses),
        _ => String::new(),
    };

    let creator_label = format!("{}{}", bet.creator_id, rep_str);

    let text = format!(
        "⚡️🎰⚡️\n*Nueva apuesta disponible*\n\n\
        💰 {} sats en juego \\({} en escrow\\)\n\
        📝 {}\n\
        👤 Creador: {}\n\
        🆔 `{}`",
        bet.amount_sats,
        bet.escrow_total(),
        escape_md(&bet.description),
        escape_md(&creator_label),
        &bet.id[..8],
    );

    let deep_link = format!(
        "https://t.me/{}?start=accept_{}",
        state.config.bot_username,
        &bet.id[..8]
    );

    let keyboard = InlineKeyboardMarkup::new(vec![vec![InlineKeyboardButton::url(
        "🎯 Aceptar esta apuesta",
        deep_link.parse().unwrap(),
    )]]);

    match bot
        .send_message(ChatId(channel_id), text)
        .parse_mode(ParseMode::MarkdownV2)
        .reply_markup(keyboard)
        .await
    {
        Ok(sent_msg) => {
            // Guarda el message_id para poder borrarlo después
            let msg_id = sent_msg.id.0 as i64;
            let _ = crate::db::queries::set_channel_message_id(&state.pool, bet_id, msg_id).await;
            tracing::info!(
                "Apuesta {} publicada en canal (msg_id={})",
                &bet_id[..8],
                msg_id
            );
        }
        Err(e) => {
            tracing::error!("Error publicando en canal: {}", e);
        }
    }
}

// ─────────────────────────────────────────────────────────────────────────────
// Handler de callbacks (botones inline)
// ─────────────────────────────────────────────────────────────────────────────

pub async fn handle_callback_query(
    bot: Bot,
    q: teloxide::types::CallbackQuery,
    state: AppState,
) -> ResponseResult<()> {
    let data = match &q.data {
        Some(d) => d.clone(),
        None => return Ok(()),
    };

    let user_id = q.from.id.0 as i64;
    let chat_id = match q.message.as_ref().map(|m| m.chat.id) {
        Some(id) => id,
        None => return Ok(()),
    };

    // Elimina el spinner de carga
    let _ = bot.answer_callback_query(&q.id).await;

    let parts: Vec<&str> = data.splitn(3, ':').collect();
    match parts.as_slice() {
        ["winner", bet_id_prefix, claimant] => {
            handle_winner_callback(&bot, chat_id, &state, user_id, bet_id_prefix, claimant).await;
        }
        ["rate", bet_id_prefix, score_str] => {
            handle_rate_callback(&bot, chat_id, &state, user_id, bet_id_prefix, score_str).await;
        }
        _ => {}
    }

    Ok(())
}

async fn handle_winner_callback(
    bot: &Bot,
    chat_id: ChatId,
    state: &AppState,
    user_id: i64,
    bet_id_prefix: &str,
    claimant: &str,
) {
    let full_id = match resolve_bet_id(&state.pool, bet_id_prefix).await {
        Some(id) => id,
        None => return,
    };

    let bet = match crate::db::queries::get_bet(&state.pool, &full_id).await {
        Ok(b) => b,
        Err(_) => return,
    };

    let winner_id = match claimant {
        "self" => user_id,
        "other" => {
            if bet.creator_id == user_id {
                match bet.opponent_id {
                    Some(id) => id,
                    None => return,
                }
            } else {
                bet.creator_id
            }
        }
        _ => return,
    };

    let loser_id = if winner_id == bet.creator_id {
        bet.opponent_id
    } else {
        Some(bet.creator_id)
    };

    match escrow::declare_winner(state, &full_id, winner_id, user_id).await {
        Ok(()) => {
            let grace_h = state.config.dispute_grace_period_secs / 3600;

            let _ = bot
                .send_message(
                    chat_id,
                    format!(
                        "🏆 Declaraste que ganó {} en apuesta `{}`\\.",
                        winner_id,
                        &full_id[..8]
                    ),
                )
                .parse_mode(ParseMode::MarkdownV2)
                .await;

            // Avisa al perdedor
            if let Some(lid) = loser_id {
                let _ = bot
                    .send_message(
                        ChatId(lid),
                        format!(
                            "📢 *Resultado declarado en apuesta `{}`*\n\n\
                            🏆 Ganador: {}\n\n\
                            Tienes *{} horas* para liberar los fondos\\.\n\n\
                            *1\\.* Genera una invoice Lightning en tu wallet por {} sats\n\
                            *2\\.* Envía:\n`/release {} <tu_invoice>`\n\n\
                            ¿No estás de acuerdo? Espera y usa `/dispute {}`",
                            &full_id[..8],
                            winner_id,
                            grace_h,
                            bet.escrow_total(),
                            &full_id[..8],
                            &full_id[..8]
                        ),
                    )
                    .parse_mode(ParseMode::MarkdownV2)
                    .await;
            }
        }
        Err(e) => {
            let _ = bot.send_message(chat_id, format!("❌ {}", e)).await;
        }
    }
}

async fn handle_rate_callback(
    bot: &Bot,
    chat_id: ChatId,
    state: &AppState,
    _user_id: i64,
    _bet_id_prefix: &str,
    score_str: &str,
) {
    let _score: f64 = match score_str.parse() {
        Ok(s) if (1.0..=5.0).contains(&s) => s,
        _ => return,
    };

    // El target_user_id está en el score_str como "SCORE_TARGETID"
    let parts: Vec<&str> = score_str.splitn(2, '_').collect();
    if parts.len() != 2 {
        return;
    }
    let score: f64 = match parts[0].parse() {
        Ok(s) => s,
        Err(_) => return,
    };
    let target_id: i64 = match parts[1].parse() {
        Ok(id) => id,
        Err(_) => return,
    };

    match crate::db::queries::add_rating(&state.pool, target_id, score).await {
        Ok(()) => {
            let stars = "⭐".repeat(score as usize);
            let _ = bot
                .send_message(chat_id, format!("✅ Valoración enviada: {}", stars))
                .await;
        }
        Err(e) => tracing::error!("Error guardando rating: {}", e),
    }
}

/// Envía solicitud de rating con botones 1-5 estrellas
async fn send_rating_request(bot: &Bot, chat_id: ChatId, bet_id: &str, target_user_id: i64) {
    let bid = &bet_id[..8];
    let keyboard = InlineKeyboardMarkup::new(vec![vec![
        InlineKeyboardButton::callback("⭐", format!("rate:{}:1_{}", bid, target_user_id)),
        InlineKeyboardButton::callback("⭐⭐", format!("rate:{}:2_{}", bid, target_user_id)),
        InlineKeyboardButton::callback("⭐⭐⭐", format!("rate:{}:3_{}", bid, target_user_id)),
        InlineKeyboardButton::callback("⭐⭐⭐⭐", format!("rate:{}:4_{}", bid, target_user_id)),
        InlineKeyboardButton::callback("⭐⭐⭐⭐⭐", format!("rate:{}:5_{}", bid, target_user_id)),
    ]]);

    let _ = bot
        .send_message(
            chat_id,
            format!("¿Cómo valorarías a tu oponente en la apuesta `{}`?", bid),
        )
        .parse_mode(ParseMode::Markdown)
        .reply_markup(keyboard)
        .await;
}

/// Genera el teclado inline para declarar ganador
fn winner_buttons(bet_id: &str) -> InlineKeyboardMarkup {
    let bid = &bet_id[..8];
    InlineKeyboardMarkup::new(vec![vec![
        InlineKeyboardButton::callback("🏆 Yo gané", format!("winner:{}:self", bid)),
        InlineKeyboardButton::callback("🏆 Ganó mi oponente", format!("winner:{}:other", bid)),
    ]])
}

/// Escapa caracteres especiales para MarkdownV2 de Telegram
fn escape_md(text: &str) -> String {
    text.chars()
        .flat_map(|c| {
            if "_*[]()~`>#+-=|{}.!\\".contains(c) {
                vec!['\\', c]
            } else {
                vec![c]
            }
        })
        .collect()
}
