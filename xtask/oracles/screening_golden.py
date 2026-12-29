#!/usr/bin/env python3
# -*- coding: utf-8 -*-
"""Generate upstream golden fixtures for screening-core Rust tests.

Oracle only: invoked through `cargo xtask upstream-golden screening` when the
frozen fixture must be regenerated against the upstream Python checkout. The
normal Rust test/verify pipeline never runs this.

The script imports the upstream screening package at commit 8f94b807 and
writes deterministic expected values into tests/fixtures/upstream_golden.json.
"""

from __future__ import annotations

import json
import math
import sys
from dataclasses import asdict, replace
from pathlib import Path

import pandas as pd

ROOT = Path(__file__).resolve().parents[2]
UPSTREAM = Path("/tmp/opencode/daily_stock_analysis_upstream")
sys.path.insert(0, str(UPSTREAM))

from src.services.screening.filter import (  # noqa: E402
    apply_hard_filters,
    check_hard_filters,
    filters_for_market,
)
from src.services.screening.models import (  # noqa: E402
    HardFilterConfig,
    Pick,
    ScreeningConfig,
)
from src.services.screening.post_analysis import (  # noqa: E402
    _scorecard_delta,
    run_post_analyzers,
)
from src.services.screening.risk import (  # noqa: E402
    apply_portfolio_overlay,
    apply_risk_overlay,
    assess_pick_risk,
)
from src.services.screening.scorer import (  # noqa: E402
    compute_screen_scores,
    normalized_factor_weights,
)
from src.services.screening.selection_variant import (  # noqa: E402
    apply_seeded_selection_variant,
)
from src.services.screening.strategy import load_all_strategies  # noqa: E402
from src.services.screening.strategy import list_strategies  # noqa: E402

STRATEGIES_DIR = UPSTREAM / "src/services/screening/strategies"
FIXTURE = ROOT / "plugins/screening-core/tests/fixtures/upstream_golden.json"


def clean(value):
    if isinstance(value, float):
        return round(value, 10)
    if isinstance(value, dict):
        return {str(k): clean(v) for k, v in value.items()}
    if isinstance(value, (list, tuple)):
        return [clean(v) for v in value]
    return value


def snapshot_row(**overrides):
    row = {
        "code": "600000",
        "name": "Example",
        "amount": 100000000,
        "price": 10,
        "total_mv": 10000000000,
        "pe_ratio": 8,
        "pb_ratio": 1,
        "change_pct": 0,
    }
    row.update(overrides)
    return row


