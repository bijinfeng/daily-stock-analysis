# a2ui-nsh (vendored)

A2UI 1.0 renderer for Native Shell (`nsh`), vendored source copy.

- Upstream: https://github.com/yerlytech/a2ui-nsh
- Commit: `29bb30b9c2248bfc1fa45199c9c3025985a0fef8` (2026-12-26)
- License: Apache-2.0 (see `LICENSE` in this directory)
- Verified on: `nsh 0.11.1` (`nsh check`, `nsh test src/index.test.ts` 6/6,
  `nsh test src/catalog/basic/Text.test.tsx` 5/5)

Scope of the copy: `src/` only (protocol core, signal store, TSX renderer,
all 18 Basic Catalog v1 components, xlarge catalog, and their tests). The
upstream `examples/` and `tests/` trees are not vendored.

How this project uses it: `import { ... } from "../vendor/a2ui-nsh/src/index"`
inside the Agent workspace page only. Fixed-layout workspace pages continue to
use `nsh-ui`; A2UI is for agent-produced dynamic cards and forms.

Re-sync procedure: copy `src/` from the new upstream commit, update the commit
hash above, then run `nsh check` and `nsh test vendor/a2ui-nsh/src/index.test.ts`.
