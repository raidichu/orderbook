mod prices;
mod routes;

use anyhow::Context;
use axum::Router;
use deadpool_redis::{Config as RedisConfig, Runtime};
use std::sync::Arc;
use tower_http::trace::TraceLayer;
use tracing_subscriber::{layer::SubscriberExt, util::SubscriberInitExt};

pub struct AppState {
    pub redis: deadpool_redis::Pool,
}

#[tokio::main]
async fn main() -> anyhow::Result<()> {
    dotenvy::dotenv().ok();

    tracing_subscriber::registry()
        .with(tracing_subscriber::EnvFilter::from_default_env())
        .with(tracing_subscriber::fmt::layer())
        .init();

    let redis_url = std::env::var("REDIS_URL").unwrap_or_else(|_| "redis://127.0.0.1:6379".into());
    let redis_cfg = RedisConfig::from_url(&redis_url);
    let redis_pool = redis_cfg
        .create_pool(Some(Runtime::Tokio1))
        .context("Failed to create Redis pool")?;

    let state = Arc::new(AppState {
        redis: redis_pool.clone(),
    });

    // Background task: refresh mock prices every 3 seconds
    tokio::spawn(prices::price_refresher(redis_pool));

    let app = Router::new()
        .merge(routes::router())
        .with_state(state)
        .layer(TraceLayer::new_for_http());

    let port = std::env::var("MARKET_SERVICE_PORT").unwrap_or_else(|_| "3001".into());
    let addr = format!("0.0.0.0:{port}");
    let listener = tokio::net::TcpListener::bind(&addr).await?;
    tracing::info!("market-service listening on {addr}");
    axum::serve(listener, app).await?;
    Ok(())
}
