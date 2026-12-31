import type { StubResponse } from "nsh/test";
import { API } from "./VisualResearchPages.support";
import { dataOverviewFixture, intelligenceSourceFixture } from "./VisualResearchPages.fixtures";
export const dataBranches: Record<string, StubResponse> = {
  [`GET ${API}/api/v1/data/overview`]: { body: dataOverviewFixture },
  [`GET ${API}/api/v1/data/capabilities`]: { body: dataOverviewFixture },
  [`GET ${API}/api/v1/intelligence/sources?page_size=50`]: { body: { items: [intelligenceSourceFixture], total: 1 } },
  [`GET ${API}/api/v1/intelligence/items?page_size=30`]: { body: { items: [{ id: 11, source_id: 7, source_name: "财联社热门", source_type: "rss", title: "茅台发布年报", summary: "业绩稳健", url: "https://example.com/news/11", published_at: "2026-12-30T09:00:00Z", fetched_at: "2026-12-30T09:05:00Z", market: "cn" }], total: 1 } },
  [`GET ${API}/api/v1/market-sentiment/snapshots?end_date=*&limit=30`]: { body: { items: [{ market: "cn", trade_date: "2026-12-30", quality_status: "ok", metrics: { advancing_count: 3000, declining_count: 1800, limit_up_count: 60, advancing_ratio: 0.62 }, narrative: { analysis: "情绪偏暖" } }] } },
  [`GET ${API}/api/v1/market-sentiment/trend?end_date=*&limit=30`]: { body: { end_date: "2026-12-30", window_sessions: 30, session_dates: ["2026-12-30"], missing_dates: [], items: [{ trade_date: "2026-12-30", metrics: { advancing_count: 3000, declining_count: 1800, limit_up_count: 60 } }] } },
};
