---
title: Server Time & Network
---

# Server Time & Network

> Admin only

## GET `/system/config/time`

Read the system time and time zone

```bash
curl -X GET "https://<host>/api/system/config/time" \
  -H "Authorization: Bearer <token>"
```

## POST `/system/config/time/sync`

Synchronise the clock via NTP

```bash
curl -X POST "https://<host>/api/system/config/time/sync" \
  -H "Authorization: Bearer <token>"
```

## POST `/system/config/time/timezone`

Set the time zone

```bash
curl -X POST "https://<host>/api/system/config/time/timezone" \
  -H "Authorization: Bearer <token>"
```

## GET `/system/config/time/timezones`

List available time zones

```bash
curl -X GET "https://<host>/api/system/config/time/timezones" \
  -H "Authorization: Bearer <token>"
```

## GET `/system/config/network`

Read the hostname / DNS configuration

```bash
curl -X GET "https://<host>/api/system/config/network" \
  -H "Authorization: Bearer <token>"
```

## POST `/system/config/network/hostname`

Change the hostname

```bash
curl -X POST "https://<host>/api/system/config/network/hostname" \
  -H "Authorization: Bearer <token>"
```

## POST `/system/config/network/resolver`

Change the DNS resolvers

```bash
curl -X POST "https://<host>/api/system/config/network/resolver" \
  -H "Authorization: Bearer <token>"
```

