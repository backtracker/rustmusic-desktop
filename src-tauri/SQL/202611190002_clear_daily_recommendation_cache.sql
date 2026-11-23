-- 2026-11-19 : les anciennes entrées de cache «今日推荐» datent d'avant la
-- sélection multi-bibliothèques (Emby exclu) et portent un LIMIT 30 périmé.
-- On les supprime UNE FOIS ; la prochaine ouverture régénère la carte.
DELETE FROM settings WHERE key LIKE 'daily_recommendation:%';
