# 研究数据与辅助入口全页验收 — 2027-01-01

## 最终结论

- 原生 AppKit 全量：**32 tests: 31 passed, 1 failed（56.4s）**。唯一最终 FAIL 是 Markdown 超长原文不可完整阅读，未掩盖、未修业务。
- **42 张 PNG**：28 张主图、11 张重要子分支、1 张首次 setup、2 张诊断图。主图为7路由×浅/深×1280×820/960×640。
- `nsh check`：**No type errors in .**。未使用 any、ts-ignore；不安装、不提交。
- 截图由主线程统一视觉检查，本任务没有逐图读取/人工认证。自动通过不代表所有像素细节通过。

## 复现命令与实际 API

```sh
nsh test VisualResearchPages.test.tsx --target macos --headless
nsh test VisualResearchPages.test.tsx --target macos --headless --filter diagnostic
nsh check
```

API 文档来自本机生成声明 `.nsh/types/nsh/test.d.ts`：OpenOptions.network、App.screenshot、setViewport、layout/layoutTree、scroll、requests；以及 `.nsh/types/nsh/index.d.ts`：UrlSchemeModule.setUrl/url。

- 所有请求使用 network 对象 stub，未列出的请求失败，绝无 live 回落。storage SERVER_BASE_KEY 恒为 `http://127.0.0.1:8000`。
- home/data/screener/usage/login 直接打开实际 App.tsx。gallery/404 原生没有导航入口，前缀 bootstrap 在 import 实际 App.tsx 之前设置原生当前地址，实际 initRouter 读取后渲染对应页面；没有替换页面或路由组件。research.invalid 仅用于地址状态，不请求该主机。未使用原生 target 不支持的 openWithUrl/modules/urlScheme 测试选项。
- 从 App.test.tsx 复制必要领域 fixture 到独立前缀支持文件，没有 import App.test.tsx 注册原测试。
- 未创建规则、交易、提醒，未真实调用 LLM。只有硬过滤与运行选股分支调用精确 mock 的 screen/check、screen POST；其他采集检查无非 GET 请求。登录/首次 setup 仅渲染，不提交密码。

## 覆盖矩阵

| 路由 | 主分支实际内容断言 | 主图覆盖 | 附加分支：仅浅色1280×820 |
|---|---|---|---|
| home | 贵州茅台、75 分 | 两主题×两窗口 | 决策信号：自选关注；分析任务：task-1 |
| data | 1,728.00，行情及历史数据 | 两主题×两窗口 | 数据概览：daily_bars；情报：茅台发布年报；市场情绪：情绪偏暖 |
| screener | 双低选股策略库 | 两主题×两窗口 | 硬过滤执行后：存在未通过条件；运行后：示例银行；历史打开run-1：示例银行 |
| usage | gpt-4o-mini，模型表有数据 | 两主题×两窗口 | 960窗口六列表头/数值行独立布局门禁 |
| login | 输入管理员密码（非免登录面板） | 两主题×两窗口 | 首次setup：设置管理员密码 |
| gallery | 基础组：语义色板 | 两主题×两窗口 | 表单：输入控件；数据与反馈：提示条；弹层：浮层与菜单 |
| 404 | 页面未找到 | 两主题×两窗口 | 实际未知路由，非普通空态 |

每图先 waitFor 实际内容并显式 expect 文本。附加分支不重复四组合，避免截图爆炸。截图为指定窗口的**完整应用视口**，不是把所有滚动内容拼接成长图；不宣称所有折叠项、弹窗或滚动尾部覆盖。截图采集26个用例全部通过；独立诊断6个，5过1失败。

## 独立缺陷门禁与精确证据

### FAIL：报告 Markdown 超长原文被截断

用例 `diagnostic markdown long line stays inside viewport`，失败断言 `VisualResearchPages.test.tsx:146`。

复现：home → 分析任务 → 查看报告1 → 960×640 → 滚动至Markdown。fixture为 `MarkdownLongLine_` 重复32次（544字符）。

