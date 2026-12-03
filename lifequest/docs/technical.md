# LifeQuest 技术事实与集成边界

本文只记录已经确认的架构边界、线上实测结果和集成约束。未验证的设想不在这里作为既定设计。

最后核实日期：2026-12-03。

## 1. 当前基线

| 项目 | 当前事实 |
| --- | --- |
| LifeQuest | 位于 LifeOS 仓库的 `lifequest/`，是 LifeOS 内的 AI 与游戏化模块 |
| Habitica 源码 | 位于 LifeOS 仓库外的 `../habitica`，只用于源码参考 |
| Habitica 源码基线 | `release` 分支，HEAD 精确对应标签 `v5.53.1` |
| Habitica hosted API | `https://habitica.com/api/v3`，实测状态正常，返回 `appVersion: 5.53.1` |
| 当前接入方式 | 官方 hosted API；不维护定制分支、不自托管、不修改 Habitica 核心代码 |

旧文档入口 `https://habitica.com/apidoc/` 和 `/apidoc/index` 在核实当日均返回 404。文档镜像可用于定位接口，但最终契约应以当前官方源码和隔离环境实测为准。

## 2. 职责边界

| 组件 | 职责 |
| --- | --- |
| LifeOS | 现有桌面应用、本地 Vault、日记和人生管理数据 |
| LifeQuest AI | 理解自然语言、读取上下文、提取事件、提出任务匹配与规划建议 |
| LifeQuest 确认与记录 | 要求用户确认、保存事件流水、防止重复结算、保存成长反馈 |
| Habitica | 保存任务并计算 XP、金币、等级等 RPG 状态 |

AI 不直接修改角色数值。LifeQuest 只能在用户确认后调用任务结算接口，实际数值以 Habitica 返回结果为准。

## 3. 已核实的 API

### 3.1 请求头

除公开状态接口外，第三方请求需要：

```text
x-api-user: Habitica User ID
x-api-key: Habitica API Token
x-client: UserID-appname
```

`X-Client` 是官方使用规范中的强制要求，用于识别第三方工具，不能使用虚构 User ID。

### 3.2 本次验证涉及的接口

| 方法 | 路径 | 已验证用途 |
| --- | --- | --- |
| `GET` | `/status` | 检查 hosted API 状态与版本 |
| `POST` | `/user/auth/local/login` | 一次性测试中取得 User ID 和 API Token |
| `GET` | `/user?userFields=stats` | 读取角色成长数值 |
| `GET` | `/tasks/user` | 读取当前用户任务 |
| `POST` | `/tasks/user` | 创建虚构 Todo 和 Habit |
| `POST` | `/tasks/{taskId}/score/up` | 完成 Todo 或正向结算 Habit |
| `GET` | `/tasks/{taskId}` | 回读任务，确认服务器持久化 |

线上登录响应使用 `data.id` 和 `data.apiToken`。缓存文档中的 `data._id` 示例与本次线上响应不同，集成时不能照搬该字段示例。

角色数值字段包括：

- `exp`：经验值。
- `gp`：金币。
- `lvl`：等级。
- `hp`：生命值。

任务结算响应直接包含更新后的角色数值。响应中的 `data.delta` 是任务价值变化，不应直接当作 XP 增量展示。

## 4. 限流与调用约束

- 所有响应应检查 `X-RateLimit-Limit`、`X-RateLimit-Remaining` 和 `X-RateLimit-Reset`。
- 本次实测的 `X-RateLimit-Limit` 为 `30`，但不能把这个观测值硬编码为永久配额。
- 超过限制时可能返回 `429 Too Many Requests`，应遵循 `Retry-After`。
- 官方要求后台自动脚本在 API 调用之间间隔 30 秒，包括读请求和写请求。
- 自动流程必须具备停止条件，不能在任务已结算或前置条件失效后继续调用。

## 5. 隔离实测结果

测试使用专用账号和明确标记的虚构 Todo/Habit，没有使用真实人生数据。

| 检查项 | 结果 |
| --- | --- |
| 初始角色 | `0 XP`、`0 金币`、1 级 |
| 完成一个 Todo | 增加到 `6 XP`、`1 金币` |
| 正向结算一个 Habit | 累计增加到 `12 XP`、`2 金币` |
| Todo 持久化回读 | `completed: true`，并存在完成时间字段 |
| Habit 持久化回读 | `counterUp: 1`、`value: 1` |
| 最终角色回读 | `12 XP`、`2 金币`、1 级 |
| LifeOS 工作区 | 验证过程未修改项目文件 |

本次只验证了等级字段的读取与返回，没有专门验证升级流程。

## 6. 数据与密钥边界

- 真实日记和个人数据默认留在 LifeOS Vault，不写入 LifeQuest 代码仓库。
- 外部测试继续使用隔离账号和虚构数据。
- 功能代码不得保存 Habitica 账号密码；后续集成使用 User ID 和 API Token。
- User ID、API Token、AI 服务密钥不得提交到 Git，也不得写入日志。
- 密钥的具体本机保存方式尚未确定。
- 真实任务内容允许同步到 Habitica 的范围尚未确定，在确认前不能默认同步日记原文。
- 接入真实账号前必须实现用户确认和事件幂等，避免重复领奖。

## 7. 尚未确定的实现决策

- AI 服务提供方、模型和结构化输出方式。
- 最小闭环先使用终端还是直接进入桌面界面。
- 本地事件、任务映射和系统记忆的数据结构。
- 六维人生属性的确定计算规则。
- 主动提醒的触发方式。
- 系统自我进化的审核、版本保存和回滚机制。

## 参考资料

- [Habitica 官方仓库](https://github.com/HabitRPG/habitica)
- [Habitica API 使用规范](https://github.com/HabitRPG/habitica/wiki/API-Usage-Guidelines)
- [Habitica API 文档镜像](https://context7.com/websites/habitica_apidoc)
- [Habitica API 状态](https://habitica.com/api/v3/status)
