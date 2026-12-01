---
title: Zap 设置（面板自身配置）
---

# Zap 设置（面板自身配置）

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

| 参数 | 类型 | 必填 | 说明 |
| --- | --- | :-: | --- |
| server | object | 否 | 服务设置：address（绑定 IP，如 0.0.0.0）、port（1-65535）、url_prefix（留空表示不启用前缀） |
| ssl | object | 否 | 证书设置：source（self-signed / library / manual）、cert_id（library 时必填）、cert_file、key_file、cert_content、key_content（manual 时必填，PEM 且需与证书匹配） |

## POST `/system/config/zap/ssl/self-sign`

删除现有证书文件并重新签发自签证书（重启 zapd 后生效）

```bash
curl -X POST "https://<host>/api/system/config/zap/ssl/self-sign" \
  -H "Authorization: Bearer <token>"
```

## GET `/system/config/cluster`

读取集群功能开关：enabled 当前生效值、manual 管理员是否显式设置过（false = 按是否已纳管节点自动判定）、node_count 现有节点数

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

| 参数 | 类型 | 必填 | 说明 |
| --- | --- | :-: | --- |
| enabled | bool | 是 | true 开启 / false 关闭；写入即为显式值，此后不再跟随节点数量自动变化 |

## GET `/system/config/reseller`

读取客户管理（多租户）功能开关：enabled 当前生效值、manual 管理员是否显式设置过（false = 按是否已有客户账号自动判定）、tenant_count 现有客户 / 经销商账号数

```bash
curl -X GET "https://<host>/api/system/config/reseller" \
  -H "Authorization: Bearer <token>"
```

## POST `/system/config/reseller`

保存客户管理功能开关，保存即生效：关闭后侧栏「客户管理」整组菜单（客户列表 / 套餐 / 通知模板 / 群发通知 / 账号能力）与对应动态路由一起消失，客户账号、套餐与授权关系原样保留。与集群不同，这里不给接口加守卫——`/system/user/*` 与「个人中心 → 团队成员」共用，拒了会连带打断成员子账号管理（仅 admin）

```bash
curl -X POST "https://<host>/api/system/config/reseller" \
  -H "Authorization: Bearer <token>" \
  -H "Content-Type: application/json" \
  -d '{
     "enabled": "<bool>"
   }'
```

| 参数 | 类型 | 必填 | 说明 |
| --- | --- | :-: | --- |
| enabled | bool | 是 | true 开启 / false 关闭；写入即为显式值，此后不再跟随客户账号数量自动变化 |

