-- Append-only ledger written inside the same DB transaction as each trade.
-- Enables point-in-time balance reconstruction and PnL queries without replaying audit events.
CREATE TABLE IF NOT EXISTS portfolio_balance_histories (
    id           UUID PRIMARY KEY DEFAULT gen_random_uuid(),
    user_id      UUID NOT NULL REFERENCES users(id) ON DELETE CASCADE,
    order_id     UUID REFERENCES orders(id),
    event_type   TEXT NOT NULL CHECK (event_type IN ('BUY', 'SELL', 'DEPOSIT', 'WITHDRAW')),
    cash_before  NUMERIC(18,8) NOT NULL,
    cash_after   NUMERIC(18,8) NOT NULL,
    asset_symbol TEXT,
    qty_before   NUMERIC(18,8),
    qty_after    NUMERIC(18,8),
    price        NUMERIC(18,8),
    created_at   TIMESTAMPTZ NOT NULL DEFAULT NOW()
);

CREATE INDEX IF NOT EXISTS idx_bal_hist_user_time
    ON portfolio_balance_histories(user_id, created_at DESC);
