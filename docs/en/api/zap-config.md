---
title: ZAP Settings
---

# ZAP Settings

> 动态修改 zap.yaml 的 server.*：绑定 IP / 监听端口 / 面板 HTTPS 证书 / URL 前缀；仅 admin，保存后需重启 zapd 生效；其中「功能开关」是运行期开关，保存即生效，不需要重启面板

## GET `/system/config/zap`

读取 Zap 设置：server 配置、当前面板证书信息（CN / 域名 / 有效期 / 是否与私钥匹配）、证书库可选证书、zap.yaml 路径与加载状态

```bash
curl -X GET "https://<host>/api/system/config/zap" \
  -H "Authorization: Bearer <token>"
```

## POST `/system/config/zap`

保存 Zap 设置，按 Tab 部分提交（只传本次修改的部分，未传字段保持不变）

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
| server | object | No | 服务设置：address（绑定 IP，如 0.0.0.0）、port（1-65535）、url_prefix（留空表示不启用前缀） |
| ssl | object | No | 证书设置：source（self-signed / library / manual）、cert_id（library 时必填）、cert_file、key_file、cert_content、key_content（manual 时必填，PEM 且需与证书匹配） |

## POST `/system/config/zap/ssl/self-sign`

删除现有证书文件并重新签发自签证书（重启 zapd 后生效）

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

保存集群功能开关，保存即生效：关闭后侧栏「集群」菜单与动态路由消失、节点采集与告警巡检停止、集群接口返回 403，但节点配置与历史数据原样保留（仅 admin）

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
| enabled | bool | Yes | true 开启 / false 关闭；写入即为显式值，此后不再跟随节点数量自动变化 |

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

