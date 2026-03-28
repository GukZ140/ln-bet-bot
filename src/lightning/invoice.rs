/// Módulo de gestión de Hold Invoices para el escrow P2P
///
/// Flujo de una Hold Invoice:
///
///  Bot genera preimage + hash ──► AddHoldInvoice(hash) ──► Invoice BOLT11
///          │
///          ▼
///  Usuario paga la invoice ──► LND acepta el HTLC pero NO lo liquida
///          │                   (estado: ACCEPTED)
///          ▼
///  Bot tiene los fondos "retenidos" en el nodo (escrow)
///          │
///     ┌────┴────┐
///     │  Win    │  Cancel (refund)
///     ▼         ▼
///  SettleInvoice  CancelInvoice
///  (libera al     (devuelve al
///   ganador)       pagador)
use crate::errors::{BotError, BotResult};
use crate::lightning::client::{invoicesrpc, lnrpc, LndClient};
use rand::RngCore;
use sha2::{Digest, Sha256};
use tokio_stream::StreamExt;

// ─────────────────────────────────────────────────────────────────────────────
// Tipos de resultado
// ─────────────────────────────────────────────────────────────────────────────

#[derive(Debug, Clone)]
pub struct HoldInvoiceResult {
    /// Invoice BOLT11 que se envía al usuario para pagar
    pub payment_request: String,
    /// Hash del pago (identificador en LND)
    pub payment_hash: String,
    /// Preimage (secreto). El bot lo guarda para liquidar cuando gane
    pub preimage: String,
}

#[derive(Debug, Clone, PartialEq)]
pub enum InvoiceState {
    Open,
    Accepted, // HTLC retenido — fondos en escrow
    Settled,
    Cancelled,
    Unknown,
}

// ─────────────────────────────────────────────────────────────────────────────
// Generación de Hold Invoice
// ─────────────────────────────────────────────────────────────────────────────

/// Genera un preimage aleatorio y su hash SHA-256
fn generate_preimage_and_hash() -> (Vec<u8>, Vec<u8>) {
    let mut preimage = vec![0u8; 32];
    rand::thread_rng().fill_bytes(&mut preimage);
    let hash = Sha256::digest(&preimage).to_vec();
    (preimage, hash)
}

/// Crea una Hold Invoice en el nodo LND para el escrow
///
/// La hold invoice NO se liquida automáticamente cuando el usuario paga.
/// Los fondos quedan retenidos hasta que el bot llame a `settle_hold_invoice`
/// o `cancel_hold_invoice`.
pub async fn create_hold_invoice(
    client: &mut LndClient,
    amount_sats: i64,
    memo: &str,
    expiry_secs: u64,
) -> BotResult<HoldInvoiceResult> {
    let (preimage_bytes, hash_bytes) = generate_preimage_and_hash();

    let request = invoicesrpc::AddHoldInvoiceRequest {
        memo: memo.to_string(),
        hash: hash_bytes.clone(),
        value: amount_sats,
        expiry: expiry_secs as i64,
        // Permite que la invoice se pague en partes (MPP) — opcional
        // route_hints, cltv_expiry, etc. se pueden configurar aquí
        ..Default::default()
    };

    let response = client
        .invoices
        .add_hold_invoice(request)
        .await
        .map_err(|status| {
            tracing::error!("LND AddHoldInvoice falló: {}", status);
            BotError::LndGrpc(status)
        })?
        .into_inner();

    Ok(HoldInvoiceResult {
        payment_request: response.payment_request,
        payment_hash: hex::encode(&hash_bytes),
        preimage: hex::encode(&preimage_bytes),
    })
}

// ─────────────────────────────────────────────────────────────────────────────
// Monitoreo del estado de la invoice
// ─────────────────────────────────────────────────────────────────────────────

/// Consulta el estado actual de una hold invoice por su payment_hash
pub async fn get_invoice_state(
    client: &mut LndClient,
    payment_hash_hex: &str,
) -> BotResult<InvoiceState> {
    let hash_bytes = hex::decode(payment_hash_hex)
        .map_err(|e| anyhow::anyhow!("payment_hash hex inválido: {}", e))?;

    let request = lnrpc::PaymentHash {
        r_hash: hash_bytes,
        ..Default::default()
    };

    let invoice = client
        .lightning
        .lookup_invoice(request)
        .await
        .map_err(|status| BotError::LndGrpc(status))?
        .into_inner();

    // Estado numérico definido en el proto de LND:
    // 0=OPEN, 1=SETTLED, 2=CANCELLED, 3=ACCEPTED
    Ok(match invoice.state {
        0 => InvoiceState::Open,
        1 => InvoiceState::Settled,
        2 => InvoiceState::Cancelled,
        3 => InvoiceState::Accepted,
        _ => InvoiceState::Unknown,
    })
}

