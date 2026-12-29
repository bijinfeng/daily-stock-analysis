#!/usr/bin/env python3
"""Generate golden backtest fixtures from the frozen upstream Python engine.

Oracle only: invoked through `cargo xtask upstream-golden backtest` when the
frozen fixture must be regenerated against the upstream Python checkout. The
normal Rust test/verify pipeline never runs this.
"""

from __future__ import annotations

import json
import sys
from dataclasses import dataclass
from datetime import date, timedelta
from pathlib import Path
from typing import Any

UPSTREAM = Path("/tmp/opencode/daily_stock_analysis_upstream")
if not (UPSTREAM / "src").exists():
    raise SystemExit("upstream checkout is required at /tmp/opencode/daily_stock_analysis_upstream")
sys.path.insert(0, str(UPSTREAM))

from src.core.backtest_engine import BacktestEngine, EvaluationConfig, OVERALL_SENTINEL_CODE


@dataclass
class Bar:
    date: date
    high: float | None
    low: float | None
    close: float | None
    open: float | None = None


@dataclass
class QuantRow:
    analysis_date: date | None = None
    analysis_history_id: int | None = None
    code: str | None = "600519"
    position_recommendation: str = "long"
    outcome: str | None = "win"
    direction_correct: bool | None = True
    stock_return_pct: float | None = 0.0
    simulated_return_pct: float | None = 0.0
    hit_stop_loss: bool | None = False
    hit_take_profit: bool | None = False
    first_hit: str | None = "neither"
    first_hit_trading_days: int | None = None
    operation_advice: str | None = "买入"
    simulated_exit_reason: str | None = "window_end"
    eval_status: str = "completed"


def bars_from(closes, highs=None, lows=None, opens=None, start=date(2024, 1, 1)):
    highs = highs or closes
    lows = lows or closes
    opens = opens or [None] * len(closes)
    return [
        Bar(
            date=start + timedelta(days=i + 1),
            high=highs[i],
            low=lows[i],
            close=closes[i],
            open=opens[i],
        )
        for i, c in enumerate(closes)
    ][: len(closes)]


def row(**kwargs):
    return QuantRow(**kwargs)


def normalize(value: Any) -> Any:
    if isinstance(value, date):
        return value.isoformat()
    if isinstance(value, dict):
        return {key: normalize(item) for key, item in value.items()}
    if isinstance(value, (list, tuple)):
        return [normalize(item) for item in value]
    return value


