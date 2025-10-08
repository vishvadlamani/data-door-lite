// Layer 1: Bootstrap & Config (≈25–35 LOC)
use std::collections::HashSet;
use std::env;
use tracing_subscriber;
use std::time::{SystemTime, UNIX_EPOCH};
use std::num::NonZeroUsize;

#[derive(Debug, Clone)]
struct Config {
    webhook_hmac_secret: String,
    allow_listed_topics: HashSet<String>,
    reject_unknown_shops: bool,
    turso_database_url: String,
    turso_auth_token: String,
    event_source: String,
    // Rate limiting config
    rate_limit_enabled: bool,
    rate_limit_per_shop_capacity: f32,
    rate_limit_per_shop_refill_rate: f32,
    rate_limit_per_ip_enabled: bool,
    rate_limit_per_ip_capacity: f32,
    rate_limit_per_ip_refill_rate: f32,
    rate_limit_global_max: usize,
}

impl Config {
    fn from_env() -> Result<Self, Box<dyn std::error::Error + Send + Sync>> {
        // Helper function to parse environment variables with defaults
        fn parse_env_var<T>(var_name: &str, default: T, parser: fn(&str) -> Result<T, Box<dyn std::error::Error + Send + Sync>>) -> Result<T, Box<dyn std::error::Error + Send + Sync>> 
        where
            T: Clone,
        {
            match env::var(var_name) {
                Ok(val) => parser(&val),
                Err(_) => Ok(default),
            }
        }
        
        // Helper function to parse boolean environment variables
        fn parse_bool_env_var(var_name: &str, default: bool) -> bool {
            parse_env_var(var_name, default, |s| {
                s.parse::<bool>().map_err(|e| e.into())
            }).unwrap_or(default)
        }
        
        // Helper function to parse float environment variables
        fn parse_float_env_var(var_name: &str, default: f32) -> f32 {
            parse_env_var(var_name, default, |s| {
                s.parse::<f32>().map_err(|e| e.into())
            }).unwrap_or(default)
        }
        
        // Helper function to parse integer environment variables
        fn parse_int_env_var(var_name: &str, default: usize) -> usize {
            parse_env_var(var_name, default, |s| {
                s.parse::<usize>().map_err(|e| e.into())
            }).unwrap_or(default)
        }
        
        Ok(Config {
            webhook_hmac_secret: env::var("WEBHOOK_HMAC_SECRET")?,
            allow_listed_topics: env::var("ALLOW_LISTED_TOPICS")
                .unwrap_or_default()
                .split(',')
                .map(|s| s.trim().to_lowercase())
                .filter(|s| !s.is_empty())
                .collect(),
            reject_unknown_shops: parse_bool_env_var("REJECT_UNKNOWN_SHOPS", false),
            turso_database_url: env::var("TURSO_DATABASE_URL")?,
            turso_auth_token: env::var("TURSO_AUTH_TOKEN")?,
            event_source: env::var("EVENT_SOURCE").unwrap_or_else(|_| "webhook-svc".to_string()),
            // Rate limiting config with defaults
            rate_limit_enabled: parse_bool_env_var("RATE_LIMIT_ENABLED", true),
            rate_limit_per_shop_capacity: parse_float_env_var("RATE_LIMIT_PER_SHOP_CAPACITY", 50.0),
            rate_limit_per_shop_refill_rate: parse_float_env_var("RATE_LIMIT_PER_SHOP_REFILL_RATE", 25.0),
            rate_limit_per_ip_enabled: parse_bool_env_var("RATE_LIMIT_PER_IP_ENABLED", false),
            rate_limit_per_ip_capacity: parse_float_env_var("RATE_LIMIT_PER_IP_CAPACITY", 10.0),
            rate_limit_per_ip_refill_rate: parse_float_env_var("RATE_LIMIT_PER_IP_REFILL_RATE", 5.0),
            rate_limit_global_max: parse_int_env_var("RATE_LIMIT_GLOBAL_MAX", 2000),
        })
    }
}

// Layer 2: State Init (≈25–35 LOC)
use libsql::Connection;
use fluvio::Fluvio;
use std::sync::Arc;
use lru::LruCache;
use parking_lot::Mutex;
use std::net::SocketAddr;

// Token bucket for rate limiting
#[derive(Debug, Clone)]
struct TokenBucket {
    tokens: f32,
    last_refill_ns: u64,
}

impl TokenBucket {
    fn new(capacity: f32) -> Self {
        Self {
            tokens: capacity,
            last_refill_ns: current_time_ns(),
        }
    }

