---
title: Roles
---

# Roles

> Admin only

## GET `/system/role/list`

List roles

```bash
curl -X GET "https://<host>/api/system/role/list" \
  -H "Authorization: Bearer <token>"
```

## POST `/system/role/add`

Create a role

```bash
curl -X POST "https://<host>/api/system/role/add" \
  -H "Authorization: Bearer <token>"
```

## POST `/system/role/update`

Update a role

```bash
curl -X POST "https://<host>/api/system/role/update" \
  -H "Authorization: Bearer <token>"
```

## POST `/system/role/delete`

Delete a role

```bash
curl -X POST "https://<host>/api/system/role/delete" \
  -H "Authorization: Bearer <token>"
```

## GET `/system/role/permissions`

List the permissions (menus) granted to a role

```bash
curl -X GET "https://<host>/api/system/role/permissions" \
  -H "Authorization: Bearer <token>"
```

## POST `/system/role/permissions/set`

Assign permissions to a role (list of menu IDs)

```bash
curl -X POST "https://<host>/api/system/role/permissions/set" \
  -H "Authorization: Bearer <token>"
```

