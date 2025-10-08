use reqwest::Client;
use std::time::Instant;
use tokio;

#[tokio::main]
async fn main() -> Result<(), Box<dyn std::error::Error>> {
    let client = Client::new();
    let base_url = "http://localhost:3000";
    
    // Test with just 10 requests first
    let num_requests = 10;
    
    println!("Starting simple load test with {} requests", num_requests);
    
    let start_time = Instant::now();
    
    // Send requests sequentially
    for i in 0..num_requests {
        send_webhook_request(&client, base_url, i).await?;
    }
    
    let duration = start_time.elapsed();
    println!("Completed {} requests in {:?}", num_requests, duration);
    println!("Requests per second: {:.2}", num_requests as f64 / duration.as_secs_f64());
    
    Ok(())
}

async fn send_webhook_request(client: &Client, base_url: &str, request_id: usize) -> Result<(), reqwest::Error> {
    // Create unique payload for each request
    let payload = format!(r#"{{"id": {},"title": "Test Product {}","variants": [{{"id": {},"price": "19.99","sku": "TEST-PRODUCT-{:04}"}}]}}"#, 
                         100000 + request_id, 
                         request_id, 
                         200000 + request_id, 
                         request_id);
    
    // Generate HMAC for the payload
    let hmac = generate_hmac(&payload);
    
    let url = format!("{}/webhooks/products/create", base_url);
    
    let res = client
        .post(&url)
        .header("X-Shopify-Topic", "products/create")
        .header("X-Shopify-Shop-Domain", "test-shop.myshopify.com")
        .header("X-Shopify-Webhook-Id", format!("test-webhook-id-{}", request_id))
        .header("X-Shopify-Hmac-Sha256", hmac)
        .header("Content-Type", "application/json")
        .body(payload)
        .send()
        .await?;
    
    let status = res.status();
    if status.is_success() {
        let text = res.text().await?;
        println!("Request {} completed with status: {} and response: {}", request_id, status, text);
    } else {
        let text = res.text().await?;
        println!("Request {} failed with status: {} and response: {}", request_id, status, text);
    }
    
    Ok(())
}

fn generate_hmac(payload: &str) -> String {
    // Using the same secret as in our .env file
    let secret = "test-secret";
    
    use hmac::{Hmac, Mac};
    use sha2::Sha256;
    use base64::{Engine as _, engine::general_purpose};
    
    type HmacSha256 = Hmac<Sha256>;
    
    let mut mac = HmacSha256::new_from_slice(secret.as_bytes()).expect("HMAC can take key of any size");
    mac.update(payload.as_bytes());
    let result = mac.finalize();
    general_purpose::STANDARD.encode(result.into_bytes())
}