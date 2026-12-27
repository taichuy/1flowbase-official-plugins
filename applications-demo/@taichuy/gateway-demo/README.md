# Gateway Demo

release v27：模型供应商列表排除已卸载插件，保留的实例单独管理。可从官方目录重新安装。支持完整 URL 的供应商在 API Endpoint 旁显示开关和协议地址预览。

Release v27: Uninstalled providers are separated from active providers. Manage retained instances separately and reinstall available plugins from the official catalog. Supported endpoints include an inline Full URL switch and a protocol-aware preview.

release v26：应用抽屉新增「添加模型」和「API」页签。OpenAI Chat Completions、OpenAI Responses 和 Anthropic Messages 分别提供可复制的 URL、cURL 和官方文档入口。示例读取默认路由的请求模型名，使用环境变量 `API_KEY`，不包含真实密钥。

此模板来自本地 `/route` 工作台，包含页面、关联应用、数据模型定义及关系、MCP 实例 `1flowbase`。页面中的分页、筛选和区块设置随页面文档一起保存。

`manifest.json` 使用 `1flowbase.application-template-archive/v1`，分片保留完整 `1flowbase.portable-template/v4` 定义。`package.release.template_id` 为稳定身份，`release_version` 为正整数。内容变更必须递增版本，同版本不同 ZIP bytes 拒绝发布。发布、签名与工具用法见 [应用模板说明](../../README.md)。

release v3 同步报表三个区块的源码、`reportState` 端口声明和 `usage.reportState` 映射：概览统一请求数据，趋势图及用户表共享当前结果；筛选更新期间保留已有结果，切回页面复用当前查询。升级时这些定义一起安装，页面和区块的模板 ID 保持不变。

模板仅携带定义，不包含业务数据记录、用户密码、供应商密钥或外部数据库连接。系统内置数据模型按 code 引用，页面依赖宿主内置的 `1flowbase@2.0.0`。

后端镜像内置本目录。默认在启动时安装或更新模板，已有资源直接覆盖，缺失资源新增；不会根据用户是否编辑进行保护。设置 `API_APPLICATION_TEMPLATE_AUTO_UPDATE=false` 可同时关闭空库初始化和后续自动更新。扩展中心的“应用模板”仍允许手动安装。

升级不删除模板未提及的资源与业务记录。安装失败不会记录为成功版本，后续启动可重试。

## 工作流节点 MCP

release v4 增加工作流节点工具分组，提供 HTTP、SQL、数据 CRUD、模板转换、代码和变量聚合的配置示例与单点调试入口。先读取 `application_create_workflow` 的完整说明，再创建或复用应用、获取节点目录、保存编排并调试。节点调用在 `mcp_call` 外层传入这份前置说明的当前 `des_id`；应用、节点与权限仍由后端校验。单点执行不会自动运行上游，写节点会真实修改授权数据。需支持此描述校验契约的宿主（导出版本 0.5.3）。模板不包含验收应用或测试记录。

## Workflow node MCP

Release v4 adds configuration examples and node-preview tools for HTTP, SQL, data CRUD, template transforms, code, and variable aggregation. Read the complete `application_create_workflow` description first, create or reuse an application, discover its nodes, save the graph, and preview a target node. Pass the prerequisite description’s current `des_id` at the outer `mcp_call` level. The backend still validates the application, node, and permissions. A preview does not run upstream nodes, and write nodes modify authorized data. The host must support this description-validation contract (exported from 0.5.3). This template excludes acceptance applications and test records.

## 文件管理与 ChatGPT 文件导入

Release v11 加入文件管理页面 `/route/pages/01a14516-1821-740b-b87a-665c0657eaed`，复用宿主 `FileTableView` 查看和管理文件表。MCP 实例 `1flowbase` 在 `/tool/chatgpt` 提供 `chatgpt_import_file`，绑定 `POST /api/console/files/import-remote`。宿主最低版本为 0.5.7。

ChatGPT 调用时把文件引用放在 `mcp_call` 外层 `file`，`arguments` 传 `{}` 即可保存到默认附件表；指定目标时传 `arguments.file_table_id`（文件表 UUID）。文件引用包含 `download_url`、`file_id`，可选 `file_name` 和 `mime_type`。也支持直接传 `arguments.file`；两处同时传入时必须一致。下载地址必须可访问，不能直接传 `sandbox:/` 路径。接口返回 `file_table_id`、`storage_id` 和持久化 `record`；ChatGPT 的临时 `file_id` 不等于保存后的 `record.id`。

## File management and ChatGPT file import

Release v11 adds the file management page at `/route/pages/01a14516-1821-740b-b87a-665c0657eaed`, using the host’s `FileTableView` to browse and manage file tables. The `1flowbase` MCP instance exposes `chatgpt_import_file` under `/tool/chatgpt`, backed by `POST /api/console/files/import-remote`. Host version 0.5.7 or later is required.

Pass the ChatGPT file reference in the outer `mcp_call.file` field and use `arguments: {}` to save to the default attachments table. To choose a table, set `arguments.file_table_id` to its UUID. The reference requires `download_url` and `file_id`; `file_name` and `mime_type` are optional. You can also pass the reference directly as `arguments.file`; if both locations are provided, they must match. The download URL must be accessible; a `sandbox:/` path cannot be used directly. The result contains `file_table_id`, `storage_id`, and the persisted `record`. ChatGPT’s temporary `file_id` is different from the saved `record.id`.

## Workflow document validation / 工作流文档校验

