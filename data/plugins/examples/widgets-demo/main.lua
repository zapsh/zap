-- 组件示例：协议 v2 声明式表单 + 结构化返回
--
-- hello / report 的表单由宿主按 manifest 的 actions.<name>.params schema
-- 自动生成（无需 ui.html）；ctx.params 是宿主校验 / coerce 后的原生类型值，
-- 也是插件唯一的入参通道。

function on_run(ctx)
  local p = ctx.params or {}

  -- report：返回对象数组 → 宿主渲染成表格
  if ctx.action == 'report' then
    local n = tonumber(p.rows) or 3
    if n < 1 then n = 1 end
    if n > 20 then n = 20 end
    local rows = {}
    for i = 1, n do
      rows[#rows + 1] = {
        id = i,
        name = '条目 ' .. i,
        score = (i * 37) % 100,
        ok = i % 2 == 0,
      }
    end
    return rows
  end

  -- hello（默认动作）：返回对象 → 宿主渲染成键值列表
  local name = p.name
  if name == nil or name == '' then name = 'World' end
  local greeting = p.greeting
  if greeting == nil or greeting == '' then greeting = 'Hello' end
  local message = greeting .. ', ' .. name .. '!'
  if p.loud == true then message = string.upper(message) end
  return {
    message = message,
    greeting = greeting,
    -- 沙箱不含 os 库：取时间走宿主 API zap.date（chrono 格式串）
    at = zap.date('%Y-%m-%d %H:%M:%S'),
  }
end
