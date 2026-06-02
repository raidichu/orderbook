use rskafka::{
    client::partition::{Compression, PartitionClient},
    record::Record,
};
use shared::types::CreateAuditEventRequest;
use std::sync::Arc;
use uuid::Uuid;

pub const TOPIC: &str = "audit-events";

pub async fn emit(
    producer: &Arc<PartitionClient>,
    event_type: &str,
    user_id: Option<Uuid>,
    order_id: Option<Uuid>,
    payload: Option<serde_json::Value>,
) {
    let req = CreateAuditEventRequest {
        event_type: event_type.to_string(),
        user_id,
        order_id,
        payload,
    };

    let json = match serde_json::to_vec(&req) {
        Ok(b) => b,
        Err(e) => {
            tracing::warn!("Failed to serialise audit event {event_type}: {e}");
            return;
        }
    };

    let record = Record {
        key: None,
        value: Some(json),
        headers: Default::default(),
        timestamp: chrono::Utc::now(),
    };

    if let Err(e) = producer
        .produce(vec![record], Compression::NoCompression)
        .await
    {
        tracing::warn!("Failed to publish audit event {event_type} to Kafka: {e}");
    }
}