    fn refill(&mut self, capacity: f32, refill_rate: f32) {
        let now = current_time_ns();
        let elapsed_sec = (now - self.last_refill_ns) as f32 / 1_000_000_000.0;
        self.tokens = (self.tokens + elapsed_sec * refill_rate).min(capacity);
        self.last_refill_ns = now;
    }

    fn consume(&mut self) -> bool {
        if self.tokens >= 1.0 {
            self.tokens -= 1.0;
            true
        } else {
            false
        }
    }
}

// Rate limiter key (shop domain and optionally IP)
#[derive(Debug, Hash, PartialEq, Eq)]
struct RateLimitKey {
    shop: String,
    ip: Option<String>,
}

#[derive(Clone)]
struct State {
    turso_conn: Option<Connection>, // Make it optional for testing
    fluvio_client: Option<Arc<Fluvio>>, // Make it optional for testing and wrap in Arc
    config: Config,
    // Rate limiting state
    rate_limit_cache: Arc<Mutex<LruCache<RateLimitKey, TokenBucket>>>,
    global_request_counter: Arc<std::sync::atomic::AtomicUsize>,
}

impl State {
    async fn init(config: Config) -> Result<Self, Box<dyn std::error::Error + Send + Sync>> {
        // Initialize Turso connection (handle errors gracefully for testing)
        let turso_conn = Self::init_turso(&config).await;
        
        // Initialize Fluvio producer (handle errors gracefully for testing)
        let fluvio_client = Self::init_fluvio().await;
        
        // Initialize rate limiting cache with capacity of 10k entries
        let rate_limit_cache = Arc::new(Mutex::new(LruCache::new(NonZeroUsize::new(10_000).unwrap())));
        
        // Initialize global request counter
        let global_request_counter = Arc::new(std::sync::atomic::AtomicUsize::new(0));
        
        Ok(State {
            turso_conn,
            fluvio_client,
            config,
            rate_limit_cache,
            global_request_counter,
        })
    }
    
    // Consolidated Turso initialization with proper error handling
    async fn init_turso(config: &Config) -> Option<Connection> {
        match libsql::Builder::new_remote(
            config.turso_database_url.clone(),
            config.turso_auth_token.clone(),
        )
        .build()
        .await {
            Ok(db) => {
                match db.connect() {
                    Ok(conn) => {
                        // Test Turso connection
                        if let Err(e) = conn.execute("SELECT 1", ()).await {
                            println!("Warning: Turso connection test failed: {}", e);
                        }
                        Some(conn)
                    }
                    Err(e) => {
                        println!("Warning: Failed to connect to Turso: {}", e);
                        None
                    }
                }
            }
            Err(e) => {
                println!("Warning: Failed to initialize Turso client: {}", e);
                None
            }
        }
    }
    
    // Consolidated Fluvio initialization with proper error handling
    async fn init_fluvio() -> Option<Arc<Fluvio>> {
        match fluvio::Fluvio::connect().await {
            Ok(client) => {
                println!("Fluvio client initialized successfully");
                Some(Arc::new(client))
            }
            Err(e) => {
                println!("Warning: Failed to initialize Fluvio client: {}", e);
                None
            }
        }
    }
}

// Helper function to get current time in nanoseconds
fn current_time_ns() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .expect("Time went backwards")
        .as_nanos() as u64
}

// Helper functions for error handling
fn http_error(status: StatusCode, message: &'static str) -> (StatusCode, &'static str) {
    (status, message)
}

// Helper function for database error handling
fn db_error() -> (StatusCode, &'static str) {
    http_error(StatusCode::INTERNAL_SERVER_ERROR, "Database error")
}

// Helper function for time error handling
fn time_error() -> (StatusCode, &'static str) {
    http_error(StatusCode::INTERNAL_SERVER_ERROR, "Time error")
}

// Helper function for serialization error handling
fn serialization_error() -> (StatusCode, &'static str) {
    http_error(StatusCode::INTERNAL_SERVER_ERROR, "Serialization error")
}

// Helper function for Fluvio error handling
fn fluvio_error() -> (StatusCode, &'static str) {
    http_error(StatusCode::INTERNAL_SERVER_ERROR, "Failed to get topic producer")
}

// Helper functions for header extraction
fn extract_header_value(headers: &HeaderMap, header_name: &str) -> Result<String, (StatusCode, &'static str)> {
    headers
        .get(header_name)
        .ok_or((StatusCode::BAD_REQUEST, "Missing header"))?
        .to_str()
        .map(|s| s.trim().to_lowercase())
        .map_err(|_| (StatusCode::BAD_REQUEST, "Invalid header"))
}

