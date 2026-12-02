---
title: SSH Service & Keys
---

# SSH Service & Keys

> Admin only

## GET `/system/config/ssh/status`

SSH service status and port

```bash
curl -X GET "https://<host>/api/system/config/ssh/status" \
  -H "Authorization: Bearer <token>"
```

## POST `/system/config/ssh/restart`

Restart the SSH service

```bash
curl -X POST "https://<host>/api/system/config/ssh/restart" \
  -H "Authorization: Bearer <token>"
```

## POST `/system/config/ssh/install`

Install / configure SSH (key-based login, etc.)

```bash
curl -X POST "https://<host>/api/system/config/ssh/install" \
  -H "Authorization: Bearer <token>"
```

## GET `/system/config/ssh/install/log/{run_id}`

Installation task log

```bash
curl -X GET "https://<host>/api/system/config/ssh/install/log/{run_id}" \
  -H "Authorization: Bearer <token>"
```

## GET `/system/config/ssh/keys`

List local SSH key pairs

```bash
curl -X GET "https://<host>/api/system/config/ssh/keys" \
  -H "Authorization: Bearer <token>"
```

## GET `/system/config/ssh/keys/content`

Read a key pair's public / private key

```bash
curl -X GET "https://<host>/api/system/config/ssh/keys/content" \
  -H "Authorization: Bearer <token>"
```

## POST `/system/config/ssh/keys/generate`

Generate a new key pair

```bash
curl -X POST "https://<host>/api/system/config/ssh/keys/generate" \
  -H "Authorization: Bearer <token>"
```

## POST `/system/config/ssh/keys/import`

Import a key pair

```bash
curl -X POST "https://<host>/api/system/config/ssh/keys/import" \
  -H "Authorization: Bearer <token>"
```

## POST `/system/config/ssh/keys/delete`

Delete a key pair

```bash
curl -X POST "https://<host>/api/system/config/ssh/keys/delete" \
  -H "Authorization: Bearer <token>"
```

## GET `/system/config/ssh/authorized_keys`

List authorized_keys entries

```bash
curl -X GET "https://<host>/api/system/config/ssh/authorized_keys" \
  -H "Authorization: Bearer <token>"
```

## POST `/system/config/ssh/authorize`

Add a public key to authorized_keys

```bash
curl -X POST "https://<host>/api/system/config/ssh/authorize" \
  -H "Authorization: Bearer <token>"
```

## POST `/system/config/ssh/deauthorize`

Remove a public key from authorized_keys

```bash
curl -X POST "https://<host>/api/system/config/ssh/deauthorize" \
  -H "Authorization: Bearer <token>"
```

