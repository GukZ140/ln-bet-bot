use serde::{Deserialize, Serialize};
use sqlx::FromRow;

// ─────────────────────────────────────────────────────────────────────────────
// Estados de la apuesta (máquina de estados)
// ─────────────────────────────────────────────────────────────────────────────
//
//  PENDING_CREATOR ──► PENDING_OPPONENT ──► PENDING_OPP_DEPOSIT ──► ACTIVE
//                                                                        │
//                                                              /declare_winner
//                                                                        │
//                                                              PENDING_RELEASE
//                                                                   /  \
//                                                          /release   /dispute (tras gracia)
//                                                              │          │
//                                                          SETTLED   UNDER_REVIEW
//                                                                        │
//                                                               /settle_winner (admin)
//                                                                        │
//                                                                    SETTLED
//
// CANCELLED puede alcanzarse desde cualquier estado antes de SETTLED

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, sqlx::Type)]
#[sqlx(type_name = "TEXT")]
pub enum BetStatus {
    PendingCreator,
    PendingOpponent,
    PendingOppDeposit,
    Active,
    PendingRelease,
    UnderReview,
    Settled,
    Cancelled,
}

impl BetStatus {
    pub fn as_str(&self) -> &'static str {
        match self {
            Self::PendingCreator => "PENDING_CREATOR",
            Self::PendingOpponent => "PENDING_OPPONENT",
            Self::PendingOppDeposit => "PENDING_OPP_DEPOSIT",
            Self::Active => "ACTIVE",
            Self::PendingRelease => "PENDING_RELEASE",
            Self::UnderReview => "UNDER_REVIEW",
            Self::Settled => "SETTLED",
            Self::Cancelled => "CANCELLED",
        }
    }

    pub fn from_str(s: &str) -> Option<Self> {
        match s {
            "PENDING_CREATOR" => Some(Self::PendingCreator),
            "PENDING_OPPONENT" => Some(Self::PendingOpponent),
            "PENDING_OPP_DEPOSIT" => Some(Self::PendingOppDeposit),
            "ACTIVE" => Some(Self::Active),
            "PENDING_RELEASE" => Some(Self::PendingRelease),
            "UNDER_REVIEW" => Some(Self::UnderReview),
            "SETTLED" => Some(Self::Settled),
            "CANCELLED" => Some(Self::Cancelled),
            _ => None,
        }
    }

    /// Verifica si la transición de estado es válida
    pub fn can_transition_to(&self, next: &BetStatus) -> bool {
        matches!(
            (self, next),
            (Self::PendingCreator, Self::PendingOpponent)
                | (Self::PendingCreator, Self::Cancelled)
                | (Self::PendingOpponent, Self::PendingOppDeposit)
                | (Self::PendingOpponent, Self::Cancelled)
                | (Self::PendingOppDeposit, Self::Active)
                | (Self::PendingOppDeposit, Self::Cancelled)
                | (Self::Active, Self::PendingRelease)
                | (Self::Active, Self::Cancelled)
                | (Self::PendingRelease, Self::Settled)
                | (Self::PendingRelease, Self::UnderReview)
                | (Self::UnderReview, Self::Settled)
                | (Self::UnderReview, Self::Cancelled)
        )
    }
}

// ─────────────────────────────────────────────────────────────────────────────

#[derive(Debug, Clone, FromRow)]
pub struct Bet {
    pub id: String,
    pub creator_id: i64,
    pub opponent_id: Option<i64>,
    pub amount_sats: i64,
    pub description: String,
    pub status: String, // Se mapea a BetStatus con from_str()

    pub creator_payment_hash: Option<String>,
    pub opponent_payment_hash: Option<String>,
    pub creator_preimage: Option<String>,
    pub opponent_preimage: Option<String>,
    pub invoice_creator: Option<String>,
    pub invoice_opponent: Option<String>,

    pub winner_id: Option<i64>,
    pub declared_winner_by: Option<i64>,

    pub dispute_filed_at: Option<String>,
    pub dispute_filed_by: Option<i64>,

    pub created_at: String,
    pub updated_at: String,
    pub expires_at: String,
    pub release_deadline: Option<String>,

    /// ID del mensaje en el canal público (para borrarlo al aceptar/cancelar)
    pub channel_message_id: Option<i64>,
}

impl Bet {
    pub fn status(&self) -> BetStatus {
        BetStatus::from_str(&self.status).unwrap_or(BetStatus::Cancelled)
    }

    /// Monto total en escrow (ambos depósitos)
    pub fn escrow_total(&self) -> i64 {
        self.amount_sats * 2
    }
}

// ─────────────────────────────────────────────────────────────────────────────

#[derive(Debug, Clone, Serialize, Deserialize)]
pub enum TxType {
    Deposit,
    Withdrawal,
    Refund,
    Fee,
}

impl TxType {
    pub fn as_str(&self) -> &'static str {
        match self {
            Self::Deposit => "DEPOSIT",
            Self::Withdrawal => "WITHDRAWAL",
            Self::Refund => "REFUND",
            Self::Fee => "FEE",
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub enum TxStatus {
    Pending,
    Accepted,
    Settled,
    Cancelled,
    Failed,
}

impl TxStatus {
    pub fn as_str(&self) -> &'static str {
        match self {
            Self::Pending => "PENDING",
            Self::Accepted => "ACCEPTED",
            Self::Settled => "SETTLED",
            Self::Cancelled => "CANCELLED",
            Self::Failed => "FAILED",
        }
    }
}

#[derive(Debug, Clone, FromRow)]
pub struct Transaction {
    pub id: String,
    pub bet_id: String,
    pub user_id: i64,
    pub tx_type: String,
    pub amount_sats: i64,
    pub payment_hash: Option<String>,
    pub preimage: Option<String>,
    pub status: String,
    pub created_at: String,
    pub settled_at: Option<String>,
}

// ─────────────────────────────────────────────────────────────────────────────

#[derive(Debug, Clone, FromRow)]
pub struct UserStats {
    pub user_id: i64,
    pub username: Option<String>,
    pub wins: i64,
    pub losses: i64,
    pub disputes_filed: i64,
    pub disputes_lost: i64,
    pub total_volume_sats: i64,
    pub rating: f64,           // Promedio de valoraciones 0.0–5.0
    pub total_reviews: i64,    // Número de valoraciones recibidas
    pub created_at: String,
    pub updated_at: String,
}
