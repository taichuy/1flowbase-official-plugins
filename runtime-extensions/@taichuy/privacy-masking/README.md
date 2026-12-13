# Privacy Masking（隐私脱敏）

`1flowbase` 官方隐私脱敏后台插件，提供 **脱敏规则**、**脱敏主体**、**脱敏日志** 三个管理视图，在模型调用发往外部供应商之前自动将敏感信息替换为确定性占位符（`{{KIND_<8位标签>}}`），并默认开启**双向还原**。

## 核心能力

- **脱敏规则**：内置 12 类常见规则（PEM 私钥、主流云/AI API Key、JWT 令牌、连接串密码、配置密钥赋值、中文对话密码/密钥、电子邮箱、中国大陆手机号防订单号误杀、中国大陆 18 位身份证 GB 11643 校验、银行卡 Luhn 校验、加密钱包私钥、公网 IPv4），支持线性时间自定义正则表达式、白名单豁免及在线试一试预览。
- **脱敏主体**：点击「新建主体」，选择主体类型，再搜索未配置的对象并保存。切换类型会清空未保存的对象和配置。按类型显示已配置和未配置的对象，支持搜索、状态筛选和勾选批量配置。直接打开行开关即可使用全部已启用规则和双向还原；停用保留配置，清除绑定不会删除原对象。支持为工作区内的 **模型实例（`model_provider_instance`）** 与 **`agent-flow`（`agent_flow`）** 独立启停脱敏、选择「全部已启用规则 / 指定规则」以及控制「双向还原」开关（默认开启）。多重命中按 `agent_flow -> model_provider_instance` 路由链顺序执行，双向还原按后进先出（LIFO）逆序还原。
- **脱敏日志**：记录结构化脱敏元数据与脱敏后上下文摘要，**绝不落盘任何原始敏感明文**，支持按主体类型、占位符类型与 Flow Run ID 筛选及游标分页。

从 0.1.4 起，插件通过通用 PluginData v1 管理设置、自定义规则与已修改的内置规则、主体绑定及规则选择，宿主只接收完整策略用于执行。只读操作可直接展示非空的旧 `workspace_config.policy_json`，不申请写权限；首次进入编辑写操作或重试发布时在工作区锁下迁移。校验后在同一事务标记迁移完成并清除旧文档，不自动发布；空白工作区也不会自动发布默认策略。新设置写入 `workspace_settings`；旧 `workspace_config` 为回退保留（旧字段为 NOT NULL），正常编辑不写入它。

## 采集日志脱敏（`agent_logs`）

`GET …/subjects` 的 `agent_logs` 返回已有绑定，`GET …/subjects?view=candidates` 返回未绑定项（`binding: null`）。在 `…/subjects/agent_logs/{subject_id}` 使用 `PUT` 保存或 `DELETE` 删除绑定。`all` 表示全部采集来源。日志只做单向脱敏，`restore_output` 始终为 `false`。

所有采集来源共用一个全局主体。请先将宿主升级到支持 `agent_logs` 采集脱敏的构建，再安装本版本。历史日志不变。

## 打包与安装（Linux x86-64）

将插件仓库与匹配版本的宿主仓库相邻检出。宿主目录须命名为 `1flowbase`，以便 Cargo 解析相对路径。准备 Rust（含 `x86_64-unknown-linux-gnu` target）、Node.js 和 `tar`。在本插件目录 `runtime-extensions/@taichuy/privacy-masking` 执行：

```bash
host="$(cd ../../../../1flowbase && pwd)"
out="$PWD/target/pkg-out"
cargo test --locked -j 2
cargo build --locked -j 2 --release --target x86_64-unknown-linux-gnu
node "$host/scripts/node/plugin/cli.js" package . \
  --runtime-binary "$PWD/target/x86_64-unknown-linux-gnu/release/privacy-masking" \
  --target x86_64-unknown-linux-gnu --out "$out"
sha256sum "$out/1flowbase@privacy-masking@0.1.4@linux-amd64.1flowbasepkg"
```

1. 使用有安装权限的账户进入 **设置 → 扩展中心**，上传 `.1flowbasepkg`。上述命令产出未签名的开发包；仅在隔离验证环境按宿主给出的风险提示确认，正式部署应使用可信签名包。**同族升级上传可能切换当前版本；先确认下文的切换条件。**
2. 由 **Root** 在扩展中心对该安装版本显式启用，并审核和授权相应托管贡献：`privacy.subjects.read`（读取主体、内置规则和调用上下文）、`privacy.policy.sync`（同步策略及预览）、`privacy.logs.read`（读取审计日志）。同时按清单授权该贡献的基础权限：`service.execute`，以及适用的 `plugin_data.owned.read` 或 `plugin_data.owned.write`（写授权已含读）。启用后进入 **设置 → 隐私脱敏**，确认当前工作区正确。

