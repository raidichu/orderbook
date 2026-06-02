# AI Usage Documentation

## Tools Used

- **Claude Code (claude-sonnet-4-6)** via the Claude Code CLI / VSCode extension
  - Used as the primary AI coding agent throughout the entire project

---

## Development Session Overview

This project was built end-to-end in a single Claude Code session. The AI agent was used to:

1. **Design the system architecture** — proposed microservice split, database schema, Redis key patterns, and technology stack choices
2. **Scaffold the workspace** — Cargo workspace, crate structure, Dockerfiles, docker-compose.yml
3. **Implement all service code** — shared crate, market-service, audit-service, portfolio-service
4. **Write database migrations** — 5 SQL files including the `portfolio_balance_histories` ledger table
5. **Write integration tests** — using `wiremock` for market-service mocking
6. **Write documentation** — README.md, CLAUDE.md, AI_USAGE.md

---

## Key Prompts

| Prompt (paraphrased) | What the AI did |
|---|---|
| *"Plan the system: Rust, PostgreSQL, Redis, Docker Compose"* | Designed full architecture, service responsibilities, DB schema, Redis patterns, technology choices |
| *"Do we need a portfolio_balance_histories table?"* | Immediately recognized the value, designed the schema with point-in-time balance lookup in mind |
| *"Build the complete system following the approved plan"* | Generated all source files, migrations, tests, docs |

---

## Tasks Delegated to AI

| Task | Delegation Level |
|---|---|
| Architecture design | Fully delegated — AI proposed microservice split, DB schema, Redis TTLs |
| Workspace scaffold (Cargo.toml, Dockerfiles) | Fully delegated |
| `shared` crate (types, errors, market_client) | Fully delegated |
| `market-service` (price refresher, routes) | Fully delegated |
| `audit-service` | Fully delegated |
| `portfolio-service` (order execution, DB transactions) | Fully delegated with review |
| Integration tests | Fully delegated |
| README + documentation | Fully delegated |

---

## Accepted vs. Modified

### Accepted as-is

- Database schema design (all 5 tables, indexes)
- `shared/errors.rs` — `AppError` with `IntoResponse` impl
- `shared/types.rs` — all domain types
- `market-service` price refresh background task
- `audit-service` routes and DB queries
- Docker Compose configuration with healthchecks
- SQL migrations

### Modified After Review

- **`routes.rs` (portfolio-service)**: The AI initially used `futures::executor::block_on` inside an async function to fetch asset prices — this is incorrect in a Tokio context and would cause a panic. It was replaced with a proper sequential async loop.

- **`market_client.rs`**: The AI initially did not expose the Redis pool from `MarketClient`. A `pub fn redis()` getter was added when the portfolio-service needed to invalidate portfolio cache keys.

- **`order.rs` cache invalidation**: The AI used `state.market.redis_pool().await` (incorrect — not an async method). Fixed to `state.market.redis().get().await`.

---

## Example of Incorrect AI Output

### Problem

In the initial `get_portfolio` route, the AI generated:

```rust
let assets_with_prices: Vec<AssetHolding> = assets
    .into_iter()
    .map(|mut a| {
        if let Ok(info) = futures::executor::block_on(state.market.get_price(&a.symbol)) {
            a.current_price = Some(info.price);
            a.value = Some(info.price * a.quantity);
        }
        a
    })
    .collect();
```

### Why It Was Wrong

`futures::executor::block_on` cannot be called inside a Tokio async runtime — it will panic with *"Cannot start a runtime from within a runtime"*. This is a classic mistake when mixing sync iterator combinators with async operations in Rust.

### How It Was Fixed

The `map` iterator was replaced with a sequential `for` loop using `.await`:

```rust
for a in raw_assets {
    let price_info = state.market.get_price(&a.symbol).await.ok();
    let current_price = price_info.as_ref().map(|p| p.price);
    let value = current_price.map(|p| p * a.quantity);
    if let Some(v) = value { total_value += v; }
    assets_with_prices.push(AssetHolding {
        symbol: a.symbol,
        quantity: a.quantity,
        current_price,
        value,
    });
}
```

This is the correct Rust async pattern: async operations cannot be used inside synchronous iterator closures.

---

## Observations

- The AI was strongest at **boilerplate generation** (Cargo.toml, Dockerfiles, migration SQL, error types) where it produced correct output on the first try.
- The AI required **human review** for async correctness — mixing sync and async Rust is a subtle area that benefits from careful inspection.
- The **architecture suggestions** (adding `portfolio_balance_histories`, Redis cache-aside pattern, `sqlx::Transaction` for atomicity) were genuinely valuable and adopted without modification.
