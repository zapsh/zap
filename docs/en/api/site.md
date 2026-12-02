---
title: Sites
---

# Sites

> A site can bind several domains and IPs; covers site synchronisation, start / stop, security (WAF / rate limiting), logs and traffic analytics

## GET `/site/list`

List sites (search domains / IPs by keyword)

```bash
curl -X GET "https://<host>/api/site/list" \
  -H "Authorization: Bearer <token>"
```

| Parameter | Type | Required | Description |
| --- | --- | :-: | --- |
| search | string | No | Keyword matching a domain or an IP |
| status | int | No | Filter by enabled state (0 / 1) |
| user_id | int | No | Filter by owning user (for admin / reseller) |

## GET `/site/users`

List users that can own a site (used by admin / reseller when creating one)

```bash
curl -X GET "https://<host>/api/site/users" \
  -H "Authorization: Bearer <token>"
```

## GET `/site/feature`

The current account's site capabilities: reverse proxy (proxy), WAF and custom directories

```bash
curl -X GET "https://<host>/api/site/feature" \
  -H "Authorization: Bearer <token>"
```

## GET `/site/loc-directives`

Whitelist of extra location directives (the panel dropdown, validated against the same source as the executor)

```bash
curl -X GET "https://<host>/api/site/loc-directives" \
  -H "Authorization: Bearer <token>"
```

## POST `/site/add`

Create a site

```bash
curl -X POST "https://<host>/api/site/add" \
  -H "Authorization: Bearer <token>" \
  -H "Content-Type: application/json" \
  -d '{
     "user_id": "<int>",
     "name": "<string>",
     "domains": "<string[]>",
     "ips": "<string[]>",
     "site_type": "<string>",
     "php_instance": "<string>",
     "web_root_custom": "<bool>",
     "web_root": "<string>",
     "web_root_sub": "<string>",
     "ssl_cert_id": "<int>",
     "force_https": "<bool>",
     "remark": "<string>"
   }'
```

| Parameter | Type | Required | Description |
| --- | --- | :-: | --- |
| user_id | int | No | Owning user ID; required for admin / reseller, ignored for regular users (always themselves) |
| name | string | No | Site name; defaults to the first domain when empty |
| domains | string[] | Yes | Domains to bind (several allowed) |
| ips | string[] | No | IPs to bind (several allowed) |
| site_type | string | No | Site type: php (default) / static / proxy (reverse proxy) |
| php_instance | string | No | PHP instance identifier (the instance of a PHP app installed from the app store, e.g. php74); empty means no binding |
| web_root_custom | bool | No | true reuses an existing custom directory under the owner's home (web_root must be given too) |
| web_root | string | No | Absolute path of the custom site directory (required when web_root_custom=true) |
| web_root_sub | string | No | Custom sub-path of the automatic directory, relative to the owner's home (e.g. www/blog); empty uses the panel's default layout |
| ssl_cert_id | int | No | Certificate store id to bind; 0 disables HTTPS |
| force_https | bool | No | Allow the HTTP to HTTPS redirect (only applies once a certificate is bound) |
| remark | string | No | Remark |

## POST `/site/update`

Update a site (omitted fields stay as they are, supplied ones replace the whole value; an empty domains / ips list or ssl_cert_id 0 clears / unbinds them)

```bash
curl -X POST "https://<host>/api/site/update" \
  -H "Authorization: Bearer <token>" \
  -H "Content-Type: application/json" \
  -d '{
     "id": "<int>",
     "name": "<string>",
     "domains": "<string[]>",
     "ips": "<string[]>",
     "run_state": "<string>",
     "status": "<int>",
     "php_instance": "<string>",
     "site_type": "<string>",
     "web_root_custom": "<bool>",
     "web_root": "<string>",
     "web_root_sub": "<string>",
     "ssl_cert_id": "<int>",
     "force_https": "<bool>",
     "sec": "<object>",
     "remark": "<string>"
   }'
```

