-- Sistema de reputación: rating promedio y número de valoraciones
ALTER TABLE user_stats ADD COLUMN rating REAL NOT NULL DEFAULT 0.0;
ALTER TABLE user_stats ADD COLUMN total_reviews INTEGER NOT NULL DEFAULT 0;