Release v12 修正 Workflow Start 的 MCP 编排说明：`outputs` 必须为 `[]`，输入变量由 `config.input_fields` 派生；节点目录的 `document_schema` 在宿主支持时提供机器可读结构约束。保存后需要实际打开编排页面，单点调试通过不能代替页面验收。

同时移除“应用 API Key 汇总”草稿及已发布定义中重复的 Start 输出声明，保留排序参数、变量引用和 API 映射。模板不包含本轮日志删除测试应用、临时会话或测试记录。后端结构校验由宿主负责，不能只依赖 MCP 说明；允许未完成草稿，拒绝非法节点结构。

Release v12 corrects the Workflow Start authoring guidance: `outputs` must be `[]`, and input variables come from `config.input_fields`. When supported by the host, node discovery exposes structural constraints through `document_schema`. Open the saved orchestration in the editor as part of verification; a successful node preview does not establish editor compatibility.

The API Key summary draft and published definition no longer duplicate Start input fields in `outputs`. Sorting parameters, variable references and API mappings are preserved. This template excludes the log-deletion test application, temporary sessions and test records. The host owns structural validation: incomplete drafts remain editable, while invalid node structures must be rejected.

## Release v14：无供应商时也能安装 / Install without model providers

默认内置包保留管理页面、数据建模定义、MCP、模型使用统计和应用 API Key 汇总。日报设置仍引用同一个工作流；内置包只安装其草稿和关闭的定时配置。配置日报的大语言模型后，先发布工作流，再启用定时任务。重新导出时保留这个边界：不要导出日报的已发布版本或启用定时任务。

示例对话 AgentFlow 不再随镜像内置；配置所需供应商后，可单独安装 [Gateway Demo Conversation](../gateway-demo-conversation/README.md)。升级不会删除已存在的对话应用，也不会撤销已存在的日报发布；应用发布仍使用宿主原有校验。

The bundled template retains the management pages, data model definitions, MCP, model usage statistics, and application API key summary. The daily report settings still reference the same workflow, but the bundle only installs its draft and disabled schedule. Configure its LLM, publish the workflow, and then enable the schedule. When re-exporting, leave the daily report unpublished and its schedule disabled.

The sample conversation AgentFlow is now a separate [Gateway Demo Conversation](../gateway-demo-conversation/README.md) template. Configure the required providers before installing it. Existing conversation applications and daily report publications are not removed by the upgrade.

## Release v19：接入地址与主题预设

Application groups 和 API keys 页面更新接入地址展示，并补齐中英文词条。模板随包提供「深海靛蓝」和「赤陶暖阳」；加上宿主内置的 Emerald Light，共三种主题，不携带当前启用状态。`/backend_settings/theme` MCP 分组保留列出、创建、更新、启用和删除主题的五个工具。

## Release v20：通用定时任务工作台

`Scheduled tasks` 页面升级为通用多工作流定时任务管理，支持按分钟/小时/每天/每周/每月及自定义 Cron 配置、时区选择、任务新建/编辑/启停/删除与运行队列查看；`export.config.json` 显式保留 `每日日报` 工作流草稿与禁用态定时触发器。

## Release v25：角色控制共享应用

在支持 portable-template/v4 的宿主中由 Root 安装。导出配置的 `role_codes` 选择 `gateway_developer`。首次安装创建角色；再次升级仅更新本模板拥有且未被本地改写的角色，保留工作区白名单，不复制用户和 Key。其他来源的同码角色会阻止导入。内置 Admin 和 member 的后台策略不随模板覆盖。

- 在权限管理中将 `member` 配为默认角色，Agent 应用使用「仅白名单」，其余类型按需限制。允许查询应用列表、获取应用、创建/查询/撤销应用 API Key（范围「全部」，仍受应用范围约束），关闭创建、编辑、删除应用。为页面提供区块运行、代码和列表只读权限。在「权限管理 → 应用白名单 → Agent 应用」勾选「包含共享应用」。内置角色由管理员配置，模板不会改写。
- 管理员在「应用分组」切换「共享」。需要支持 `PUT /api/console/applications/{id}/sharing`（请求体 `{"shared":true}` 或 `{"shared":false}`）和应用列表 `shared` 字段的宿主。共享标志不随模板分发。受限角色需要同时开启对应类型的 `include_shared`。模板仅为 `gateway_developer` 预设 `shared_application_kinds: [agent_flow]`，不导出具体授权 ID。未设置的受限角色默认不包含共享应用；不限制模式始终按原有接口权限访问。共享只扩展查看和个人 Key 的应用范围，不授予编辑、日志或其他管理权限，仍需对应接口和页面权限。网关开发者另可创建个人应用。
- 升级保留旧版本角色白名单，不推断全员共享；已有授权请在权限页核对。关闭共享不会删除单独授权。用户的最后一份使用权限被撤回后，个人 Key 调用被拒绝。
- 如升级预览显示旧区块缺少基线，请先比对本地源码；安装不会强行覆盖未知来源的区块。

### Member sharing and gateway developers

Install as Root on a v4-capable host. The template owns `gateway_developer`, not built-in roles. Configure `member` as the default with an Agent Flow allowlist, application list/detail and personal key operations, and read-only block runtime access. Enable **Include shared applications** for Agent Flow under the member role. The template opts gateway developers in for Agent Flow only. Toggle **Shared** to allow opted-in roles with the relevant list, read and personal key operations to use the application. Unrestricted roles are unaffected. Requires a host with the application sharing endpoint. Sharing never edits roles or grants administration rights. Legacy allowlists remain independent of this switch. Developers can create unpublished personal Agent Flows. Existing local shares are retained. A conflicting local role is not overwritten; review skipped blocks with unknown baselines before updating them.
