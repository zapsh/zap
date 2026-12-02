---
title: Health Check
---

# Health Check

> No authentication required

## GET `/health`

Health check; returns the version and a timestamp

```bash
curl -X GET "https://<host>/api/health" \
  -H "Authorization: Bearer <token>"
```

