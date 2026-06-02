FROM rust:1.80-alpine AS builder
RUN apk add --no-cache musl-dev pkgconfig openssl-dev openssl-libs-static
WORKDIR /app
COPY Cargo.toml Cargo.lock ./
COPY crates/shared/Cargo.toml crates/shared/Cargo.toml
COPY crates/market-service/Cargo.toml crates/market-service/Cargo.toml
COPY crates/portfolio-service/Cargo.toml crates/portfolio-service/Cargo.toml
COPY crates/audit-service/Cargo.toml crates/audit-service/Cargo.toml
# Dummy source files to cache dependencies
RUN mkdir -p crates/shared/src && echo "pub fn _dummy() {}" > crates/shared/src/lib.rs
RUN mkdir -p crates/market-service/src && echo "fn main() {}" > crates/market-service/src/main.rs
RUN mkdir -p crates/portfolio-service/src && echo "fn main() {}" > crates/portfolio-service/src/main.rs
RUN mkdir -p crates/audit-service/src && echo "fn main() {}" > crates/audit-service/src/main.rs
RUN cargo build --release --bin market-service 2>/dev/null || true
# Real source
COPY crates/shared/src crates/shared/src
COPY crates/market-service/src crates/market-service/src
RUN touch crates/shared/src/lib.rs crates/market-service/src/main.rs
RUN cargo build --release --bin market-service

FROM alpine:3.20
RUN apk add --no-cache libgcc
COPY --from=builder /app/target/release/market-service /usr/local/bin/
EXPOSE 3001
CMD ["market-service"]
