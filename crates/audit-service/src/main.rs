mod db;
mod routes;

use anyhow::Context;
use axum::Router;
use rskafka::client::{
    partition::{OffsetAt, PartitionClient, UnknownTopicHandling},
    ClientBuilder,
};
use shared::types::CreateAuditEventRequest;
use sqlx::postgres::PgPoolOptions;
use std::{sync::Arc, time::Duration};
use tower_http::trace::TraceLayer;
use tracing_subscriber::{layer::SubscriberExt, util::SubscriberInitExt};

pub struct AppState {
    pub db: sqlx::PgPool,
}

const TOPIC: &str = "audit-events";

#[tokio::main]
async fn main() -> anyhow::Result<()> {
    dotenvy::dotenv().ok();

    tracing_subscriber::registry()
        .with(tracing_subscriber::EnvFilter::from_default_env())
        .with(tracing_subscriber::fmt::layer())
        .init();

    let database_url =
        std::env::var("DATABASE_URL").context("DATABASE_URL must be set")?;

    let kafka_brokers: Vec<String> = std::env::var("KAFKA_BROKERS")
        .unwrap_or_else(|_| "localhost:9092".into())
        .split(',')
        .map(str::trim)
        .map(String::from)
        .collect();

    let pool = PgPoolOptions::new()
        .max_connections(10)
        .connect(&database_url)
        .await
        .context("Failed to connect to PostgreSQL")?;

    sqlx::migrate!("../../migrations")
        .run(&pool)
        .await
        .context("Failed to run migrations")?;

    // Connect to Kafka and ensure topic exists.
    let kafka_client = ClientBuilder::new(kafka_brokers)
        .build()
        .await
        .context("Failed to connect to Kafka")?;

    if let Ok(ctrl) = kafka_client.controller_client() {
        ctrl.create_topic(TOPIC, 1, 1, 5_000).await.ok();
    }

    let partition = Arc::new(
        kafka_client
            .partition_client(TOPIC, 0, UnknownTopicHandling::Retry)
            .await
            .context("Failed to get Kafka partition client")?,
    );

    // Consume audit events in a background task and persist them to PostgreSQL.
    let db_clone = pool.clone();
    tokio::spawn(async move {
        consume_audit_events(partition, db_clone).await;
    });

    let state = Arc::new(AppState { db: pool });

    let app = Router::new()
        .merge(routes::router())
        .with_state(state)
        .layer(TraceLayer::new_for_http());

    let port = std::env::var("AUDIT_SERVICE_PORT").unwrap_or_else(|_| "3003".into());
    let addr = format!("0.0.0.0:{port}");
    let listener = tokio::net::TcpListener::bind(&addr).await?;
    tracing::info!("audit-service listening on {addr}");
    axum::serve(listener, app).await?;
    Ok(())
}

// Reads from the Kafka topic and writes each event to the DB.
// Starts at the latest offset — fire-and-forget semantics (matching CLAUDE.md).
// Events produced while this service is down are not replayed.
async fn consume_audit_events(partition: Arc<PartitionClient>, db: sqlx::PgPool) {
    let mut offset = match partition.get_offset(OffsetAt::Latest).await {
        Ok(o) => o,
        Err(e) => {
            tracing::error!("Failed to fetch initial Kafka offset: {e}");
            return;
        }
    };

    tracing::info!("Kafka consumer ready, starting at offset {offset}");

    loop {
        match partition.fetch_records(offset, 1..1_000_000, 500).await {
            Ok((records, _high_watermark)) => {
                for rec in &records {
                    offset = rec.offset + 1;
                    let Some(ref value) = rec.record.value else {
                        continue;
                    };
                    match serde_json::from_slice::<CreateAuditEventRequest>(value) {
                        Ok(req) => {
                            if let Err(e) = db::insert_event(
                                &db,
                                &req.event_type,
                                req.user_id,
                                req.order_id,
                                req.payload,
                            )
                            .await
                            {
                                tracing::error!("DB insert failed for audit event: {e}");
                            }
                        }
                        Err(e) => tracing::warn!("Failed to parse Kafka record: {e}"),
                    }
                }

                if records.is_empty() {
                    tokio::time::sleep(Duration::from_millis(500)).await;
                }
            }
            Err(e) => {
                tracing::error!("Kafka fetch error: {e}");
                tokio::time::sleep(Duration::from_secs(1)).await;
            }
        }
    }
}
