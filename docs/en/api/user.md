---
title: Users
---

# Users

> Create and manage customer accounts (admin / reseller)

## GET `/system/user/list`

Paginated user list

```bash
curl -X GET "https://<host>/api/system/user/list" \
  -H "Authorization: Bearer <token>"
```

| Parameter | Type | Required | Description |
| --- | --- | :-: | --- |
| page | int | No | Page number, defaults to 1 |
| page_size | int | No | Rows per page, defaults to 20 |
| keyword | string | No | Fuzzy search by username / nickname |

## POST `/system/user/add`

Create a user

```bash
curl -X POST "https://<host>/api/system/user/add" \
  -H "Authorization: Bearer <token>" \
  -H "Content-Type: application/json" \
  -d '{
     "username": "<string>",
     "password": "<string>",
     "role": "<string>"
   }'
```

| Parameter | Type | Required | Description |
| --- | --- | :-: | --- |
| username | string | Yes | Username |
| password | string | Yes | Initial password |
| role | string | Yes | Role: admin / reseller / user |

## POST `/system/user/update`

Update a user (nickname / status / role / password reset, etc.)

```bash
curl -X POST "https://<host>/api/system/user/update" \
  -H "Authorization: Bearer <token>"
```

## POST `/system/user/delete`

Delete a user

```bash
curl -X POST "https://<host>/api/system/user/delete" \
  -H "Authorization: Bearer <token>"
```

## GET `/system/user/resellers`

List reseller accounts (used when picking a parent account)

```bash
curl -X GET "https://<host>/api/system/user/resellers" \
  -H "Authorization: Bearer <token>"
```

