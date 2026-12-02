---
title: Authentication
---

# Authentication

> Login / logout / change password / two-factor authentication (TOTP)

## POST `/auth/login`

Log in with a username and password; returns a JWT carrying the user profile on success

```bash
curl -X POST "https://<host>/api/auth/login" \
  -H "Authorization: Bearer <token>" \
  -H "Content-Type: application/json" \
  -d '{
     "username": "<string>",
     "password": "<string>",
     "totp_code": "<string>"
   }'
```

| Parameter | Type | Required | Description |
| --- | --- | :-: | --- |
| username | string | Yes | Username |
| password | string | Yes | Password |
| totp_code | string | No | Six-digit code, required once 2FA is enabled |

## GET `/auth/logout`

Log out

```bash
curl -X GET "https://<host>/api/auth/logout" \
  -H "Authorization: Bearer <token>"
```

## POST `/auth/reflash_token`

Exchange the current JWT for a new one

```bash
curl -X POST "https://<host>/api/auth/reflash_token" \
  -H "Authorization: Bearer <token>"
```

## POST `/auth/change_password`

Change the current account password

```bash
curl -X POST "https://<host>/api/auth/change_password" \
  -H "Authorization: Bearer <token>" \
  -H "Content-Type: application/json" \
  -d '{
     "old_password": "<string>",
     "new_password": "<string>"
   }'
```

| Parameter | Type | Required | Description |
| --- | --- | :-: | --- |
| old_password | string | Yes | Current password |
| new_password | string | Yes | New password (at least 6 characters) |

## GET `/auth/totp/setup`

Get the TOTP secret, the QR code URI and the manual-entry key

```bash
curl -X GET "https://<host>/api/auth/totp/setup" \
  -H "Authorization: Bearer <token>"
```

## POST `/auth/totp/verify`

Verify the code and enable two-factor authentication

```bash
curl -X POST "https://<host>/api/auth/totp/verify" \
  -H "Authorization: Bearer <token>" \
  -H "Content-Type: application/json" \
  -d '{
     "code": "<string>"
   }'
```

| Parameter | Type | Required | Description |
| --- | --- | :-: | --- |
| code | string | Yes | Six-digit code shown in the authenticator app |

## POST `/auth/totp/disable`

Disable two-factor authentication

```bash
curl -X POST "https://<host>/api/auth/totp/disable" \
  -H "Authorization: Bearer <token>"
```

## GET `/auth/totp/status`

Report whether two-factor authentication is enabled

```bash
curl -X GET "https://<host>/api/auth/totp/status" \
  -H "Authorization: Bearer <token>"
```

## GET `/user/info`

Profile of the currently logged-in user

```bash
curl -X GET "https://<host>/api/user/info" \
  -H "Authorization: Bearer <token>"
```