```text
MARKDOWN LONG LINE {"x":37,"y":559,"width":886,"height":16,"hidden":false,"clipped":false}
✗ VisualResearchPages.test.tsx › diagnostic markdown long line stays inside viewport (3.6s)
    expected 16 to be greater than 16
    at <anonymous> (VisualResearchPages.test.tsx:146:30)
error 32 tests: 31 passed, 1 failed (56.4s)
```

544个12px等宽字符无法在886pt单行完整显示。断言要求长行可换行阅读（height >16），没有改标准换绿。源码证据：src/workspace.tsx 报告行 `min-w-0 truncate select-text font-mono text-xs text-foreground`，外层 overflow-hidden，内层仅垂直 Scroll，无横向读取路径。`clipped=false` 只说明节点框未被祖先裁切，不证明文字没有省略。

截图：[home-markdown-long-line-960x640.png](../../../screenshots/full-ui-2027-01-01/research/home-markdown-long-line-960x640.png)。按授权未修改业务；未 test.fails/skip。

### PASS：960窗口Tabs末项可达

非裁切、右边界≤960，点击后选中或出现实际分支内容：

```text
TAB home: {"x":146,"y":50,"width":74,"height":24,"hidden":false,"clipped":false}
TAB data: {"x":232,"y":142,"width":74,"height":24,"hidden":false,"clipped":false}
TAB screener: {"x":269,"y":258,"width":48,"height":20,"hidden":false,"clipped":false}
TAB gallery: {"x":218,"y":142,"width":46,"height":24,"hidden":false,"clipped":false}
```

选股历史Tab带数量徽章，实际可访问名称不精确等于“历史记录”；用其文本子节点定位，点击后断言run-1，未将选择器错误当业务缺陷。

### PASS：usage模型表头与数值列960窗口

六列表头y=389/h=16；六列数据y=426/h=20；x分别41/407/487/591/695/811；最右边919<960。两行均六个Text节点，未折行、未祖先裁切。通过唯一“模型”和“620”锚点追溯真实行，避免汇总卡片中“总 Token”及相同数值重复造成歧义。

数值5 / 1,200 / 800 / 2,000 / 620，模型gpt-4o-mini，最近调用480 Token。不是空态。该门禁验证框布局，不声称字形逐像素无省略。

截图：[usage-model-diagnostic-960x640.png](../../../screenshots/full-ui-2027-01-01/research/usage-model-diagnostic-960x640.png)。

## 执行轨迹及命令结果

1. 先跑最小首页：初次因限定截图目录不存在失败；创建该目录后最小命令通过，1 test:1 passed。随后才扩展。
2. 扩展版语法缺少数组右括号，修复自己的测试。
3. 全量29 passed/3 failed：两处历史Tab精确名称选择器问题、usage重复“总 Token”歧义；修正定位，未改业务。
4. 聚焦历史与diagnostic：7 tests:7 passed,0 failed。发现不能把clipped=false当无文字截断，补齐真正长行可读门禁。
5. 最终全量：31 passed/1 failed；nsh check无类型错误。开发态signal-written-in-effect/component警告与Rust19 warnings仍存在，本任务未处理。

最终类型检查输出：

```text
Checking dsa-native…
✓ Checked dsa-native (2.2s, 19 warnings: -v shows them)
→ nsh-icon 0.2.6 ships no API record
→ nsh-icon-lucide 0.2.6 ships no API record
→ nsh-ui 0.2.0 ships no API record
✓ No type errors in .
```

## 文件与变更边界

- 测试：`VisualResearchPages.test.tsx`。
- 独立支持：`VisualResearchPages.support.ts`、`.fixtures.ts`、`.data.ts`、`.Gallery.tsx`/`.GalleryBootstrap.ts`、`.NotFound.tsx`/`.NotFoundBootstrap.ts`。
- 图片限定目录：`screenshots/full-ui-2027-01-01/research/`。
- 本报告。

仅写以上资产。仓库同时存在他人修改的theme/src/skill和其他测试资产，未编辑、回退或删除。未安装依赖，未提交，未创建临时脚本或交付外编译二进制。nsh自身缓存属于运行环境。

## 最终结果完整逐用例输出（仅去重复warn）

