-- ─────────────────────────────────────────────────────────────────────────────
-- Apuestas P2P con escrow Lightning Network
-- ─────────────────────────────────────────────────────────────────────────────

CREATE TABLE IF NOT EXISTS bets (
    -- Identificador único (UUID v4)
    id              TEXT PRIMARY KEY NOT NULL,

    -- Participantes
    creator_id      INTEGER NOT NULL,   -- Telegram user_id del creador
    opponent_id     INTEGER,            -- Telegram user_id del oponente (NULL hasta que acepta)

    -- Condiciones de la apuesta
    amount_sats     INTEGER NOT NULL CHECK (amount_sats > 0),
    description     TEXT    NOT NULL,

    -- ─── Estados del ciclo de vida ───────────────────────────────────────────
    -- PENDING_CREATOR   : Invoice generada, esperando depósito del creador
    -- PENDING_OPPONENT  : Creador depositó, esperando que alguien acepte
    -- PENDING_OPP_DEPOSIT: Oponente aceptó, esperando su depósito
    -- ACTIVE            : Ambos depósitos confirmados, apuesta en curso
    -- PENDING_RELEASE   : Resultado declarado, esperando /release del perdedor
    -- UNDER_REVIEW      : Disputa abierta, esperando decisión del admin
    -- SETTLED           : Fondos enviados al ganador
    -- CANCELLED         : Apuesta cancelada, fondos devueltos (hold invoices canceladas)
    status          TEXT NOT NULL DEFAULT 'PENDING_CREATOR',

    -- ─── Hold Invoices (depósito en escrow) ──────────────────────────────────
    -- payment_hash: identifica la hold invoice en el nodo LND
    creator_payment_hash    TEXT UNIQUE,
    opponent_payment_hash   TEXT UNIQUE,

    -- preimage: secreto que liquida la hold invoice (guardado cifrado en prod)
    creator_preimage        TEXT,
    opponent_preimage       TEXT,

    -- Invoice BOLT11 que se envía al usuario para que pague
    invoice_creator         TEXT,
    invoice_opponent        TEXT,

    -- ─── Resolución ──────────────────────────────────────────────────────────
    winner_id               INTEGER,    -- Telegram user_id del ganador declarado
    declared_winner_by      INTEGER,    -- Quién declaró el ganador (admin o auto)

    -- ─── Disputa ─────────────────────────────────────────────────────────────
    dispute_filed_at        TEXT,       -- ISO-8601
    dispute_filed_by        INTEGER,    -- Telegram user_id

    -- ─── Timestamps ──────────────────────────────────────────────────────────
    created_at      TEXT NOT NULL,      -- ISO-8601
    updated_at      TEXT NOT NULL,      -- ISO-8601
    expires_at      TEXT NOT NULL,      -- Expiración total de la apuesta
    -- Tiempo límite para que el perdedor ejecute /release antes de que el
    -- ganador pueda abrir disputa
    release_deadline TEXT
);

-- ─────────────────────────────────────────────────────────────────────────────
-- Registro de todas las transacciones Lightning asociadas a una apuesta
-- ─────────────────────────────────────────────────────────────────────────────

CREATE TABLE IF NOT EXISTS transactions (
    id              TEXT PRIMARY KEY NOT NULL,
    bet_id          TEXT NOT NULL REFERENCES bets(id) ON DELETE CASCADE,
    user_id         INTEGER NOT NULL,

    -- DEPOSIT    : Hold invoice pagada por el usuario (fondos en escrow)
    -- WITHDRAWAL : Pago al ganador (keysend o invoice)
    -- REFUND     : Devolución al perdedor si se cancela
    -- FEE        : Comisión del bot
    tx_type         TEXT NOT NULL,

    amount_sats     INTEGER NOT NULL CHECK (amount_sats > 0),
    payment_hash    TEXT,
    preimage        TEXT,

    -- PENDING | ACCEPTED | SETTLED | CANCELLED | FAILED
    status          TEXT NOT NULL DEFAULT 'PENDING',

    created_at      TEXT NOT NULL,
    settled_at      TEXT
);

-- ─────────────────────────────────────────────────────────────────────────────
-- Reputación de usuarios (victorias / derrotas / disputas)
-- ─────────────────────────────────────────────────────────────────────────────

CREATE TABLE IF NOT EXISTS user_stats (
    user_id         INTEGER PRIMARY KEY NOT NULL,
    username        TEXT,
    wins            INTEGER NOT NULL DEFAULT 0,
    losses          INTEGER NOT NULL DEFAULT 0,
    disputes_filed  INTEGER NOT NULL DEFAULT 0,
    disputes_lost   INTEGER NOT NULL DEFAULT 0,
    total_volume_sats INTEGER NOT NULL DEFAULT 0,
    created_at      TEXT NOT NULL,
    updated_at      TEXT NOT NULL
);

-- ─────────────────────────────────────────────────────────────────────────────
-- Log de acciones de administradores (auditoría)
-- ─────────────────────────────────────────────────────────────────────────────

CREATE TABLE IF NOT EXISTS admin_actions (
    id          TEXT PRIMARY KEY NOT NULL,
    admin_id    INTEGER NOT NULL,
    bet_id      TEXT REFERENCES bets(id),
    action      TEXT NOT NULL,   -- settle_winner | force_cancel | override_dispute
    details     TEXT,            -- JSON con contexto adicional
    created_at  TEXT NOT NULL
);

-- ─────────────────────────────────────────────────────────────────────────────
-- Índices
-- ─────────────────────────────────────────────────────────────────────────────

CREATE INDEX IF NOT EXISTS idx_bets_creator     ON bets(creator_id);
CREATE INDEX IF NOT EXISTS idx_bets_opponent    ON bets(opponent_id);
CREATE INDEX IF NOT EXISTS idx_bets_status      ON bets(status);
CREATE INDEX IF NOT EXISTS idx_bets_expires     ON bets(expires_at);
CREATE INDEX IF NOT EXISTS idx_tx_bet           ON transactions(bet_id);
CREATE INDEX IF NOT EXISTS idx_tx_user          ON transactions(user_id);
CREATE INDEX IF NOT EXISTS idx_tx_hash          ON transactions(payment_hash);
