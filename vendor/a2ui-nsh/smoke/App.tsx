// Smoke app for the vendored a2ui-nsh renderer. Renders one A2UI 1.0 surface
// (a Column with a bound Text plus a static caption) from messages passed in
// host.params. Used by smoke/smoke.test.tsx and by `nsh run` for manual checks.
import { Scroll, mount } from "nsh";
import { host, type JSX } from "nsh";
import {
  A2uiStore,
  A2uiSurface,
  BASIC_CATALOG_V1_ID,
  Catalog,
  buildV10BasicCatalogDocument,
  createBasicCatalogRegistry,
} from "../src/index";

function messagesFromParams(): unknown[] {
  const raw = host.params?.["messages"];
  if (Array.isArray(raw)) {
    return raw;
  }
  return [
    {
      version: "1.0",
      createSurface: {
        surfaceId: "s_dsa",
        catalogId: BASIC_CATALOG_V1_ID,
        dataModel: { title: "贵州茅台 600519", score: "82" },
        components: [
          { id: "root", component: "Column", children: ["t_title", "t_caption"] },
          { id: "t_title", component: "Text", text: { "@path": "/title" }, variant: "body" },
          { id: "t_caption", component: "Text", text: "A2UI 1.0 · vendored renderer", variant: "caption" },
        ],
      },
    },
  ];
}

function SmokeApp(): JSX.Element {
  const registry = createBasicCatalogRegistry(BASIC_CATALOG_V1_ID);
  const store = new A2uiStore({
    catalogs: [Catalog.fromJson(buildV10BasicCatalogDocument())],
    strictMode: true,
  });
  store.processMessages(messagesFromParams());
  return (
    <Scroll class="flex-1 bg-background" contentClass="p-4">
      <Each of={store.surfaces()} key={(s) => s.surfaceId}>
        {(surface) => <A2uiSurface store={surface()} registry={registry} />}
      </Each>
    </Scroll>
  );
}

mount(SmokeApp);
