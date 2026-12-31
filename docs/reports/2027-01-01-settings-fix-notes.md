# 设置修复 notes

## Motion inventory（实现前）
- schema 控件编辑：沿用共享 Switch/Select/Input/NumberInput 的原生反馈与 reduced motion。
- 配置、旧数据最终决定：沿用库 AlertDialog 默认开闭 motion / reduced motion；取消不清输入。
- 不改 Scroll、960 tabs、共享 theme/control28/touch48。

## 已核实的接口边界
- 本地 src/api.ts ConfigSchemaField 及 crates/dsa-service-system-api/src/lib.rs schema_fields 只有 key/type/required/secret/default/description；无 enum 选项、readonly 元数据。不能凭空发明枚举选项或服务端字段；enum 缺少选项时只能兼容文本并明确说明。
- import_config 实际只接受 .env（注释、export 前缀、单/双引号、首个等号分割、键转小写、重复键后者覆盖）。不假称支持 JSON。

## 实现
- schema 字段（包括仅有默认值、尚未持久化的字段）驱动 Switch / NumberInput / masked Input / string Input；保留未知字段的高级 string 兼容。
- 必填校验和服务端 issues 显示在对应控件旁；字段说明保留默认值/必填/中文说明，敏感默认值不展示。
- 已脱敏控件初始为空，留空、未修改或再次输入原 mask 都不提交该项；只提交编辑项，保留服务端原值。
- 配置导入使用多行 Textarea，禁用自动纠正和大写，按后端 .env 规则本地提取去重键名，预览新增/覆盖及高影响提示，不展示值。最终确认才调用 import API；取消不清输入；请求绑定预览版本，409 保留输入。
- 旧数据沿用扫描/校验预览，增加最终 AlertDialog（将导入/跳过/备份说明）；取消不 apply。路径变动使旧校验失效，apply 使用已校验路径。

## 验证
- 测试先红：独立 6 项均失败（缺 Switch、必填提示、最终确认）。实现后补冲突、secret/string 序列化、服务端错误定位回归；另先红复现数字清空误存 0 后修复，共 10 项。
- `nsh check`：通过；原有 dsa-native 19 warnings / 依赖无 API record 提示仍在。
- `nsh build`：通过。
- `nsh test SettingsUiFixes.test.tsx`：最终 10/10 通过（13.3s）。
- `nsh test SettingsUiFixes.test.tsx --target macos --headless`：最终 10/10 通过（46.6s）。覆盖 switch/spinbutton roles、typed 序列化、原 mask 不提交、必填阻止请求、两类取消零导入请求/最终确认单次请求、409 输入保留、secret/string 编辑提交、服务端错误距离对应控件小于 80px、清空数字阻止误存 0。
- `nsh test VisualSettingsPages.test.tsx --target macos --headless --filter 'shared Scroll retention'`：4/4 通过（浅深、宽屏/960）；未改原测试和 Scroll/tabs 实现。
- `nsh test App.test.tsx`：123/128 通过；下述 3 项是新确认流程要求的正确适配，另有 2 项非本设置补丁范围失败。未运行整个仓库全部测试。
- `git diff --check`：通过。未升级依赖、未提交、未触碰共享主题/Chrome/DESIGN/其他人文件。所有本轮网络均为 mock，没有读取用户旧目录、真实配置写入、通知发送或调度。

## 主线程需要更新 App.test.tsx（本线程未编辑）
1. `runs the legacy import wizard: scan, validate, apply`（约 2629 行）及 `localizes legacy import details, issues and skipped items`（约 2952 行）：原 `label:确认导入旧数据` 后增加 `label:最终确认旧数据导入`；可先断言 role:alertdialog 和取消零 apply。
2. `Round B: edits validates saves exports and imports system config`（约 3031 行）：原 `label:导入系统配置` 后增加 `label:最终确认配置导入`。输入 label 保持 `导入配置内容`，现为多行 Textarea。
3. 非本补丁范围失败：`Round B: data overview, intelligence sources fetch search and sentiment`（等不到“情绪快照”，网络 fixture 缺响应）；`Round B: analysis tasks, flow, report markdown and market review`（等不到原始“# 贵州茅台分析”文本）。交给对应负责人处理。

## AppKit 截图与视觉检查
目录：`screenshots/fixes-2027-01-01/settings/`。
- schema-light.png / schema-dark.png
- config-confirm-light.png / config-confirm-dark.png
- legacy-confirm-light.png / legacy-confirm-dark.png

6 张均已实际读取复查（1280×1000）：控件边框、圆角、字级、间距和对齐沿用现有系统，无新增 raw color；确认框内标题/范围/操作可见，浅深主题无裁切。桌面输入与按钮沿用 28 控件体系，未覆盖 touch48 tokens。确认开关沿用库 motion；未额外验证系统 reduced-motion 切换和手机 touch48 实机，也未把截图当成这两项通过证据。

## 明确限制
- enum Select 未实现：真实 schema 与 ConfigSchemaField 无选项字段，无法在不发明服务端能力的前提下提供正确选项。fixture enum 验证明确提示的文本兼容，不能宣称满足 enum Select 验收。readonly 同样无元数据，不擅自发明。
- 高级新增项仍为既有兼容文本入口；没有扩建配置系统。
- 不验证真实导入落盘与备份效果；备份说明沿用现有服务端流程和已校验预览，测试只 mock。
