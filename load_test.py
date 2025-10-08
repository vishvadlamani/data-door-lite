import requests
import json
import time
import hmac
import hashlib
import base64
from concurrent.futures import ThreadPoolExecutor, as_completed
import threading

# Configuration
BASE_URL = "http://localhost:3000"
NUM_REQUESTS = 1000
CONCURRENT_THREADS = 50
SECRET = "test-secret"

# Statistics
success_count = 0
fail_count = 0
lock = threading.Lock()

def generate_hmac(payload, secret):
    """Generate HMAC-SHA256 for the payload"""
    mac = hmac.new(secret.encode(), payload.encode(), hashlib.sha256)
    return base64.b64encode(mac.digest()).decode()

def send_request(request_id):
    """Send a single webhook request"""
    global success_count, fail_count
    
    # Create unique payload
    payload = json.dumps({
        "id": 100000 + request_id,
        "title": f"Test Product {request_id}",
        "variants": [
            {
                "id": 200000 + request_id,
                "price": "19.99",
                "sku": f"TEST-PRODUCT-{request_id:04d}"
            }
        ]
    })
    
    # Generate unique webhook ID
    webhook_id = f"test-webhook-id-{request_id}-{int(time.time() * 1000000)}"
    
    # Generate HMAC
    hmac_signature = generate_hmac(payload, SECRET)
    
    # Headers
    headers = {
        "Content-Type": "application/json",
        "X-Shopify-Topic": "products/create",
        "X-Shopify-Shop-Domain": "test-shop.myshopify.com",
        "X-Shopify-Webhook-Id": webhook_id,
        "X-Shopify-Hmac-Sha256": hmac_signature
    }
    
    # URL
    url = f"{BASE_URL}/webhooks/products/create"
    
    try:
        response = requests.post(url, headers=headers, data=payload, timeout=10)
        with lock:
            if response.status_code == 200:
                success_count += 1
                if request_id % 100 == 0:
                    print(f"Request {request_id} completed successfully")
            else:
                fail_count += 1
                if request_id % 100 == 0:
                    print(f"Request {request_id} failed with status {response.status_code}")
    except Exception as e:
        with lock:
            fail_count += 1
            if request_id % 100 == 0:
                print(f"Request {request_id} failed with exception: {str(e)}")

def main():
    global success_count, fail_count
    
    print(f"Starting load test with {NUM_REQUESTS} requests using {CONCURRENT_THREADS} concurrent threads")
    
    start_time = time.time()
    
    # Create a thread pool
    with ThreadPoolExecutor(max_workers=CONCURRENT_THREADS) as executor:
        # Submit all requests
        futures = [executor.submit(send_request, i) for i in range(1, NUM_REQUESTS + 1)]
        
        # Wait for all requests to complete
        for future in as_completed(futures):
            future.result()
    
    end_time = time.time()
    duration = end_time - start_time
    
    print("Load test completed!")
    print(f"Successful requests: {success_count}")
    print(f"Failed requests: {fail_count}")
    print(f"Total time: {duration:.2f} seconds")
    if duration > 0:
        print(f"Requests per second: {NUM_REQUESTS / duration:.2f}")

if __name__ == "__main__":
    main()