-- 组件示例：协议 v2 声明式表单 + 结构化返回
--
-- hello / report 的表单由宿主按 manifest 的 actions.<name>.params schema
-- 自动生成（无需 ui.html）；ctx.params 是宿主校验 / coerce 后的原生类型值。
-- legacy 动作没有 params，回落插件级 options 表单，读 ctx.opts（原始字符串）。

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

  -- legacy：v1 行为——options 表单的原始字符串在 ctx.opts，返回可直读文本
  if ctx.action == 'legacy' then
    local opts = ctx.opts or {}
    local msg = opts.msg or 'Hello Zap'
    local count = tonumber(opts.count) or 3
    if opts.upper == 'true' then msg = string.upper(msg) end
    local picked = opts.picked or 'a'
    local files = opts.files or '(none)'
    return ('legacy 结果: msg=%s count=%d picked=%s files=%s'):format(msg, count, picked, files)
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
    at = os.date('%Y-%m-%d %H:%M:%S'),
  }
end
