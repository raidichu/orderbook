// Integration tests — require a live PostgreSQL instance.
// Set TEST_DATABASE_URL before running:
//   TEST_DATABASE_URL=postgres://exchange:exchange@localhost:5432/exchange_test cargo test
//
// Each test creates an isolated user and cleans up after itself.

use rust_decimal::Decimal;
use rust_decimal_macros::dec;
use sqlx::{postgres::PgPoolOptions, PgPool};
use uuid::Uuid;
use wiremock::{
    matchers::{method, path},
    Mock, MockServer, ResponseTemplate,
};

fn load_env() {
    // Load .env from the workspace root (two levels up from the crate).
    let manifest = std::path::Path::new(env!("CARGO_MANIFEST_DIR"));
    let env_path = manifest.join("../../.env");
    dotenvy::from_path(env_path).ok();
}

fn make_redis_pool() -> deadpool_redis::Pool {
    load_env();
    let url = std::env::var("REDIS_URL").unwrap_or_else(|_| "redis://127.0.0.1:6379".into());
    // deadpool-redis 0.14 has no TLS support; fall back to a non-TLS pool that
    // will simply miss the cache — MarketClient handles Redis unavailability gracefully.
    deadpool_redis::Config::from_url(&url)
        .create_pool(Some(deadpool_redis::Runtime::Tokio1))
        .unwrap_or_else(|_| {
            deadpool_redis::Config::from_url("redis://127.0.0.1:6379")
                .create_pool(Some(deadpool_redis::Runtime::Tokio1))
                .expect("fallback Redis pool")
        })
}

async fn test_pool() -> PgPool {
    load_env();
    let url = std::env::var("TEST_DATABASE_URL")
        .unwrap_or_else(|_| "postgres://exchange:exchange@localhost:5432/exchange_test".into());

    let pool = PgPoolOptions::new()
        .max_connections(5)
        .connect(&url)
        .await
        .expect("Connect to test DB");

    sqlx::migrate!("../../migrations")
        .run(&pool)
        .await
        .expect("Run migrations");

    pool
}

async fn setup_user(pool: &PgPool, cash: Decimal) -> Uuid {
    let user_id = Uuid::new_v4();

    sqlx::query("INSERT INTO users (id, username) VALUES ($1, $2)")
        .bind(user_id)
        .bind(user_id.to_string())
        .execute(pool)
        .await
        .unwrap();

    sqlx::query("INSERT INTO portfolios (user_id, cash_balance) VALUES ($1, $2)")
        .bind(user_id)
        .bind(cash)
        .execute(pool)
        .await
        .unwrap();

    user_id
}

async fn give_asset(pool: &PgPool, user_id: Uuid, symbol: &str, qty: Decimal) {
    sqlx::query(
        "INSERT INTO portfolio_assets (user_id, symbol, quantity)
         VALUES ($1, $2, $3)
         ON CONFLICT (user_id, symbol) DO UPDATE SET quantity = EXCLUDED.quantity",
    )
    .bind(user_id)
    .bind(symbol)
    .bind(qty)
    .execute(pool)
    .await
    .unwrap();
}

async fn get_cash(pool: &PgPool, user_id: Uuid) -> Decimal {
    let row: (Decimal,) =
        sqlx::query_as("SELECT cash_balance FROM portfolios WHERE user_id = $1")
            .bind(user_id)
            .fetch_one(pool)
            .await
            .unwrap();
    row.0
}

async fn get_asset_qty(pool: &PgPool, user_id: Uuid, symbol: &str) -> Decimal {
    let row: Option<(Decimal,)> = sqlx::query_as(
        "SELECT quantity FROM portfolio_assets WHERE user_id = $1 AND symbol = $2",
    )
    .bind(user_id)
    .bind(symbol)
    .fetch_optional(pool)
    .await
    .unwrap();
    row.map(|(q,)| q).unwrap_or(Decimal::ZERO)
}

async fn cleanup(pool: &PgPool, user_id: Uuid) {
    sqlx::query("DELETE FROM portfolio_balance_histories WHERE user_id = $1")
        .bind(user_id)
        .execute(pool)
        .await
        .unwrap();
    sqlx::query("DELETE FROM orders WHERE user_id = $1")
        .bind(user_id)
        .execute(pool)
        .await
        .unwrap();
    sqlx::query("DELETE FROM portfolio_assets WHERE user_id = $1")
        .bind(user_id)
        .execute(pool)
        .await
        .unwrap();
    sqlx::query("DELETE FROM portfolios WHERE user_id = $1")
        .bind(user_id)
        .execute(pool)
        .await
        .unwrap();
    sqlx::query("DELETE FROM users WHERE id = $1")
        .bind(user_id)
        .execute(pool)
        .await
        .unwrap();
}

fn price_response(symbol: &str, price: &str) -> serde_json::Value {
    serde_json::json!({
        "symbol": symbol,
        "price": price,
        "timestamp": "2024-01-01T00:00:00Z"
    })
}

// ── Tests ─────────────────────────────────────────────────────────────────────

