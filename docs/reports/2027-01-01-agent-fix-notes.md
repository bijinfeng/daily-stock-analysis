# Agent 局部修复

Motion inventory：窄端侧栏开/关使用 nsh-ui Sheet 原生滑入/退出及遮罩动效；尊重库 reduced-motion 策略。选择策略/会话后关闭同一 Sheet；Esc/返回/关闭恢复触发器焦点。无自定义浮层或新动效。

域例外：会话与策略是多行内容按钮，共用 AGENT_CONTENT_ROW（内容高度、token 最小目标、统一内距）；不固定到28裁字。桌面目标取 control-height，触屏取 touch-target(48)。其余紧凑控件不变。

红测：原 agent diagnostic 6例中4通过、390浅深2失败；输入(325,619,16,28)，发送(333,619,84,28)，右边417>390。

实现：<768pt 使用有命名入口、SheetHeader/Title 的正式左 Sheet，复用完整会话/策略/技能内容；>=768pt 保留280侧栏。Sheet onClose 显式 focus 触发器，修复默认恢复到全局导航的问题。头部窄端上下分行；Sheet 标题避让 macOS 窗口按钮。

绿测：`nsh test AgentUiFixes.test.tsx --target macos --headless` 4/4；`nsh test VisualBusinessPages.test.tsx --target macos --headless --filter 'diagnostic agent'` 6/6。390浅深输入(29,679,236,28)、发送(277,679,84,28)，right=361<390，均clipped=false；桌面策略行宽280、输入高28。

专属回归覆盖：打开、Esc关闭、Enter焦点恢复重开、返回关闭、选择策略自动关闭、真实输入值编辑且不发送、reducedMotion=true关闭。请求均GET；无LLM及网络写入。未改旧测试、未skip/fails。

截图：`screenshots/fixes-2027-01-01/agent/{sheet,chat}-{light,dark}-390x820.png` 4张，均真实AppKit并已逐张复核。圆角/字号/间距/对齐/浅深语义色/选中与焦点状态通过本次视觉复查；hover/pressed全矩阵未测。Motion正常及reduced-motion开关流程通过，未做逐帧曲线测量。

`nsh check` 首次通过；最终并行工作时被非拥有文件 SettingsUiFixes.test.tsx 第8/43/73行 TS2560阻塞，Agent未报类型错误，待主线程集成复跑。未测：真机触屏48实测、iOS/Android、历史会话内容加载与创建/删除自定义策略写入（功能沿用原实现）、长历史/长技能列表、真实模型/导出。未更改共享主题/组件、其他页面/报告；无安装升级、提交或发布。
