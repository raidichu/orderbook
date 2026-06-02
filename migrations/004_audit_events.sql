CREATE TABLE IF NOT EXISTS audit_events (
    id         UUID PRIMARY KEY DEFAULT gen_random_uuid(),
    event_type TEXT NOT NULL,
    user_id    UUID,
    order_id   UUID,
    payload    JSONB,
    created_at TIMESTAMPTZ NOT NULL DEFAULT NOW()
);

CREATE INDEX IF NOT EXISTS idx_audit_user ON audit_events(user_id);
CREATE INDEX IF NOT EXISTS idx_audit_order ON audit_events(order_id);
CREATE INDEX IF NOT EXISTS idx_audit_event_type ON audit_events(event_type);