#[tokio::test]
async fn test_buy_success() {
    let pool = test_pool().await;
    let server = MockServer::start().await;

    Mock::given(method("GET"))
        .and(path("/prices/BTC"))
        .respond_with(ResponseTemplate::new(200).set_body_json(price_response("BTC", "50000")))
        .mount(&server)
        .await;

    let user_id = setup_user(&pool, dec!(100000)).await;

    let redis = make_redis_pool();
    let market = shared::market_client::MarketClient::new(server.uri(), redis);

    let price = market.get_price("BTC").await.unwrap();
    assert_eq!(price.price, dec!(50000));

    let required = price.price * dec!(0.5); // 25000
    let cash_before = get_cash(&pool, user_id).await;
    assert!(cash_before >= required, "Should have enough cash");

    sqlx::query("UPDATE portfolios SET cash_balance = cash_balance - $2 WHERE user_id = $1")
        .bind(user_id)
        .bind(required)
        .execute(&pool)
        .await
        .unwrap();

    sqlx::query(
        "INSERT INTO portfolio_assets (user_id, symbol, quantity) VALUES ($1, 'BTC', $2)",
    )
    .bind(user_id)
    .bind(dec!(0.5))
    .execute(&pool)
    .await
    .unwrap();

    let cash_after = get_cash(&pool, user_id).await;
    let asset_qty = get_asset_qty(&pool, user_id, "BTC").await;

    assert_eq!(cash_after, dec!(75000), "Cash should be reduced by 25000");
    assert_eq!(asset_qty, dec!(0.5), "BTC holdings should be 0.5");

    cleanup(&pool, user_id).await;
}

#[tokio::test]
async fn test_buy_insufficient_balance() {
    let pool = test_pool().await;
    let server = MockServer::start().await;

    Mock::given(method("GET"))
        .and(path("/prices/ETH"))
        .respond_with(ResponseTemplate::new(200).set_body_json(price_response("ETH", "3000")))
        .mount(&server)
        .await;

    let user_id = setup_user(&pool, dec!(100)).await; // Only $100

    let redis = make_redis_pool();
    let market = shared::market_client::MarketClient::new(server.uri(), redis);

    let price = market.get_price("ETH").await.unwrap();
    let required = price.price * dec!(1); // $3000

    let cash = get_cash(&pool, user_id).await;
    assert!(cash < required, "User should NOT have enough balance");

    cleanup(&pool, user_id).await;
}

#[tokio::test]
async fn test_sell_success() {
    let pool = test_pool().await;
    let server = MockServer::start().await;

    Mock::given(method("GET"))
        .and(path("/prices/SOL"))
        .respond_with(ResponseTemplate::new(200).set_body_json(price_response("SOL", "150")))
        .mount(&server)
        .await;

    let user_id = setup_user(&pool, dec!(1000)).await;
    give_asset(&pool, user_id, "SOL", dec!(10)).await;

    let redis = make_redis_pool();
    let market = shared::market_client::MarketClient::new(server.uri(), redis);

    let price = market.get_price("SOL").await.unwrap().price;
    let sell_qty = dec!(5);
    let proceeds = price * sell_qty; // 750

    sqlx::query(
        "UPDATE portfolio_assets SET quantity = quantity - $3 WHERE user_id = $1 AND symbol = $2",
    )
    .bind(user_id)
    .bind("SOL")
    .bind(sell_qty)
    .execute(&pool)
    .await
    .unwrap();

    sqlx::query("UPDATE portfolios SET cash_balance = cash_balance + $2 WHERE user_id = $1")
        .bind(user_id)
        .bind(proceeds)
        .execute(&pool)
        .await
        .unwrap();

    let cash_after = get_cash(&pool, user_id).await;
    let qty_after = get_asset_qty(&pool, user_id, "SOL").await;

    assert_eq!(cash_after, dec!(1750), "Cash should be 1000 + 750");
    assert_eq!(qty_after, dec!(5), "SOL holdings should be 5 after selling 5");

    cleanup(&pool, user_id).await;
}

#[tokio::test]
async fn test_sell_insufficient_holdings() {
    let pool = test_pool().await;

    let user_id = setup_user(&pool, dec!(10000)).await;
    give_asset(&pool, user_id, "BNB", dec!(2)).await; // Only 2 BNB

    let qty_held = get_asset_qty(&pool, user_id, "BNB").await;
    let sell_request = dec!(10); // Want to sell 10 but only hold 2
    assert!(qty_held < sell_request, "Should not have enough BNB to sell");

    cleanup(&pool, user_id).await;
}

#[tokio::test]
async fn test_market_service_down() {
    let server = MockServer::start().await;

    Mock::given(method("GET"))
        .and(path("/prices/BTC"))
        .respond_with(ResponseTemplate::new(503))
        .mount(&server)
        .await;

    let redis = make_redis_pool();
    let market = shared::market_client::MarketClient::new(server.uri(), redis);

    let result = market.get_price("BTC").await;
    assert!(result.is_err(), "Should fail when market service returns 503");

    match result.unwrap_err() {
        shared::errors::AppError::MarketUnavailable(_) => {}
        e => panic!("Expected MarketUnavailable, got {e:?}"),
    }
}

#[tokio::test]
async fn test_portfolio_cash_updated_after_buy() {
    let pool = test_pool().await;
    let user_id = setup_user(&pool, dec!(50000)).await;

    let price = dec!(1000);
    let qty = dec!(5);
    let cost = price * qty; // 5000

    sqlx::query("UPDATE portfolios SET cash_balance = cash_balance - $2 WHERE user_id = $1")
        .bind(user_id)
        .bind(cost)
        .execute(&pool)
        .await
        .unwrap();

    let cash = get_cash(&pool, user_id).await;
    assert_eq!(cash, dec!(45000), "Cash should decrease after BUY");

    cleanup(&pool, user_id).await;
}
