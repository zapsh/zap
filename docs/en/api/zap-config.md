---
title: ZAP Settings
---

# ZAP Settings

> Modify server.* in zap.yaml: bind address / listening port / panel HTTPS certificate / URL prefix; admin only, and saving takes effect after zapd restarts. The feature switches on this page are different — they are runtime switches and apply immediately, without restarting the panel

## GET `/system/config/zap`

Read ZAP settings: the server block, the current panel certificate (CN / domains / validity / whether it matches the key), the certificates available from the certificate store, and the zap.yaml path and load status

```bash
curl -X GET "https://<host>/api/system/config/zap" \
  -H "Authorization: Bearer <token>"
```

## POST `/system/config/zap`

Save ZAP settings, submitted per tab: send only the section you changed, omitted fields keep their current value

```bash
curl -X POST "https://<host>/api/system/config/zap" \
  -H "Authorization: Bearer <token>" \
  -H "Content-Type: application/json" \
  -d '{
     "server": "<object>",
     "ssl": "<object>"
   }'
```

| Parameter | Type | Required | Description |
| --- | --- | :-: | --- |
| server | object | No | Server settings: address (bind IP, e.g. 0.0.0.0), port (1-65535), url_prefix (empty means no prefix) |
| ssl | object | No | Certificate settings: source (self-signed / library / manual), cert_id (required for library), cert_file, key_file, cert_content, key_content (required for manual, PEM and matching the certificate) |

## POST `/system/config/zap/ssl/self-sign`

Delete the existing certificate files and issue a fresh self-signed certificate (takes effect after zapd restarts)

```bash
curl -X POST "https://<host>/api/system/config/zap/ssl/self-sign" \
  -H "Authorization: Bearer <token>"
```

## GET `/system/config/cluster`

Read the cluster feature switch: enabled, manual (false = derived from whether any node is managed), node_count

```bash
curl -X GET "https://<host>/api/system/config/cluster" \
  -H "Authorization: Bearer <token>"
```

## POST `/system/config/cluster`

Save the cluster feature switch; takes effect immediately. Closing it removes the Cluster menu and its dynamic routes from the sidebar, stops node sampling and the alert sweep, and makes cluster endpoints return 403, while node configuration and historical data are kept as they are (admin only)

```bash
curl -X POST "https://<host>/api/system/config/cluster" \
  -H "Authorization: Bearer <token>" \
  -H "Content-Type: application/json" \
  -d '{
     "enabled": "<bool>"
   }'
```

| Parameter | Type | Required | Description |
| --- | --- | :-: | --- |
| enabled | bool | Yes | true turns it on, false turns it off; writing it pins the value, so it no longer follows the number of nodes |

## GET `/system/config/reseller`

Read the customer management (multi-tenancy) feature switch: enabled, manual (false = derived from whether any customer account exists), tenant_count

```bash
curl -X GET "https://<host>/api/system/config/reseller" \
  -H "Authorization: Bearer <token>"
```

## POST `/system/config/reseller`

Save the customer management feature switch; takes effect immediately. Closing it removes the whole Customer management group from the sidebar (customer accounts, packages, notification templates, mass mailing, account capabilities) together with its dynamic routes, while accounts, packages and grants are kept as they are. Unlike the cluster switch there is no API guard here: `/system/user/*` is shared with "Profile → Team members", so rejecting it would break member sub-accounts too (admin only)

```bash
curl -X POST "https://<host>/api/system/config/reseller" \
  -H "Authorization: Bearer <token>" \
  -H "Content-Type: application/json" \
  -d '{
     "enabled": "<bool>"
   }'
```

| Parameter | Type | Required | Description |
| --- | --- | :-: | --- |
| enabled | bool | Yes | true turns it on, false turns it off; writing it pins the value, so it no longer follows the number of customer accounts |

