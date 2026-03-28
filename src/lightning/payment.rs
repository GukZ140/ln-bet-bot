/// Módulo de pagos salientes: envío de fondos al ganador
///
/// Estrategia de pago:
/// 1. Si el ganador nos proporciona una invoice BOLT11  → `send_payment`
/// 2. Si el ganador no tiene invoice disponible         → `keysend` (pago espontáneo)
use crate::errors::{BotError, BotResult};
use crate::lightning::client::{lnrpc, routerrpc, LndClient};
use tokio_stream::StreamExt;

#[derive(Debug)]
pub struct PaymentResult {
    pub payment_hash: String,
    pub preimage: String,
    pub fee_sats: i64,
    pub status: PaymentStatus,
}

#[derive(Debug, PartialEq)]
pub enum PaymentStatus {
    Succeeded,
    Failed(String),
    InFlight,
}

// ─────────────────────────────────────────────────────────────────────────────
// Validación de invoice BOLT11 (decode antes de pagar)
// ─────────────────────────────────────────────────────────────────────────────

/// Decodifica y valida una invoice BOLT11 antes de pagar.
///
/// Verifica: formato válido, no expirada, monto coherente con lo esperado.
/// Si expected_sats = 0 acepta cualquier monto (invoice amountless).
pub async fn validate_invoice(
    client: &mut LndClient,
    payment_request: &str,
    expected_sats: i64,
) -> BotResult<i64> {
    let decoded = client
        .lightning
        .decode_pay_req(lnrpc::PayReqString {
            pay_req: payment_request.to_string(),
        })
        .await
        .map_err(|s| BotError::InvalidInvoice {
            reason: format!("LND no pudo decodificar la invoice: {}", s.message()),
        })?
        .into_inner();

    // Verifica que no haya expirado
    let now = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap()
        .as_secs() as i64;
    let expires_at = decoded.timestamp + decoded.expiry;
    if expires_at < now {
        return Err(BotError::InvoiceAlreadyExpired {
            secs: now - expires_at,
        });
    }

    // Verifica monto si la invoice no es amountless (num_satoshis > 0)
    if decoded.num_satoshis > 0 && expected_sats > 0
        && decoded.num_satoshis != expected_sats
    {
        return Err(BotError::InvoiceAmountMismatch {
            expected: expected_sats,
            got: decoded.num_satoshis,
        });
    }

    tracing::info!(
        "Invoice validada: {} sats dest={} expiry={}s",
        decoded.num_satoshis,
        &decoded.destination[..16],
        decoded.expiry
    );

    Ok(decoded.num_satoshis)
}

// ─────────────────────────────────────────────────────────────────────────────
// Pago mediante invoice BOLT11
// ─────────────────────────────────────────────────────────────────────────────

/// Envía fondos al ganador usando su invoice BOLT11.
///
/// Utiliza SendPaymentV2 con MPP habilitado (multi-path payments)
/// para maximizar la probabilidad de encontrar ruta — especialmente
/// importante para apuestas grandes. El `routing_fee_limit_sats` es
/// independiente de la comisión del bot.
pub async fn send_payment(
    client: &mut LndClient,
    payment_request: &str,
    routing_fee_limit_sats: i64,
    timeout_secs: i32,
) -> BotResult<PaymentResult> {
    let request = routerrpc::SendPaymentRequest {
        payment_request: payment_request.to_string(),
        fee_limit_sat: routing_fee_limit_sats,
        timeout_seconds: timeout_secs,
        // MPP: permite dividir el pago en múltiples partes para mejor routing
        // Ref: BOLT11 + tutorial "Learning Bitcoin from the Command Line" cap. 20
        max_parts: 10,
        no_inflight_updates: false,
        ..Default::default()
    };

    let mut stream = client
        .router
        .send_payment_v2(request)
        .await
        .map_err(|s| BotError::LndGrpc(s))?
        .into_inner();

    while let Some(update) = stream.next().await {
        match update {
            Ok(payment) => {
                // Status: 0=UNKNOWN, 1=IN_FLIGHT, 2=SUCCEEDED, 3=FAILED
                match payment.status {
                    2 => {
                        tracing::info!(
                            "Pago SUCCEEDED hash={}",
                            payment.payment_hash
                        );
                        return Ok(PaymentResult {
                            payment_hash: payment.payment_hash,
                            preimage: payment.payment_preimage,
                            fee_sats: payment.fee_sat,
                            status: PaymentStatus::Succeeded,
                        });
                    }
                    3 => {
                        let reason = format!("{:?}", payment.failure_reason);
                        tracing::error!("Pago FAILED: {}", reason);
                        return Err(BotError::RoutingFailure { details: reason });
                    }
                    _ => {
                        tracing::debug!("Pago in-flight hash={}", payment.payment_hash);
                        continue;
                    }
                }
            }
            Err(status) => {
                return Err(BotError::LndGrpc(status));
            }
        }
    }

    Err(BotError::RoutingFailure {
        details: "Stream terminó sin resultado".to_string(),
    })
}

// ─────────────────────────────────────────────────────────────────────────────
// Keysend (pago espontáneo sin invoice)
// ─────────────────────────────────────────────────────────────────────────────

/// Envía fondos al ganador sin requerir una invoice (keysend / push payment).
///
/// Requiere conocer la pubkey del nodo receptor. Útil cuando el ganador
/// no tiene un nodo Lightning pero sí una wallet con soporte keysend.
pub async fn send_keysend(
    client: &mut LndClient,
    dest_pubkey_hex: &str,
    amount_sats: i64,
    max_fee_sats: i64,
    timeout_secs: i32,
) -> BotResult<PaymentResult> {
    use std::collections::HashMap;

    let dest_bytes = hex::decode(dest_pubkey_hex)
        .map_err(|e| anyhow::anyhow!("Pubkey hex inválido: {}", e))?;

    // Genera preimage aleatorio para el keysend
    let mut preimage = vec![0u8; 32];
    rand::RngCore::fill_bytes(&mut rand::thread_rng(), &mut preimage);

    // TLV type 5482373484 = keysend preimage (convención estándar)
    let mut dest_custom_records: HashMap<u64, Vec<u8>> = HashMap::new();
    dest_custom_records.insert(5482373484, preimage.clone());

    let request = routerrpc::SendPaymentRequest {
        dest: dest_bytes,
        amt: amount_sats,
        dest_custom_records,
        fee_limit_sat: max_fee_sats,
        timeout_seconds: timeout_secs,
        no_inflight_updates: false,
        ..Default::default()
    };

    let mut stream = client
        .router
        .send_payment_v2(request)
        .await
        .map_err(|s| BotError::LndGrpc(s))?
        .into_inner();

    while let Some(update) = stream.next().await {
        match update {
            Ok(payment) => match payment.status {
                2 => {
                    tracing::info!("Keysend SUCCEEDED a {}", dest_pubkey_hex);
                    return Ok(PaymentResult {
                        payment_hash: payment.payment_hash,
                        preimage: hex::encode(&preimage),
                        fee_sats: payment.fee_sat,
                        status: PaymentStatus::Succeeded,
                    });
                }
                3 => {
                    let reason = format!("{:?}", payment.failure_reason);
                    return Err(BotError::RoutingFailure { details: reason });
                }
                _ => continue,
            },
            Err(s) => return Err(BotError::LndGrpc(s)),
        }
    }

    Err(BotError::RoutingFailure {
        details: "Keysend stream terminó sin resultado".to_string(),
    })
}
