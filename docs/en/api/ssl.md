---
title: SSL/TLS (Certificates)
---

# SSL/TLS (Certificates)

> Import SSL certificates (crt / key / ca-bundle / csr), generate self-signed ones and request them from Let's Encrypt

## GET `/ssl/cert/list`

List certificates (metadata only, never the key material)

```bash
curl -X GET "https://<host>/api/ssl/cert/list" \
  -H "Authorization: Bearer <token>"
```

## GET `/ssl/cert/detail`

Certificate details, including the crt / key / ca-bundle / csr in plain text

```bash
curl -X GET "https://<host>/api/ssl/cert/detail" \
  -H "Authorization: Bearer <token>"
```

| Parameter | Type | Required | Description |
| --- | --- | :-: | --- |
| id | int | Yes | Certificate ID |

## POST `/ssl/cert/parse`

Parse a certificate / CSR: reads the domains (SAN + CN), validity, issuer, public key and fingerprints; when key_pem is supplied it also checks that the two match

```bash
curl -X POST "https://<host>/api/ssl/cert/parse" \
  -H "Authorization: Bearer <token>" \
  -H "Content-Type: application/json" \
  -d '{
     "pem": "<string>",
     "key_pem": "<string>"
   }'
```

| Parameter | Type | Required | Description |
| --- | --- | :-: | --- |
| pem | string | Yes | PEM text (a certificate or a CSR; with several certificates only the first leaf is parsed) |
| key_pem | string | No | Private key PEM; when provided the response carries key_match (true/false) or key_error (the key could not be parsed) |

## POST `/ssl/cert/add`

Add a certificate manually (at least one of cert / key / csr; domains are parsed from the certificate when left empty; cert and key are checked against each other and a mismatch is rejected)

```bash
curl -X POST "https://<host>/api/ssl/cert/add" \
  -H "Authorization: Bearer <token>" \
  -H "Content-Type: application/json" \
  -d '{
     "name": "<string>",
     "domains": "<string>",
     "cert_content": "<string>",
     "key_content": "<string>",
     "ca_bundle": "<string>",
     "csr": "<string>",
     "remark": "<string>"
   }'
```

| Parameter | Type | Required | Description |
| --- | --- | :-: | --- |
| name | string | Yes | Certificate name |
| domains | string | No | Domains to record, comma separated |
| cert_content | string | No | Certificate PEM (crt) |
| key_content | string | No | Private key PEM (key) |
| ca_bundle | string | No | CA intermediate chain PEM |
| csr | string | No | CSR PEM |
| remark | string | No | Remark |

## POST `/ssl/cert/update`

Update a certificate (name / content / remark / status); omitted PEM sections keep their value and only an empty string clears them; a key that does not match the certificate is rejected

```bash
curl -X POST "https://<host>/api/ssl/cert/update" \
  -H "Authorization: Bearer <token>" \
  -H "Content-Type: application/json" \
  -d '{
     "id": "<int>",
     "name": "<string>",
     "status": "<int>"
   }'
```

| Parameter | Type | Required | Description |
| --- | --- | :-: | --- |
| id | int | Yes | Certificate ID |
| name | string | Yes | Certificate name |
| status | int | No | 1 enables, 0 disables |

## POST `/ssl/cert/delete`

Delete a certificate

```bash
curl -X POST "https://<host>/api/ssl/cert/delete" \
  -H "Authorization: Bearer <token>" \
  -H "Content-Type: application/json" \
  -d '{
     "id": "<int>"
   }'
```

| Parameter | Type | Required | Description |
| --- | --- | :-: | --- |
| id | int | Yes | Certificate ID |

## POST `/ssl/cert/self-sign`

Generate a self-signed certificate (rcgen; accepts domains and IPs, stores crt/key/csr)

```bash
curl -X POST "https://<host>/api/ssl/cert/self-sign" \
  -H "Authorization: Bearer <token>" \
  -H "Content-Type: application/json" \
  -d '{
     "name": "<string>",
     "domains": "<string>",
     "days": "<int>",
     "remark": "<string>"
   }'
```

| Parameter | Type | Required | Description |
| --- | --- | :-: | --- |
| name | string | Yes | Certificate name |
| domains | string | Yes | Domains / IPs, comma separated |
| days | int | No | Validity in days, defaults to 365 |
| remark | string | No | Remark |

## POST `/ssl/cert/letsencrypt`

Request a certificate from Let's Encrypt (ACME HTTP-01, port 80 must be reachable)

```bash
curl -X POST "https://<host>/api/ssl/cert/letsencrypt" \
  -H "Authorization: Bearer <token>" \
  -H "Content-Type: application/json" \
  -d '{
     "domains": "<string>",
     "email": "<string>",
     "name": "<string>",
     "staging": "<bool>",
     "remark": "<string>"
   }'
```

| Parameter | Type | Required | Description |
| --- | --- | :-: | --- |
| domains | string | Yes | Domains (IPs not allowed), comma separated; the first is the primary domain |
| email | string | Yes | ACME account e-mail |
| name | string | No | Certificate name; defaults to the primary domain |
| staging | bool | No | true uses the Let's Encrypt staging environment |
| remark | string | No | Remark |