```text
✓ VisualResearchPages.test.tsx › capture home light (1.2s)
✓ VisualResearchPages.test.tsx › capture home dark (1.2s)
✓ VisualResearchPages.test.tsx › capture data light (1.7s)
✓ VisualResearchPages.test.tsx › capture data dark (1.7s)
✓ VisualResearchPages.test.tsx › capture screener light (1.6s)
✓ VisualResearchPages.test.tsx › capture screener dark (1.6s)
✓ VisualResearchPages.test.tsx › capture usage light (1.6s)
✓ VisualResearchPages.test.tsx › capture usage dark (1.6s)
✓ VisualResearchPages.test.tsx › capture login light (1.1s)
✓ VisualResearchPages.test.tsx › capture login dark (1.1s)
✓ VisualResearchPages.test.tsx › capture gallery light (1.1s)
✓ VisualResearchPages.test.tsx › capture gallery dark (1.2s)
✓ VisualResearchPages.test.tsx › capture 404 light (1.0s)
✓ VisualResearchPages.test.tsx › capture 404 dark (1.0s)
✓ VisualResearchPages.test.tsx › capture branch home 决策信号 (1.5s)
✓ VisualResearchPages.test.tsx › capture branch home 分析任务 (1.5s)
✓ VisualResearchPages.test.tsx › capture branch data 数据概览 (1.9s)
✓ VisualResearchPages.test.tsx › capture branch data 情报 (2.0s)
✓ VisualResearchPages.test.tsx › capture branch data 市场情绪 (2.0s)
✓ VisualResearchPages.test.tsx › capture branch screener 硬过滤检查 (2.6s)
✓ VisualResearchPages.test.tsx › capture branch screener 运行选股 (2.6s)
✓ VisualResearchPages.test.tsx › capture branch screener 历史记录 (2.5s)
✓ VisualResearchPages.test.tsx › capture branch gallery 表单 (1.4s)
✓ VisualResearchPages.test.tsx › capture branch gallery 数据与反馈 (4.9s)
✓ VisualResearchPages.test.tsx › capture branch gallery 弹层 (1.4s)
✓ VisualResearchPages.test.tsx › capture login first setup (912ms)
TAB home: {"x":146,"y":50,"width":74,"height":24,"hidden":false,"clipped":false}
✓ VisualResearchPages.test.tsx › diagnostic last tab reachable home 960 (1.5s)
TAB data: {"x":232,"y":142,"width":74,"height":24,"hidden":false,"clipped":false}
✓ VisualResearchPages.test.tsx › diagnostic last tab reachable data 960 (2.0s)
TAB screener: {"x":269,"y":258,"width":48,"height":20,"hidden":false,"clipped":false}
✓ VisualResearchPages.test.tsx › diagnostic last tab reachable screener 960 (1.9s)
TAB gallery: {"x":218,"y":142,"width":46,"height":24,"hidden":false,"clipped":false}
✓ VisualResearchPages.test.tsx › diagnostic last tab reachable gallery 960 (1.5s)
USAGE HEADER ROW {"type":"view","frame":{"x":25,"y":381,"width":910,"height":33},"hidden":false,"clipped":false,"children":[{"type":"text","frame":{"x":41,"y":389,"width":358,"height":16},"hidden":false,"clipped":false,"children":[]},{"type":"text","frame":{"x":407,"y":389,"width":72,"height":16},"hidden":false,"clipped":false,"children":[]},{"type":"text","frame":{"x":487,"y":389,"width":96,"height":16},"hidden":false,"clipped":false,"children":[]},{"type":"text","frame":{"x":591,"y":389,"width":96,"height":16},"hidden":false,"clipped":false,"children":[]},{"type":"text","frame":{"x":695,"y":389,"width":108,"height":16},"hidden":false,"clipped":false,"children":[]},{"type":"text","frame":{"x":811,"y":389,"width":108,"height":16},"hidden":false,"clipped":false,"children":[]}]}
USAGE VALUE ROW {"type":"view","frame":{"x":25,"y":414,"width":910,"height":44},"hidden":false,"clipped":false,"children":[{"type":"text","frame":{"x":41,"y":426,"width":358,"height":20},"hidden":false,"clipped":false,"children":[]},{"type":"text","frame":{"x":407,"y":426,"width":72,"height":20},"hidden":false,"clipped":false,"children":[]},{"type":"text","frame":{"x":487,"y":426,"width":96,"height":20},"hidden":false,"clipped":false,"children":[]},{"type":"text","frame":{"x":591,"y":426,"width":96,"height":20},"hidden":false,"clipped":false,"children":[]},{"type":"text","frame":{"x":695,"y":426,"width":108,"height":20},"hidden":false,"clipped":false,"children":[]},{"type":"text","frame":{"x":811,"y":426,"width":108,"height":20},"hidden":false,"clipped":false,"children":[]}]}
✓ VisualResearchPages.test.tsx › diagnostic usage model header and numerical columns 960 (1.6s)
MARKDOWN LONG LINE {"x":37,"y":559,"width":886,"height":16,"hidden":false,"clipped":false}
✗ VisualResearchPages.test.tsx › diagnostic markdown long line stays inside viewport (3.6s)
    expected 16 to be greater than 16
    at <anonymous> (VisualResearchPages.test.tsx:146:30)
error 32 tests: 31 passed, 1 failed (56.4s)
✓ Checked dsa-native (2.2s, 19 warnings: -v shows them)
✓ No type errors in .
```

