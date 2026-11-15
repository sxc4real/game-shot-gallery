# 项目开发与动效性能规范（游戏截图画廊）

## 1. 技术栈与架构红线
- **后端**：Rust + Tauri v2（`src-tauri/`），内嵌本地 HTTP 服务（`127.0.0.1:8787`）与 SQLite 数据库。
- **路径备注**：本项目 Rust 代码实际位于 `desktop/src-tauri/`；后文出现的 `src-tauri/` 均指该目录。
- **前端**：纯原生 HTML5 / CSS3 / ES2022+（全部位于 `static/` 目录）。**严禁引入 React、Vue、Tailwind CSS 或任何前端打包构建工具**，所有组件与动效必须用零依赖原生代码实现。
- **静态资源防缓存**：每次修改 `static/style.css` 或 `static/app.js` 后，**必须**同步递增 `static/index.html` 中的 `?v=XX` 版本号（如 `?v=41` -> `?v=42`），否则 WebView2 会继续读取旧缓存。

---

## 2. 排查与修改动效的强制工作流（禁止局部打补丁）
本地 Agent 在修改任何 UI 交互、页面切换或动画问题时，**必须遵守以下流程**：
1. **先盘完整时间轴，再写代码**：禁止只盯着单个报错或抖动的元素做“最小改动（Minimal Diff）”。动手前必须按毫秒顺序梳理整条链路上的所有参与者：
   - 退场视图的状态与位移（是否带 `translateY` 下沉/上浮）
   - 页面的滚动条位置（`window.scrollY` 是否残留）
   - 过渡代理层（Proxy）的起止坐标、缩放比与显隐时机
   - 进场视图与**周围兄弟元素**的并行动画（是否也在上下位移造成视觉晃动）
   - 触发按钮的反馈状态
2. **从源头修复，禁止补丁式覆盖**：不要通过追加 `.is-xxx { animation: none !important; }` 去强行压制症状，必须直接修正动画起点、曲线或状态机逻辑。

---

## 3. WebView2 高刷新率（60fps / 200Hz）性能铁律
- **只动合成层属性**：CSS 过渡与关键帧动画**只能**修改 `transform`（`translate3d`、`scale`、`rotate`）和 `opacity`。严禁动画化 `width`、`height`、`top`、`left`、`margin`、`padding` 或 `backdrop-filter` 模糊半径。
- **退场瞬间立即卸载 `backdrop-filter`**：WebView2 对正在缩放或淡出的大面积毛玻璃图层逐帧重算高斯模糊会导致严重掉帧。任何弹窗（`#settings`）或带悬浮顶栏的页面（`.lib-header`、`.detail-bar`）在加上 `.closing` / `.leaving` / `.collapsing` 的瞬间，**必须立即设置 `backdrop-filter: none`** 并回退为高不透明度纯色背景。
- **长列表缩放退场前剔除离屏元素**：在整页缩放退场（如平铺游戏库、相册详情页）前，必须遍历卡片并隐藏视口外的元素（`r.bottom < -40 || r.top > vh + 40` 时设 `visibility: hidden`），避免 WebView2 在首帧把几十张屏幕外大图重新光栅化进显存。
- **Canvas / WebGL2 渲染克制**：DPR 上限控制在 `1.5 ~ 2`；静态渐变与点阵底纹必须预烘焙到离屏 Canvas（如 `ensureSharedBg`）每帧 `drawImage` 复用；封面贴图必须走 `globalSpriteCache` 离屏缓存，禁止每帧解码图片。

---

## 4. 容器变形（Morph / FLIP）与层级规范
- **禁止 `animation` 与 `transition` 打架**：同一个元素上如果挂了 `animation: ... forwards`，不要指望用 `transition` 去覆盖它的 `transform` 或 `opacity`（CSS 层叠中 `animation` 优先级高于 `transition`）。退场必须使用独立的 `@keyframes xxx-out`，或提前清除 `animation`。
- **测量坐标前必须保持 1:1 原始尺寸**：使用 `getBoundingClientRect()` 计算 FLIP 或形变替身（`.settings-morph-proxy`）坐标时，目标容器在初始隐藏态（`.morph-entering`）**必须保持 `transform: none`**，禁止提前加 `scale(0.95)` 导致测量坐标偏小错位。
- **杜绝双层阴影重影**：形变替身（Proxy）与真实弹窗交叉溶解（Cross-fade）期间，替身**严禁**叠加与真实弹窗相同的重黑 `box-shadow`，否则半透明重叠时会在窗口边缘产生黑色重影。
- **大面板缩回小按钮的“内容先隐”原则**：大弹窗收进小圆钮时，前 `90ms ~ 130ms` 必须先将内部文字和卡片淡出，再由纯色玻璃空壳替身完成圆角与尺寸形变，抵达目标按钮瞬间触发按钮的弹性回弹（`.catch-pop`），避免文字被压扁成杂点。

---

## 5. 视觉风格与安全交互约定
- **黑曜石烟熏磨砂风格**：全局底色 `#050608`，浮层统一使用烟熏黑半透明渐变 + `1px` 微光内描边；所有计数值、分辨率、倒计时必须启用 `font-variant-numeric: tabular-nums` 防止数字跳动。
- **高危操作双层点击验证**：涉及删除本地文件夹、删除磁盘截图文件、清空全部缓存的按钮，前端**必须**实现“第一下点击进入红色警示激活态（`.armed` + 水平微抖动 + 3.5~4s 倒计时）→ 第二下点击才真正发请求”的状态机；后端接口必须校验 `confirmed: true` 才允许执行磁盘删除。
