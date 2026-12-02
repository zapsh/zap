---
title: System Status & Audit
---

# System Status & Audit

> Monitoring dashboard / operation audit

## GET `/system/info`

Basic host information (CPU / memory / disk / network, etc.)

```bash
curl -X GET "https://<host>/api/system/info" \
  -H "Authorization: Bearer <token>"
```

## GET `/system/status`

Runtime snapshot and historical curve data

```bash
curl -X GET "https://<host>/api/system/status" \
  -H "Authorization: Bearer <token>"
```

| Parameter | Type | Required | Description |
| --- | --- | :-: | --- |
| range | string | No | Time range: live (default, raw points from the last 5 minutes) / 1h / 6h / 24h / 7d / 30d (downsampled with AVG per time bucket, returns roughly 120-180 points) |

## GET `/system/overview`

Dashboard overview (chart data source)

```bash
curl -X GET "https://<host>/api/system/overview" \
  -H "Authorization: Bearer <token>"
```

## GET `/system/job/stop`

Stop the monitoring collector

```bash
curl -X GET "https://<host>/api/system/job/stop" \
  -H "Authorization: Bearer <token>"
```

## GET `/system/job/start`

Start the monitoring collector

```bash
curl -X GET "https://<host>/api/system/job/start" \
  -H "Authorization: Bearer <token>"
```

## GET `/system/audit/list`

Operation audit log (paginated / filtered by action and user)

```bash
curl -X GET "https://<host>/api/system/audit/list" \
  -H "Authorization: Bearer <token>"
```

