use crate::{db, order, AppState};
use axum::{
    extract::{Path, Query, State},
    http::StatusCode,
    routing::{get, post},
    Json, Router,
};
use serde::Deserialize;
use shared::{
    errors::AppError,
    types::{
        AssetHolding, BalanceHistoryEntry, CreateOrderRequest, OrderResponse, OrderStatus,
        PortfolioResponse,
    },
};
use std::sync::Arc;
use uuid::Uuid;

pub fn router() -> Router<Arc<AppState>> {
    Router::new()
        .route("/orders", post(create_order))
        .route("/orders/:order_id", get(get_order))
        .route("/portfolio/:user_id", get(get_portfolio))
        .route("/portfolio/:user_id/history", get(get_history))
}

async fn create_order(
    State(state): State<Arc<AppState>>,
    Json(req): Json<CreateOrderRequest>,
) -> Result<(StatusCode, Json<OrderResponse>), AppError> {
    if req.quantity <= rust_decimal::Decimal::ZERO {
        return Err(AppError::Validation("quantity must be positive".into()));
    }

    let resp = order::process_order(&state, req).await?;
    let status = if resp.status == OrderStatus::Executed {
        StatusCode::CREATED
    } else {
        StatusCode::UNPROCESSABLE_ENTITY
    };
    Ok((status, Json(resp)))
}

async fn get_order(
    State(state): State<Arc<AppState>>,
    Path(order_id): Path<Uuid>,
) -> Result<Json<OrderResponse>, AppError> {
    let row = db::get_order(&state.db, order_id)
        .await?
        .ok_or_else(|| AppError::NotFound(format!("Order {order_id} not found")))?;

    Ok(Json(order::order_row_to_response(row)))
}

async fn get_portfolio(
    State(state): State<Arc<AppState>>,
    Path(user_id): Path<Uuid>,
) -> Result<Json<PortfolioResponse>, AppError> {
    if !db::ensure_portfolio(&state.db, user_id).await? {
        return Err(AppError::NotFound(format!("User {user_id} not found")));
    }

    let cash = db::get_cash_balance(&state.db, user_id).await?;
    let raw_assets = db::get_assets(&state.db, user_id).await?;

    let mut total_value = cash;
    let mut assets_with_prices: Vec<AssetHolding> = Vec::with_capacity(raw_assets.len());

    for a in raw_assets {
        let price_info = state.market.get_price(&a.symbol).await.ok();
        let current_price = price_info.as_ref().map(|p| p.price);
        let value = current_price.map(|p| p * a.quantity);
        if let Some(v) = value {
            total_value += v;
        }
        assets_with_prices.push(AssetHolding {
            symbol: a.symbol,
            quantity: a.quantity,
            current_price,
            value,
        });
    }

    Ok(Json(PortfolioResponse {
        user_id,
        cash_balance: cash,
        assets: assets_with_prices,
        total_value: Some(total_value),
    }))
}

#[derive(Deserialize)]
struct HistoryQuery {
    limit: Option<i64>,
}

async fn get_history(
    State(state): State<Arc<AppState>>,
    Path(user_id): Path<Uuid>,
    Query(q): Query<HistoryQuery>,
) -> Result<Json<Vec<BalanceHistoryEntry>>, AppError> {
    if !db::ensure_portfolio(&state.db, user_id).await? {
        return Err(AppError::NotFound(format!("User {user_id} not found")));
    }

    let limit = q.limit.unwrap_or(50).min(200);
    let rows = db::get_balance_history(&state.db, user_id, limit).await?;

    let entries = rows
        .into_iter()
        .map(|r| BalanceHistoryEntry {
            id: r.id,
            order_id: r.order_id,
            event_type: r.event_type,
            cash_before: r.cash_before,
            cash_after: r.cash_after,
            asset_symbol: r.asset_symbol,
            qty_before: r.qty_before,
            qty_after: r.qty_after,
            price: r.price,
            created_at: r.created_at,
        })
        .collect();

    Ok(Json(entries))
}