def main() -> None:
    strategies = load_all_strategies(STRATEGIES_DIR)
    dual_low = strategies["dual_low"]

    out: dict[str, object] = {}

    out["strategy_names"] = sorted(strategies)
    out["strategy_summary"] = {
        name: {
            "version": s.version,
            "category": s.category,
            "market_scope": list(s.screening.market_scope),
            "tags": list(s.tags),
            "analysis_skills": list(s.analysis_skills),
            "display_name": s.display_name,
            "max_output": s.screening.max_output,
            "factor_weights": normalized_factor_weights(s.screening),
        }
        for name, s in sorted(strategies.items())
    }
    out["strategy_infos"] = clean(
        [asdict(info) for info in list_strategies(STRATEGIES_DIR)]
    )

    out["dual_low_checks_pass"] = clean(
        check_hard_filters(snapshot_row(), dual_low.screening.hard_filters)
    )
    out["dual_low_checks_fail_minimal"] = clean(
        check_hard_filters({"name": "ST Example"}, dual_low.screening.hard_filters)
    )
    out["dual_low_checks_missing_price"] = clean(
        check_hard_filters(snapshot_row(price=None), dual_low.screening.hard_filters)
    )
    out["dual_low_checks_invalid_price"] = clean(
        check_hard_filters(snapshot_row(price="bad"), dual_low.screening.hard_filters)
    )
    out["dual_low_checks_edge"] = clean(
        check_hard_filters(
            snapshot_row(
                price=3, total_mv=300000000000, pe_ratio=15, pb_ratio=2.0,
                change_pct=4.5, amount=50000000,
            ),
            dual_low.screening.hard_filters,
        )
    )

    # numeric alias + zero thresholds
    alias_filters = HardFilterConfig(
        price_min=0, price_max=0, market_cap_min=100, pe_ttm_max=8, pb_min=1
    )
    alias_row = {"名称": "Example", "最新价": "0", "总市值": "100", "市盈率": "8", "市净率": "1"}
    out["alias_checks"] = clean(check_hard_filters(alias_row, alias_filters))
    out["alias_checks_canonical_wins"] = clean(
        check_hard_filters({**alias_row, "price": -1}, alias_filters)
    )

    # bool + whitelist conditions
    daily_filters = HardFilterConfig(
        exclude_st=False,
        require_ma_bullish=True,
        require_price_above_ma20=True,
        signal_score_min=60,
        macd_status_whitelist=["bullish", "neutral"],
        rsi_status_whitelist=["oversold"],
    )
    out["daily_checks_missing"] = clean(check_hard_filters({"code": "600000"}, daily_filters))
    out["daily_checks_fail"] = clean(
        check_hard_filters(
            {
                "ma_bullish": False,
                "price_above_ma20": False,
                "signal_score": 50,
                "macd_status": "bearish",
                "rsi_status": "overbought",
            },
            daily_filters,
        )
    )
    out["daily_checks_pass"] = clean(
        check_hard_filters(
            {
                "ma_bullish": True,
                "price_above_ma20": True,
                "signal_score": 65,
                "macd_status": "bullish",
                "rsi_status": "oversold",
            },
            daily_filters,
        )
    )

    # us market disables exclude_st
    us_filters = filters_for_market(
        strategies["us_momentum_quality"].screening.hard_filters, "us"
    )
    out["us_filters_exclude_st"] = us_filters.exclude_st
    out["us_checks_cost"] = clean(
        check_hard_filters(
            {
                "code": "COST",
                "name": "Costco Wholesale",
                "amount": 500000000,
                "price": 800,
                "total_mv": 400000000000,
                "change_pct": 1.0,
            },
            us_filters,
        )
    )

    # apply_hard_filters row semantics
    frame = pd.DataFrame(
        [
            snapshot_row(code="600001", amount=1_000_000_000),
            snapshot_row(code="600002", name="ST Bad"),
            snapshot_row(code="600003", pe_ratio=20),
            snapshot_row(code="600004", price=1),
        ]
    )
    out["dual_low_filtered_codes"] = list(
        apply_hard_filters(frame, dual_low.screening.hard_filters)["code"]
    )

    # normalized factor weights
    out["weights"] = {
        "default": normalized_factor_weights(ScreeningConfig()),
        "tech_0.2": normalized_factor_weights(ScreeningConfig(tech_weight=0.2)),
        "all_zero": normalized_factor_weights(
            ScreeningConfig(factor_weights={"value": 0, "stability": 0})
        ),
        "tiny": normalized_factor_weights(
            ScreeningConfig(factor_weights={"value": 0.00004, "momentum": 0.00006})
        ),
        "negative_dropped": normalized_factor_weights(
            ScreeningConfig(factor_weights={"value": -1, "momentum": 2})
        ),
        "dual_low": normalized_factor_weights(dual_low.screening),
    }

    out["scores"] = {}
    # Test suite golden: low value vs high value
    two = pd.DataFrame(
        [
            {
                "code": "low_value", "name": "Low Value", "price": 10.0,
                "amount": 200_000_000, "pe_ratio": 5.0, "pb_ratio": 0.6,
                "turnover_rate": 2.0, "volume_ratio": 1.2, "change_pct": 0.0,
            },
            {
                "code": "high_value", "name": "High Value", "price": 10.0,
                "amount": 20_000_000, "pe_ratio": 15.0, "pb_ratio": 2.0,
                "turnover_rate": 2.0, "volume_ratio": 1.2, "change_pct": 0.0,
            },
        ]
    )
    scored_two = compute_screen_scores(two, ScreeningConfig(factor_weights={"value": 1.0}))
    out["scores"]["value_only"] = {
        str(row["code"]): {
            "screen_score": float(row["screen_score"]),
            "factor_value_score": float(row["factor_value_score"]),
            "factor_liquidity_score": float(row["factor_liquidity_score"]),
            "factor_stability_score": float(row["factor_stability_score"]),
            "factor_momentum_score": float(row["factor_momentum_score"]),
            "factor_activity_score": float(row["factor_activity_score"]),
        }
        for _, row in scored_two.iterrows()
    }

    # Richer pool with every factor column to pin each factor formula.
    rich_rows = [
        {
            "code": "600001", "name": "A", "price": 10.0, "amount": 500_000_000,
            "total_mv": 60_000_000_000, "pe_ratio": 6.0, "pb_ratio": 0.8,
            "turnover_rate": 2.5, "volume_ratio": 1.3, "change_pct": 1.5,
            "change_60d": 8.0, "signal_score": 62.0, "macd_status": "bullish",
            "rsi_status": "neutral", "ma_bullish": True, "price_above_ma20": True,
            "breakout_20d_pct": 2.0, "range_20d_pct": 12.0, "volume_ratio_20d": 1.1,
            "body_pct": 0.9, "pullback_to_ma20_pct": 1.5, "consolidation_days_20d": 10,
            "volatility_20d_pct": 22.0, "max_drawdown_20d_pct": -5.0, "atr_20_pct": 2.8,
            "daily_quality_score": 92.0, "daily_quality_flags": "",
            "industry": "银行", "concepts": "金融科技", "board_heat_score": 71.0,
            "board_heat_trend_score": 3.0, "board_heat_observations": 4,
            "board_heat_persistence_score": 68.0, "board_heat_cooling_score": 2.0,
            "board_heat_summary": "银行:rank:3",
        },
        {
            "code": "000002", "name": "B", "price": 25.0, "amount": 120_000_000,
            "total_mv": 20_000_000_000, "pe_ratio": 12.0, "pb_ratio": 1.4,
            "turnover_rate": 4.5, "volume_ratio": 2.4, "change_pct": 5.8,
            "change_60d": 28.0, "signal_score": 55.0, "macd_status": "bullish",
            "rsi_status": "overbought", "ma_bullish": True, "price_above_ma20": True,
            "breakout_20d_pct": 6.0, "range_20d_pct": 20.0, "volume_ratio_20d": 1.8,
            "body_pct": 1.6, "pullback_to_ma20_pct": 6.2, "consolidation_days_20d": 5,
            "volatility_20d_pct": 38.0, "max_drawdown_20d_pct": -11.0, "atr_20_pct": 5.4,
            "daily_quality_score": 78.0, "daily_quality_flags": "stale_cache",
            "industry": "半导体", "concepts": "AI算力", "board_heat_score": 88.0,
            "board_heat_trend_score": -2.0, "board_heat_observations": 3,
            "board_heat_persistence_score": 55.0, "board_heat_cooling_score": 5.0,
            "board_heat_summary": "半导体:rank:1",
        },
        {
            "code": "300003", "name": "C", "price": 8.0, "amount": 90_000_000,
            "total_mv": 9_000_000_000, "pe_ratio": -12.0, "pb_ratio": 3.2,
            "turnover_rate": 0.0, "volume_ratio": 0.7, "change_pct": -3.2,
            "change_60d": -22.0, "signal_score": 42.0, "macd_status": "bearish",
            "rsi_status": "oversold", "ma_bullish": False, "price_above_ma20": False,
            "breakout_20d_pct": -6.0, "range_20d_pct": 30.0, "volume_ratio_20d": 0.9,
            "body_pct": 0.3, "pullback_to_ma20_pct": -3.5, "consolidation_days_20d": 14,
            "volatility_20d_pct": 48.0, "max_drawdown_20d_pct": -15.0, "atr_20_pct": 7.0,
            "daily_quality_score": 62.0, "daily_quality_flags": "fetch_failed;stale_cache",
            "industry": "房地产", "concepts": "地产链", "board_heat_score": 45.0,
            "board_heat_trend_score": 1.0, "board_heat_observations": 1,
            "board_heat_persistence_score": 40.0, "board_heat_cooling_score": 9.0,
            "board_heat_summary": "房地产:rank:7",
        },
    ]
    rich = pd.DataFrame(rich_rows)
    for key, cfg in [
        ("dual_low", dual_low.screening),
        ("capital_heat", strategies["capital_heat"].screening),
        ("oversold_reversal", strategies["oversold_reversal"].screening),
        ("low_volatility_quality", strategies["low_volatility_quality"].screening),
        ("us_momentum_quality", strategies["us_momentum_quality"].screening),
        ("balanced_alpha", strategies["balanced_alpha"].screening),
    ]:
        scored = compute_screen_scores(rich, cfg)
        factor_cols = [c for c in scored.columns if c.startswith("factor_")]
        out["scores"][key] = {
            str(row["code"]): {
                "screen_score": float(row["screen_score"]),
                **{col: float(row[col]) for col in factor_cols if pd.notna(row[col])},
            }
            for _, row in scored.iterrows()
        }

    # Small-sample rank blend: factor_rank_blend=1 only for n>5
    blend_cfg = ScreeningConfig(
        factor_weights={"value": 1.0},
        scoring_profile={"factor_rank_blend": 1.0},
    )
    out["scores"]["blend_small_pool"] = {
        "n": 5,
        "screen_score": float(
            compute_screen_scores(two, blend_cfg).iloc[0]["screen_score"]
        ),
        "factor_value_score": float(
            compute_screen_scores(two, blend_cfg).iloc[0]["factor_value_score"]
        ),
    }

    # ---------- risk overlay ----------
    risk_picks = [
        Pick(
            rank=1, code="600001", name="Chase", final_score=80.0, screen_score=80.0,
            change_pct=9.5, volume_ratio=7.5, turnover_rate=18.0, pe_ratio=-3.0,
            pb_ratio=9.5, signal_score=40.0, macd_status="bearish", rsi_status="overbought",
            industry="银行", llm_sector="银行", llm_risks=["story risk", "valuation risk"],
            daily_quality_score=60.0, daily_quality_flags="fetch_failed;stale_cache",
        ),
        Pick(
            rank=2, code="600002", name="Calm", final_score=80.0, screen_score=80.0,
            change_pct=1.0, volume_ratio=1.5, turnover_rate=2.0, pe_ratio=10.0,
            pb_ratio=1.2, signal_score=70.0, macd_status="bullish", rsi_status="neutral",
            industry="银行", llm_sector="银行",
        ),
        Pick(
            rank=3, code="600003", name="Other", final_score=79.0, screen_score=79.0,
            change_pct=-8.0, volume_ratio=1.0, turnover_rate=1.0, pe_ratio=20.0,
            pb_ratio=2.0, signal_score=60.0, macd_status="neutral", rsi_status="neutral",
            industry="电力", llm_sector="电力",
        ),
        Pick(
            rank=4, code="600004", name="Bank2", final_score=78.0, screen_score=78.0,
            change_pct=0.5, volume_ratio=1.0, turnover_rate=1.0, pe_ratio=8.0,
            pb_ratio=0.9, signal_score=65.0, macd_status="bullish", rsi_status="neutral",
            industry="券商", llm_sector="券商",
        ),
    ]
    picked, degradation = apply_risk_overlay(
        [replace(p) for p in risk_picks], max_penalty=12.0, veto_high_risk=False
    )
    out["risk_overlay"] = {
        "degradation": degradation,
        "picks": [
            {
                "code": p.code,
                "final_score": p.final_score,
                "risk_penalty": p.risk_penalty,
                "risk_score": p.risk_score,
                "risk_level": p.risk_level,
                "risk_flags": p.risk_flags,
                "rank": p.rank,
            }
            for p in picked
        ],
    }
    vetoed, veto_deg = apply_risk_overlay(
        [replace(p) for p in risk_picks], max_penalty=12.0, veto_high_risk=True
    )
    out["risk_overlay_veto"] = {
        "kept": [p.code for p in vetoed],
        "degradation": veto_deg,
    }
    points, flags = assess_pick_risk(replace(risk_picks[0]))
    out["risk_assess_chase"] = {"points": points, "flags": flags}

    # portfolio overlay
    port_picks = [
        Pick(rank=1, code="600001", name="A", final_score=90.0, screen_score=90.0,
             industry="银行", llm_sector="银行"),
        Pick(rank=2, code="600002", name="B", final_score=89.0, screen_score=89.0,
             industry="券商", llm_sector="券商"),
        Pick(rank=3, code="600003", name="C", final_score=88.0, screen_score=88.0,
             industry="白酒", llm_sector="白酒"),
        Pick(rank=4, code="600004", name="D", final_score=87.0, screen_score=87.0,
             industry="电力", llm_sector="电力"),
    ]
    overlaid, notes = apply_portfolio_overlay(
        [replace(p) for p in port_picks],
        profile=dual_low.screening.portfolio_profile,
    )
    out["portfolio_overlay"] = {
        "notes": notes,
        "picks": [
            {
                "code": p.code,
                "final_score": p.final_score,
                "portfolio_penalty": p.portfolio_penalty,
                "portfolio_flags": p.portfolio_flags,
                "risk_flags": p.risk_flags,
                "rank": p.rank,
            }
            for p in overlaid
        ],
    }

    crowded = [
        Pick(rank=1, code="600001", name="A", final_score=90.0, screen_score=90.0,
             industry="银行", llm_sector="银行"),
        Pick(rank=2, code="600002", name="B", final_score=89.0, screen_score=89.0,
             industry="券商", llm_sector="券商"),
        Pick(rank=3, code="600003", name="C", final_score=88.0, screen_score=88.0,
             industry="保险", llm_sector="保险"),
        Pick(rank=4, code="600004", name="D", final_score=87.0, screen_score=87.0,
             industry="白酒", llm_sector="白酒"),
    ]
    crowded_out, crowded_notes = apply_portfolio_overlay(
        [replace(p) for p in crowded],
        profile=dual_low.screening.portfolio_profile,
    )
    out["portfolio_overlay_crowded"] = {
        "notes": crowded_notes,
        "picks": [
            {
                "code": p.code,
                "final_score": p.final_score,
                "portfolio_penalty": p.portfolio_penalty,
                "portfolio_flags": p.portfolio_flags,
                "risk_flags": p.risk_flags,
                "rank": p.rank,
            }
            for p in crowded_out
        ],
    }

    hard_cap, hard_cap_notes = apply_portfolio_overlay(
        [replace(p) for p in crowded],
        profile=strategies["us_momentum_quality"].screening.portfolio_profile,
    )
    out["portfolio_overlay_hard_cap"] = {
        "notes": hard_cap_notes,
        "codes": [p.code for p in hard_cap],
    }

    # scorecard
    sc_pick = Pick(
        rank=1, code="600001", name="S", final_score=85.0, screen_score=85.0,
        factor_scores={
            "value": 78.0, "stability": 72.0, "momentum": 75.0,
            "activity": 70.0, "reversal": 76.0,
        },
        change_pct=-1.5, volume_ratio=5.2, llm_confidence=0.8,
        llm_catalysts=["催化1", "催化2"], llm_risks=["风险1"],
    )
    delta, sflags, stags, summary = _scorecard_delta(
        sc_pick, profile=dual_low.screening.scorecard_profile
    )
    out["scorecard"] = {
        "delta": delta, "flags": sflags, "tags": stags, "summary": summary,
    }
    post_picks = [replace(p) for p in port_picks]
    post_picks[0].factor_scores = {
        "value": 78.0, "stability": 72.0, "momentum": 75.0,
        "activity": 70.0, "reversal": 76.0,
    }
    post_picks[0].change_pct = -1.5
    post_picks[0].llm_confidence = 0.8
    post_picks[0].llm_catalysts = ["催化1", "催化2"]
    post_picks[0].llm_risks = ["风险1"]
    analyzed, post_deg = run_post_analyzers(
        post_picks,
        analyzer_names=["scorecard"],
        run_id="golden-run",
        config=type("C", (), {"post_analysis_max_picks": 3})(),
        scorecard_profile=dual_low.screening.scorecard_profile,
    )
    out["post_analysis"] = {
        "degradation": post_deg,
        "picks": [
            {
                "code": p.code,
                "final_score": p.final_score,
                "rank": p.rank,
                "post_analysis_status": dict(p.post_analysis_status),
                "post_analysis_summaries": dict(p.post_analysis_summaries),
                "post_analysis_score_deltas": dict(p.post_analysis_score_deltas),
                "risk_flags": p.risk_flags,
                "post_analysis_tags": p.post_analysis_tags,
            }
            for p in analyzed
        ],
    }

    # selection variant
    def variant_picks():
        scores = [90.0, 86.0, 84.0, 83.7, 83.3, 82.0, 80.0]
        return [
            Pick(
                rank=index, code=f"00000{index}", name=f"Stock {index}",
                screen_score=score, final_score=score,
                risk_flags=["kept-risk"] if index == 4 else [],
            )
            for index, score in enumerate(scores, start=1)
        ]

    no_seed = apply_seeded_selection_variant(
        variant_picks(), max_output=3, seed="", period="2026-08-01"
    )
    out["selection_variant"] = {
        "no_seed_codes": [p.code for p in no_seed.picks],
        "no_seed_applied": no_seed.applied,
        "seeded": {
            f"browser-{i}": {
                "codes": [
                    p.code
                    for p in apply_seeded_selection_variant(
                        variant_picks(),
                        max_output=3,
                        seed=f"browser-{i}",
                        period="2026-08-01",
                    ).picks
                ],
                "applied": apply_seeded_selection_variant(
                    variant_picks(), max_output=3, seed=f"browser-{i}", period="2026-08-01"
                ).applied,
            }
            for i in range(6)
        },
        "close_scores": {
            f"run-{i}": [
                p.code
                for p in apply_seeded_selection_variant(
                    [
                        Pick(
                            rank=idx, code=f"00000{idx}", name=f"Stock {idx}",
                            screen_score=score, final_score=score,
                        )
                        for idx, score in enumerate(
                            [84.5, 84.4, 84.3, 84.2, 84.1, 80.0, 79.0], start=1
                        )
                    ],
                    max_output=3,
                    seed="browser-a",
                    period=f"2026-08-01:run-{i}",
                ).picks
            ]
            for i in range(4)
        },
    }

    FIXTURE.parent.mkdir(parents=True, exist_ok=True)
    FIXTURE.write_text(
        json.dumps(clean(out), ensure_ascii=False, indent=2, sort_keys=True) + "\n",
        encoding="utf-8",
    )
    print(f"wrote {FIXTURE} ({FIXTURE.stat().st_size} bytes)")


if __name__ == "__main__":
    main()
