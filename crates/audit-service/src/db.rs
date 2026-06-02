use chrono::{DateTime, Utc};
use serde_json::Value;
use sqlx::{FromRow, PgPool};
use uuid::Uuid;

#[derive(FromRow)]
pub struct AuditEventRow {
    pub id: Uuid,
    pub event_type: String,
    pub user_id: Option<Uuid>,
    pub order_id: Option<Uuid>,
    pub payload: Option<Value>,
    pub created_at: DateTime<Utc>,
}

pub async fn insert_event(
    pool: &PgPool,
    event_type: &str,
    user_id: Option<Uuid>,
    order_id: Option<Uuid>,
    payload: Option<Value>,
) -> sqlx::Result<AuditEventRow> {
    sqlx::query_as::<_, AuditEventRow>(
        "INSERT INTO audit_events (event_type, user_id, order_id, payload)
         VALUES ($1, $2, $3, $4)
         RETURNING id, event_type, user_id, order_id, payload, created_at",
    )
    .bind(event_type)
    .bind(user_id)
    .bind(order_id)
    .bind(payload)
    .fetch_one(pool)
    .await
}

pub async fn list_events_by_user(
    pool: &PgPool,
    user_id: Uuid,
) -> sqlx::Result<Vec<AuditEventRow>> {
    sqlx::query_as::<_, AuditEventRow>(
        "SELECT id, event_type, user_id, order_id, payload, created_at
         FROM audit_events WHERE user_id = $1
         ORDER BY created_at DESC",
    )
    .bind(user_id)
    .fetch_all(pool)
    .await
}
