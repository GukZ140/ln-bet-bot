-- Columna para trackear el mensaje publicado en el canal público
ALTER TABLE bets ADD COLUMN channel_message_id INTEGER;
