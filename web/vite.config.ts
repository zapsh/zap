import { readFileSync } from 'node:fs'
import { fileURLToPath, URL } from 'node:url'
import { loadEnv, defineConfig } from 'vite'
import vue from '@vitejs/plugin-vue'
// import vueDevTools from 'vite-plugin-vue-devtools'
import UnoCSS from 'unocss/vite'
import AutoImport from 'unplugin-auto-import/vite'
import Components from 'unplugin-vue-components/vite'
import { ElementPlusResolver } from 'unplugin-vue-components/resolvers'
// import { visualizer } from "rollup-plugin-visualizer";
import Icons from 'unplugin-icons/vite'

// zapd - footer version
function workspaceVersion(): string {
  const fromEnv = process.env.ZAP_VERSION?.trim()
  if (fromEnv) return fromEnv
  try {
    const cargo = readFileSync(fileURLToPath(new URL('../Cargo.toml', import.meta.url)), 'utf-8')
    return cargo.match(/^\[workspace\.package\][\s\S]*?^version\s*=\s*"([^"]+)"/m)?.[1] ?? ''
  } catch {
    return ''
  }
}

const APP_VERSION = workspaceVersion()

// https://vite.dev/config/
export default defineConfig(({ mode }) => {
  console.log(mode)
  const env = loadEnv(mode, process.cwd())
  const useProxy = env.VITE_USE_PROXY === 'true'

  return {
    base: './',
    plugins: [
      vue(),
      // vueDevTools(),
      UnoCSS(),
      AutoImport({
        resolvers: [ElementPlusResolver()],
        imports: ['vue', 'vue-router', 'pinia'],
      }),
      Components({
        resolvers: [ElementPlusResolver()],
      }),
      // visualizer({
      //   gzipSize: true,
      //   brotliSize: true,
      //   emitFile: false,
      //   filename: "a.html", //分析图生成的文件名
      //   open:true //如果存在本地服务端口，将在打包后自动展示
      // }),
      // Material Symbols 图标：`~icons/material-symbols/*` 在构建期被编译成 Vue
      // 组件（统一出口见 src/icons/index.ts），只有用到的图标会进产物。
      Icons({
        // 关闭自动安装：内网/离线构建时 npm 拉取图标包会失败。
        // 需要的图标集需显式安装（当前只用 @iconify-json/material-symbols）。
        autoInstall: false,
        compiler: 'vue3',
      }),
    ],
    resolve: {
      alias: {
        '@': fileURLToPath(new URL('./src', import.meta.url)),
      },
    },
    server: {
      host: '0.0.0.0',
      port: 5173,
      allowedHosts: ['.cn', '127.0.0.1', 'localhost'],
      proxy: useProxy
        ? {
            '/api': {
              target: 'https://127.0.0.1:2663',
              changeOrigin: true,
              secure: false,
              // rewrite: (path) => path.replace(/^\/api/, ''),
            },
          }
        : undefined,
    },
    define: {
      // Zap 版本：workspace 统一版本（根 Cargo.toml [workspace.package]），
      // 由 build.sh 通过 ZAP_VERSION 传入（单独构建时自行解析 Cargo.toml）
      'import.meta.env.VITE_APP_VERSION': JSON.stringify(APP_VERSION),
      // Web 版本：前端包自身版本（web/package.json），与 Zap 版本相互独立
      'import.meta.env.VITE_WEB_VERSION': JSON.stringify(process.env.npm_package_version),
    },
    build: {
      rolldownOptions: {
        output: {
          // 只把**首屏必需**的框架与组件库单独成 chunk：它们比业务代码稳定，
          // 分组后改业务代码时用户不用重下框架部分，也消除主包 >500kB 的告警。
          // 刻意不做 node_modules 一刀切分组：xterm / codemirror 等是路由懒加载的，
          // 一旦混进公共 vendor 会被入口连带首屏加载，反而更慢。
          codeSplitting: {
            groups: [
              {
                name: 'framework',
                test: /node_modules[\\/](?:vue|vue-router|vue-i18n|pinia|@vue|@intlify|@pinia)[\\/]/,
                priority: 20,
              },
              {
                // element-plus 的运行时依赖（弹层定位 / 日期 / 校验等）与组件本体分开，
                // 否则组件本体 + 依赖合成一块会略超 500kB 告警线。
                name: 'ui-deps',
                test: /node_modules[\\/](?:@element-plus|@floating-ui|@popperjs|dayjs|lodash-es|lodash-unified|async-validator|memoize-one)[\\/]/,
                priority: 15,
              },
              {
                name: 'element-plus',
                test: /node_modules[\\/]element-plus[\\/]/,
                priority: 10,
              },
            ],
          },
        },
      },
    },
  }
})
