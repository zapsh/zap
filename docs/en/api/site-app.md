---
title: Site Applications
---

# Site Applications

> Applications under a domain site (Application Manager): capability and runtime lookups, deploy, redeploy, start / stop, remove and logs. All of them require Bearer authentication and access to the site_id

## GET `/site/app/caps`

What this site may deploy (the app_type list and port range allowed by the plan)

```bash
curl -X GET "https://<host>/api/site/app/caps" \
  -H "Authorization: Bearer <token>"
```

| Parameter | Type | Required | Description |
| --- | --- | :-: | --- |
| site_id | int | Yes | Site ID |

## GET `/site/app/runtimes`

Available runtime versions (python / nodejs / go and their choices)

```bash
curl -X GET "https://<host>/api/site/app/runtimes" \
  -H "Authorization: Bearer <token>"
```

## GET `/site/app/list_all`

Every site with its applications (site_id / site_name / name / app_type / workdir / orphan), for the two-level dropdown.
A row with `orphan=true` is a **leftover service**: the `zap-app-*.service` unit is still installed on the server while the
database no longer has a record for it (deleted record, restored backup). Such rows have no `id` and an empty `app_type`;
their workdir and port are read from the unit itself, so the panel only offers start / stop / log / clean. Removal still
goes through `POST /site/app/remove`

```bash
curl -X GET "https://<host>/api/site/app/list_all" \
  -H "Authorization: Bearer <token>"
```

## GET `/site/app/list`

List the applications of one site

```bash
curl -X GET "https://<host>/api/site/app/list" \
  -H "Authorization: Bearer <token>"
```

| Parameter | Type | Required | Description |
| --- | --- | :-: | --- |
| site_id | int | Yes | Site ID |

## POST `/site/app/deploy`

Deploy an application (create / update and build; many parameters, meant for a first release or a complex setup)

```bash
curl -X POST "https://<host>/api/site/app/deploy" \
  -H "Authorization: Bearer <token>" \
  -H "Content-Type: application/json" \
  -d '{
     "site_id": "<int>",
     "name": "<string>",
     "app_type": "<string>",
     "runtime_version": "<string>",
     "build_cmd": "<string>",
     "create_venv": "<bool>",
     "workdir": "<string>",
     "entry": "<string>",
     "command": "<string>",
     "port": "<int>",
     "env": "<string>",
     "autostart": "<bool>",
     "install_deps": "<bool>",
     "auto_port": "<bool>",
     "domain": "<string>",
     "mount_path": "<string>",
     "match_mode": "<string>",
     "strip_prefix": "<bool>",
     "repo_url": "<string>",
     "branch": "<string>",
     "git_ref": "<string>",
     "git_subdir": "<string>",
     "git_depth": "<int>",
     "build_output": "<string>"
   }'
```

| Parameter | Type | Required | Description |
| --- | --- | :-: | --- |
| site_id | int | Yes | Site ID (either this or domain) |
| name | string | Yes | Application name (unique within the site), letters, digits and -_. only, at most 48 characters |
| app_type | string | Yes | python / nodejs / go / static / generic, etc. (restricted by the plan's caps.types) |
| runtime_version | string | No | Runtime version (e.g. 3.11 / 20); empty uses the system default |
| build_cmd | string | No | Build command to run first during deployment; empty skips the build |
| create_venv | bool | No | python: whether to create a .venv (on by default) |
| workdir | string | No | Working directory; empty uses the site's web_root |
| entry | string | No | Entry point |
| command | string | No | Custom start command (overrides the per-type template when set; required for generic) |
| port | int | No | Port; combined with auto_port it can be assigned automatically |
| env | string | No | Environment variables, one KEY=VALUE per line |
| autostart | bool | No | Whether to start it automatically on boot / after deployment (default true) |
| install_deps | bool | No | Whether to install dependencies (pip / npm) |
| auto_port | bool | No | Assign the port automatically (ignores port when true) |
| domain | string | No | Public repository URL (empty reuses the existing workdir); a domain instead creates a reverse-proxy site automatically |
| mount_path | string | No | Mount prefix of the reverse proxy on the site, defaults to / |
| match_mode | string | No | Match mode: empty = prefix, exact = exact, prefer = prefer prefix |
| strip_prefix | bool | No | Whether to strip the mount prefix before forwarding |
| repo_url | string | No | Source code repository (empty reuses the existing workdir) |
| branch | string | No | Branch (empty detects the default branch) |
| git_ref | string | No | Specific commit / tag (optional) |
| git_subdir | string | No | Sub-directory inside the repository (when the application root is not the repository root) |
| git_depth | int | No | Shallow clone depth (0 clones the full history) |
| build_output | string | No | Build output directory for static sites, relative to the workdir (empty lets the executor detect it) |

## POST `/site/app/git-update`

Pull the latest code, rebuild and restart (that is, redeploy the application); the best fit for automation

```bash
curl -X POST "https://<host>/api/site/app/git-update" \
  -H "Authorization: Bearer <token>" \
  -H "Content-Type: application/json" \
  -d '{
     "site_id": "<int>",
     "name": "<string>"
   }'
```

| Parameter | Type | Required | Description |
| --- | --- | :-: | --- |
| site_id | int | Yes | Site ID |
| name | string | Yes | Application name (unique within the site) |

## POST `/site/app/action`

Run a start / stop action on an application

```bash
curl -X POST "https://<host>/api/site/app/action" \
  -H "Authorization: Bearer <token>" \
  -H "Content-Type: application/json" \
  -d '{
     "site_id": "<int>",
     "name": "<string>",
     "action": "<string>"
   }'
```

| Parameter | Type | Required | Description |
| --- | --- | :-: | --- |
| site_id | int | Yes | Site ID |
| name | string | Yes | Application name |
| action | string | Yes | start / stop / restart / enable / disable |

## POST `/site/app/remove`

Remove an application (stops it and deletes the process configuration; deleting the data is optional)

```bash
curl -X POST "https://<host>/api/site/app/remove" \
  -H "Authorization: Bearer <token>" \
  -H "Content-Type: application/json" \
  -d '{
     "site_id": "<int>",
     "name": "<string>"
   }'
```

| Parameter | Type | Required | Description |
| --- | --- | :-: | --- |
| site_id | int | Yes | Site ID |
| name | string | Yes | Application name |

## GET `/site/app/log`

Tail of the application log (stdout / stderr)

```bash
curl -X GET "https://<host>/api/site/app/log" \
  -H "Authorization: Bearer <token>"
```

| Parameter | Type | Required | Description |
| --- | --- | :-: | --- |
| site_id | int | Yes | Site ID |
| name | string | Yes | Application name |
| lines | int | No | Number of lines to return, defaults to 200 |

