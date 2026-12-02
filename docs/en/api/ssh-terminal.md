---
title: SSH Terminal (Connections)
---

# SSH Terminal (Connections)

> Saved host connections; the page embeds a web terminal

## GET `/terminal/connections`

List saved connections

```bash
curl -X GET "https://<host>/api/terminal/connections" \
  -H "Authorization: Bearer <token>"
```

## GET `/terminal/connections/{id}`

Connection details

```bash
curl -X GET "https://<host>/api/terminal/connections/{id}" \
  -H "Authorization: Bearer <token>"
```

## POST `/terminal/connections/create`

Create a connection (host / port / authentication method, etc.)

```bash
curl -X POST "https://<host>/api/terminal/connections/create" \
  -H "Authorization: Bearer <token>"
```

## POST `/terminal/connections/{id}/update`

Update a connection

```bash
curl -X POST "https://<host>/api/terminal/connections/{id}/update" \
  -H "Authorization: Bearer <token>"
```

## POST `/terminal/connections/{id}/delete`

Delete a connection

```bash
curl -X POST "https://<host>/api/terminal/connections/{id}/delete" \
  -H "Authorization: Bearer <token>"
```

## GET `/terminal/connections/test`

Test connectivity

```bash
curl -X GET "https://<host>/api/terminal/connections/test" \
  -H "Authorization: Bearer <token>"
```

## POST `/terminal/connections/{id}/push-key`

Push the local public key to the target host

```bash
curl -X POST "https://<host>/api/terminal/connections/{id}/push-key" \
  -H "Authorization: Bearer <token>"
```

## POST `/terminal/push-key`

Push a public key straight from the form (no saved connection needed)

```bash
curl -X POST "https://<host>/api/terminal/push-key" \
  -H "Authorization: Bearer <token>"
```

## WS `/terminal/ws/{id}`

WebSocket terminal channel (the JWT travels in the query string; record=0 disables session recording)

```bash
curl -X WS "https://<host>/api/terminal/ws/{id}" \
  -H "Authorization: Bearer <token>"
```

## GET `/terminal/sftp/list`

List an SFTP directory (reuses the terminal connection)

```bash
curl -X GET "https://<host>/api/terminal/sftp/list" \
  -H "Authorization: Bearer <token>"
```

## GET `/terminal/sftp/download`

Download a file over SFTP (base64)

```bash
curl -X GET "https://<host>/api/terminal/sftp/download" \
  -H "Authorization: Bearer <token>"
```

## POST `/terminal/sftp/upload`

Upload a file over SFTP (base64)

```bash
curl -X POST "https://<host>/api/terminal/sftp/upload" \
  -H "Authorization: Bearer <token>"
```

## POST `/terminal/sftp/mkdir`

Create an SFTP directory

```bash
curl -X POST "https://<host>/api/terminal/sftp/mkdir" \
  -H "Authorization: Bearer <token>"
```

## POST `/terminal/sftp/remove`

Delete a file / directory over SFTP

```bash
curl -X POST "https://<host>/api/terminal/sftp/remove" \
  -H "Authorization: Bearer <token>"
```

## POST `/terminal/sftp/rename`

Rename / move over SFTP

```bash
curl -X POST "https://<host>/api/terminal/sftp/rename" \
  -H "Authorization: Bearer <token>"
```

## GET `/terminal/recordings`

List session recordings (isolated per user)

```bash
curl -X GET "https://<host>/api/terminal/recordings" \
  -H "Authorization: Bearer <token>"
```

## GET `/terminal/recordings/{id}`

Fetch one recording (asciinema cast text, for playback)

```bash
curl -X GET "https://<host>/api/terminal/recordings/{id}" \
  -H "Authorization: Bearer <token>"
```

## POST `/terminal/recordings/{id}/delete`

Delete a session recording

```bash
curl -X POST "https://<host>/api/terminal/recordings/{id}/delete" \
  -H "Authorization: Bearer <token>"
```

