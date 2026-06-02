use chrono::{DateTime, Utc};
use rust_decimal::Decimal;
use sqlx::{FromRow, PgPool, Postgres, Transaction};
use uuid::Uuid;

// ── User / seed ───────────────────────────────────────────────────────────────

pub async fn seed_default_user(pool: &PgPool) -> sqlx::Result<Uuid> {
    let row: (Uuid,) = sqlx::query_as(
        "INSERT INTO users (username) VALUES ('default_user')
         ON CONFLICT (username) DO UPDATE SET username = EXCLUDED.username
         RETURNING id",
    )
    .fetch_one(pool)
    .await?;

    sqlx::query("INSERT INTO portfolios (user_id) VALUES ($1) ON CONFLICT DO NOTHING")
        .bind(row.0)
        .execute(pool)
        .await?;

    Ok(row.0)
}

pub async fn ensure_portfolio(pool: &PgPool, user_id: Uuid) -> sqlx::Result<bool> {
    let row: Option<(bool,)> =
        sqlx::query_as("SELECT EXISTS(SELECT 1 FROM users WHERE id = $1)")
            .bind(user_id)
            .fetch_optional(pool)
            .await?;

    Ok(row.map(|(v,)| v).unwrap_or(false))
}

// ── Portfolio read ─────────────────────────────────────────────────────────────

pub async fn get_cash_balance(pool: &PgPool, user_id: Uuid) -> sqlx::Result<Decimal> {
    let row: (Decimal,) =
        sqlx::query_as("SELECT cash_balance FROM portfolios WHERE user_id = $1")
            .bind(user_id)
            .fetch_one(pool)
            .await?;

    Ok(row.0)
}

#[derive(FromRow)]
pub struct AssetRow {
    pub symbol: String,
    pub quantity: Decimal,
}

pub async fn get_assets(pool: &PgPool, user_id: Uuid) -> sqlx::Result<Vec<AssetRow>> {
    sqlx::query_as::<_, AssetRow>(
        "SELECT symbol, quantity FROM portfolio_assets WHERE user_id = $1 AND quantity > 0",
    )
    .bind(user_id)
    .fetch_all(pool)
    .await
}

pub async fn get_asset_quantity(
    tx: &mut Transaction<'_, Postgres>,
    user_id: Uuid,
    symbol: &str,
) -> sqlx::Result<Decimal> {
    let row: Option<(Decimal,)> = sqlx::query_as(
        "SELECT quantity FROM portfolio_assets WHERE user_id = $1 AND symbol = $2 FOR UPDATE",
    )
    .bind(user_id)
    .bind(symbol)
    .fetch_optional(&mut **tx)
    .await?;

    Ok(row.map(|(q,)| q).unwrap_or(Decimal::ZERO))
}

// ── Order ─────────────────────────────────────────────────────────────────────

#[derive(FromRow)]
pub struct OrderRow {
    pub id: Uuid,
    pub user_id: Uuid,
    pub symbol: String,
    pub side: String,
    pub quantity: Decimal,
    pub price: Option<Decimal>,
    pub status: String,
    pub reject_reason: Option<String>,
    pub created_at: DateTime<Utc>,
    pub executed_at: Option<DateTime<Utc>>,
}

pub async fn insert_order(
    pool: &PgPool,
    user_id: Uuid,
    symbol: &str,
    side: &str,
    quantity: Decimal,
) -> sqlx::Result<OrderRow> {
    sqlx::query_as::<_, OrderRow>(
        "INSERT INTO orders (user_id, symbol, side, quantity)
         VALUES ($1, $2, $3, $4)
         RETURNING id, user_id, symbol, side, quantity, price, status,
                   reject_reason, created_at, executed_at",
    )
    .bind(user_id)
    .bind(symbol)
    .bind(side)
    .bind(quantity)
    .fetch_one(pool)
    .await
}

pub async fn get_order(pool: &PgPool, order_id: Uuid) -> sqlx::Result<Option<OrderRow>> {
    sqlx::query_as::<_, OrderRow>(
        "SELECT id, user_id, symbol, side, quantity, price, status,
                reject_reason, created_at, executed_at
         FROM orders WHERE id = $1",
    )
    .bind(order_id)
    .fetch_optional(pool)
    .await
}

pub async fn reject_order(pool: &PgPool, order_id: Uuid, reason: &str) -> sqlx::Result<()> {
    let rows = sqlx::query(
        "UPDATE orders SET status = 'REJECTED', reject_reason = $2
         WHERE id = $1 AND status = 'PENDING'",
    )
    .bind(order_id)
    .bind(reason)
    .execute(pool)
    .await?;

    if rows.rows_affected() == 0 {
        return Err(sqlx::Error::RowNotFound);
    }
    Ok(())
}

// ── BUY transaction ──────────────────────────────────────────────────────────

pub struct BuyParams {
    pub user_id: Uuid,
    pub order_id: Uuid,
    pub symbol: String,
    pub quantity: Decimal,
    pub price: Decimal,
    pub required_cash: Decimal,
    pub cash_before: Decimal,
    pub qty_before: Decimal,
}

