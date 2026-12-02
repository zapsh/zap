---
title: API Overview
---

# ZAP Control Panel API Reference

> 181 endpoints in total, base path `/api`. The sidebar groups them by feature.

## Authentication

- Every business endpoint carries its credential in a request header: Authorization: Bearer &lt;token&gt;
- Two kinds of credential are accepted: 1) the JWT from /api/auth/login (short-lived; log in again or call /api/auth/reflash_token once it expires); 2) a long-lived API token (created under "Development → Manage API Tokens", prefixed with zap_, optionally expiring and revocable at any time).
- What a caller may reach depends on the role: admin has every permission; reseller manages its own customers; user manages its own resources; demo (read-only demo) may only browse with GET and every write returns 403.
- Uniform response shape: {"code": 0, "message": "OK", "data": ...}; any code other than 0 means failure and message explains it.
- Path variables are written {name} and must be replaced with real values when calling.

## Unified Response

```json
{ "code": 0, "message": "OK", "data": ... }
```

Any `code` other than 0 means failure; `message` carries a human-readable error description.

## Endpoint Index

| Group | Endpoints |
| --- | -: |
| [Health Check](/en/api/health) | 1 |
| [Authentication](/en/api/auth) | 9 |
| [Users](/en/api/user) | 5 |
| [Roles](/en/api/role) | 6 |
| [Menus](/en/api/menu) | 6 |
| [Server Time & Network](/en/api/network) | 7 |
| [IP Pool](/en/api/ip-pool) | 5 |
| [Services & Processes](/en/api/process) | 4 |
| [SSH Service & Keys](/en/api/ssh) | 12 |
| [SSH Terminal (Connections)](/en/api/ssh-terminal) | 18 |
| [System Status & Audit](/en/api/audit) | 6 |
| [Cluster Management](/en/api/cluster) | 19 |
| [File Management](/en/api/file) | 10 |
| [App Store](/en/api/appstore) | 16 |
| [Plugins](/en/api/plugin) | 8 |
| [Sites](/en/api/site) | 20 |
| [Site Applications](/en/api/site-app) | 9 |
| [Development (API Tokens)](/en/api/token) | 5 |
| [SSL/TLS (Certificates)](/en/api/ssl) | 8 |
| [ZAP Settings](/en/api/zap-config) | 7 |