| Parameter | Type | Required | Description |
| --- | --- | :-: | --- |
| id | int | Yes | Site ID |
| name | string | No | Site name |
| domains | string[] | No | Replaces the domains; omitted leaves them unchanged, an empty array clears them |
| ips | string[] | No | Replaces the IPs |
| run_state | string | No | Runtime state: running / stopped / maintenance (takes precedence when sent together with status) |
| status | int | No | Enabled state (0 / 1) |
| php_instance | string | No | None leaves it unchanged; an empty string clears the PHP instance binding |
| site_type | string | No | Site type (None leaves it unchanged) |
| web_root_custom | bool | No | Some(true) switches to an existing directory; Some(false) switches back to the panel's automatic directory |
| web_root | string | No | Absolute path of the custom site directory (required when web_root_custom=true and it is set for the first time) |
| web_root_sub | string | No | Custom sub-path of the automatic directory (Some(non-empty) refreshes it to {home}/{sub}) |
| ssl_cert_id | int | No | None leaves it unchanged; Some(0) unbinds the certificate, Some(id) binds it |
| force_https | bool | No | Allow the HTTP to HTTPS redirect (None leaves it unchanged) |
| sec | object | No | Security configuration (WAF / rate limiting / connection limiting); None leaves it untouched. See /site/security/save for the shape |
| remark | string | No | Remark |

## POST `/site/delete`

Delete sites (cascades to domain / IP bindings; deleting the site data is optional)

```bash
curl -X POST "https://<host>/api/site/delete" \
  -H "Authorization: Bearer <token>" \
  -H "Content-Type: application/json" \
  -d '{
     "ids": "<int[]>",
     "remove_data": "<bool>"
   }'
```

| Parameter | Type | Required | Description |
| --- | --- | :-: | --- |
| ids | int[] | Yes | Site IDs (batch supported) |
| remove_data | bool | No | true also removes the document root (site files) and the log directory; false or omitted deletes only the configuration and keeps the data |

## POST `/site/sync`

Synchronise one site's vhost configuration so the executor picks up the change

```bash
curl -X POST "https://<host>/api/site/sync" \
  -H "Authorization: Bearer <token>" \
  -H "Content-Type: application/json" \
  -d '{
     "id": "<int>"
   }'
```

| Parameter | Type | Required | Description |
| --- | --- | :-: | --- |
| id | int | Yes | Site ID |

## POST `/site/sync_all`

Synchronise every site's vhost configuration (bulk apply after a deploy or migration)

```bash
curl -X POST "https://<host>/api/site/sync_all" \
  -H "Authorization: Bearer <token>"
```

## POST `/site/state`

Switch the site's three runtime states (synchronises the vhost: stopping removes the symlink, maintenance publishes the maintenance page)

```bash
curl -X POST "https://<host>/api/site/state" \
  -H "Authorization: Bearer <token>" \
  -H "Content-Type: application/json" \
  -d '{
     "id": "<int>",
     "state": "<string>"
   }'
```

| Parameter | Type | Required | Description |
| --- | --- | :-: | --- |
| id | int | Yes | Site ID |
| state | string | Yes | running (start) / stopped (stop) / maintenance (maintenance page) |

## POST `/site/dirs`

Browse sub-directories of the owner's home (for picking an existing directory)

```bash
curl -X POST "https://<host>/api/site/dirs" \
  -H "Authorization: Bearer <token>" \
  -H "Content-Type: application/json" \
  -d '{
     "user_id": "<int>",
     "path": "<string>"
   }'
```

| Parameter | Type | Required | Description |
| --- | --- | :-: | --- |
| user_id | int | No | Owning user id; admin / reseller may name someone else, regular users have it ignored (always themselves) |
| path | string | No | Directory being browsed (omitted = the home root); returns its sub-directories |

## GET `/site/security`

Read the site's security configuration (WAF / rate limiting / connection limiting) plus both capability flags

```bash
curl -X GET "https://<host>/api/site/security" \
  -H "Authorization: Bearer <token>"
```