def main():
    advice = [
        "买入", "加仓", "强烈买入", "增持", "建仓", "strong buy", "buy", "add",
        "卖出", "减仓", "强烈卖出", "清仓", "strong sell", "sell", "reduce",
        "持有", "震荡观望", "洗盘观察", "持有观察", "hold", "Range-bound watch",
        "Shakeout watch", "Hold and watch", "观望", "等待", "wait",
        "建议买入", "继续持有", "建议持有", "建议洗盘观察", "先观望再买入", "观望后买入",
        "do not sell", "不要卖出", "不跌破支撑继续持有", "wait for a dip then buy",
        "some gibberish text", "", None,
    ]
    inference = [
        {
            "advice": item,
            "position": BacktestEngine.infer_position_recommendation(item),
            "direction": BacktestEngine.infer_direction_expected(item),
        }
        for item in advice
    ]

    single_cases = []

    def add_single(name, **kwargs):
        cfg = kwargs.pop("config", EvaluationConfig(eval_window_days=3, neutral_band_pct=2.0))
        result = BacktestEngine.evaluate_single(
            analysis_date=kwargs.pop("analysis_date", date(2024, 1, 1)),
            config=cfg,
            **kwargs,
        )
        single_cases.append({"name": name, "input": {
            "operation_advice": kwargs.get("operation_advice"),
            "analysis_date": "2024-01-01",
            "start_price": kwargs.get("start_price"),
            "stop_loss": kwargs.get("stop_loss"),
            "take_profit": kwargs.get("take_profit"),
            "bars": [
                {
                    "date": b.date.isoformat(), "open": getattr(b, "open", None),
                    "high": b.high, "low": b.low, "close": b.close,
                }
                for b in kwargs.get("forward_bars", [])
            ],
            "config": {
                "eval_window_days": cfg.eval_window_days,
                "neutral_band_pct": cfg.neutral_band_pct,
                "engine_version": cfg.engine_version,
            },
        }, "expected": result})

    add_single("buy_win_up", operation_advice="买入", start_price=100,
               forward_bars=bars_from([102, 104, 105], [103, 105, 106], [101, 103, 104]),
               stop_loss=95, take_profit=110)
    add_single("sell_win_down_cash", operation_advice="卖出", start_price=100,
               forward_bars=bars_from([98, 97, 96], [99, 98, 97], [97, 96, 95]),
               stop_loss=95, take_profit=110)
    add_single("wait_flat_loss", operation_advice="观望", start_price=100,
               forward_bars=bars_from([98, 96, 95], [99, 97, 96], [97, 95, 94]),
               stop_loss=95, take_profit=110)
    add_single("hold_flat_win", operation_advice="持有", start_price=100,
               forward_bars=bars_from([100.5, 100.2, 101], [101, 101, 101], [99.8, 99.9, 100]),
               stop_loss=None, take_profit=None)
    add_single("stop_first", operation_advice="买入", start_price=100,
               forward_bars=bars_from([99, 98, 97], [101, 100, 99], [94, 97, 96]),
               stop_loss=95, take_profit=110)
    add_single("target_first", operation_advice="买入", start_price=100,
               forward_bars=bars_from([105, 106, 107], [111, 107, 108], [103, 105, 106]),
               stop_loss=95, take_profit=110)
    add_single("same_day_ambiguous", operation_advice="买入", start_price=100,
               forward_bars=bars_from([100, 100], [111, 100], [94, 99]),
               stop_loss=95, take_profit=110,
               config=EvaluationConfig(eval_window_days=2, neutral_band_pct=2.0))
    add_single("neutral_band", operation_advice="买入", start_price=100,
               forward_bars=bars_from([100.5, 100.2, 100.8], [101, 101, 101], [100, 100, 100]),
               stop_loss=None, take_profit=None)
    add_single("insufficient", operation_advice="买入", start_price=100,
               forward_bars=bars_from([100, 101]), stop_loss=None, take_profit=None,
               config=EvaluationConfig(eval_window_days=5, neutral_band_pct=2.0))
    add_single("invalid_targets", operation_advice="买入", start_price=110,
               forward_bars=bars_from([111], [112], [109]), stop_loss=110, take_profit=120,
               config=EvaluationConfig(eval_window_days=1))
    add_single("gap_down_stop", operation_advice="买入", start_price=100.0,
               forward_bars=[Bar(date(2024, 1, 2), 91.0, 87.0, 89.0, 88.0),
                             Bar(date(2024, 1, 3), 92.0, 88.0, 90.0, 89.0)],
               stop_loss=95.0, take_profit=110.0,
               config=EvaluationConfig(eval_window_days=2))
    add_single("gap_up_target_wins", operation_advice="买入", start_price=100.0,
               forward_bars=[Bar(date(2024, 1, 2), 116.0, 90.0, 92.0, 115.0),
                             Bar(date(2024, 1, 3), 93.0, 91.0, 92.0, 92.0)],
               stop_loss=95.0, take_profit=110.0,
               config=EvaluationConfig(eval_window_days=2))
    add_single("legacy_no_gap_fill", operation_advice="买入", start_price=100.0,
               forward_bars=[Bar(date(2024, 1, 2), 91.0, 87.0, 89.0, 88.0)],
               stop_loss=95.0, take_profit=110.0,
               config=EvaluationConfig(eval_window_days=1, engine_version="v1.1"))
    add_single("error_zero_start", operation_advice="买入", start_price=0,
               forward_bars=bars_from([100]), stop_loss=None, take_profit=None)
    add_single("none_end_close", operation_advice="买入", start_price=100,
               forward_bars=[Bar(date(2024, 1, 2), 101, 99, None)],
               stop_loss=None, take_profit=None,
               config=EvaluationConfig(eval_window_days=1))
    add_single("missing_bounds", operation_advice="买入", start_price=100,
               forward_bars=[Bar(date(2024, 1, 2), None, None, 103)],
               stop_loss=None, take_profit=None,
               config=EvaluationConfig(eval_window_days=1))

    decision_cases = []
    for name, direction, closes in [
        ("up_hit", "up", [101, 102, 103]),
        ("not_down_neutral", "not_down", [99.5, 99, 99]),
        ("not_up_hit", "not_up", [100.5, 101, 101.5]),
        ("not_up_miss", "not_up", [101, 102, 103]),
        ("unknown_direction", "sideways", [101, 102, 103]),
    ]:
        cfg = EvaluationConfig(eval_window_days=3, neutral_band_pct=2.0, engine_version="decision-signal-v1")
        forward = bars_from(closes)
        result = BacktestEngine.evaluate_decision_signal(
            direction_expected=direction, anchor_date=date(2024, 1, 1),
            start_price=100, forward_bars=forward, config=cfg,
        )
        decision_cases.append({
            "name": name,
            "input": {
                "direction_expected": direction, "anchor_date": "2024-01-01",
                "start_price": 100, "bars": [
                    {"date": b.date.isoformat(), "open": None, "high": b.high, "low": b.low, "close": b.close}
                    for b in forward
                ], "config": {
                    "eval_window_days": cfg.eval_window_days,
                    "neutral_band_pct": cfg.neutral_band_pct,
                    "engine_version": cfg.engine_version,
                },
            },
            "expected": result,
        })

    quant_sets = []

    def add_summary(name, rows, *, eval_window_days=10, engine_version="v1.2", scope="overall", code=OVERALL_SENTINEL_CODE):
        summary = BacktestEngine.compute_summary(
            results=rows, scope=scope, code=code,
            eval_window_days=eval_window_days, engine_version=engine_version,
        )
        quant_sets.append({
            "name": name,
            "rows": [
                {
                    "eval_status": r.eval_status,
                    "position_recommendation": r.position_recommendation,
                    "outcome": r.outcome,
                    "direction_correct": r.direction_correct,
                    "stock_return_pct": r.stock_return_pct,
                    "simulated_return_pct": r.simulated_return_pct,
                    "hit_stop_loss": r.hit_stop_loss,
                    "hit_take_profit": r.hit_take_profit,
                    "first_hit": r.first_hit,
                    "first_hit_trading_days": r.first_hit_trading_days,
                    "operation_advice": r.operation_advice,
                    "simulated_exit_reason": r.simulated_exit_reason,
                    "analysis_date": r.analysis_date.isoformat() if r.analysis_date else None,
                    "analysis_history_id": r.analysis_history_id,
                    "code": r.code,
                }
                for r in rows
            ],
            "params": {
                "scope": scope,
                "code": None if code == OVERALL_SENTINEL_CODE else code,
                "eval_window_days": eval_window_days,
                "engine_version": engine_version,
            },
            "expected": summary,
        })

    add_summary("empty", [])
    add_summary("same_day_equal_weight", [
        row(code=c, analysis_date=date(2026, 2, 10), analysis_history_id=i, simulated_return_pct=ret)
        for i, (c, ret) in enumerate((("600519", 10.0), ("AAPL", 20.0), ("00700", 0.0)), 1)
    ] + [row(code="TSLA", analysis_date=date(2026, 2, 10), analysis_history_id=4,
             position_recommendation="cash", outcome="neutral", simulated_return_pct=0.0,
             simulated_exit_reason="cash", operation_advice="观望")])
    add_summary("profit_factor_drawdown_ratios", [
        row(analysis_date=date(2026, 2, 10), analysis_history_id=3, outcome="win",
            simulated_return_pct=15.0, stock_return_pct=15.0,
            simulated_exit_reason="take_profit", operation_advice="买入"),
        row(analysis_date=date(2025, 11, 2), analysis_history_id=1, outcome="win",
            simulated_return_pct=10.0, stock_return_pct=10.0,
            simulated_exit_reason="take_profit", operation_advice="买入"),
        row(analysis_date=date(2025, 12, 5), analysis_history_id=2, outcome="loss",
            direction_correct=False, simulated_return_pct=-5.0, stock_return_pct=-5.0,
            simulated_exit_reason="stop_loss", operation_advice="加仓"),
        row(analysis_date=date(2026, 3, 12), analysis_history_id=4,
            position_recommendation="cash", outcome="neutral", direction_correct=None,
            simulated_return_pct=0.0, stock_return_pct=-1.0,
            simulated_exit_reason="cash", operation_advice="观望"),
    ])
    add_summary("curve_cap_50", [
        row(analysis_date=date(2026, 1, 1) + timedelta(days=i - 1), analysis_history_id=i,
            simulated_return_pct=2.0, stock_return_pct=2.0)
        for i in range(1, 51)
    ], eval_window_days=5, scope="stock", code="AAPL")
    add_summary("micro_drawdown_guards_calmar", [
        row(analysis_date=date(2025, 12, 1), analysis_history_id=1, outcome="win",
            simulated_return_pct=10.0, stock_return_pct=10.0, simulated_exit_reason="take_profit"),
        row(analysis_date=date(2026, 1, 15), analysis_history_id=2, outcome="loss",
            direction_correct=False, simulated_return_pct=-0.006, stock_return_pct=-0.006),
        row(analysis_date=date(2026, 3, 10), analysis_history_id=3, outcome="win",
            simulated_return_pct=5.0, stock_return_pct=5.0, simulated_exit_reason="take_profit"),
    ])
    add_summary("invalid_targets_only", [
        row(analysis_date=date(2026, 3, 2), analysis_history_id=1, simulated_return_pct=None,
            stock_return_pct=10.0, simulated_exit_reason="invalid_targets"),
    ])
    add_summary("same_day_rerun", [
        row(analysis_date=d, analysis_history_id=idx + 1, outcome="loss" if ret < 0 else "win",
            simulated_return_pct=ret, stock_return_pct=ret, simulated_exit_reason=("window_end" if ret < 0 else "take_profit"))
        for idx, (d, ret) in enumerate([
            (date(2026, 3, 10), 25.0), (date(2026, 3, 10), 25.0),
            (date(2026, 3, 11), -20.0), (date(2026, 3, 11), -20.0),
        ])
    ])
    add_summary("calmar_6m", [
        row(analysis_date=date(2025, 1, 1), analysis_history_id=1, simulated_return_pct=20.0,
            outcome="win", simulated_exit_reason="take_profit"),
        row(analysis_date=date(2025, 7, 3), analysis_history_id=2, simulated_return_pct=-10.0,
            outcome="loss", direction_correct=False, simulated_exit_reason="stop_loss"),
    ])
    add_summary("calmar_2y", [
        row(analysis_date=date(2024, 1, 1), analysis_history_id=1, simulated_return_pct=20.0,
            outcome="win", simulated_exit_reason="take_profit"),
        row(analysis_date=date(2026, 1, 1), analysis_history_id=2, simulated_return_pct=-10.0,
            outcome="loss", direction_correct=False, simulated_exit_reason="stop_loss"),
    ])
    add_summary("legacy_v1_sequential", [
        row(analysis_date=date(2026, 1, 5), analysis_history_id=1, simulated_return_pct=10.0),
        row(analysis_date=date(2026, 1, 6), analysis_history_id=2, position_recommendation="cash",
            simulated_return_pct=0.0, simulated_exit_reason="cash", outcome="neutral"),
        row(analysis_date=date(2026, 1, 7), analysis_history_id=3, simulated_return_pct=-4.0,
            outcome="loss", direction_correct=False, simulated_exit_reason="stop_loss"),
    ], engine_version="v1.1")

    out = {
        "upstream_commit": "8f94b807d926e3dad33c87e2d8608a53c8243ac1",
        "engine": "src/core/backtest_engine.py",
        "inference": inference,
        "single_cases": single_cases,
        "decision_cases": decision_cases,
        "summary_cases": quant_sets,
    }
    target = Path(__file__).resolve().parents[2] / "plugins/backtest-core/tests/fixtures/upstream_golden.json"
    target.parent.mkdir(parents=True, exist_ok=True)
    target.write_text(json.dumps(normalize(out), ensure_ascii=False, indent=2, allow_nan=False) + "\n")
    print(f"wrote {target} ({target.stat().st_size} bytes)")
    print(f"inference={len(inference)} single={len(single_cases)} decision={len(decision_cases)} summary={len(quant_sets)}")


if __name__ == "__main__":
    main()