/// Suscripción en streaming al estado de una hold invoice.
///
/// Llama al callback cuando el estado cambia a ACCEPTED (fondos retenidos).
/// Esto permite que el bot reaccione en tiempo real sin polling.
pub async fn wait_for_invoice_accepted(
    client: &mut LndClient,
    payment_hash_hex: &str,
) -> BotResult<InvoiceState> {
    let hash_bytes = hex::decode(payment_hash_hex)
        .map_err(|e| anyhow::anyhow!("payment_hash hex inválido: {}", e))?;

    let request = invoicesrpc::SubscribeSingleInvoiceRequest {
        r_hash: hash_bytes,
    };

    let mut stream = client
        .invoices
        .subscribe_single_invoice(request)
        .await
        .map_err(|s| BotError::LndGrpc(s))?
        .into_inner();

    while let Some(invoice_update) = stream.next().await {
        match invoice_update {
            Ok(inv) => {
                tracing::debug!(
                    "Invoice update hash={} state={}",
                    payment_hash_hex,
                    inv.state
                );
                match inv.state {
                    3 => {
                        // ACCEPTED — fondos retenidos en escrow
                        tracing::info!(
                            "Hold invoice ACCEPTED: hash={}",
                            payment_hash_hex
                        );
                        return Ok(InvoiceState::Accepted);
                    }
                    2 => {
                        // CANCELLED — expiró o fue cancelada
                        tracing::warn!(
                            "Hold invoice CANCELLED: hash={}",
                            payment_hash_hex
                        );
                        return Ok(InvoiceState::Cancelled);
                    }
                    1 => {
                        // SETTLED — ya liquidada
                        return Ok(InvoiceState::Settled);
                    }
                    _ => continue, // OPEN — seguir esperando
                }
            }
            Err(status) => {
                tracing::error!("Error en stream de invoice: {}", status);
                return Err(BotError::LndGrpc(status));
            }
        }
    }

    Ok(InvoiceState::Unknown)
}

// ─────────────────────────────────────────────────────────────────────────────
// Liquidación y cancelación de Hold Invoices
// ─────────────────────────────────────────────────────────────────────────────

/// Liquida una hold invoice revelando el preimage.
///
/// Esto transfiere los fondos retenidos al balance del nodo del bot,
/// desde donde se enviarán al ganador.
pub async fn settle_hold_invoice(
    client: &mut LndClient,
    preimage_hex: &str,
) -> BotResult<()> {
    let preimage_bytes = hex::decode(preimage_hex)
        .map_err(|e| anyhow::anyhow!("preimage hex inválido: {}", e))?;

    client
        .invoices
        .settle_invoice(invoicesrpc::SettleInvoiceMsg {
            preimage: preimage_bytes,
        })
        .await
        .map_err(|status| {
            tracing::error!("LND SettleInvoice falló: {}", status);
            BotError::LndGrpc(status)
        })?;

    tracing::info!("Hold invoice SETTLED para preimage={}", preimage_hex);
    Ok(())
}

/// Cancela una hold invoice (devuelve los fondos al pagador).
///
/// Se usa en caso de cancelación de apuesta o expiración.
pub async fn cancel_hold_invoice(
    client: &mut LndClient,
    payment_hash_hex: &str,
) -> BotResult<()> {
    let hash_bytes = hex::decode(payment_hash_hex)
        .map_err(|e| anyhow::anyhow!("payment_hash hex inválido: {}", e))?;

    client
        .invoices
        .cancel_invoice(invoicesrpc::CancelInvoiceMsg {
            payment_hash: hash_bytes,
        })
        .await
        .map_err(|status| {
            tracing::error!("LND CancelInvoice falló: {}", status);
            BotError::LndGrpc(status)
        })?;

    tracing::info!("Hold invoice CANCELLED hash={}", payment_hash_hex);
    Ok(())
}
