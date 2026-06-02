mod audit_client;
mod db;
mod order;
mod routes;

use anyhow::Context;
use axum::Router;
use deadpool_redis::{Config as RedisConfig, Runtime};
use rskafka::client::{partition::UnknownTopicHandling, ClientBuilder};
use shared::market_client::MarketClient;
use sqlx::postgres::PgPoolOptions;
use std::sync::Arc;
use tower_http::trace::TraceLayer;
use tracing_subscriber::{layer::SubscriberExt, util::SubscriberInitExt};

pub struct AppState {
    pub db: sqlx::PgPool,
    pub market: MarketClient,
    pub kafka_producer: Arc<rskafka::client::partition::PartitionClient>,
}

#[tokio::main]
async fn main() -> anyhow::Result<()> {
    dotenvy::dotenv().ok();

    tracing_subscriber::registry()
        .with(tracing_subscriber::EnvFilter::from_default_env())
        .with(tracing_subscriber::fmt::layer())
        .init();

    let database_url = std::env::var("DATABASE_URL").context("DATABASE_URL must be set")?;
    let redis_url =
        std::env::var("REDIS_URL").unwrap_or_else(|_| "redis://127.0.0.1:6379".into());
    let market_url = std::env::var("MARKET_SERVICE_URL")
        .unwrap_or_else(|_| "http://localhost:3001".into());

    let kafka_brokers: Vec<String> = std::env::var("KAFKA_BROKERS")
        .unwrap_or_else(|_| "localhost:9092".into())
        .split(',')
        .map(str::trim)
        .map(String::from)
        .collect();

    let pool = PgPoolOptions::new()
        .max_connections(20)
        .connect(&database_url)
        .await
        .context("Failed to connect to PostgreSQL")?;

    sqlx::migrate!("../../migrations")
        .run(&pool)
        .await
        .context("Failed to run migrations")?;

    let redis_cfg = RedisConfig::from_url(&redis_url);
    let redis_pool = redis_cfg
        .create_pool(Some(Runtime::Tokio1))
        .context("Failed to create Redis pool")?;

    // Connect to Kafka and ensure the topic exists.
    let kafka_client = ClientBuilder::new(kafka_brokers)
        .build()
        .await
        .context("Failed to connect to Kafka")?;

    if let Ok(ctrl) = kafka_client.controller_client() {
        ctrl.create_topic(audit_client::TOPIC, 1, 1, 5_000)
            .await
            .ok(); // ok if already exists
    }

    let kafka_producer = Arc::new(
        kafka_client
            .partition_client(audit_client::TOPIC, 0, UnknownTopicHandling::Retry)
            .await
            .context("Failed to get Kafka partition client")?,
    );

    let seed_id = db::seed_default_user(&pool).await?;
    tracing::info!("Default user id: {seed_id}");

    let state = Arc::new(AppState {
        db: pool,
        market: MarketClient::new(market_url, redis_pool),
        kafka_producer,
    });

    let app = Router::new()
        .merge(routes::router())
        .with_state(state)
        .layer(TraceLayer::new_for_http());

    let port = std::env::var("PORTFOLIO_SERVICE_PORT").unwrap_or_else(|_| "3002".into());
    let addr = format!("0.0.0.0:{port}");
    let listener = tokio::net::TcpListener::bind(&addr).await?;
    tracing::info!("portfolio-service listening on {addr}");
    axum::serve(listener, app).await?;
    Ok(())
}