pub async fn execute_buy(pool: &PgPool, p: BuyParams) -> sqlx::Result<()> {
    let mut tx = pool.begin().await?;

    // Atomic deduct: WHERE clause ensures cash never goes negative even under concurrent spam.
    let rows = sqlx::query(
        "UPDATE portfolios SET cash_balance = cash_balance - $2, updated_at = NOW()
         WHERE user_id = $1 AND cash_balance >= $2",
    )
    .bind(p.user_id)
    .bind(p.required_cash)
    .execute(&mut *tx)
    .await?;

    if rows.rows_affected() == 0 {
        tx.rollback().await?;
        return Err(sqlx::Error::RowNotFound);
    }

    let cash_after = p.cash_before - p.required_cash;
    let qty_after = p.qty_before + p.quantity;

    sqlx::query(
        "INSERT INTO portfolio_assets (user_id, symbol, quantity)
         VALUES ($1, $2, $3)
         ON CONFLICT (user_id, symbol) DO UPDATE
             SET quantity = portfolio_assets.quantity + $3, updated_at = NOW()",
    )
    .bind(p.user_id)
    .bind(&p.symbol)
    .bind(p.quantity)
    .execute(&mut *tx)
    .await?;

    let rows = sqlx::query(
        "UPDATE orders SET status = 'EXECUTED', price = $2, executed_at = NOW()
         WHERE id = $1 AND status = 'PENDING'",
    )
    .bind(p.order_id)
    .bind(p.price)
    .execute(&mut *tx)
    .await?;

    if rows.rows_affected() == 0 {
        tx.rollback().await?;
        return Err(sqlx::Error::RowNotFound);
    }

    sqlx::query(
        "INSERT INTO portfolio_balance_histories
             (user_id, order_id, event_type, cash_before, cash_after,
              asset_symbol, qty_before, qty_after, price)
         VALUES ($1, $2, 'BUY', $3, $4, $5, $6, $7, $8)",
    )
    .bind(p.user_id)
    .bind(p.order_id)
    .bind(p.cash_before)
    .bind(cash_after)
    .bind(&p.symbol)
    .bind(p.qty_before)
    .bind(qty_after)
    .bind(p.price)
    .execute(&mut *tx)
    .await?;

    tx.commit().await?;
    Ok(())
}

// ── SELL transaction ─────────────────────────────────────────────────────────

pub struct SellParams {
    pub user_id: Uuid,
    pub order_id: Uuid,
    pub symbol: String,
    pub quantity: Decimal,
    pub price: Decimal,
    pub proceeds: Decimal,
    pub cash_before: Decimal,
    pub qty_before: Decimal,
}

pub async fn execute_sell(pool: &PgPool, p: SellParams) -> sqlx::Result<()> {
    let mut tx = pool.begin().await?;

    let qty_after = p.qty_before - p.quantity;
    let cash_after = p.cash_before + p.proceeds;

    // Atomic deduct: WHERE clause ensures quantity never goes negative even under concurrent spam.
    let rows = if qty_after == Decimal::ZERO {
        sqlx::query(
            "DELETE FROM portfolio_assets WHERE user_id = $1 AND symbol = $2 AND quantity >= $3",
        )
        .bind(p.user_id)
        .bind(&p.symbol)
        .bind(p.quantity)
        .execute(&mut *tx)
        .await?
    } else {
        sqlx::query(
            "UPDATE portfolio_assets SET quantity = quantity - $3, updated_at = NOW()
             WHERE user_id = $1 AND symbol = $2 AND quantity >= $3",
        )
        .bind(p.user_id)
        .bind(&p.symbol)
        .bind(p.quantity)
        .execute(&mut *tx)
        .await?
    };

    if rows.rows_affected() == 0 {
        tx.rollback().await?;
        return Err(sqlx::Error::RowNotFound);
    }

    sqlx::query("UPDATE portfolios SET cash_balance = $2, updated_at = NOW() WHERE user_id = $1")
        .bind(p.user_id)
        .bind(cash_after)
        .execute(&mut *tx)
        .await?;

    let rows = sqlx::query(
        "UPDATE orders SET status = 'EXECUTED', price = $2, executed_at = NOW()
         WHERE id = $1 AND status = 'PENDING'",
    )
    .bind(p.order_id)
    .bind(p.price)
    .execute(&mut *tx)
    .await?;

    if rows.rows_affected() == 0 {
        tx.rollback().await?;
        return Err(sqlx::Error::RowNotFound);
    }

    sqlx::query(
        "INSERT INTO portfolio_balance_histories
             (user_id, order_id, event_type, cash_before, cash_after,
              asset_symbol, qty_before, qty_after, price)
         VALUES ($1, $2, 'SELL', $3, $4, $5, $6, $7, $8)",
    )
    .bind(p.user_id)
    .bind(p.order_id)
    .bind(p.cash_before)
    .bind(cash_after)
    .bind(&p.symbol)
    .bind(p.qty_before)
    .bind(qty_after)
    .bind(p.price)
    .execute(&mut *tx)
    .await?;

    tx.commit().await?;
    Ok(())
}

// ── Balance history ───────────────────────────────────────────────────────────

#[derive(FromRow)]
pub struct BalanceHistoryRow {
    pub id: Uuid,
    pub order_id: Option<Uuid>,
    pub event_type: String,
    pub cash_before: Decimal,
    pub cash_after: Decimal,
    pub asset_symbol: Option<String>,
    pub qty_before: Option<Decimal>,
    pub qty_after: Option<Decimal>,
    pub price: Option<Decimal>,
    pub created_at: DateTime<Utc>,
}

pub async fn get_balance_history(
    pool: &PgPool,
    user_id: Uuid,
    limit: i64,
) -> sqlx::Result<Vec<BalanceHistoryRow>> {
    sqlx::query_as::<_, BalanceHistoryRow>(
        "SELECT id, order_id, event_type, cash_before, cash_after,
                asset_symbol, qty_before, qty_after, price, created_at
         FROM portfolio_balance_histories
         WHERE user_id = $1
         ORDER BY created_at DESC
         LIMIT $2",
    )
    .bind(user_id)
    .bind(limit)
    .fetch_all(pool)
    .await
}
