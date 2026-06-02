use crate::{db, AppState};
use axum::{
    extract::{Path, State},
    http::StatusCode,
    routing::{get, post},
    Json, Router,
};
use shared::types::{AuditEventResponse, CreateAuditEventRequest};
use std::sync::Arc;
use uuid::Uuid;

pub fn router() -> Router<Arc<AppState>> {
    Router::new()
        .route("/events", post(create_event))
        .route("/events/:user_id", get(list_events))
}

async fn create_event(
    State(state): State<Arc<AppState>>,
    Json(req): Json<CreateAuditEventRequest>,
) -> Result<(StatusCode, Json<AuditEventResponse>), (StatusCode, Json<serde_json::Value>)> {
    let row = db::insert_event(&state.db, &req.event_type, req.user_id, req.order_id, req.payload)
        .await
        .map_err(|e| {
            (
                StatusCode::INTERNAL_SERVER_ERROR,
                Json(serde_json::json!({"error": e.to_string()})),
            )
        })?;

    Ok((
        StatusCode::CREATED,
        Json(AuditEventResponse {
            id: row.id,
            event_type: row.event_type,
            user_id: row.user_id,
            order_id: row.order_id,
            payload: row.payload,
            created_at: row.created_at,
        }),
    ))
}

async fn list_events(
    State(state): State<Arc<AppState>>,
    Path(user_id): Path<Uuid>,
) -> Result<Json<Vec<AuditEventResponse>>, (StatusCode, Json<serde_json::Value>)> {
    let rows = db::list_events_by_user(&state.db, user_id)
        .await
        .map_err(|e| {
            (
                StatusCode::INTERNAL_SERVER_ERROR,
                Json(serde_json::json!({"error": e.to_string()})),
            )
        })?;

    let events = rows
        .into_iter()
        .map(|r| AuditEventResponse {
            id: r.id,
            event_type: r.event_type,
            user_id: r.user_id,
            order_id: r.order_id,
            payload: r.payload,
            created_at: r.created_at,
        })
        .collect();

    Ok(Json(events))
}
