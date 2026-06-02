-- Ensure cash_balance and asset quantity can never go negative at the DB level.
-- portfolio_assets.quantity already has CHECK (quantity >= 0) from migration 002.
ALTER TABLE portfolios ADD CONSTRAINT chk_cash_balance_non_negative CHECK (cash_balance >= 0);
