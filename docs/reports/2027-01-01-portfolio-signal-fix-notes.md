# Portfolio / Signal UI fixes

## 范围和实现
仅 holdings/signals/backtest 三页、PortfolioSignalUiFixes 独立测试及 support、本 notes。无依赖安装、提交或真实业务副作用；API 白名单 mock。

Motion inventory：宽表沿用原生即时横向 Scroll，风险刷新沿用既有状态更新，不新增动画。

- B1：持仓 872pt 列宽保留；增加横向 Scroll。持仓页面纵向滚动具有独立 label，避免滚到最近的内层横向容器。
- B2：回测交易 844pt、后验730pt、持仓交易760pt，表头/表体同一 Table，外包 horizontal Scroll。1050 后验表本身可完整容纳，不应强行滚动零溢出内容。
- B3：信号详情入场区间独占完整一行，非 truncate Text；止损/目标继续原两列，不缩字号。
- B4：风险 fixture 是 triggered=false / status=near，非后端错误。normal 使用 success；near 显示接近阈值/warning；triggered=true 或 breach 使用已触发/destructive，逐项跌破也使用 destructive。
- B5：总权益币种独立右上 slot，金额无 truncate，保留加载/缺价提示。

## 实际验证
- 修复前独立原生红测 13 FAIL：包含缺横向容器、币种slot与三态文案失败；首版信号文本选择器因列表/详情重复而歧义，后改独立详情 label，不将该选择器错误算作几何证据。
- nsh test PortfolioSignalUiFixes.test.tsx：最新完整引擎运行 13 PASS / 0 FAIL（14.3s），之后增加横向恢复前不可见与x减少断言，再次运行结果见最终回报。
- nsh check：No type errors。native crate 有既有19 warnings；第三方3库无API record提示。
- nsh build：成功（1.5MB js / 5.1MB bytecode / 1 asset），无新增bundle错误。git diff --check 通过。
- 1050 浅深横向恢复：before=(1053,496,30,24), clipped=true；after=(957,496,30,24), clipped=false。横向距离96；操作真实点击，记录恰好1次白名单mock POST /portfolio/positions/600519/analysis。
- 信号入场金额浅深1280/960均501pt宽、20pt高，clipped=false；960坐标(430,250)，1280(750,250)，足以显示1,700.00 – 1,720.00。仍需AppKit截图确认像素。
- 回测交易离场原因=(929,562,31,20), clipped=false；后验展开按钮=(947,553,24,24), clipped=false，实际展开方向判断。
- footer引擎记录：960三按钮在y596，高28，x708/781/854，均被标clipped=true；1280也有同样标记。未凭引擎标记改布局，此项必须主线程AppKit复查，不能称通过。

## 主线程必须串行复验
用户要求停止原生并行后未再启动AppKit。未完成最终截图/逐像素颜色检查/完整套件，不能标全验收通过。

采图命令：PORTFOLIO_SCREENSHOTS=1 nsh test PortfolioSignalUiFixes.test.tsx --target macos --headless
显式自定义开关仅控制screenshot调用；无测试skip、expectedfail或几何断言旁路。截图目标为screenshots/fixes-2027-01-01/portfolio-signal。

VisualBusinessPages.test.tsx不能再对label:持仓明细做纵向滚动（最近滚动容器已是水平）。改为app.scroll("label:持仓页面滚动",260)，1050再app.scroll("label:持仓横向滚动",96)，其他宽度没有溢出则无需水平滚。保留原完整可见标准并点击mock分析。此组没有修改该文件。

## 中间错误已修复
一次整文件Write误用了Read的50KB截断内容，导致holdings/backtest文件尾缺失。已使用git show HEAD只读原文恢复尾段，前半定点补丁保留；三页无工具截断标记。最终check/build确认应用可bundling。
