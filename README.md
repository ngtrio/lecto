# Lecto

**Lecto** 是一款自用优先、面向开源社区打磨的**单容器轻量自托管 EPUB 电子书管理与英文双语精读服务**。

前端（Vite + React + `foliate-js`）在构建期编译为静态 SPA，经由 `rust-embed` 直接内嵌进 Rust（Axum + SeaORM）单二进制可执行文件中：无需 Calibre 依赖、默认 SQLite WAL 零运维单文件存储（按需可无缝切换 PostgreSQL）、空载内存占用低于 100 MB，适合个人或家庭少量账号长期自托管使用。

---

## 核心特性

- **单容器轻量化部署 & 前后台权限分离**
  - 首次启动引导创建管理员账号，关闭公开注册，支持一次性邀请码添加家庭成员。
  - 书库运维（批量上传 EPUB、元数据与封面编辑、删书、全局 AI 接口配置、后台整书翻译队列）集中在管理后台（`/admin`）；前台面向所有成员提供纯净阅读、个人书架、阅读进度与划线隔离。
- **纯只读 EPUB 入库与智能翻译体检**
  - 入库计算 `sha256` 全站去重且绝不改写原始 EPUB 文件，自动解析 OPF 元数据、目录与封面。
  - 毫秒级入库体检：基于正文语种探测自动防呆跳过中文书，自动识别封面/版权/目录/索引等非正文跳过页，并预估待译章节数与 Token 消耗区间。
- **桌面 & 移动端响应式现代阅读器**
  - 基于 `foliate-js` 深度封装，支持分页（宽屏自适应双栏/单栏）与连续滚动、4 套温润阅读主题（纸感暖白 / 羊皮护眼 / 青绿柔光 / 深邃墨夜）、3 组中英字体配对、交互式多级目录以及跨设备防抖同步阅读进度（CFI）。
- **英文双语精读工作流**
  - **四模式零跳动秒切**：`original`（纯原文）、`dual`（逐段双语）、`mask`（模糊遮罩、点击单段揭晓）、`translated`（纯译文）；译文节点经 CFI 过滤器彻底隔离，双语模式下划线切回纯原文位置零偏移。
  - **共享译文缓存 & 双优先级调度**：同翻译配置下译文全站共享，换设备或换家庭成员零重复调用 LLM；阅读器前台翻页高优插队 SSE 流式出译文，管理后台整书翻译队列支持暂停、断点续翻、重试失败块与限流/欠费保护。
  - **三态本书术语表**：支持导入前自动预提取 `proposed` 候选术语，人工审核为 `confirmed` 或 `locked`（译后机械校验防专有名词漂移），随时支持按最新术语表重翻单章。
  - **OpenAI-Compatible 接口**：兼容 OpenAI、DeepSeek、Qwen、Gemini 及本地 Ollama 等 `/v1/chat/completions` 接口；支持管理员全局配置与成员个人覆盖，API Key 采用 AES-256-GCM 加密落库。
- **多色划线笔记、Obsidian 导出与划词 AI 释义**
  - 支持 5 种语义高亮色与批注、按章节分组定位，以及一键导出带 YAML Frontmatter 的结构化 **Obsidian Markdown** 笔记。
  - 选中英文单词、短语或长难句时，自动携带所在完整句语境流式获取 AI 释义，并可一键存为笔记或加入本书术语表。

> **当前版本范围说明（MVP v0.1）**：专注标准 `.epub` 电子书的在线管理与双语精读；`.txt` 自动转 EPUB、双语 EPUB 离线重打包导出、OPDS / KOReader 同步、PDF 支持等规划在后续阶段迭代。

---

## Docker Compose 一键部署

### 1. 快速启动（默认 SQLite WAL）

```bash
git clone <repository-url>
cd lecto

# 预先创建数据目录（容器内以 UID/GID 1000 的非 root 用户 lecto 运行）
mkdir -p data

# 构建并后台启动单容器服务（首次启动会自动构建本地镜像）
docker compose up -d
```

启动完成后访问 `http://localhost:8765`：
1. 首次访问时系统会自动进入 `/setup` 页面，引导创建首位管理员账号。
2. 登录后前往右上角/左下角入口进入 **管理后台（`/admin`）**，配置 OpenAI-Compatible AI 接口并上传 `.epub` 电子书即可开始阅读与双语精读。

### 2. 数据持久化与权限说明

挂载目录 `./data:/data` 保存全部状态，升级容器只需重建镜像并重启即可无损保留数据：

```text
data/
├── lecto.db        # 默认 SQLite WAL 数据库（启用 PostgreSQL 时不使用）
├── .secret_key     # 未显式配置 LECTO_SECRET_KEY 时自动生成的持久密钥
├── blobs/          # 按 sha256 分片存储的不可变原始 EPUB 文件
└── covers/         # 提取或上传的书籍封面图
```

### 3. 可选：HTTPS 反向代理与 PostgreSQL

