#!/bin/bash

# Rate limit test script
# Sends rapid requests to test rate limiting

echo "Testing rate limiting with rapid requests"

# Send 60 requests rapidly (exceeds our limit of 50)
for i in {1..60}; do
  # Create unique payload
  payload="{\"id\": $((123456 + i)),\"title\": \"Test Product $i\",\"variants\": [{\"id\": $((789012 + i)),\"price\": \"19.99\",\"sku\": \"TEST-PRODUCT-$(printf "%03d" $i)\"}]}"
  
  # Generate HMAC for the payload
  hmac=$(echo -n "$payload" | openssl dgst -sha256 -hmac "test-secret" -binary | base64)
  
  response=$(curl -s -w "%{http_code}" -o /dev/null -X POST http://localhost:3000/webhooks/products/create \
    -H "X-Shopify-Topic: products/create" \
    -H "X-Shopify-Shop-Domain: test-shop.myshopify.com" \
    -H "X-Shopify-Webhook-Id: test-webhook-id-rate-limit-$i" \
    -H "X-Shopify-Hmac-Sha256: $hmac" \
    -H "Content-Type: application/json" \
    -d "$payload")
  
  if [ "$response" -eq 200 ]; then
    echo "Request $i: Success"
  elif [ "$response" -eq 429 ]; then
    echo "Request $i: Rate Limited (429)"
  else
    echo "Request $i: Failed with status $response"
  fi
done

echo "Rate limit test completed"