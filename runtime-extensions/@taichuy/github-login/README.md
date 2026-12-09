# GitHub

[English](README.en.md)

GitHub 官方受管认证插件，贡献 `1flowbase/github-login` 登录方式。使用 GitHub OAuth App、state 和 PKCE S256，仅申请 `user:email`，不申请仓库权限。Host 持有配置密文，负责不可变数字 GitHub ID 绑定、首次注册和会话；插件管理 OAuth 事务，验证 GitHub 身份及注册年限。

## 配置

**0.1.5** 最低要求 1flowbase **0.6.13**（使用 `AuthenticationExchangeV1` 与插件临时存储）。请先升级宿主，再升级插件。

1. 安装插件，在认证中心创建 GitHub 登录入口。 设置 `public_origin`（如 `https://example.com`）；每个入口的回调地址为 `{{public_origin}}/api/public/auth/entries/{{id}}/callback`。
2. 在 GitHub **Settings → Developer settings → OAuth Apps** 创建应用，将 Host 显示的只读「回调地址」原样填写到 **Authorization callback URL**。
3. 将 OAuth App 的「客户端ID」和「客户端密钥」填入认证中心并保存，启用登录入口。
4. 按需打开「允许新用户注册」，设置「GitHub账号最低注册年限」（非负整数，默认 0 不限）。已有绑定用户不受注册开关、年限或邮箱缺失影响。

登录按钮通过 Host 的 `ctx.auth.redirectToExternalLogin()` 跳转到 `/api/public/auth/entries/{id}/start`，无需在 UI Block 填写配置、密钥或绝对地址。`public_variable_keys` 为空；密钥、OAuth code、PKCE verifier 和 access token 不进入公共 UI、身份 profile 或错误信息。

## 身份和注册限制

身份键为 `github_user_id` + GitHub 数字 ID，GitHub 用户名变化不改变绑定。profile 包含规范化初始化字段 `account`、`name`、`nickname`，以及 `login`、`avatar_url`、从 GitHub `html_url` 映射的 `profile_url`、`created_at`、已验证主邮箱（存在时）和 `email_verified`。未验证或非主邮箱不用作注册邮箱；Host 只在首次注册时要求邮箱。

最低年限按 UTC 日历周年检查；2 月 29 日账号在非闰年的周年日固定为 2 月 28 日。无效或未来的 `created_at` 拒绝首次注册，包括年限设置为 0 时。插件不创建用户，也不改变已绑定账号。

## 构建与验证

运行 `cargo test --manifest-path runtime-extensions/@taichuy/github-login/Cargo.toml` 可执行定向 fixtures，包括 multiplex Host HTTP mock、PKCE、秘密不泄漏、邮箱筛选、稳定 ID 和周年边界。所有 HTTP 通过 runtime-extension-sdk 的 Host egress 发起，插件不构造网络客户端。

现有 `list-provider-package-targets.mjs` 自动发现此目录；`provider-release` 统一生成各平台包、签名和 registry 项。开发变更不主动创建 release。SDK git revision 必须指向包含认证 contract reexport 的 Host 提交；本地联调可使用不提交的 Cargo patch 配置。

## 依赖范围

本插件新建独立 Rust 包，宿主不新增第三方依赖。插件使用现有 `runtime-extension-sdk`（git revision 固定在 `Cargo.toml` / `Cargo.lock`）提供通信和 HTTP 出口；不自行实现 worker 协议或网络客户端。直接第三方依赖的锁定版本和用途如下：

| 包 | 锁定版本 | 用途 |
| --- | --- | --- |
| `tokio` | 1.53.3 | SDK worker 的异步运行时与测试 IO |
| `serde` / `serde_json` | 1.0.229 / 1.0.154 | typed 配置、认证请求和 JSON 响应 |
| `base64` | 0.22.1 | Host HTTP wire 的请求/响应正文编码 |
| `url` | 2.5.8 | OAuth URL 和表单编码 |
| `time` | 0.3.55 | UTC 日期与日历周年检查 |

登录入口声明 `entry_action: external_login`：用户在登录方式列表点击 GitHub 后，宿主直接发起授权，不再先打开包含第二个登录按钮的区块。未声明动作的入口默认 `render_ui`，保留表单流程。直接访问入口链接或仅有该入口时仍需用户点击；取消或失败后不自动重试。

首次注册时，插件将 GitHub 用户名映射为 `account`、公开名称映射为 `nickname`（空名称回退用户名），并提供 `avatar_url`。Host 校验这些初始化提示，在账号重名时自动添加唯一后缀；插件将姓名 `name` 默认设为 GitHub 用户名；这只作为注册初始资料，不代表实名核验。宿主只校验并保存插件显式提供的姓名，不从账号自动补全。已有账号显式绑定及后续登录均不覆盖本地资料。

## 账号安全

个人资料的安全设置按登录方式展示 GitHub 账号、昵称、头像、个人主页、绑定时间和绑定状态；禁用插件后仍保留已有记录。解绑必须保留另一种实际可用的登录方式。解绑后的身份仍归原本站账号，匿名授权不会重新注册或自动恢复；登录原账号后验证同一 GitHub 身份可恢复绑定。

账号密码属于宿主内置登录方式，在账号密码标签填写旧密码、新密码和确认新密码进行修改；GitHub 登录与绑定在 GitHub 标签独立管理。仅通过 GitHub 注册且没有本地密码的账号，当前不提供自助首次设置密码入口。身份迁移属于需双方账号验证的独立高级流程，当前不提供自助迁移，也不会合并权限或资源。
