CREATE TABLE IF NOT EXISTS portfolios (
    user_id       UUID PRIMARY KEY REFERENCES users(id) ON DELETE CASCADE,
    cash_balance  NUMERIC(18,8) NOT NULL DEFAULT 10000.0,
    updated_at    TIMESTAMPTZ NOT NULL DEFAULT NOW()
);

CREATE TABLE IF NOT EXISTS portfolio_assets (
    user_id    UUID NOT NULL REFERENCES users(id) ON DELETE CASCADE,
    symbol     TEXT NOT NULL,
    quantity   NUMERIC(18,8) NOT NULL DEFAULT 0 CHECK (quantity >= 0),
    updated_at TIMESTAMPTZ NOT NULL DEFAULT NOW(),
    PRIMARY KEY (user_id, symbol)
);
