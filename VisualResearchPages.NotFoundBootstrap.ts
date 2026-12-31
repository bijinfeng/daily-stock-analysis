import { UrlScheme } from "nsh";
// Set the native launch address before the real App.tsx initializes its router.
// UrlSchemeModule.setUrl/url are documented in .nsh/types/nsh/index.d.ts.
UrlScheme.setUrl("http://research.invalid/missing-research-page");
