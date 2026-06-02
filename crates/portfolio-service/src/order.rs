use crate::{audit_client, db, AppState};
use rust_decimal::Decimal;
use shared::{
    errors::AppError,
    types::{CreateOrderRequest, OrderResponse, OrderSide, OrderStatus, EVENT_ORDER_CREATED, EVENT_ORDER_EXECUTED, EVENT_ORDER_REJECTED},
};
use std::sync::Arc;
use uuid::Uuid;

pub async fn process_order(
    state: &Arc<AppState>,
    req: CreateOrderRequest,
) -> Result<OrderResponse, AppError> {
    // 1. Validate user exists
    if !db::ensure_portfolio(&state.db, req.user_id).await? {
        return Err(AppError::NotFound(format!("User {} not found", req.user_id)));
    }

    // 2. Create order as PENDING
    let order = db::insert_order(
        &state.db,
        req.user_id,
        &req.symbol.to_uppercase(),
        &req.side.to_string(),
        req.quantity,
    )
    .await?;

    emit_event(
        state,
        EVENT_ORDER_CREATED,
        Some(req.user_id),
        Some(order.id),
        Some(serde_json::json!({"symbol": order.symbol, "side": order.side, "quantity": order.quantity})),
    )
    .await;

    // 3. Fetch price (Redis cache → market-service)
    let price_info = match state.market.get_price(&order.symbol).await {
        Ok(p) => p,
        Err(e) => {
            let reason = format!("market unavailable: {e}");
            db::reject_order(&state.db, order.id, &reason).await?;
            emit_event(state, EVENT_ORDER_REJECTED, Some(req.user_id), Some(order.id),
                Some(serde_json::json!({"reason": reason}))).await;
            return Err(AppError::MarketUnavailable(reason));
        }
    };

    let price = price_info.price;

    match req.side {
        OrderSide::Buy => execute_buy(state, req.user_id, order.id, &order.symbol, req.quantity, price).await,
        OrderSide::Sell => execute_sell(state, req.user_id, order.id, &order.symbol, req.quantity, price).await,
    }
    .map_err(|e| {
        // Ensure order stays REJECTED if we returned an error
        e
    })?;

    // Re-fetch the final order state
    let final_order = db::get_order(&state.db, order.id)
        .await?
        .expect("order must exist after insert");

    Ok(order_row_to_response(final_order))
}

async fn execute_buy(
    state: &Arc<AppState>,
    user_id: Uuid,
    order_id: Uuid,
    symbol: &str,
    quantity: Decimal,
    price: Decimal,
) -> Result<(), AppError> {
    let required_cash = price * quantity;
    let cash_before = db::get_cash_balance(&state.db, user_id).await?;

    if cash_before < required_cash {
        let reason = format!(
            "insufficient balance: need {required_cash:.2}, have {cash_before:.2}"
        );
        db::reject_order(&state.db, order_id, &reason).await?;
        emit_event(state, EVENT_ORDER_REJECTED, Some(user_id), Some(order_id),
            Some(serde_json::json!({"reason": &reason}))).await;
        return Err(AppError::InsufficientBalance(reason));
    }

    // Fetch current asset qty (used for ledger history)
    let mut tx: sqlx::Transaction<'_, sqlx::Postgres> = state.db.begin().await?;
    let qty_before = db::get_asset_quantity(&mut tx, user_id, symbol).await?;
    tx.rollback().await?;

    db::execute_buy(
        &state.db,
        db::BuyParams {
            user_id,
            order_id,
            symbol: symbol.to_string(),
            quantity,
            price,
            required_cash,
            cash_before,
            qty_before,
        },
    )
    .await?;

    emit_event(
        state,
        EVENT_ORDER_EXECUTED,
        Some(user_id),
        Some(order_id),
        Some(serde_json::json!({"symbol": symbol, "side": "BUY", "price": price, "quantity": quantity})),
    )
    .await;

    // Invalidate portfolio cache
    invalidate_portfolio_cache(state, user_id).await;

    Ok(())
}

async fn execute_sell(
    state: &Arc<AppState>,
    user_id: Uuid,
    order_id: Uuid,
    symbol: &str,
    quantity: Decimal,
    price: Decimal,
) -> Result<(), AppError> {
    let mut tx = state.db.begin().await?;
    let qty_before = db::get_asset_quantity(&mut tx, user_id, symbol).await?;
    tx.rollback().await?;

    if qty_before < quantity {
        let reason = format!(
            "insufficient holdings: need {quantity}, have {qty_before}"
        );
        db::reject_order(&state.db, order_id, &reason).await?;
        emit_event(state, EVENT_ORDER_REJECTED, Some(user_id), Some(order_id),
            Some(serde_json::json!({"reason": &reason}))).await;
        return Err(AppError::InsufficientHoldings(reason));
    }

    let cash_before = db::get_cash_balance(&state.db, user_id).await?;
    let proceeds = price * quantity;

    db::execute_sell(
        &state.db,
        db::SellParams {
            user_id,
            order_id,
            symbol: symbol.to_string(),
            quantity,
            price,
            proceeds,
            cash_before,
            qty_before,
        },
    )
    .await?;

    emit_event(
        state,
        EVENT_ORDER_EXECUTED,
        Some(user_id),
        Some(order_id),
        Some(serde_json::json!({"symbol": symbol, "side": "SELL", "price": price, "quantity": quantity})),
    )
    .await;

    invalidate_portfolio_cache(state, user_id).await;

    Ok(())
}

async fn invalidate_portfolio_cache(state: &Arc<AppState>, user_id: Uuid) {
    use deadpool_redis::redis::AsyncCommands;
    if let Ok(mut conn) = state.market.redis().get().await {
        let key = format!("portfolio:{user_id}");
        let _: Result<(), _> = conn.del(key.as_str()).await;
    }
}

async fn emit_event(
    state: &Arc<AppState>,
    event_type: &str,
    user_id: Option<Uuid>,
    order_id: Option<Uuid>,
    payload: Option<serde_json::Value>,
) {
    audit_client::emit(&state.kafka_producer, event_type, user_id, order_id, payload).await;
}

pub fn order_row_to_response(row: db::OrderRow) -> OrderResponse {
    OrderResponse {
        order_id: row.id,
        user_id: row.user_id,
        symbol: row.symbol,
        side: if row.side == "BUY" { OrderSide::Buy } else { OrderSide::Sell },
        quantity: row.quantity,
        price: row.price,
        status: match row.status.as_str() {
            "EXECUTED" => OrderStatus::Executed,
            "REJECTED" => OrderStatus::Rejected,
            _ => OrderStatus::Pending,
        },
        reject_reason: row.reject_reason,
        created_at: row.created_at,
        executed_at: row.executed_at,
    }
}
