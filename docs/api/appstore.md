---
title: 应用商店 AppStore
---

# 应用商店 AppStore

> 商店源应用 / 脚本安装、运行与日志

## GET `/appstore/store`

商店源状态（版本号 / 内容摘要 / 包数 / 来源通道）

```bash
curl -X GET "https://<host>/api/appstore/store" \
  -H "Authorization: Bearer <token>"
```

## POST `/appstore/store/check`

检查商店源更新（只查不装，异步任务返回 `task_id`）

```bash
curl -X POST "https://<host>/api/appstore/store/check" \
  -H "Authorization: Bearer <token>"
```

## POST `/appstore/store/sync`

同步商店源到最新（下载源码包 → 内容摘要校验 → 原子换入 `official/`，异步任务返回 `task_id`）

```bash
curl -X POST "https://<host>/api/appstore/store/sync" \
  -H "Authorization: Bearer <token>" \
  -H "Content-Type: application/json" \
  -d '{"ref_name":"v1.2.3"}'   # 可省略，默认取最新
```

## POST `/appstore/store/upload`

上传商店源码包（`.tar.gz` / `.tgz` / `.zip`，multipart，≤ 64 MiB；离线 / 私有分发用）

```bash
curl -X POST "https://<host>/api/appstore/store/upload" \
  -H "Authorization: Bearer <token>" \
  -F "file=@appstore-v1.2.3.tar.gz" \
  -F "ref=v1.2.3" \
  -F "digest=<可选，内容摘要 sha256>"
```

## GET `/appstore/packages`

可安装应用 / 包列表

```bash
curl -X GET "https://<host>/api/appstore/packages" \
  -H "Authorization: Bearer <token>"
```

## POST `/appstore/install`

安装应用

```bash
curl -X POST "https://<host>/api/appstore/install" \
  -H "Authorization: Bearer <token>"
```

## POST `/appstore/uninstall`

卸载应用

```bash
curl -X POST "https://<host>/api/appstore/uninstall" \
  -H "Authorization: Bearer <token>"
```

## POST `/appstore/upgrade`

升级应用

```bash
curl -X POST "https://<host>/api/appstore/upgrade" \
  -H "Authorization: Bearer <token>"
```

## GET `/appstore/scripts/tree`

脚本文件树

```bash
curl -X GET "https://<host>/api/appstore/scripts/tree" \
  -H "Authorization: Bearer <token>"
```

## GET `/appstore/script/read`

读取脚本内容

```bash
curl -X GET "https://<host>/api/appstore/script/read" \
  -H "Authorization: Bearer <token>"
```

## POST `/appstore/script/write`

保存脚本

```bash
curl -X POST "https://<host>/api/appstore/script/write" \
  -H "Authorization: Bearer <token>"
```

## POST `/appstore/script/run`

运行脚本 / 安装任务

```bash
curl -X POST "https://<host>/api/appstore/script/run" \
  -H "Authorization: Bearer <token>"
```

## POST `/appstore/script/stop`

停止运行中的任务

```bash
curl -X POST "https://<host>/api/appstore/script/stop" \
  -H "Authorization: Bearer <token>"
```

## GET `/appstore/runs`

历史运行记录

```bash
curl -X GET "https://<host>/api/appstore/runs" \
  -H "Authorization: Bearer <token>"
```

## GET `/appstore/log/{run_id}`

运行日志

```bash
curl -X GET "https://<host>/api/appstore/log/{run_id}" \
  -H "Authorization: Bearer <token>"
```

## WS `/appstore/ws/{run_id}`

WebSocket 实时日志流

```bash
curl -X WS "https://<host>/api/appstore/ws/{run_id}" \
  -H "Authorization: Bearer <token>"
```

