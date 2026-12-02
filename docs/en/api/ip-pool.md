---
title: IP Pool
---

# IP Pool

> Admin only; maintain assignable / reserved IP resources

## GET `/system/ip/list`

Paginated IP pool

```bash
curl -X GET "https://<host>/api/system/ip/list" \
  -H "Authorization: Bearer <token>"
```

## POST `/system/ip/add`

Add IPs in bulk (CIDR blocks and ranges are expanded)

```bash
curl -X POST "https://<host>/api/system/ip/add" \
  -H "Authorization: Bearer <token>" \
  -H "Content-Type: application/json" \
  -d '{
     "addresses": "<string[]>",
     "remark": "<string>"
   }'
```

| Parameter | Type | Required | Description |
| --- | --- | :-: | --- |
| addresses | string[] | Yes | An IP or a CIDR block (e.g. 1.1.1.0/24) |
| remark | string | No | Remark |

## POST `/system/ip/delete`

Delete an IP

```bash
curl -X POST "https://<host>/api/system/ip/delete" \
  -H "Authorization: Bearer <token>"
```

## POST `/system/ip/update`

Update an IP (remark, etc.)

```bash
curl -X POST "https://<host>/api/system/ip/update" \
  -H "Authorization: Bearer <token>"
```

## POST `/system/ip/batch-reserved`

Reserve / unreserve IPs in bulk

```bash
curl -X POST "https://<host>/api/system/ip/batch-reserved" \
  -H "Authorization: Bearer <token>"
```