## 实际截图清单

主矩阵缺失数：0；PNG总数：42。像素大小包含原生倍率，文件名尺寸为逻辑视口。

| 文件 | PNG像素 | 字节 |
|---|---|---:|
| [404-dark-1280x820.png](../../../screenshots/full-ui-2027-01-01/research/404-dark-1280x820.png) | 1280×820 | 96948 |
| [404-dark-960x640.png](../../../screenshots/full-ui-2027-01-01/research/404-dark-960x640.png) | 960×640 | 49014 |
| [404-light-1280x820.png](../../../screenshots/full-ui-2027-01-01/research/404-light-1280x820.png) | 1280×820 | 96605 |
| [404-light-960x640.png](../../../screenshots/full-ui-2027-01-01/research/404-light-960x640.png) | 960×640 | 48316 |
| [data-dark-1280x820.png](../../../screenshots/full-ui-2027-01-01/research/data-dark-1280x820.png) | 1280×820 | 184157 |
| [data-dark-960x640.png](../../../screenshots/full-ui-2027-01-01/research/data-dark-960x640.png) | 960×640 | 118884 |
| [data-light-1280x820.png](../../../screenshots/full-ui-2027-01-01/research/data-light-1280x820.png) | 1280×820 | 183286 |
| [data-light-960x640.png](../../../screenshots/full-ui-2027-01-01/research/data-light-960x640.png) | 960×640 | 118098 |
| [data-市场情绪-light-1280x820.png](../../../screenshots/full-ui-2027-01-01/research/data-市场情绪-light-1280x820.png) | 1280×820 | 148657 |
| [data-情报-light-1280x820.png](../../../screenshots/full-ui-2027-01-01/research/data-情报-light-1280x820.png) | 1280×820 | 152774 |
| [data-数据概览-light-1280x820.png](../../../screenshots/full-ui-2027-01-01/research/data-数据概览-light-1280x820.png) | 1280×820 | 132178 |
| [gallery-dark-1280x820.png](../../../screenshots/full-ui-2027-01-01/research/gallery-dark-1280x820.png) | 1280×820 | 190617 |
| [gallery-dark-960x640.png](../../../screenshots/full-ui-2027-01-01/research/gallery-dark-960x640.png) | 960×640 | 116626 |
| [gallery-light-1280x820.png](../../../screenshots/full-ui-2027-01-01/research/gallery-light-1280x820.png) | 1280×820 | 189311 |
| [gallery-light-960x640.png](../../../screenshots/full-ui-2027-01-01/research/gallery-light-960x640.png) | 960×640 | 114935 |
| [gallery-弹层-light-1280x820.png](../../../screenshots/full-ui-2027-01-01/research/gallery-弹层-light-1280x820.png) | 1280×820 | 126313 |
| [gallery-数据与反馈-light-1280x820.png](../../../screenshots/full-ui-2027-01-01/research/gallery-数据与反馈-light-1280x820.png) | 1280×820 | 147803 |
| [gallery-表单-light-1280x820.png](../../../screenshots/full-ui-2027-01-01/research/gallery-表单-light-1280x820.png) | 1280×820 | 170738 |
| [home-dark-1280x820.png](../../../screenshots/full-ui-2027-01-01/research/home-dark-1280x820.png) | 1280×820 | 204101 |
| [home-dark-960x640.png](../../../screenshots/full-ui-2027-01-01/research/home-dark-960x640.png) | 960×640 | 110186 |
| [home-light-1280x820.png](../../../screenshots/full-ui-2027-01-01/research/home-light-1280x820.png) | 1280×820 | 201779 |
| [home-light-960x640.png](../../../screenshots/full-ui-2027-01-01/research/home-light-960x640.png) | 960×640 | 108657 |
| [home-markdown-long-line-960x640.png](../../../screenshots/full-ui-2027-01-01/research/home-markdown-long-line-960x640.png) | 960×640 | 91233 |
| [home-决策信号-light-1280x820.png](../../../screenshots/full-ui-2027-01-01/research/home-决策信号-light-1280x820.png) | 1280×820 | 135326 |
| [home-分析任务-light-1280x820.png](../../../screenshots/full-ui-2027-01-01/research/home-分析任务-light-1280x820.png) | 1280×820 | 176435 |
| [login-dark-1280x820.png](../../../screenshots/full-ui-2027-01-01/research/login-dark-1280x820.png) | 1280×820 | 54598 |
| [login-dark-960x640.png](../../../screenshots/full-ui-2027-01-01/research/login-dark-960x640.png) | 960×640 | 45864 |
| [login-first-setup-light-1280x820.png](../../../screenshots/full-ui-2027-01-01/research/login-first-setup-light-1280x820.png) | 1280×820 | 76681 |
| [login-light-1280x820.png](../../../screenshots/full-ui-2027-01-01/research/login-light-1280x820.png) | 1280×820 | 53943 |
| [login-light-960x640.png](../../../screenshots/full-ui-2027-01-01/research/login-light-960x640.png) | 960×640 | 45611 |
| [screener-dark-1280x820.png](../../../screenshots/full-ui-2027-01-01/research/screener-dark-1280x820.png) | 1280×820 | 168666 |
| [screener-dark-960x640.png](../../../screenshots/full-ui-2027-01-01/research/screener-dark-960x640.png) | 960×640 | 109189 |
| [screener-light-1280x820.png](../../../screenshots/full-ui-2027-01-01/research/screener-light-1280x820.png) | 1280×820 | 167488 |
| [screener-light-960x640.png](../../../screenshots/full-ui-2027-01-01/research/screener-light-960x640.png) | 960×640 | 108609 |
| [screener-历史记录-light-1280x820.png](../../../screenshots/full-ui-2027-01-01/research/screener-历史记录-light-1280x820.png) | 1280×820 | 190182 |
| [screener-硬过滤检查-light-1280x820.png](../../../screenshots/full-ui-2027-01-01/research/screener-硬过滤检查-light-1280x820.png) | 1280×820 | 196914 |
| [screener-运行选股-light-1280x820.png](../../../screenshots/full-ui-2027-01-01/research/screener-运行选股-light-1280x820.png) | 1280×820 | 191490 |
| [usage-dark-1280x820.png](../../../screenshots/full-ui-2027-01-01/research/usage-dark-1280x820.png) | 1280×820 | 149059 |
| [usage-dark-960x640.png](../../../screenshots/full-ui-2027-01-01/research/usage-dark-960x640.png) | 960×640 | 86687 |
| [usage-light-1280x820.png](../../../screenshots/full-ui-2027-01-01/research/usage-light-1280x820.png) | 1280×820 | 148410 |
| [usage-light-960x640.png](../../../screenshots/full-ui-2027-01-01/research/usage-light-960x640.png) | 960×640 | 86471 |
| [usage-model-diagnostic-960x640.png](../../../screenshots/full-ui-2027-01-01/research/usage-model-diagnostic-960x640.png) | 960×640 | 86471 |