| Parameter | Type | Required | Description |
| --- | --- | :-: | --- |
| id | int | Yes | Site ID |

## POST `/site/security/save`

Save the site's security configuration and synchronise the vhost immediately (the security snippet applies with it)

```bash
curl -X POST "https://<host>/api/site/security/save" \
  -H "Authorization: Bearer <token>" \
  -H "Content-Type: application/json" \
  -d '{
     "id": "<int>",
     "sec": "<object>"
   }'
```

| Parameter | Type | Required | Description |
| --- | --- | :-: | --- |
| id | int | Yes | Site ID |
| sec | object | Yes | Security object: waf_enable(bool), waf_mode (0 follow the global setting / 1 block / 2 detect only), waf_rules(string), waf_audit(bool), whitelist (string, IP / CIDR), limit_dry_run(bool), limit_req_enable(bool), limit_req_rate (u32, request ceiling per second), limit_req_burst (u32, burst allowance), limit_conn_enable(bool), limit_conn_num (u32, concurrent connections per IP) |

## GET `/site/security/caps`

Site-level WAF capability: whether the global setup is ready (waf_ready), whether the plan allows it (waf_allowed) and what blocks it

```bash
curl -X GET "https://<host>/api/site/security/caps" \
  -H "Authorization: Bearer <token>"
```

## GET `/site/logs`

Tail of a site log (the current file or an archive, with keyword / status code filters)

```bash
curl -X GET "https://<host>/api/site/logs" \
  -H "Authorization: Bearer <token>"
```

| Parameter | Type | Required | Description |
| --- | --- | :-: | --- |
| id | int | Yes | Site ID |
| kind | string | No | Log type: access / error; empty uses the default |
| archive | string | No | Archive file name (from /site/logs/archives); empty means the current log |
| lines | int | No | Number of lines to return, defaults to 200 |
| keyword | string | No | Keyword filter |
| status | string | No | Filter by HTTP status code (e.g. 404 / 500) |

## GET `/site/logs/archives`

List the current log and its archives (for viewing / downloading history)

```bash
curl -X GET "https://<host>/api/site/logs/archives" \
  -H "Authorization: Bearer <token>"
```

| Parameter | Type | Required | Description |
| --- | --- | :-: | --- |
| id | int | Yes | Site ID |

## POST `/site/logs/clear`

Truncate the site's current logs

```bash
curl -X POST "https://<host>/api/site/logs/clear" \
  -H "Authorization: Bearer <token>" \
  -H "Content-Type: application/json" \
  -d '{
     "id": "<int>",
     "kind": "<string>"
   }'
```

| Parameter | Type | Required | Description |
| --- | --- | :-: | --- |
| id | int | Yes | Site ID |
| kind | string | No | access / error; empty clears both |

## POST `/site/logs/rotate`

Rotate this site's logs manually (daily split plus archive)

```bash
curl -X POST "https://<host>/api/site/logs/rotate" \
  -H "Authorization: Bearer <token>" \
  -H "Content-Type: application/json" \
  -d '{
     "id": "<int>"
   }'
```

| Parameter | Type | Required | Description |
| --- | --- | :-: | --- |
| id | int | Yes | Site ID |

## GET `/site/logs/audit`

Look up this site's WAF audit details by unique_id

```bash
curl -X GET "https://<host>/api/site/logs/audit" \
  -H "Authorization: Bearer <token>"
```

| Parameter | Type | Required | Description |
| --- | --- | :-: | --- |
| id | int | Yes | Site ID |
| unique_id | string | Yes | The unique_id in the WAF audit log (a high-entropy random string) |

## GET `/site/traffic`

Site traffic analytics (daily curve + top URLs + totals)

```bash
curl -X GET "https://<host>/api/site/traffic" \
  -H "Authorization: Bearer <token>"
```

| Parameter | Type | Required | Description |
| --- | --- | :-: | --- |
| id | int | Yes | Site ID |
| days | int | No | Number of days to analyse, defaults to 30 (0 counts as 30, maximum 365) |

