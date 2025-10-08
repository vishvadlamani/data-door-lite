#!/bin/bash

# Aggressive rate limit test script
# Sends very rapid requests to test rate limiting

echo "Testing rate limiting with aggressive rapid requests"

success_count=0
rate_limited_count=0
other_fail_count=0

# Send 100 requests in parallel to exceed rate limits
for i in {1..100}; do
  # Create unique payload
  payload="{\"id\": $((123456 + i)),\"title\": \"Test Product $i\",\"variants\": [{\"id\": $((789012 + i)),\"price\": \"19.99\",\"sku\": \"TEST-PRODUCT-$(printf "%03d" $i)\"}]}"
  
  # Generate HMAC for the payload
  hmac=$(echo -n "$payload" | openssl dgst -sha256 -hmac "test-secret" -binary | base64)
  
  # Send requests in background and capture response
  (
    response=$(curl -s -w "%{http_code}" -o /dev/null -X POST http://localhost:3000/webhooks/products/create \
      -H "X-Shopify-Topic: products/create" \
      -H "X-Shopify-Shop-Domain: test-shop.myshopify.com" \
      -H "X-Shopify-Webhook-Id: test-webhook-id-rate-limit-$i" \
      -H "X-Shopify-Hmac-Sha256: $hmac" \
      -H "Content-Type: application/json" \
      -d "$payload")
    
    if [ "$response" -eq 200 ]; then
      echo "Request $i: Success (200)"
      echo "success" >> /tmp/rate_test_results.txt
    elif [ "$response" -eq 429 ]; then
      echo "Request $i: Rate Limited (429)"
      echo "rate_limited" >> /tmp/rate_test_results.txt
    else
      echo "Request $i: Failed with status $response"
      echo "failed" >> /tmp/rate_test_results.txt
    fi
  ) &
  
  # Small delay to avoid overwhelming the system completely
  if [ $((i % 10)) -eq 0 ]; then
    sleep 0.01
  fi
done

# Wait for all requests to complete
wait

# Count results
if [ -f /tmp/rate_test_results.txt ]; then
  success_count=$(grep -c "success" /tmp/rate_test_results.txt)
  rate_limited_count=$(grep -c "rate_limited" /tmp/rate_test_results.txt)
  other_fail_count=$(grep -c "failed" /tmp/rate_test_results.txt)
  
  echo "Results:"
  echo "  Success: $success_count"
  echo "  Rate Limited: $rate_limited_count"
  echo "  Other Failures: $other_fail_count"
  
  # Clean up
  rm /tmp/rate_test_results.txt
fi

echo "Aggressive rate limit test completed"