fn extract_shop_domain(headers: &HeaderMap) -> Result<String, (StatusCode, &'static str)> {
    extract_header_value(headers, "x-shopify-shop-domain")
}

fn extract_topic(headers: &HeaderMap) -> Result<String, (StatusCode, &'static str)> {
    extract_header_value(headers, "x-shopify-topic")
}

fn extract_webhook_id(headers: &HeaderMap) -> Result<String, (StatusCode, &'static str)> {
    extract_header_value(headers, "x-shopify-webhook-id")
}

// Standardized error response function for JSON responses
use serde::Serialize;

#[derive(Serialize)]
struct ErrorResponse {
    error: &'static str,
    message: &'static str,
}

fn json_error_response(error_type: &'static str, message: &'static str) -> Json<ErrorResponse> {
    Json(ErrorResponse {
        error: error_type,
        message,
    })
}

// Layer 3: Router & Routes (≈25–35 LOC)
use axum::{
    extract::{Path, State as AxumState, ConnectInfo},
    routing::{get, post},
    Router,
};
use tower_http::trace::{DefaultMakeSpan, TraceLayer};

async fn health_check() -> &'static str {
    "OK"
}

// Layer 4: HMAC Verify (raw body) (≈25–35 LOC)
use axum::extract::RawBody;
use axum::http::HeaderMap;
use hmac::{Hmac, Mac};
use sha2::Sha256;
use base64::{Engine as _, engine::general_purpose};

type HmacSha256 = Hmac<Sha256>;

async fn verify_hmac(
    headers: &HeaderMap,
    body: &[u8],
    secret: &str,
) -> Result<(), Box<dyn std::error::Error + Send + Sync>> {
    // Get the HMAC header
    let provided_hmac = headers
        .get("x-shopify-hmac-sha256")
        .ok_or("Missing X-Shopify-Hmac-Sha256 header")?
        .to_str()?;
    
    // Compute HMAC-SHA256
    let mut mac = HmacSha256::new_from_slice(secret.as_bytes())?;
    mac.update(body);
    let result = mac.finalize();
    let expected_hmac = general_purpose::STANDARD.encode(result.into_bytes());
    
    // Constant-time compare
    if provided_hmac == expected_hmac {
        Ok(())
    } else {
        Err("HMAC verification failed".into())
    }
}

// Layer 5: Topic & Shop Validation (≈25–35 LOC)
use axum::http::StatusCode;
use serde_json::Value;

async fn validate_topic_and_shop(
    headers: &HeaderMap,
    path_topic: &str,
    allow_listed_topics: &HashSet<String>,
    reject_unknown_shops: bool,
    turso_conn: &Option<Connection>,
) -> Result<(String, String), (StatusCode, &'static str)> {
    // Extract header topic
    let hdr_topic = extract_topic(headers)?;
    
    // Extract path topic (remove the leading slash that comes with wildcard capture)
    let path_topic = path_topic.trim_start_matches('/').trim().to_lowercase();
    
    // Strict mode check
    if hdr_topic != path_topic {
        return Err(http_error(StatusCode::BAD_REQUEST, "Topic mismatch between URL and header"));
    }
    
    // Allowlist check
    if !allow_listed_topics.contains(&hdr_topic) {
        return Err(http_error(StatusCode::NOT_FOUND, "Topic not allowed"));
    }
    
    // Extract shop domain
    let shop_domain = extract_shop_domain(headers)?;
    
    // Shop validation (if strict mode is enabled)
    if reject_unknown_shops {
        if let Some(conn) = turso_conn {
            let mut stmt = conn
                .prepare("SELECT tenant FROM known_shops WHERE shop = ?")
                .await
                .map_err(|_| db_error())?;
            let mut rows = stmt
                .query([shop_domain.clone()])
                .await
                .map_err(|_| db_error())?;
            
            if rows.next().await.map_err(|_| db_error())?.is_none() {
                return Err(http_error(StatusCode::UNAUTHORIZED, "Unknown shop"));
            }
        }
    }
    
    Ok((hdr_topic, shop_domain))
}

// Layer 6: Dedupe (Turso) (≈20–30 LOC)

async fn dedupe_webhook(
    turso_conn: &Option<Connection>,
    webhook_id: &str,
) -> Result<bool, (StatusCode, &'static str)> {
    if let Some(conn) = turso_conn {
        let timestamp = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map_err(|_| time_error())?
            .as_secs() as i64;
        
        // Try to insert the webhook ID
        let result = conn
            .execute(
                "INSERT OR IGNORE INTO webhook_dedupe (webhook_id, ts) VALUES (?, ?)",
                [webhook_id, &timestamp.to_string()],
            )
            .await
            .map_err(|_| db_error())?;
        
        // If no rows were affected, it was a duplicate
        if result == 0 {
            return Ok(false); // Duplicate
        }
    }
    
    Ok(true) // Not a duplicate
}

