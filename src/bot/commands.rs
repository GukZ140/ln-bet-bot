use teloxide::utils::command::BotCommands;

#[derive(BotCommands, Clone)]
#[command(
    rename_rule = "lowercase",
    description = "Comandos del bot de apuestas P2P"
)]
pub enum Command {
    #[command(description = "Iniciar bot")]
    Start(String),

    #[command(description = "Mostrar ayuda")]
    Help,

    #[command(description = "Crear apuesta: /bet <sats> <descripción>")]
    Bet(String),

    #[command(description = "Ver apuestas abiertas disponibles")]
    Open,

    #[command(description = "Aceptar apuesta: /accept <bet_id>")]
    Accept(String),

    #[command(description = "Ver estado de una apuesta: /status <bet_id>")]
    Status(String),

    #[command(description = "Mis apuestas activas")]
    My,

    #[command(description = "Declarar ganador: /winner <bet_id> <user_id>")]
    Winner(String),

    #[command(
        description = "Liberar fondos al ganador (perdedor): /release <bet_id> <invoice_ganador>"
    )]
    Release(String),

    #[command(description = "Abrir disputa: /dispute <bet_id>")]
    Dispute(String),

    #[command(description = "Cancelar apuesta: /cancel <bet_id>")]
    Cancel(String),

    #[command(description = "Ver mis estadísticas")]
    Stats,
}

#[derive(BotCommands, Clone)]
#[command(rename_rule = "lowercase", description = "Comandos de administración")]
pub enum AdminCommand {
    #[command(
        description = "Resolver disputa: /settle_winner <bet_id> <user_id> <invoice_ganador>"
    )]
    SettleWinner(String),

    #[command(description = "Forzar cancelación: /force_cancel <bet_id>")]
    ForceCancel(String),

    #[command(description = "Ver apuestas bajo revisión")]
    Disputes,

    #[command(description = "Ver log de acciones admin")]
    AdminLog,

    #[command(description = "Estado del nodo LND")]
    NodeStatus,
}