- **HTTPS 部署**：在 Nginx / Caddy / Traefik 后对外提供 HTTPS 时，建议在 `docker-compose.yml` 中取消注释 `LECTO_COOKIE_SECURE: "true"`（注意为 SSE 端点关闭反向代理缓冲，例如 Nginx 设置 `proxy_buffering off;`）。
- **固定加密密钥**：如需跨机器迁移或独立管理密钥，可取消注释 `LECTO_SECRET_KEY` 并填入随机密钥（例如 `openssl rand -hex 32`）。
- **切换 PostgreSQL**：如需使用外部或同栈 PostgreSQL，直接参考 `docker-compose.yml` 中的注释取消 `LECTO_DATABASE_URL`、`depends_on` 与 `postgres` 服务即可自动执行迁移并切换。

---

## 环境变量说明

| 环境变量 | 默认值 | 说明 |
| :--- | :--- | :--- |
| `LECTO_DATA_DIR` | `./data`（容器内 `/data`） | 持久化数据目录，存放默认 SQLite 数据库、`.secret_key`、原始 EPUB `blobs/` 与封面 `covers/` |
| `LECTO_PORT` | `8765` | HTTP 服务监听端口 |
| `LECTO_DATABASE_URL` | `sqlite://<LECTO_DATA_DIR>/lecto.db?mode=rwc` | 可选；填写 `postgres://user:pass@host:5432/dbname` 自动切换至 PostgreSQL |
| `LECTO_SECRET_KEY` | 自动生成至 `<LECTO_DATA_DIR>/.secret_key` | 可选；用于 Session 签名与数据库中 AI API Key 的 AES-256-GCM 加密 |
| `LECTO_COOKIE_SECURE` | `false` | 可选；设为 `true` 或 `1` 时为 Session Cookie 添加 `Secure` 属性（HTTPS 部署建议开启） |
| `RUST_LOG` | `lecto_backend=info,tower_http=info` | 可选；Rust `tracing` 日志过滤级别 |

---

## 本地开发与 OpenAPI 类型同步

### 环境要求

- **Rust**：支持 Edition 2024 的工具链（Rust `1.85+`），以及 C 编译工具链（`build-essential` / Xcode CLT，用于编译内嵌 SQLite 与 `ring`）
- **Node.js**：`22+`
- **pnpm**：`10+`（可通过 `corepack enable` 启用）

### 开发模式运行

```bash
# 1. 安装前端依赖，并首次构建 web/dist（Rust 通过 rust-embed 在编译期校验 web/dist 目录存在）
pnpm --dir web install
pnpm --dir web run build

# 2. 启动前端开发服务器（默认 http://localhost:5173，自动将 /api 代理至 127.0.0.1:8765）
pnpm --dir web run dev

# 3. 另开终端启动 Rust 后端（默认监听 http://127.0.0.1:8765）
cargo run --bin lecto
```

> 若后端使用自定义端口（如 `LECTO_PORT=9000 cargo run --bin lecto`），可在启动前端时同步指定 `LECTO_PORT=9000 pnpm --dir web run dev`，Vite 代理会自动跟随该端口。

### OpenAPI 契约与前端类型同步

Lecto 以 Rust 后端的 `utoipa` Schema 作为接口唯一真相来源，前端 TypeScript 类型文件 `web/src/lib/api/schema.d.ts` 由 OpenAPI 规范自动生成。每当修改后端路由或请求/响应 DTO 后，运行仓库内置脚本同步即可：

```bash
./scripts/gen-api.sh
```

该脚本依次执行：

```bash
cargo run --bin gen-openapi -- backend/openapi.json
pnpm --dir web run gen:api
```

### 测试与生产单二进制构建

```bash
# 运行后端单元测试与集成测试（含 EPUB 块提取 Golden Test 与 FakeLlmAdapter 端到端测试）
cargo test --workspace

# 运行前端测试（含与后端共享夹具的块提取 Golden Test）
pnpm --dir web test

# 编译前端静态包并打入单二进制 release 可执行文件（产物：target/release/lecto）
pnpm --dir web run build
cargo build --release --bin lecto
```

---

## 项目结构

```text
lecto/
├── Cargo.toml                 # Rust workspace（edition 2024）
├── backend/                   # Rust Axum + SeaORM 后端服务
│   ├── migration/             # SQLite / PostgreSQL 双兼容迁移
│   └── src/                   # auth / epub / storage / llm / translation / library / reader / web_assets
├── web/                       # Vite + React + TypeScript + TanStack SPA
│   ├── src/lib/api/           # OpenAPI 生成类型与 SSE 客户端
│   ├── src/lib/foliate-adapter/ # foliate-js 深度封装（双语层注入与 CFI 隔离）
│   └── vendor/foliate-js/     # 锁定版本的 MIT foliate-js 阅读内核
├── fixtures/                  # 跨 Rust 与前端共享的 EPUB 块提取 Golden Test 夹具
├── scripts/gen-api.sh         # OpenAPI JSON 导出与 TS 类型同步脚本
├── Dockerfile                 # 三阶段单容器构建（Node -> Rust -> Debian slim）
└── docker-compose.yml         # 单容器一键部署配置（附可选 PostgreSQL 示例）
```

---

## License

本项目采用 [MIT License](./Cargo.toml) 开源。
