# Research UI fixes — 2027-01-01

## Motion inventory (written before implementation)
- Report load/refresh: retain loading/error feedback; native TextView selection and scroll, no decorative motion.
- Sentiment date help: static visible text; retain shared Input/Button feedback and reduced-motion policy.
- Saved views disclosure: retain layout/chevron behavior, bind native expanded state to the same signal; no new animation.
- Gallery: copy/type inheritance only; preserve shared hover/press feedback and all sizes.

## Patch
- `src/workspace.tsx`: replace per-line truncated Text/vertical nested Scroll with official `nsh/base` TextView markdown + selectable. It grows in the existing page scroll, wraps prose, and owns horizontal code/table scrolling; no custom parser or raw-heading compatibility hack.
- `src/data-page.tsx`: optional narrative date gets Field/FieldLabel/FieldDescription, short YYYY-MM-DD placeholder, unchanged accessibilityLabel. Visible help describes actual fallback order: latest snapshot date, then cutoff date; previous placeholder's cutoff-only rule did not match generateNarrative.
- `src/pages/screener-page.tsx`: saved view disclosure binds expanded={open()}. Locked nsh-ui 0.2.0 additionally REQUIRES its real expandable prop to expose state (not invented): `.nsh/types/nsh-ui.d.ts` ButtonProps lines 1262–1265 document it; installed src/components/button.rs lines 530–538 gate native expanded on has_popup OR expandable. Base Button's newer online doc alone does not describe this styled wrapper. Verified false → true → false through actual role/state tree. No shared-layer edits.
- `src/pages/gallery-page.tsx`: lg label 大号, sm text inherits size typography; xs/sm/md/lg examples remain.
- `ResearchUiFixes.test.tsx`: eight isolated native regressions, all routes mocked, all tests reject non-GET requests. No real screening, LLM or persistence actions.

## Verification / exact evidence
- RED: own saved-view regression failed with `expected undefined to be false` before fix. Binding expanded alone still failed in actual tree, leading to locked-version API investigation above.
- `nsh test ResearchUiFixes.test.tsx --target macos --headless`: **8 passed, 0 failed**, final run 52.0s.
- 960×640 long-report measurement in BOTH appearances: x=41, y=381, width=878, height=153, clipped=false; original diagnostic reported a single 16pt line. Tests require height>16, no clipping, right edge<=960, and a trailing separate paragraph fully visible with bottom<=640 after scrolling. This is layout/readability evidence, not merely texts containing source.
- Native AppKit screenshots: `screenshots/full-ui-2027-01-01/research-fixes/{report,date-help,saved-views,gallery}-{light,dark}-960.png` (8 images).
- `nsh test VisualResearchPages.test.tsx --filter diagnostic --target macos --headless`: **5 passed, 1 failed**. All four existing Tabs960 gates and usage model/numeric-columns gate remain green; untouched.
- Remaining VisualResearch failure is semantic: line 134 waits for raw `# 贵州茅台分析`; TextView correctly renders 贵州茅台分析 as a heading. Coordinator should change line 134 to `await app.waitFor("text:贵州茅台分析")` and line 137 scroll anchor to `"text:贵州茅台分析"`; retain long-line selector, width and height assertions at 136/138–146. Do not delete/skip or weaken this gate.
- `App.test.tsx` Round B test at line 3340 has the same raw heading wait: change to `await app.waitFor("text:贵州茅台分析")`. Exported chat markdown raw-content test at line 2161 is unrelated; leave it unchanged. Existing test files NOT edited.
- Initial `nsh check` passed with no type errors. Final reruns blocked by concurrent, out-of-scope SettingsUiFixes.test.tsx TS2560 errors at 8:42, 43:52, 73:65 (function supplied where StubResponse expected); no errors reported in owned files. `nsh build` produced App bundle successfully, while reporting those same type errors. 19 Rust warnings and existing signal-write warnings remain outside scope.
- Full application suite not claimed green or run: native screenshot tests require --target and the global check has independent blockers. No installs/upgrades/commits, no modifications to existing VisualResearch/App tests, DESIGN/theme/shared UI/chrome/usage.

## Visual / interaction review
- Reviewed native light/dark report and help screenshots: token surfaces/text, readable type hierarchy, consistent radii/insets/alignment, wrapping without cutoff, and document end reachable. Saved-view dark screenshot shows chevron and expanded content aligned; native state transition assertions cover open/close.
- Reviewed gallery and saved-view screenshots in BOTH appearances: consistent token surfaces, radii, spacing and alignment. Gallery typography assertions verify sm>xs and absence of misleading touch-screen label. No new hover/press/focus mechanism added: existing shared control feedback retained.
- Motion inventory verified insofar as changed behavior: report scrolling, visible static help, disclosure open/close and retained size examples. Hover/pressed/reduced-motion visual capture and comprehensive keyboard traversal not newly measured; no new animation introduced.
- Early Bash tool calls hung even on pwd; run_script's sh restored execution. No temporary solver, compiled artifact, or downloaded fixture created in the deliverable directory; images are requested evidence.
