---
title: Menus
---

# Menus

> Admin only; the front-end navigation and routes are generated from this data

## GET `/system/menus/tree`

Menu tree (rendered into the sidebar after login)

```bash
curl -X GET "https://<host>/api/system/menus/tree" \
  -H "Authorization: Bearer <token>"
```

## GET `/system/menus/list`

List menus

```bash
curl -X GET "https://<host>/api/system/menus/list" \
  -H "Authorization: Bearer <token>"
```

## POST `/system/menus/add`

Create a menu

```bash
curl -X POST "https://<host>/api/system/menus/add" \
  -H "Authorization: Bearer <token>"
```

## POST `/system/menus/update`

Update a menu

```bash
curl -X POST "https://<host>/api/system/menus/update" \
  -H "Authorization: Bearer <token>"
```

## POST `/system/menus/delete`

Delete a menu

```bash
curl -X POST "https://<host>/api/system/menus/delete" \
  -H "Authorization: Bearer <token>"
```

## POST `/system/menus/status`

Enable / disable a menu

```bash
curl -X POST "https://<host>/api/system/menus/status" \
  -H "Authorization: Bearer <token>"
```

