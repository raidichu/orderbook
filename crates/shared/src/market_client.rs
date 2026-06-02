use crate::{errors::AppError, types::PriceInfo};
use chrono::Utc;
use deadpool_redis::{redis::AsyncCommands, Pool as RedisPool};
use rust_decimal::Decimal;
use std::str::FromStr;

pub struct MarketClient {
    http: reqwest::Client,
    base_url: String,
    redis: RedisPool,
}

impl MarketClient {
    pub fn new(base_url: String, redis: RedisPool) -> Self {
        Self {
            http: reqwest::Client::new(),
            base_url,
            redis,
        }
    }

    pub fn redis(&self) -> &RedisPool {
        &self.redis
    }

    pub async fn get_price(&self, symbol: &str) -> Result<PriceInfo, AppError> {
        let cache_key = format!("price:{}", symbol.to_uppercase());

        // Try Redis cache first
        if let Ok(mut conn) = self.redis.get().await {
            if let Ok(cached) = conn.get::<&str, String>(cache_key.as_str()).await {
                if let Ok(price) = Decimal::from_str(&cached) {
                    return Ok(PriceInfo {
                        symbol: symbol.to_uppercase(),
                        price,
                        timestamp: Utc::now(),
                    });
                }
            }
        }

        // Cache miss — call market-service
        let url = format!("{}/prices/{}", self.base_url, symbol.to_uppercase());
        let resp = self
            .http
            .get(&url)
            .send()
            .await
            .map_err(|e| AppError::MarketUnavailable(e.to_string()))?;

        if !resp.status().is_success() {
            return Err(AppError::MarketUnavailable(format!(
                "market-service returned {}",
                resp.status()
            )));
        }

        let info: PriceInfo = resp
            .json()
            .await
            .map_err(|e| AppError::MarketUnavailable(e.to_string()))?;

        // Populate cache (best-effort, 5 s TTL)
        if let Ok(mut conn) = self.redis.get().await {
            let _: Result<(), _> = conn
                .set_ex(cache_key.as_str(), info.price.to_string(), 5u64)
                .await;
        }

        Ok(info)
    }
}
