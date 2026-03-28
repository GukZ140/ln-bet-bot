use thiserror::Error;

#[derive(Debug, Error)]
pub enum BotError {
    // ── Lightning ──────────────────────────────────────────────────────────
    #[error("Error de conexión con el nodo LND: {0}")]
    LndConnection(#[from] tonic::transport::Error),

    #[error("Error gRPC de LND: {0}")]
    LndGrpc(#[from] tonic::Status),

    #[error("Hold invoice expirada para la apuesta {bet_id}")]
    InvoiceExpired { bet_id: String },

    #[error("Fallo de ruta en la red Lightning: {details}")]
    RoutingFailure { details: String },

    #[error("Pago ya en vuelo o duplicado: {payment_hash}")]
    DuplicatePayment { payment_hash: String },

    #[error("Preimage inválido para payment_hash {payment_hash}")]
    InvalidPreimage { payment_hash: String },

    // ── Base de datos ──────────────────────────────────────────────────────
    #[error("Error de base de datos: {0}")]
    Database(#[from] sqlx::Error),

    #[error("Error de migración: {0}")]
    Migration(#[from] sqlx::migrate::MigrateError),

    #[error("Apuesta no encontrada: {bet_id}")]
    BetNotFound { bet_id: String },

    // ── Lógica de negocio ──────────────────────────────────────────────────
    #[error("Transición de estado inválida: {from} -> {to} para apuesta {bet_id}")]
    InvalidStateTransition {
        bet_id: String,
        from: String,
        to: String,
    },

    #[error("El usuario {user_id} no tiene permisos para esta acción en apuesta {bet_id}")]
    Unauthorized { user_id: i64, bet_id: String },

    #[error("El usuario {user_id} no es administrador")]
    NotAdmin { user_id: i64 },

    #[error("La apuesta {bet_id} ya tiene oponente")]
    BetAlreadyTaken { bet_id: String },

    #[error("No puedes apostar contra ti mismo")]
    SelfBet,

    #[error("Monto inválido: mínimo {min} sats, recibido {amount}")]
    InvalidAmount { amount: i64, min: i64 },

    #[error("Disputa aún no disponible; el período de gracia termina en {remaining_secs}s")]
    DisputeNotYetAvailable { remaining_secs: i64 },

    #[error("Invoice BOLT11 inválida: {reason}")]
    InvalidInvoice { reason: String },

    #[error("Invoice expirada (expiró hace {secs}s)")]
    InvoiceAlreadyExpired { secs: i64 },

    #[error("Invoice por monto incorrecto: esperado {expected} sats, tiene {got} sats")]
    InvoiceAmountMismatch { expected: i64, got: i64 },

    // ── Telegram ───────────────────────────────────────────────────────────
    #[error("Error de Telegram: {0}")]
    Telegram(#[from] teloxide::RequestError),

    // ── Genérico ───────────────────────────────────────────────────────────
    #[error("Error interno: {0}")]
    Internal(#[from] anyhow::Error),
}

pub type BotResult<T> = Result<T, BotError>;