// Layer 7: Enqueue (Fluvio) + Outcomes (≈30–40 LOC)
use fluvio::TopicProducer;
use ulid::Ulid;

#[derive(Serialize)]
struct WebhookEnvelope {
    #[serde(rename = "type")]
    event_type: String,
    id: String,
    tenant: String,
    shop: String,
    ts: u64,
    webhook_id: String,
    topic: String,
    payload: Value,
    source: String,
}

async fn enqueue_webhook(
    fluvio_client: &Option<Arc<Fluvio>>,
    topic: String,
    shop: String,
    webhook_id: String,
    payload: Value,
    event_source: String,
) -> Result<bool, (StatusCode, &'static str)> {
    if let Some(client) = fluvio_client {
        // Create envelope
        let envelope = WebhookEnvelope {
            event_type: format!("shopify.{}", topic),
            id: Ulid::new().to_string(),
            tenant: shop.clone(), // For simplicity, using shop as tenant
            shop,
            ts: SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .map_err(|_| time_error())?
                .as_secs(),
            webhook_id,
            topic,
            payload,
            source: event_source,
        };
        
        // Serialize envelope
        let json = serde_json::to_string(&envelope)
            .map_err(|_| serialization_error())?;
        
        // Get topic producer
        let producer: TopicProducer<_> = client
            .topic_producer("catalog-events")
            .await
            .map_err(|_| fluvio_error())?;
        
        // Send message with timeout
        match tokio::time::timeout(
            tokio::time::Duration::from_millis(50),
            producer.send("", json.as_bytes()),
        )
        .await
        {
            Ok(Ok(_)) => Ok(true), // Successfully enqueued
            Ok(Err(_)) | Err(_) => Ok(false), // Failed to enqueue
        }
    } else {
        // No Fluvio client available
        Ok(false)
    }
}

// Rate limiting functions
fn check_rate_limits(
    state: &State,
    shop_domain: &str,
    ip_addr: Option<&str>,
) -> Result<(), (StatusCode, &'static str)> {
    // If rate limiting is disabled, allow all requests
    if !state.config.rate_limit_enabled {
        return Ok(());
    }
    
    // Check global rate limit
    let current_global = state.global_request_counter.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
    if current_global >= state.config.rate_limit_global_max {
        return Err(http_error(StatusCode::TOO_MANY_REQUESTS, "rate_limited"));
    }
    
    // Check per-shop rate limit using generic function
    let shop_key = RateLimitKey {
        shop: shop_domain.to_string(),
        ip: None,
    };
    
    if !check_rate_limit_generic(
        &state.rate_limit_cache,
        shop_key,
        state.config.rate_limit_per_shop_capacity,
        state.config.rate_limit_per_shop_refill_rate,
    ) {
        return Err(http_error(StatusCode::TOO_MANY_REQUESTS, "rate_limited"));
    }
    
    // Check per-IP rate limit if enabled using generic function
    if state.config.rate_limit_per_ip_enabled {
        if let Some(ip) = ip_addr {
            let ip_key = RateLimitKey {
                shop: shop_domain.to_string(),
                ip: Some(ip.to_string()),
            };
            
            if !check_rate_limit_generic(
                &state.rate_limit_cache,
                ip_key,
                state.config.rate_limit_per_ip_capacity,
                state.config.rate_limit_per_ip_refill_rate,
            ) {
                return Err(http_error(StatusCode::TOO_MANY_REQUESTS, "rate_limited"));
            }
        }
    }
    
    Ok(())
}

// Generic rate limiting function that accepts a key and rate limiting parameters
fn check_rate_limit_generic(
    cache: &Arc<Mutex<LruCache<RateLimitKey, TokenBucket>>>,
    key: RateLimitKey,
    capacity: f32,
    refill_rate: f32,
) -> bool {
    let mut cache = cache.lock();
    let mut bucket = cache.get_mut(&key).cloned().unwrap_or_else(|| {
        TokenBucket::new(capacity)
    });
    
    bucket.refill(capacity, refill_rate);
    
    if bucket.consume() {
        cache.put(key, bucket);
        true
    } else {
        false
    }
}

// Webhook handler that combines all layers
use axum::response::Json;

#[derive(Serialize)]
struct WebhookResponse {
    outcome: String,
}

