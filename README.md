# Mini Exchange Portfolio System

A simplified trading platform backend built in Rust, demonstrating microservices architecture with PostgreSQL, Redis, and Docker Compose.

## Architecture

```
┌─────────────────────────────────────────────────────────────┐
│                        Client / Tests                        │
└──────────────┬──────────────────┬───────────────────────────┘
               │                  │
        :3002  │           :3001  │                   :3003
┌──────────────▼──────┐  ┌───────▼──────┐  ┌─────────────────┐
│  portfolio-service  │  │market-service│  │  audit-service  │
│  (orders, balances) │  │(price feed)  │  │  (event log)    │
└──────────┬──────────┘  └──────┬───────┘  └────────┬────────┘
           │ HTTP                │ Redis              │
           │                     ▼                    │
           │             ┌──────────────┐             │
           │             │   Redis 7    │             │
           │             │price:{SYM}   │             │
           │             └──────────────┘             │
           │                                          │
           └──────────────┬───────────────────────────┘
                          ▼
                  ┌──────────────┐
                  │ PostgreSQL 16│
                  │ users        │
                  │ portfolios   │
                  │ orders       │
                  │ audit_events │
                  │ bal_hist..   │
                  └──────────────┘
```

## Services

| Service | Port | Responsibility |
|---|---|---|
| `market-service` | 3001 | Serves mocked prices (random walk), backed by Redis |
| `portfolio-service` | 3002 | Handles orders, balances, trade execution |
| `audit-service` | 3003 | Append-only audit event log |

## Technology Stack

- **Rust** + **Tokio** + **Axum 0.7** — async web services
- **SQLx 0.7** — async PostgreSQL with compile-time query checks
- **deadpool-redis** — pooled async Redis client
- **reqwest** — HTTP client for service-to-service calls
- **Docker Compose** — local orchestration

## Quick Start

### Prerequisites
- Docker and Docker Compose v2

### Run

```bash
git clone <repo>
cd order-book
cp .env.example .env
docker compose up --build
```

All three services start automatically. PostgreSQL migrations run on startup.

### Seed user ID

The portfolio-service prints the default user ID on startup:

```
INFO portfolio-service: Default user id: <UUID>
```

Copy this UUID for the curl commands below.

## API Reference

### Market Service (port 3001)

```bash
# List tradeable symbols
curl http://localhost:3001/symbols

# All current prices
curl http://localhost:3001/prices

# Price for a specific symbol
curl http://localhost:3001/prices/BTC
```

### Portfolio Service (port 3002)

```bash
USER_ID=<paste-from-logs>

# View portfolio
curl http://localhost:3002/portfolio/$USER_ID

# Place a BUY order
curl -X POST http://localhost:3002/orders \
  -H "Content-Type: application/json" \
  -d "{\"userId\":\"$USER_ID\",\"symbol\":\"BTC\",\"side\":\"BUY\",\"quantity\":\"0.1\"}"

# Place a SELL order
curl -X POST http://localhost:3002/orders \
  -H "Content-Type: application/json" \
  -d "{\"userId\":\"$USER_ID\",\"symbol\":\"BTC\",\"side\":\"SELL\",\"quantity\":\"0.05\"}"

# Get order details
curl http://localhost:3002/orders/<ORDER_ID>

# Balance history
curl "http://localhost:3002/portfolio/$USER_ID/history?limit=10"
```

### Audit Service (port 3003)

```bash
# View audit trail for a user
curl http://localhost:3003/events/$USER_ID
```

## Running Tests

### Prerequisites
- PostgreSQL running locally (or via Docker Compose)
- Create test database: `createdb exchange_test`

```bash
# Copy env
cp .env.example .env

# Run all tests
TEST_DATABASE_URL=postgres://exchange:exchange@localhost:5432/exchange_test \
  cargo test --workspace

# Run with output
cargo test --workspace -- --nocapture
```

### Test Coverage

| Test | Scenario |
|---|---|
| `test_buy_success` | Successful BUY reduces cash, increases asset |
| `test_buy_insufficient_balance` | BUY with too little cash → rejected |
| `test_sell_success` | Successful SELL increases cash, reduces asset |
| `test_sell_insufficient_holdings` | SELL more than held → rejected |
| `test_market_service_down` | Market returns 503 → `MarketUnavailable` error |
| `test_portfolio_cash_updated_after_buy` | Portfolio cash consistency after trade |

## Environment Variables

| Variable | Default | Description |
|---|---|---|
| `DATABASE_URL` | — | PostgreSQL connection string |
| `REDIS_URL` | `redis://localhost:6379` | Redis connection string |
| `MARKET_SERVICE_URL` | `http://localhost:3001` | Market service base URL |
| `AUDIT_SERVICE_URL` | `http://localhost:3003` | Audit service base URL |
| `MARKET_SERVICE_PORT` | `3001` | Market service listen port |
| `PORTFOLIO_SERVICE_PORT` | `3002` | Portfolio service listen port |
| `AUDIT_SERVICE_PORT` | `3003` | Audit service listen port |
| `RUST_LOG` | `info` | Log level |

## Order Execution Flow

```
POST /orders
  ├── Validate request
  ├── INSERT order (status=PENDING)
  ├── Emit ORDER_CREATED → audit-service
  ├── Fetch price (Redis cache → market-service)
  │     └── If unavailable → REJECTED + emit ORDER_REJECTED
  ├── BUY path
  │     ├── Check cash balance
  │     └── If insufficient → REJECTED + emit ORDER_REJECTED
  │         Else → DB transaction:
  │               UPDATE portfolios (cash - cost)
  │               UPSERT portfolio_assets (qty + amount)
  │               UPDATE orders (status=EXECUTED)
  │               INSERT portfolio_balance_histories
  └── SELL path
        ├── Check asset holdings
        └── If insufficient → REJECTED + emit ORDER_REJECTED
            Else → DB transaction:
                  UPDATE portfolio_assets (qty - amount)
                  UPDATE portfolios (cash + proceeds)
                  UPDATE orders (status=EXECUTED)
                  INSERT portfolio_balance_histories
```
