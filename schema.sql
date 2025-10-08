CREATE TABLE IF NOT EXISTS known_shops (
    shop TEXT PRIMARY KEY,
    tenant TEXT
);

CREATE TABLE IF NOT EXISTS webhook_dedupe (
    webhook_id TEXT PRIMARY KEY,
    ts INTEGER
);

CREATE TABLE IF NOT EXISTS outbox (
    id TEXT PRIMARY KEY,
    envelope TEXT,
    ts INTEGER
);