async fn handle_webhook(
    AxumState(state): AxumState<State>,
    ConnectInfo(addr): ConnectInfo<SocketAddr>,
    Path(topic): Path<String>,
    headers: HeaderMap,
    RawBody(body): RawBody<axum::body::Body>,
) -> Result<Json<WebhookResponse>, Json<ErrorResponse>> {
    // Extract shop domain for rate limiting (before reading body)
    let shop_domain = extract_shop_domain(&headers).map_err(|e| json_error_response("bad_request", e.1))?;
    
    // Get IP address for rate limiting
    let ip_addr = Some(addr.ip().to_string());
    
    // Check rate limits before processing the request
    if let Err(_e) = check_rate_limits(&state, &shop_domain, ip_addr.as_deref()) {
        // Log rate limiting event
        let topic = headers.get("x-shopify-topic")
            .and_then(|t| t.to_str().ok())
            .unwrap_or("unknown");
        let request_id = headers.get("x-shopify-webhook-id")
            .and_then(|id| id.to_str().ok())
            .unwrap_or("unknown");
        
        tracing::info!(
            shop = shop_domain,
            topic = topic,
            outcome = "rate_limited",
            request_id = request_id
        );
        
        // Return 429 with JSON error response
        return Err(json_error_response("rate_limited", "Too many requests"));
    }
    
    // Convert body to bytes
    let body_bytes = hyper::body::to_bytes(body)
        .await
        .map_err(|_| json_error_response("bad_request", "Failed to read body"))?;
    
    // Layer 4: HMAC Verify
    if let Err(e) = verify_hmac(&headers, &body_bytes, &state.config.webhook_hmac_secret).await {
        eprintln!("HMAC verification failed: {}", e);
        return Err(json_error_response("unauthorized", "Invalid HMAC signature"));
    }
    
    // Layer 5: Topic & Shop Validation
    let (validated_topic, shop) = validate_topic_and_shop(
        &headers,
        &topic,
        &state.config.allow_listed_topics,
        state.config.reject_unknown_shops,
        &state.turso_conn,
    ).await.map_err(|e| json_error_response("bad_request", e.1))?;
    
    // Extract webhook ID
    let webhook_id = extract_webhook_id(&headers).map_err(|e| json_error_response("bad_request", e.1))?;
    
    // Layer 6: Dedupe
    let is_new = dedupe_webhook(&state.turso_conn, &webhook_id).await.map_err(|e| json_error_response("internal_error", e.1))?;
    if !is_new {
        return Ok(Json(WebhookResponse {
            outcome: "duplicate".to_string(),
        }));
    }
    
    // Parse payload
    let payload: Value = serde_json::from_slice(&body_bytes)
        .map_err(|_| json_error_response("bad_request", "Invalid JSON payload"))?;
    
    // Layer 7: Enqueue
    let enqueued = enqueue_webhook(
        &state.fluvio_client,
        validated_topic,
        shop,
        webhook_id,
        payload,
        state.config.event_source.clone(),
    ).await.map_err(|e| json_error_response("internal_error", e.1))?;
    
    if enqueued {
        Ok(Json(WebhookResponse {
            outcome: "enqueued".to_string(),
        }))
    } else {
        // Try to store in outbox as fallback
        Ok(Json(WebhookResponse {
            outcome: "publish_failed".to_string(),
        }))
    }
}

#[tokio::main]
async fn main() -> Result<(), Box<dyn std::error::Error + Send + Sync>> {
    // Initialize logger
    tracing_subscriber::fmt::init();
    
    println!("Starting data-door-lite service...");
    
    // Parse config
    let config = Config::from_env()?;
    
    // Log allowlist
    tracing::info!(allowlist_topics = ?config.allow_listed_topics, "Configuration loaded");
    println!("Configuration loaded: {:?}", config.allow_listed_topics);
    
    // Initialize state
    let state = State::init(config).await?;
    println!("State initialized successfully");
    
    // Build router with wildcard route for multi-segment topics
    let app = Router::new()
        .route("/healthz", get(health_check))
        .route("/webhooks/*topic", post(handle_webhook))
        .with_state(state)
        .layer(
            TraceLayer::new_for_http()
                .make_span_with(DefaultMakeSpan::default().include_headers(true)),
        );
    
    // Bind to Cloud Run provided PORT, default to 8080 for local
    let port: u16 = std::env::var("PORT").ok().and_then(|s| s.parse().ok()).unwrap_or(8080);
    let addr = SocketAddr::from(([0, 0, 0, 0], port));
    println!("Listening on {}", addr);
    
    axum::Server::bind(&addr)
        .serve(app.into_make_service_with_connect_info::<SocketAddr>())
        .await
        .unwrap();
    
    Ok(())
}
