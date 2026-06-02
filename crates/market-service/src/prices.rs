use deadpool_redis::{redis::AsyncCommands, Pool};
use rand::Rng;
use rust_decimal::prelude::ToPrimitive;
use rust_decimal::Decimal;
use rust_decimal_macros::dec;
use std::collections::HashMap;
use std::str::FromStr;
use tokio::time::{interval, Duration};

pub fn base_prices() -> HashMap<&'static str, Decimal> {
    HashMap::from([
        ("BTC", dec!(65000.0)),
        ("ETH", dec!(3100.0)),
        ("SOL", dec!(145.0)),
        ("BNB", dec!(580.0)),
        ("USDT", dec!(1.0)),
    ])
}

pub fn symbols() -> Vec<&'static str> {
    vec!["BTC", "ETH", "SOL", "BNB", "USDT"]
}

/// Runs forever, writing randomised prices to Redis every 3 s.
pub async fn price_refresher(pool: Pool) {
    let mut ticker = interval(Duration::from_secs(3));

    loop {
        ticker.tick().await;

        // Compute all prices synchronously (no await) so ThreadRng is not held across suspensions.
        let prices: Vec<(String, String)> = {
            let mut rng = rand::thread_rng();
            base_prices()
                .into_iter()
                .map(|(sym, base)| {
                    let factor = 1.0 + rng.gen_range(-0.01f64..0.01f64);
                    let new_price =
                        Decimal::from_str(&(base.to_f64().unwrap_or(1.0) * factor).to_string())
                            .unwrap_or(base);
                    (format!("price:{sym}"), new_price.to_string())
                })
                .collect()
        };

        let mut conn = match pool.get().await {
            Ok(c) => c,
            Err(e) => {
                tracing::warn!("Redis unavailable for price refresh: {e}");
                continue;
            }
        };

        for (key, val) in &prices {
            let _: Result<(), _> = conn.set_ex(key.as_str(), val.as_str(), 10u64).await;
        }

        tracing::debug!("Prices refreshed");
    }
}
