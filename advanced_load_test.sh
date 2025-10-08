#!/bin/bash

# Advanced load test script for data-door-lite service
# Sends 1000 webhook requests with unique IDs to the service

echo "Starting advanced load test with 1000 requests"

# Counter for successful requests
success_count=0
fail_count=0

# Start time
start_time=$(date +%s)

# Send 1000 requests with unique IDs
for i in {1..1000}; do
  # Create unique payload
  payload="{\"id\": $((100000 + i)),\"title\": \"Test Product $i\",\"variants\": [{\"id\": $((200000 + i)),\"price\": \"19.99\",\"sku\": \"TEST-PRODUCT-$(printf "%04d" $i)\"}]}"
  
  # Generate unique webhook ID
  webhook_id="test-webhook-id-$i-$(date +%s%N)"
  
  # Generate HMAC for the payload
  hmac=$(echo -n "$payload" | openssl dgst -sha256 -hmac "test-secret" -binary | base64)
  
  # Send request
  response=$(curl -s -w "%{http_code}" -o /dev/null -X POST http://localhost:3000/webhooks/products/create \
    -H "X-Shopify-Topic: products/create" \
    -H "X-Shopify-Shop-Domain: test-shop.myshopify.com" \
    -H "X-Shopify-Webhook-Id: $webhook_id" \
    -H "X-Shopify-Hmac-Sha256: $hmac" \
    -H "Content-Type: application/json" \
    -d "$payload")
  
  # Check response
  if [ "$response" -eq 200 ]; then
    success_count=$((success_count + 1))
    if [ $((i % 100)) -eq 0 ]; then
      echo "Request $i completed successfully"
    fi
  else
    fail_count=$((fail_count + 1))
    if [ $((i % 100)) -eq 0 ]; then
      echo "Request $i failed with status $response"
    fi
  fi
  
  # Add a small delay every 50 requests to avoid overwhelming the service
  if [ $((i % 50)) -eq 0 ]; then
    sleep 0.05
  fi
done

# End time
end_time=$(date +%s)
duration=$((end_time - start_time))

echo "Load test completed!"
echo "Successful requests: $success_count"
echo "Failed requests: $fail_count"
echo "Total time: ${duration} seconds"
if [ $duration -gt 0 ]; then
  echo "Requests per second: $(echo "scale=2; 1000 / $duration" | bc)"
fi