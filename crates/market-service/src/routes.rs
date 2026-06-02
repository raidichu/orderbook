use crate::{prices, AppState};
use axum::{
    extract::{Path, State},
    http::StatusCode,
    response::IntoResponse,
    routing::get,
    Json, Router,
};
use chrono::Utc;
use deadpool_redis::redis::AsyncCommands;
use rust_decimal::Decimal;
use shared::types::PriceInfo;
use std::{collections::HashMap, str::FromStr, sync::Arc};

pub fn router() -> Router<Arc<AppState>> {
    Router::new()
        .route("/symbols", get(get_symbols))
        .route("/prices", get(get_all_prices))
        .route("/prices/:symbol", get(get_price))
}

async fn get_symbols() -> Json<Vec<&'static str>> {
    Json(prices::symbols())
}

async fn get_all_prices(
    State(state): State<Arc<AppState>>,
) -> Result<Json<HashMap<String, Decimal>>, (StatusCode, Json<serde_json::Value>)> {
    let mut conn = state.redis.get().await.map_err(|e| {
        (
            StatusCode::SERVICE_UNAVAILABLE,
            Json(serde_json::json!({"error": e.to_string()})),
        )
    })?;

    let mut map = HashMap::new();
    for sym in prices::symbols() {
        let key = format!("price:{sym}");
        if let Ok(val) = conn.get::<&str, String>(key.as_str()).await {
            if let Ok(price) = Decimal::from_str(&val) {
                map.insert(sym.to_string(), price);
            }
        }
    }
    Ok(Json(map))
}

async fn get_price(
    State(state): State<Arc<AppState>>,
    Path(symbol): Path<String>,
) -> Result<Json<PriceInfo>, impl IntoResponse> {
    let sym = symbol.to_uppercase();
    if !prices::symbols().contains(&sym.as_str()) {
        return Err((
            StatusCode::NOT_FOUND,
            Json(serde_json::json!({"error": format!("Unknown symbol: {sym}")})),
        ));
    }

    let mut conn = state.redis.get().await.map_err(|e| {
        (
            StatusCode::SERVICE_UNAVAILABLE,
            Json(serde_json::json!({"error": e.to_string()})),
        )
    })?;

    let key = format!("price:{sym}");
    let val: Option<String> = conn.get::<&str, Option<String>>(key.as_str()).await.ok().flatten();

    let price = match val.and_then(|s| Decimal::from_str(&s).ok()) {
        Some(p) => p,
        None => {
            // No cached price yet — return the base price
            *prices::base_prices()
                .get(sym.as_str())
                .unwrap_or(&rust_decimal_macros::dec!(0))
        }
    };

    Ok(Json(PriceInfo {
        symbol: sym,
        price,
        timestamp: Utc::now(),
    }))
}
