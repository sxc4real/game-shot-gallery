# Game Shot Gallery · 游戏截图画廊

> 本地优先的 Windows 游戏截图画廊：3D 封面球、平铺网格、全屏灯箱。  
> Rust + Tauri v2 + SQLite + 零依赖原生前端，绿色单 exe，数据全部留在本机。

![Rust](https://img.shields.io/badge/Rust-stable-orange?logo=rust)
![Tauri](https://img.shields.io/badge/Tauri-v2-24C8DB?logo=tauri)
![Frontend](https://img.shields.io/badge/Frontend-Vanilla%20JS-yellow)
![Platform](https://img.shields.io/badge/Platform-Windows-0078D6?logo=windows)

> **直接下载 Windows 版**：[GitHub Releases](https://github.com/sxc4real/game-shot-gallery/releases/latest)  
> 下载 `GameShotGallery-win64.zip`，解压后运行 `game-shot-gallery.exe`；数据保存在同目录 `data/`，便携零依赖。

---

## 界面预览

### 3D 封面球首页
![3D 封面球首页](docs/preview-sphere.png)

### Steam 风格平铺游戏库
![Steam 风格平铺游戏库](docs/preview-library.png)

## 简介

游戏截图画廊会把本地截图目录整理成一座可浏览的私人画廊：

- 首页可以在 **3D 封面球** 和 **Steam 风格平铺墙** 之间切换；
- 点进游戏后按 1–5 列浏览截图，单列直接读原图；
- 点击进入全屏灯箱，支持翻页、收藏、查看文件信息；
- 右键游戏可以改名、换封面、打开文件夹、移除或删除；
- 桌面版常驻系统托盘，关窗可收进托盘，数据放在 exe 旁的 `data/`，整个文件夹可拷贝迁移。

项目刻意不使用 React / Vue / Tailwind / 打包器。前端是纯 HTML + CSS + ES2022，动效和 3D 球面都由原生代码实现，启动轻、可调试、没有构建链。

## 功能

### 首页

- **3D 封面球**：Fibonacci 球面分布、屏幕空间跟手拖拽旋转、物理惯性滑行、闲置自转、悬停标题条（含置顶与收藏数）、点击进入。
- **平铺游戏墙**：按最近截图 / 截图数量 / 名称排序，支持搜索、**右键置顶游戏**（置顶优先展示、带角标与菜单锁定高光），以及**「往昔」跨年回忆**（自动匹配往年同日 / 同月截图）。
- 封面 hover 时自动提取主色，驱动背景氛围光；下滑长列表自动浮现右下角 **回到顶部** 悬浮圆钮。
- 平铺与详情页背景使用原生 **WebGL2 DotField**（静态点阵 + 鼠标透镜），页面隐藏或空闲时自动停帧。

### 游戏详情 &「往昔」回忆

- 顶栏直接提供每行 **1–5 列**调整与 **🎲 随机跳转**（同时记忆到 `localStorage`）。
- **单列模式直接加载原图**，按原始比例预览，无需再点灯箱。
- 按时间排序时自动按 **`YYYY-MM` 插入月份时间轴分隔栏**，跨多月时顶栏提供 **📅 年月快速跳转** 浮窗。
- 卡片只显示日期；完整文件名放在 `title` 里，保持版面干净。
- 收藏 ♥ 与右下角 `⋯` 默认透明，鼠标靠近才显形；删除采用“第一次点击进入警示态 → 第二次点击确认”的双层验证。

### 灯箱

- 全屏查看原图，`←` / `→` 翻页，底栏显示 **当前张数进度（`N / M`）**，`F` 收藏，`Delete` 删除，`Esc` 关闭。
- 支持 **双击图片 / `Ctrl+滚轮` `1:1` 缩放与拖拽平移**（按 `0` 键一键复位）。
- 支持 **`Ctrl+C` / 一键复制原图到 Windows 剪贴板**，以及 **`Space` / `▶ 轮播` 幻灯片自动播放**（顶边附带极细进度条）。
- **自适应沉浸模式**：鼠标静止 `2.2s` 自动隐藏底栏、翻页箭头与关闭按钮，移动鼠标或悬停控件即时恢复。
- 信息面板显示文件名、分辨率、日期、大小与完整路径，支持直接打开所在文件夹。

### 游戏管理

- 右键封面球或平铺卡片打开游戏菜单。
- **置顶 / 取消置顶**、打开所在文件夹、上传自定义封面、清除当前封面。
- **重命名**只改画廊显示名，不改本地文件夹；通过 `game_aliases` 持久化映射。
- **仅从画廊移除**会加入 `ignored_games` 名单；在**设置面板中可查看并一键恢复（或全部恢复）扫描**。
- **删除本地文件夹**会移入 Windows 回收站，必须二次确认；散图模式不会删除配置根目录。

### 设置与桌面集成

- **后台目录实时监听**：基于 Windows `ReadDirectoryChangesW` 自动检测根目录新增/删除截图，无感增量入库并刷新视图。
- 配置多个截图根目录（自动标出失效或未连接的目录）、SteamGridDB API Key、查看图库统计、清理孤儿缓存、清空全部缓存，以及一键恢复已忽略游戏。
- 关闭窗口行为支持在「每次询问 / 最小化到托盘 / 直接退出」之间切换，首次选择后自动记忆生效，使用应用内深色玻璃 Toast 与确认弹窗代替原生系统弹窗。
- 托盘图标双击恢复窗口；单实例运行，重复启动会聚焦已有窗口。

### 封面策略

优先级从高到低：

1. 游戏文件夹里的手动封面：`cover.jpg|jpeg|png|webp|bmp`
2. SteamGridDB 竖版海报（需要 API Key）
3. 用该游戏最新截图居中裁成 2:3 兜底

抓取采用信号量并发、网络错误/429 重试、7 天未匹配缓存，避免反复请求。

## 技术栈

| 层 | 技术 |
| --- | --- |
| 桌面壳 | Tauri v2（Windows / WebView2） |
| 后端 | Rust、axum、rusqlite、image、kamadak-exif、reqwest |
| 数据 | SQLite（`gallery.db`）+ 本地缩略图/封面缓存 |
| 前端 | 原生 HTML5 / CSS3 / ES2022，无框架、无打包器 |
| 背景 | 原生 WebGL2 instanced quads |

## 架构

```mermaid
flowchart LR
  UI[WebView2 / 原生前端] -->|HTTP 127.0.0.1:8787| API[Rust axum]
  API --> DB[(SQLite)]
  API --> FS[截图根目录]
  API --> CACHE[thumbs / covers 缓存]
  API -. 可选 .-> SGDB[SteamGridDB]
  SCAN[增量扫描线程] --> DB
  SCAN --> FS
```

桌面版启动时先打开 `about:blank`，等本地 HTTP 服务就绪后再加载页面。前端与后端只通过 `127.0.0.1:8787` 通信，截图文件始终从本地读取，不上传云端。

## 目录结构

```text
.
├─ static/                     # 前端原生资源（无构建）
│  ├─ index.html
│  ├─ app.js
│  ├─ style.css
│  ├─ dotfield.js              # WebGL2 点阵背景
│  └─ favicon.svg
├─ desktop/
│  ├─ package.json             # Tauri CLI
│  └─ src-tauri/
│     ├─ src/
│     │  ├─ main.rs            # Tauri 入口 / 托盘 / 关闭流程
│     │  ├─ http.rs            # axum 路由、静态资源、图片与剪贴板服务
│     │  ├─ db.rs              # SQLite schema 与查询（含往昔跨年筛选）
│     │  ├─ scan.rs            # 增量扫描
│     │  ├─ watcher.rs         # Windows 目录实时监听（ReadDirectoryChangesW）
│     │  ├─ thumbs.rs          # 缩略图、EXIF 方向、游戏目录解析
│     │  ├─ covers.rs          # SteamGridDB、兜底封面、meta 缓存
│     │  ├─ state.rs           # 配置与全局状态（支持 GSG_DATA / GSG_STATIC）
│     │  ├─ textkey.rs         # 拼音 / 自然排序
│     │  └─ util.rs            # 剪贴板 CF_DIB、回收站删除、系统调用
│     ├─ icons/                # 应用与托盘图标套组
│     ├─ tauri.conf.json
│     └─ Cargo.toml
├─ tools/
│  └─ make_icon.py             # 生成 1024px 主图与全套 .ico / .png 图标
├─ docs/
│  ├─ preview-sphere.png       # 3D 封面球首页预览图
│  └─ preview-library.png      # Steam 风格平铺游戏库预览图
├─ AGENTS.md                   # 开发与动效性能规范
└─ README.md
```

> 本机运行后还会出现 `data/`、`release/`、`desktop/src-tauri/target/` 等目录，均已在 `.gitignore` 中排除，不会进入仓库。

## 快速开始

### 环境要求

- Windows 10 / 11，已安装 **WebView2 Runtime**（Win11 通常自带）
- Rust stable + MSVC 工具链
- 可选：Python 3.10+ + Pillow（仅重新生成桌面图标 `tools/make_icon.py` 时需要）

### 开发运行（源码热加载）

```bash
# 直接通过 Cargo 运行 debug 源码版（自动读取仓库 static/ 热更新前端）
cargo run --manifest-path desktop/src-tauri/Cargo.toml
```

如需让源码版复用已有发布版的数据目录，可设置 `GSG_DATA` 环境变量：

```powershell
$env:GSG_DATA = "desktop\src-tauri\target\release\data"
cargo run --manifest-path desktop/src-tauri/Cargo.toml
```

### 构建绿色 exe

```bash
cargo build --release --manifest-path desktop/src-tauri/Cargo.toml
```

产物：

```text
desktop/src-tauri/target/release/game-shot-gallery.exe
```

把它和同目录的 `data/` 放在一起即可分发；首次启动会自动创建 `data/`、`gallery.db`、`thumbs/`、`covers/`。

## 使用说明

### 添加游戏

1. 打开右上角设置，添加一个或多个截图根目录。
2. 根目录下**每个子文件夹视为一个游戏**；直接放在根目录里的散图归属根目录名。
3. 保存后自动扫描；之后启动会做增量扫描，也可手动「重新扫描」。

支持的图片格式：`jpg`、`jpeg`、`png`、`webp`、`bmp`。

### 封面

- 想固定封面：在游戏文件夹放 `cover.jpg`（或 png/webp）。
- 想用官方海报：在设置里填入 SteamGridDB API Key，然后点「抓取封面」。
- 不填 Key 也能用：会自动取该游戏最新截图裁剪成 2:3 作为兜底封面。

### 快捷键

| 场景 | 按键 |
| --- | --- |
| 平铺页搜索 | `/` 或 `Ctrl+F`（`Esc` 返回封面球） |
| 灯箱翻页 | `←` / `→` / 滚轮 |
| 灯箱缩放与平移 | `双击图片` / `Ctrl+滚轮` / 左键拖拽（按 `0` 复位） |
| 灯箱幻灯片轮播 | `Space` |
| 复制原图到剪贴板 | `Ctrl+C` |
| 灯箱收藏 / 删除 | `F` / `Delete` |
| 关闭灯箱 | `Esc` / 右键 |
| 详情页 / 往昔页返回 | 左上角返回按钮 / 右键 |

## 数据与隐私

- 桌面版数据目录：**exe 同级的 `data/`**；开发版默认在 `desktop/src-tauri/target/debug/data/`，支持通过 `GSG_DATA` 环境变量指定。
- 目录内容：`config.json`、`gallery.db`、`thumbs/`（缩略图）、`covers/`（封面与 `meta.json`）。
- 截图只在本地读取；只有启用 SteamGridDB 抓取时才会向该服务发送游戏名。
- `sgdb_key` 以明文保存在本地 `config.json`，请使用单独的、权限有限的 Key。
- `data/`、`release/` 已被 `.gitignore` 排除，不会把个人截图路径、收藏记录或封面缓存推到仓库。

## 开发约定

动手改 UI / 动效前请先读 [`AGENTS.md`](./AGENTS.md)，里面写了这个项目的硬约束：

- 前端禁止引入 React / Vue / Tailwind 或打包工具；
- 动画与过渡只动 `transform` / `opacity`；
- 退场瞬间立即卸载大面积的 `backdrop-filter`；
- 长列表缩放退场前先隐藏视口外卡片；
- 删除类操作必须双层点击确认，后端校验 `confirmed: true`；
- 修改 `static/style.css` 或 `static/app.js` 后必须递增 `static/index.html` 里的 `?v=XX`。

## 测试

```bash
# Rust 单元测试
cargo test --manifest-path desktop/src-tauri/Cargo.toml

# 前端语法校验（需 Node.js）
node --check static/app.js
```

## 核心 API

| 方法 | 路径 | 说明 |
| --- | --- | --- |
| GET | `/api/games?sort=time\|name` | 游戏列表、置顶状态与封面版本号 |
| GET | `/api/games/{name}/shots?sort=time\|name&fav=1` | 某游戏的截图 |
| GET | `/api/favorites` | 全部收藏 |
| GET | `/api/on-this-day?mode=auto\|day\|month` | 「往昔」往年同日 / 同月截图与计数 |
| POST | `/api/fav` | 切换收藏 |
| POST | `/api/games/pin` / `/api/games/restore` | 置顶游戏 / 恢复已忽略游戏 |
| POST | `/api/shots/copy` | 将原图写入 Windows 剪贴板（`CF_DIB`） |
| POST | `/api/scan` / GET `/api/scan/status` | 触发扫描 / 扫描进度与图库版本号 |
| POST | `/api/covers/refetch` / GET `/api/covers/status` | 抓取封面 / 进度 |
| GET | `/api/stats` | 图库与缓存统计 |
| POST | `/api/cache/clean` / `/api/cache/clear` | 清理孤儿缓存 / 清空缓存 |
| GET | `/thumb?path=...` / `/image?path=...` | 缩略图 / 原图 |
| GET | `/cover?game=...` | 封面（手动 > 缓存 > 兜底） |

所有接口仅监听 `127.0.0.1`，没有对外认证。请勿把 8787 端口暴露到公网。

## 已知限制

- 主要面向 Windows；Tauri 代码原则上可跨平台，但托盘、WebView2 和删除到回收站等流程只在本机验证过。
- 截图根目录建议使用本地磁盘；网络盘/休眠磁盘上的扫描与缩略图生成会明显变慢。
- 本地 HTTP 服务优先使用 8787 端口（可通过 `GSG_PORT` 指定），若被占用会自动回退到随机空闲端口，并通过本地随机会话令牌 + 同源校验保护接口。
- 项目暂未提供自动更新、云同步或移动端。

## 致谢

- [Tauri](https://tauri.app/) 与 [WebView2](https://developer.microsoft.com/microsoft-edge/webview2/)
- [SteamGridDB](https://www.steamgriddb.com/) 提供封面数据
- DotField 背景基于 WebGL2 原生重写
