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

检查商店源更新（只查不装，异步任务返回 task_id）

```bash
curl -X POST "https://<host>/api/appstore/store/check" \
  -H "Authorization: Bearer <token>"
```

## POST `/appstore/store/sync`

同步商店源到最新（下载源码包 → 内容摘要校验 → 原子换入 official/，异步任务返回 task_id）

```bash
curl -X POST "https://<host>/api/appstore/store/sync" \
  -H "Authorization: Bearer <token>" \
  -H "Content-Type: application/json" \
  -d '{
     "ref_name": "<string>"
   }'
```

| 参数 | 类型 | 必填 | 说明 |
| --- | --- | :-: | --- |
| ref_name | string | 否 | 指定版本 / 标签，留空取最新 |

## POST `/appstore/store/upload`

上传商店源码包（multipart，≤ 64 MiB；离线 / 私有分发用）

```bash
curl -X POST "https://<host>/api/appstore/store/upload" \
  -H "Authorization: Bearer <token>" \
  -H "Content-Type: application/json" \
  -d '{
     "file": "<file>",
     "ref": "<string>",
     "digest": "<string>"
   }'
```

| 参数 | 类型 | 必填 | 说明 |
| --- | --- | :-: | --- |
| file | file | 是 | 源码包：.tar.gz / .tgz / .zip |
| ref | string | 否 | 版本号标识，留空自动记为 upload-&lt;时间戳&gt; |
| digest | string | 否 | 期望内容摘要（sha256），留空则解包后就地计算并钉住 |

## GET `/appstore/custom/tree`

自定义包目录树（data/appstore/custom/，仅管理员）

```bash
curl -X GET "https://<host>/api/appstore/custom/tree" \
  -H "Authorization: Bearer <token>"
```

## GET `/appstore/custom/read`

读取自定义包文件内容（限 1MiB 文本）

```bash
curl -X GET "https://<host>/api/appstore/custom/read" \
  -H "Authorization: Bearer <token>"
```

| 参数 | 类型 | 必填 | 说明 |
| --- | --- | :-: | --- |
| path | string | 是 | 相对 custom/ 的文件路径 |

## POST `/appstore/custom/mkdir`

在自定义包目录新建文件夹

```bash
curl -X POST "https://<host>/api/appstore/custom/mkdir" \
  -H "Authorization: Bearer <token>" \
  -H "Content-Type: application/json" \
  -d '{
     "path": "<string>"
   }'
```

| 参数 | 类型 | 必填 | 说明 |
| --- | --- | :-: | --- |
| path | string | 是 | 相对 custom/ 的目录路径 |

## POST `/appstore/custom/write`

保存自定义包文件（.sh 自动 755，其余 644）

```bash
curl -X POST "https://<host>/api/appstore/custom/write" \
  -H "Authorization: Bearer <token>" \
  -H "Content-Type: application/json" \
  -d '{
     "path": "<string>",
     "content": "<string>"
   }'
```

| 参数 | 类型 | 必填 | 说明 |
| --- | --- | :-: | --- |
| path | string | 是 | 相对 custom/ 的文件路径 |
| content | string | 是 | 文件全文 |

## POST `/appstore/custom/delete`

删除自定义包文件或目录（custom/ 根不可删）

```bash
curl -X POST "https://<host>/api/appstore/custom/delete" \
  -H "Authorization: Bearer <token>" \
  -H "Content-Type: application/json" \
  -d '{
     "path": "<string>"
   }'
```

| 参数 | 类型 | 必填 | 说明 |
| --- | --- | :-: | --- |
| path | string | 是 | 相对 custom/ 的路径 |

## POST `/appstore/custom/upload`

上传自定义包源码包（按包原子换入 custom/，覆盖同名包）

```bash
curl -X POST "https://<host>/api/appstore/custom/upload" \
  -H "Authorization: Bearer <token>" \
  -H "Content-Type: application/json" \
  -d '{
     "file": "<file>"
   }'
```

| 参数 | 类型 | 必填 | 说明 |
| --- | --- | :-: | --- |
| file | file | 是 | 源码包：.tar.gz / .tgz / .zip，需含 &lt;分类&gt;/&lt;包名&gt;/app.yaml 结构 |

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

