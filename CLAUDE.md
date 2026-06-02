# Mini Exchange Portfolio System — Claude Code Context

## Project Overview

A Rust microservices trading platform. Three services communicate over HTTP, share PostgreSQL and Redis.

```
order-book/
├── crates/
│   ├── shared/            # Types, AppError, MarketClient (Redis cache-aside)
│   ├── market-service/    # Port 3001 — mock prices via Redis background task
│   ├── portfolio-service/ # Port 3002 — orders, balances, BUY/SELL execution
│   └── audit-service/     # Port 3003 — append-only event log
├── migrations/            # 5 SQLx migration files (run by portfolio + audit services)
├── docker/                # Per-service Dockerfiles
└── docker-compose.yml
```

## Key Architectural Decisions

- **All DB mutations in `sqlx::Transaction`** — BUY/SELL update portfolios, assets, orders, and `portfolio_balance_histories` atomically.
- **Redis cache-aside for prices** — `MarketClient` checks `price:{SYMBOL}` (5s TTL) before calling market-service HTTP. Portfolio reads invalidate `portfolio:{userId}` after trades.
- **Audit events are fire-and-forget** — `audit_client::emit` does not block order execution if audit-service is down.
- **`portfolio_balance_histories`** — append-only ledger row written in the same transaction as every trade, enabling point-in-time balance queries without replaying audit events.

## Build & Run

```bash
# All services + infra
docker compose up --build

# Local dev (requires .env with DATABASE_URL, REDIS_URL)
cargo run -p market-service
cargo run -p portfolio-service
cargo run -p audit-service
```

## Testing

```bash
# Requires TEST_DATABASE_URL env var pointing at an empty/test Postgres DB
TEST_DATABASE_URL=postgres://exchange:exchange@localhost:5432/exchange_test \
  cargo test --workspace
```

Tests use `wiremock` to mock the market-service HTTP endpoint.

## Database

PostgreSQL 16. Tables: `users`, `portfolios`, `portfolio_assets`, `orders`, `audit_events`, `portfolio_balance_histories`.

Migrations are in `migrations/` and run automatically at startup via `sqlx::migrate!("../../migrations")`.

## Crate Dependency Graph

```
market-service  ──► shared
audit-service   ──► shared
portfolio-service ─► shared
```

`shared` exports: `types`, `errors::AppError`, `market_client::MarketClient`.

## Mandatory SQL Patterns

### 1 — Balance / quantity deductions must be atomic
Never compute the new value in application code and write it back. The `UPDATE` must own the arithmetic AND the guard in a single statement so no concurrent request can interleave:

```sql
-- CORRECT: atomic check-and-deduct, 0 rows affected = insufficient funds
UPDATE portfolios
   SET cash_balance = cash_balance - $2, updated_at = NOW()
 WHERE user_id = $1 AND cash_balance >= $2;

-- WRONG: application reads cash, subtracts, writes back — race window exists
UPDATE portfolios SET cash_balance = $2 WHERE user_id = $1;
```

Always check `rows.rows_affected() == 0` and rollback the transaction if it fires.

### 2 — State transitions must guard the old state
Every `UPDATE` that changes a status column, boolean flag, or lifecycle field **must** include `AND <column> = '<expected_old_value>'` in the WHERE clause. This makes the transition idempotent and prevents double-execution under concurrent requests:

```sql
-- CORRECT: only PENDING → EXECUTED transition is allowed
UPDATE orders
   SET status = 'EXECUTED', price = $2, executed_at = NOW()
 WHERE id = $1 AND status = 'PENDING';

-- WRONG: blindly overwrites any status
UPDATE orders SET status = 'EXECUTED' WHERE id = $1;
```

Again check `rows_affected() == 0` and rollback if the guard fires (order was already EXECUTED or REJECTED).

These two rules apply to **every** `UPDATE` in `db.rs`. No exceptions.

## Common Pitfalls

- Do **not** use `futures::executor::block_on` inside Tokio async handlers — use `.await` with `for` loops instead of iterator `.map` closures.
- `sqlx::query_as!` macro path is relative to workspace root — migration path in `sqlx::migrate!` must be `"../../migrations"` from inside a crate.
- `deadpool_redis::Pool::get()` returns a connection, not a future for a value — call `.get().await` then `.get::<_, T>(&key).await` on the connection.
