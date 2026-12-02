---
title: File Management
---

# File Management

> Browse the server file system

## GET `/system/files/list`

List a directory

```bash
curl -X GET "https://<host>/api/system/files/list" \
  -H "Authorization: Bearer <token>"
```

| Parameter | Type | Required | Description |
| --- | --- | :-: | --- |
| path | string | Yes | Absolute directory path |

## GET `/system/files/read`

Read a text file

```bash
curl -X GET "https://<host>/api/system/files/read" \
  -H "Authorization: Bearer <token>"
```

## POST `/system/files/write`

Write a text file

```bash
curl -X POST "https://<host>/api/system/files/write" \
  -H "Authorization: Bearer <token>"
```

## POST `/system/files/delete`

Delete a file / directory

```bash
curl -X POST "https://<host>/api/system/files/delete" \
  -H "Authorization: Bearer <token>"
```

## POST `/system/files/mkdir`

Create a directory

```bash
curl -X POST "https://<host>/api/system/files/mkdir" \
  -H "Authorization: Bearer <token>"
```

## POST `/system/files/rename`

Rename / move

```bash
curl -X POST "https://<host>/api/system/files/rename" \
  -H "Authorization: Bearer <token>"
```

## GET `/system/files/download`

Download a file (binary stream)

```bash
curl -X GET "https://<host>/api/system/files/download" \
  -H "Authorization: Bearer <token>"
```

## POST `/system/files/upload`

Upload a file (multipart)

```bash
curl -X POST "https://<host>/api/system/files/upload" \
  -H "Authorization: Bearer <token>"
```

## GET `/system/files/info`

Details of a single file

```bash
curl -X GET "https://<host>/api/system/files/info" \
  -H "Authorization: Bearer <token>"
```

## GET `/system/files/dir_size`

Compute a directory size (recursively)

```bash
curl -X GET "https://<host>/api/system/files/dir_size" \
  -H "Authorization: Bearer <token>"
```

| Parameter | Type | Required | Description |
| --- | --- | :-: | --- |
| path | string | Yes | Absolute directory path |