## 模型与 Agent-Flow 主体验证

1. 使用测试工作区、测试模型实例和回显型测试供应商。开启脱敏，启用邮箱内置规则；先用规则页的 **在线试一试** 检查合成测试地址 `privacy-check@acme-corp.org` 会被换成占位符，不需要使用真实凭证。内置邮箱规则会自动放行 RFC 2606 保留的 `example.com`、`example.net`、`example.org` 和以 `.example`、`.test`、`.invalid`、`.localhost` 结尾的域名，因此不要用这些域名验证脱敏。
2. 在 **脱敏主体 → 模型实例** 选择该模型实例并开启脱敏，确认 **双向还原** 默认开启。用同一测试地址直接调用该实例，确认外部请求只携带占位符，回显的占位符在用户侧还原为测试值。
3. 在 **脱敏主体 → Agent-Flow** 选择使用该实例的已发布 Agent-Flow 并开启脱敏，再确认默认开启双向还原。通过该流程发送同一测试值，核对外部请求与用户响应，并在 **脱敏日志** 分别按主体类型和 Flow Run ID 查询。日志只能包含脱敏上下文与命中元数据，不能包含原始测试值。为隔离两条验证路径，可先为流程配置与模型实例不同的指定规则，再分别命中两组规则；同一值不会因为已由上一层脱敏而再命中一次。

## 停用、撤权与回滚

- Root 停用安装或撤销 `privacy.policy.sync` 后，宿主清除该安装发布的运行策略；新调用应立即停止应用该策略，无需重启或等待缓存过期。撤销 `privacy.subjects.read` 或 `privacy.logs.read` 会立即拒绝受该权限保护的操作，不等同于清除已发布策略。重新启用时重新核对授权，在目标工作区显式保存配置以发布新的策略，再重复模型与 Agent-Flow 主体验证。
- 保存配置先提交插件数据并递增 `revision`，再同步宿主。同步失败或无法确认 `published_revision` 时，页面显示「已保存，未生效」，可按「重试发布」；无需重填。收到同步失败并不代表编辑已回滚。工作区锁只串行化同一 Linux 网络命名空间内的插件进程，不是分布式锁。关联切换使用 revision 指针与事务 Upsert，不依赖 SQL 复合 unique 或外键。

### 管理操作：导入与回退

以下路径相对于 `/api/console/managed-services/privacy-masking`，使用已授权的控制台会话与 CSRF。工作区由宿主会话确定；导入的 `workspace_id` 仅用于防止选错工作区。

- **一次性导入历史 authoring 快照**：不要先在空集合上保存或发布。只读导出并对账编辑态和当前 runtime snapshot；通过 `POST /policy/import` 提交 `{"workspace_id":"<目标工作区>","policy":{"enabled":true,"allowlist":[],"rules":[...],"subject_bindings":[...]},"builtin_override_ids":["<需要保留显式设置的 builtin ID>"]}`。`builtin_override_ids` 可省略；如果明确知道用户设置恰等于当前默认值，列出该规则以保留显式配置。导入只写插件集合。中断后用**同一个文件**重试；已正常配置的工作区拒绝导入。用 `GET /state` 核对规则和绑定后，才用 `POST /publication/retry`（请求体 `{}`）发布，确认 `pending=false` 且 `published_revision=revision`。
- **回退到读取旧 JSON 的包之前**：在当前 0.1.4 包仍处于活动状态时调用 `POST /policy/rollback-export`（请求体 `{}`）。此操作把当前编辑数据写入工作区的 `policy_json` 和 `config_updated_at`，不发布、不清理新集合。每个有配置的工作区分别执行，确认成功后再切换旧包。旧 `string` 字段受 PluginData v1 的 64 KiB 限制；超出时不能用此路径回退，不要截断。
- **切换前的停止条件**：某些旧试验宿主因已有 authoring 行拒绝通用 `sync_policy`。0.1.4 不绕过该保护，也不读取、修改或删除这些旧表。启用前确认目标宿主接受正常 `sync_policy`，可在受控切换窗口完成导入和核对；同族上传可能自动选择，不要把上传当预检。
