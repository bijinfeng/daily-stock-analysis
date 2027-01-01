//! SQLite access with a migration ledger, integrity checks, and atomic backups.

use rusqlite::{Connection, OptionalExtension};
use serde::{Deserialize, Serialize};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::Duration;

#[derive(Debug, thiserror::Error)]
pub enum StorageError {
    #[error("sqlite error: {0}")]
    Sqlite(#[from] rusqlite::Error),
    #[error("io error: {0}")]
    Io(#[from] std::io::Error),
    #[error("storage mutex poisoned")]
    Poisoned,
    #[error("database integrity check failed: {0}")]
    Integrity(String),
    #[error("unknown migration {0}")]
    UnknownMigration(u32),
    #[error("migration failed: {message}; restored from pre-migration backup {backup}")]
    MigrationRolledBack { message: String, backup: String },
    #[error("migration failed: {message}; restore from {backup} also failed: {restore_error}")]
    MigrationRestoreFailed {
        message: String,
        backup: String,
        restore_error: String,
    },
}

#[derive(Debug, Clone, Default)]
pub struct MigrationOutcome {
    pub applied: Vec<AppliedMigration>,
    pub backup_path: Option<PathBuf>,
}

pub type Result<T> = std::result::Result<T, StorageError>;

#[derive(Debug, Clone)]
pub struct Migration {
    pub version: u32,
    pub name: &'static str,
    pub sql: &'static str,
}

pub const MIGRATIONS: &[Migration] = &[
    Migration {
        version: 1,
        name: "core_init",
        sql: "CREATE TABLE IF NOT EXISTS dsa_runtime_meta (\n\
              key TEXT PRIMARY KEY,\n\
              value TEXT NOT NULL\n\
              );\n\
              INSERT OR IGNORE INTO dsa_runtime_meta(key, value) VALUES ('schema_version', '1');",
    },
    Migration {
        version: 2,
        name: "jobs_init",
        sql: "CREATE TABLE IF NOT EXISTS dsa_jobs (\n\
              id TEXT PRIMARY KEY,\n\
              kind TEXT NOT NULL,\n\
              state TEXT NOT NULL,\n\
              attempts INTEGER NOT NULL DEFAULT 0,\n\
              payload TEXT NOT NULL DEFAULT '{}',\n\
              created_at INTEGER NOT NULL,\n\
              updated_at INTEGER NOT NULL\n\
              );\n\
              CREATE INDEX IF NOT EXISTS idx_dsa_jobs_state ON dsa_jobs(state);",
    },
    Migration {
        version: 3,
        name: "market_history_init",
        sql: "CREATE TABLE IF NOT EXISTS stock_daily (\n\
              id INTEGER PRIMARY KEY AUTOINCREMENT,\n\
              code TEXT NOT NULL,\n\
              date TEXT NOT NULL,\n\
              open REAL,\n\
              high REAL,\n\
              low REAL,\n\
              close REAL,\n\
              volume REAL,\n\
              amount REAL,\n\
              pct_chg REAL,\n\
              ma5 REAL,\n\
              ma10 REAL,\n\
              ma20 REAL,\n\
              volume_ratio REAL,\n\
              data_source TEXT,\n\
              volume_provenance TEXT,\n\
              ohlc_provenance TEXT,\n\
              canonical_id TEXT\n\
              );\n\
              CREATE UNIQUE INDEX IF NOT EXISTS ux_stock_daily_code_date ON stock_daily(code, date);\n\
              CREATE INDEX IF NOT EXISTS ix_stock_daily_date ON stock_daily(date);\n\
              CREATE INDEX IF NOT EXISTS ix_stock_daily_canonical_id ON stock_daily(canonical_id);",
    },
    Migration {
        version: 4,
        name: "backtest_init",
        sql: "CREATE TABLE IF NOT EXISTS analysis_history (\n\
              id INTEGER PRIMARY KEY AUTOINCREMENT,\n\
              query_id TEXT, code TEXT NOT NULL, name TEXT, report_type TEXT,\n\
              sentiment_score INTEGER, operation_advice TEXT, trend_prediction TEXT,\n\
              analysis_summary TEXT, raw_result TEXT, news_content TEXT, context_snapshot TEXT,\n\
              ideal_buy REAL, secondary_buy REAL, stop_loss REAL, take_profit REAL, created_at TEXT\n\
              );\n\
              CREATE INDEX IF NOT EXISTS ix_analysis_code_time ON analysis_history(code, created_at);\n\
              CREATE TABLE IF NOT EXISTS backtest_results (\n\
              id INTEGER PRIMARY KEY AUTOINCREMENT,\n\
              analysis_history_id INTEGER NOT NULL, code TEXT NOT NULL, analysis_date TEXT,\n\
              eval_window_days INTEGER NOT NULL DEFAULT 10, engine_version TEXT NOT NULL DEFAULT 'v1.2',\n\
              eval_status TEXT NOT NULL DEFAULT 'pending', evaluated_at TEXT,\n\
              operation_advice TEXT, position_recommendation TEXT,\n\
              start_price REAL, end_close REAL, max_high REAL, min_low REAL, stock_return_pct REAL,\n\
              direction_expected TEXT, direction_correct INTEGER, outcome TEXT,\n\
              stop_loss REAL, take_profit REAL, hit_stop_loss INTEGER, hit_take_profit INTEGER,\n\
              first_hit TEXT, first_hit_date TEXT, first_hit_trading_days INTEGER,\n\
              simulated_entry_price REAL, simulated_exit_price REAL, simulated_exit_reason TEXT,\n\
              simulated_return_pct REAL,\n\
              UNIQUE(analysis_history_id, eval_window_days, engine_version)\n\
              );\n\
              CREATE INDEX IF NOT EXISTS ix_backtest_code_date ON backtest_results(code, analysis_date);\n\
              CREATE INDEX IF NOT EXISTS ix_backtest_evaluated_at ON backtest_results(evaluated_at);\n\
              CREATE TABLE IF NOT EXISTS backtest_summaries (\n\
              id INTEGER PRIMARY KEY AUTOINCREMENT,\n\
              scope TEXT NOT NULL, code TEXT, eval_window_days INTEGER NOT NULL DEFAULT 10,\n\
              engine_version TEXT NOT NULL DEFAULT 'v1', computed_at TEXT,\n\
              total_evaluations INTEGER DEFAULT 0, completed_count INTEGER DEFAULT 0,\n\
              insufficient_count INTEGER DEFAULT 0, long_count INTEGER DEFAULT 0, cash_count INTEGER DEFAULT 0,\n\
              win_count INTEGER DEFAULT 0, loss_count INTEGER DEFAULT 0, neutral_count INTEGER DEFAULT 0,\n\
              direction_accuracy_pct REAL, win_rate_pct REAL, neutral_rate_pct REAL,\n\
              avg_stock_return_pct REAL, avg_simulated_return_pct REAL,\n\
              stop_loss_trigger_rate REAL, take_profit_trigger_rate REAL, ambiguous_rate REAL,\n\
              avg_days_to_first_hit REAL, advice_breakdown_json TEXT, diagnostics_json TEXT,\n\
              UNIQUE(scope, code, eval_window_days, engine_version)\n\
              );",
    },
    Migration {
        version: 5,
        name: "alerts_init",
        sql: "CREATE TABLE IF NOT EXISTS alert_rules (\n\
              id INTEGER PRIMARY KEY AUTOINCREMENT,\n\
              name TEXT NOT NULL, target_scope TEXT NOT NULL DEFAULT 'single_symbol',\n\
              target TEXT NOT NULL, alert_type TEXT NOT NULL, parameters TEXT NOT NULL DEFAULT '{}',\n\
              severity TEXT NOT NULL DEFAULT 'warning', enabled INTEGER NOT NULL DEFAULT 1,\n\
              source TEXT NOT NULL DEFAULT 'api', cooldown_policy TEXT, notification_policy TEXT,\n\
              created_at TEXT, updated_at TEXT\n\
              );\n\
              CREATE INDEX IF NOT EXISTS ix_alert_rule_type_target ON alert_rules(alert_type, target);\n\
              CREATE INDEX IF NOT EXISTS ix_alert_rule_enabled ON alert_rules(enabled);\n\
              CREATE TABLE IF NOT EXISTS alert_triggers (\n\
              id INTEGER PRIMARY KEY AUTOINCREMENT, rule_id INTEGER, target TEXT NOT NULL,\n\
              observed_value REAL, threshold REAL, reason TEXT, data_source TEXT,\n\
              data_timestamp TEXT, triggered_at TEXT, status TEXT NOT NULL DEFAULT 'triggered',\n\
              diagnostics TEXT\n\
              );\n\
              CREATE INDEX IF NOT EXISTS ix_alert_trigger_rule_time ON alert_triggers(rule_id, triggered_at);\n\
              CREATE TABLE IF NOT EXISTS alert_notifications (\n\
              id INTEGER PRIMARY KEY AUTOINCREMENT, trigger_id INTEGER, channel TEXT NOT NULL,\n\
              attempt INTEGER NOT NULL DEFAULT 1, success INTEGER NOT NULL DEFAULT 0,\n\
              error_code TEXT, retryable INTEGER NOT NULL DEFAULT 0, latency_ms INTEGER,\n\
              diagnostics TEXT, created_at TEXT\n\
              );\n\
              CREATE INDEX IF NOT EXISTS ix_alert_notification_trigger_channel ON alert_notifications(trigger_id, channel);\n\
              CREATE TABLE IF NOT EXISTS alert_cooldowns (\n\
              id INTEGER PRIMARY KEY AUTOINCREMENT, rule_id INTEGER, rule_key TEXT, target TEXT NOT NULL,\n\
              severity TEXT NOT NULL DEFAULT 'warning', last_triggered_at TEXT, cooldown_until TEXT,\n\
              reason TEXT, state TEXT NOT NULL DEFAULT 'active', updated_at TEXT,\n\
              UNIQUE(rule_id, target, severity)\n\
              );",
    },
    Migration {
        version: 6,
        name: "portfolio_init",
        sql: "CREATE TABLE IF NOT EXISTS portfolio_accounts (\n\
              id INTEGER PRIMARY KEY AUTOINCREMENT,\n\
              owner_id TEXT,\n\
              name TEXT NOT NULL,\n\
              broker TEXT,\n\
              market TEXT NOT NULL DEFAULT 'cn',\n\
              base_currency TEXT NOT NULL DEFAULT 'CNY',\n\
              is_active INTEGER NOT NULL DEFAULT 1,\n\
              created_at TEXT,\n\
              updated_at TEXT\n\
              );\n\
              CREATE INDEX IF NOT EXISTS ix_portfolio_account_owner_active ON portfolio_accounts(owner_id, is_active);\n\
              CREATE TABLE IF NOT EXISTS portfolio_trades (\n\
              id INTEGER PRIMARY KEY AUTOINCREMENT,\n\
              account_id INTEGER NOT NULL REFERENCES portfolio_accounts(id) ON DELETE CASCADE,\n\
              trade_uid TEXT,\n\
              symbol TEXT NOT NULL,\n\
              market TEXT NOT NULL DEFAULT 'cn',\n\
              currency TEXT NOT NULL DEFAULT 'CNY',\n\
              trade_date TEXT NOT NULL,\n\
              side TEXT NOT NULL,\n\
              quantity REAL NOT NULL,\n\
              price REAL NOT NULL,\n\
              fee REAL NOT NULL DEFAULT 0,\n\
              tax REAL NOT NULL DEFAULT 0,\n\
              note TEXT,\n\
              dedup_hash TEXT,\n\
              created_at TEXT,\n\
              UNIQUE(account_id, trade_uid),\n\
              UNIQUE(account_id, dedup_hash)\n\
              );\n\
              CREATE INDEX IF NOT EXISTS ix_portfolio_trade_account_date ON portfolio_trades(account_id, trade_date);\n\
              CREATE TABLE IF NOT EXISTS portfolio_cash_ledger (\n\
              id INTEGER PRIMARY KEY AUTOINCREMENT,\n\
              account_id INTEGER NOT NULL REFERENCES portfolio_accounts(id) ON DELETE CASCADE,\n\
              event_date TEXT NOT NULL,\n\
              direction TEXT NOT NULL,\n\
              amount REAL NOT NULL,\n\
              currency TEXT NOT NULL DEFAULT 'CNY',\n\
              note TEXT,\n\
              source_uid TEXT,\n\
              created_at TEXT\n\
              );\n\
              CREATE INDEX IF NOT EXISTS ix_portfolio_cash_account_date ON portfolio_cash_ledger(account_id, event_date);\n\
              CREATE UNIQUE INDEX IF NOT EXISTS ix_portfolio_cash_source_uid ON portfolio_cash_ledger(account_id, source_uid) WHERE source_uid IS NOT NULL;\n\
              CREATE TABLE IF NOT EXISTS portfolio_corporate_actions (\n\
              id INTEGER PRIMARY KEY AUTOINCREMENT,\n\
              account_id INTEGER NOT NULL REFERENCES portfolio_accounts(id) ON DELETE CASCADE,\n\
              symbol TEXT NOT NULL,\n\
              market TEXT NOT NULL DEFAULT 'cn',\n\
              currency TEXT NOT NULL DEFAULT 'CNY',\n\
              effective_date TEXT NOT NULL,\n\
              action_type TEXT NOT NULL,\n\
              cash_dividend_per_share REAL,\n\
              split_ratio REAL,\n\
              note TEXT,\n\
              created_at TEXT\n\
              );\n\
              CREATE INDEX IF NOT EXISTS ix_portfolio_ca_account_date ON portfolio_corporate_actions(account_id, effective_date);\n\
              CREATE TABLE IF NOT EXISTS portfolio_positions (\n\
              id INTEGER PRIMARY KEY AUTOINCREMENT,\n\
              account_id INTEGER NOT NULL,\n\
              cost_method TEXT NOT NULL DEFAULT 'fifo',\n\
              symbol TEXT NOT NULL,\n\
              market TEXT NOT NULL,\n\
              currency TEXT NOT NULL,\n\
              quantity REAL NOT NULL DEFAULT 0,\n\
              avg_cost REAL NOT NULL DEFAULT 0,\n\
              total_cost REAL NOT NULL DEFAULT 0,\n\
              last_price REAL NOT NULL DEFAULT 0,\n\
              market_value_base REAL NOT NULL DEFAULT 0,\n\
              unrealized_pnl_base REAL NOT NULL DEFAULT 0,\n\
              valuation_currency TEXT NOT NULL DEFAULT 'CNY',\n\
              updated_at TEXT\n\
              );\n\
              CREATE UNIQUE INDEX IF NOT EXISTS uix_portfolio_position_account_symbol_market_currency ON portfolio_positions(account_id, symbol, market, currency, cost_method);\n\
              CREATE TABLE IF NOT EXISTS portfolio_position_lots (\n\
              id INTEGER PRIMARY KEY AUTOINCREMENT,\n\
              account_id INTEGER NOT NULL,\n\
              cost_method TEXT NOT NULL DEFAULT 'fifo',\n\
              symbol TEXT NOT NULL,\n\
              market TEXT NOT NULL,\n\
              currency TEXT NOT NULL,\n\
              open_date TEXT NOT NULL,\n\
              remaining_quantity REAL NOT NULL DEFAULT 0,\n\
              unit_cost REAL NOT NULL DEFAULT 0,\n\
              source_trade_id INTEGER,\n\
              updated_at TEXT\n\
              );\n\
              CREATE INDEX IF NOT EXISTS ix_portfolio_lot_account_symbol ON portfolio_position_lots(account_id, symbol);\n\
              CREATE TABLE IF NOT EXISTS portfolio_daily_snapshots (\n\
              id INTEGER PRIMARY KEY AUTOINCREMENT,\n\
              account_id INTEGER NOT NULL,\n\
              snapshot_date TEXT NOT NULL,\n\
              cost_method TEXT NOT NULL DEFAULT 'fifo',\n\
              base_currency TEXT NOT NULL DEFAULT 'CNY',\n\
              total_cash REAL NOT NULL DEFAULT 0,\n\
              total_market_value REAL NOT NULL DEFAULT 0,\n\
              total_equity REAL NOT NULL DEFAULT 0,\n\
              unrealized_pnl REAL NOT NULL DEFAULT 0,\n\
              realized_pnl REAL NOT NULL DEFAULT 0,\n\
              fee_total REAL NOT NULL DEFAULT 0,\n\
              tax_total REAL NOT NULL DEFAULT 0,\n\
              fx_stale INTEGER NOT NULL DEFAULT 0,\n\
              payload TEXT,\n\
              created_at TEXT,\n\
              updated_at TEXT\n\
              );\n\
              CREATE UNIQUE INDEX IF NOT EXISTS uix_portfolio_snapshot_account_date_method ON portfolio_daily_snapshots(account_id, snapshot_date, cost_method);\n\
              CREATE TABLE IF NOT EXISTS portfolio_fx_rates (\n\
              id INTEGER PRIMARY KEY AUTOINCREMENT,\n\
              from_currency TEXT NOT NULL,\n\
              to_currency TEXT NOT NULL,\n\
              rate_date TEXT NOT NULL,\n\
              rate REAL NOT NULL,\n\
              source TEXT NOT NULL DEFAULT 'manual',\n\
              is_stale INTEGER NOT NULL DEFAULT 0,\n\
              updated_at TEXT\n\
              );\n\
              CREATE UNIQUE INDEX IF NOT EXISTS uix_portfolio_fx_pair_date ON portfolio_fx_rates(from_currency, to_currency, rate_date);",
    },
    Migration {
        version: 7,
        name: "decision_signals_init",
        sql: "CREATE TABLE IF NOT EXISTS decision_signals (\n\
              id INTEGER PRIMARY KEY AUTOINCREMENT,\n\
              stock_code TEXT NOT NULL, stock_name TEXT, market TEXT NOT NULL,\n\
              source_type TEXT NOT NULL, source_agent TEXT, source_report_id INTEGER,\n\
              trace_id TEXT, decision_profile TEXT, market_phase TEXT,\n\
              trigger_source TEXT NOT NULL, action TEXT NOT NULL, action_label TEXT,\n\
              confidence REAL, score INTEGER, horizon TEXT,\n\
              entry_low REAL, entry_high REAL, stop_loss REAL, target_price REAL,\n\
              invalidation TEXT, watch_conditions TEXT, reason TEXT,\n\
              risk_summary TEXT, catalyst_summary TEXT, evidence_json TEXT,\n\
              data_quality_summary_json TEXT, plan_quality TEXT NOT NULL DEFAULT 'unknown',\n\
              status TEXT NOT NULL DEFAULT 'active', expires_at TEXT,\n\
              created_at TEXT, updated_at TEXT, metadata_json TEXT\n\
              );\n\
              CREATE INDEX IF NOT EXISTS ix_decision_signal_stock_status_time ON decision_signals(stock_code,status,created_at);\n\
              CREATE INDEX IF NOT EXISTS ix_decision_signal_market_status_time ON decision_signals(market,status,created_at);\n\
              CREATE TABLE IF NOT EXISTS decision_signal_outcomes (\n\
              id INTEGER PRIMARY KEY AUTOINCREMENT,\n\
              signal_id INTEGER NOT NULL, horizon TEXT NOT NULL, engine_version TEXT NOT NULL,\n\
              eval_status TEXT NOT NULL DEFAULT 'unable', outcome TEXT, direction_expected TEXT,\n\
              direction_correct INTEGER, unable_reason TEXT, anchor_date TEXT, eval_window_days INTEGER,\n\
              start_price REAL, end_close REAL, max_high REAL, min_low REAL, stock_return_pct REAL,\n\
              action TEXT, market TEXT, market_phase TEXT, source_type TEXT, source_agent TEXT,\n\
              plan_quality TEXT, data_quality_level TEXT, holding_state TEXT NOT NULL DEFAULT 'unknown',\n\
              created_at TEXT, updated_at TEXT,\n\
              UNIQUE(signal_id,horizon,engine_version)\n\
              );\n\
              CREATE INDEX IF NOT EXISTS ix_decision_signal_outcome_stats_action ON decision_signal_outcomes(engine_version,action,horizon);\n\
              CREATE INDEX IF NOT EXISTS ix_decision_signal_outcome_stats_market ON decision_signal_outcomes(engine_version,market,horizon);\n\
              CREATE TABLE IF NOT EXISTS decision_signal_feedback (\n\
              id INTEGER PRIMARY KEY AUTOINCREMENT,\n\
              signal_id INTEGER NOT NULL UNIQUE, feedback_value TEXT NOT NULL, reason_code TEXT,\n\
              note TEXT, source TEXT NOT NULL DEFAULT 'api', created_at TEXT, updated_at TEXT\n\
              );",
    },
    Migration {
        version: 8,
        name: "screening_intelligence_init",
        sql: "CREATE TABLE IF NOT EXISTS screening_runs (\n\
              id INTEGER PRIMARY KEY AUTOINCREMENT, run_id TEXT NOT NULL UNIQUE,\n\
              strategy TEXT NOT NULL, market TEXT NOT NULL, snapshot_source TEXT,\n\
              snapshot_count INTEGER, after_filter_count INTEGER, candidate_count INTEGER NOT NULL DEFAULT 0,\n\
              llm_ranked INTEGER, daily_enriched INTEGER, source_errors_json TEXT,\n\
              warnings_json TEXT, result_json TEXT NOT NULL, created_at TEXT NOT NULL\n\
              );\n\
              CREATE INDEX IF NOT EXISTS ix_screening_run_strategy_created ON screening_runs(strategy,created_at);\n\
              CREATE INDEX IF NOT EXISTS ix_screening_run_market_created ON screening_runs(market,created_at);\n\
              CREATE TABLE IF NOT EXISTS intelligence_sources (\n\
              id INTEGER PRIMARY KEY AUTOINCREMENT, name TEXT NOT NULL UNIQUE, source_type TEXT NOT NULL DEFAULT 'rss',\n\
              url TEXT NOT NULL, enabled INTEGER NOT NULL DEFAULT 1, scope_type TEXT NOT NULL DEFAULT 'market',\n\
              scope_value TEXT, market TEXT NOT NULL DEFAULT 'cn', description TEXT,\n\
              last_status TEXT, last_error TEXT, last_fetched_at TEXT, created_at TEXT, updated_at TEXT\n\
              );\n\
              CREATE INDEX IF NOT EXISTS ix_intel_source_scope ON intelligence_sources(scope_type,scope_value,market);\n\
              CREATE TABLE IF NOT EXISTS intelligence_items (\n\
              id INTEGER PRIMARY KEY AUTOINCREMENT, source_id INTEGER REFERENCES intelligence_sources(id) ON DELETE SET NULL,\n\
              source_name TEXT, source_type TEXT NOT NULL DEFAULT 'rss', title TEXT NOT NULL,\n\
              summary TEXT, url TEXT NOT NULL, source TEXT, published_at TEXT, fetched_at TEXT,\n\
              scope_type TEXT NOT NULL DEFAULT 'market', scope_value TEXT NOT NULL DEFAULT '__dsa_null_scope_value__',\n\
              market TEXT NOT NULL DEFAULT 'cn', raw_payload TEXT,\n\
              UNIQUE(source_id,url,scope_type,scope_value,market)\n\
              );\n\
              CREATE INDEX IF NOT EXISTS ix_intel_item_scope_time ON intelligence_items(scope_type,scope_value,market,published_at);\n\
              CREATE TABLE IF NOT EXISTS market_sentiment_snapshots (\n\
              market TEXT NOT NULL, trade_date TEXT NOT NULL, payload TEXT NOT NULL, created_at TEXT,\n\
              PRIMARY KEY(market,trade_date)\n\
              );\n\
              CREATE TABLE IF NOT EXISTS market_sentiment_narratives (\n\
              market TEXT NOT NULL, trade_date TEXT NOT NULL, payload TEXT NOT NULL, created_at TEXT,\n\
              PRIMARY KEY(market,trade_date)\n\
              );",
    },
    Migration {
        version: 9,
        name: "llm_usage_init",
        sql: "CREATE TABLE IF NOT EXISTS llm_usage (\n\
              id INTEGER PRIMARY KEY AUTOINCREMENT,\n\
              call_type TEXT NOT NULL,\n\
              model TEXT NOT NULL,\n\
              stock_code TEXT,\n\
              provider TEXT,\n\
              prompt_tokens INTEGER NOT NULL DEFAULT 0,\n\
              completion_tokens INTEGER NOT NULL DEFAULT 0,\n\
              total_tokens INTEGER NOT NULL DEFAULT 0,\n\
              session_id TEXT,\n\
              latency_ms INTEGER NOT NULL DEFAULT 0,\n\
              status TEXT NOT NULL DEFAULT 'ok',\n\
              error_code TEXT,\n\
              called_at TEXT NOT NULL\n\
              );\n\
              CREATE INDEX IF NOT EXISTS ix_llm_usage_called_at ON llm_usage(called_at);\n\
              CREATE INDEX IF NOT EXISTS ix_llm_usage_call_type ON llm_usage(call_type);\n\
              CREATE INDEX IF NOT EXISTS ix_llm_usage_model ON llm_usage(model);\n\
              CREATE INDEX IF NOT EXISTS ix_llm_usage_stock_code ON llm_usage(stock_code);\n\
              CREATE TABLE IF NOT EXISTS conversation_sessions (\n\
              id TEXT PRIMARY KEY,\n\
              title TEXT,\n\
              kind TEXT NOT NULL DEFAULT 'agent',\n\
              created_at TEXT NOT NULL,\n\
              updated_at TEXT NOT NULL\n\
              );\n\
              CREATE TABLE IF NOT EXISTS conversation_messages (\n\
              id INTEGER PRIMARY KEY AUTOINCREMENT,\n\
              session_id TEXT NOT NULL REFERENCES conversation_sessions(id) ON DELETE CASCADE,\n\
              role TEXT NOT NULL,\n\
              content TEXT NOT NULL,\n\
              metadata_json TEXT,\n\
              created_at TEXT NOT NULL\n\
              );\n\
              CREATE INDEX IF NOT EXISTS ix_conversation_messages_session ON conversation_messages(session_id, id);\n\
              CREATE TABLE IF NOT EXISTS agent_runs (\n\
              run_id TEXT PRIMARY KEY,\n\
              session_id TEXT NOT NULL,\n\
              status TEXT NOT NULL DEFAULT 'running',\n\
              thread_id TEXT,\n\
              started_at TEXT NOT NULL,\n\
              finished_at TEXT,\n\
              error TEXT\n\
              );\n\
              CREATE INDEX IF NOT EXISTS ix_agent_runs_session ON agent_runs(session_id);",
    },
    Migration {
        version: 10,
        name: "remaining_upstream_tables_init",
        sql: "CREATE TABLE IF NOT EXISTS database_instance_meta (\n\
              meta_key TEXT PRIMARY KEY,\n\
              instance_id TEXT NOT NULL,\n\
              bound_target_hash TEXT NOT NULL,\n\
              ledger_digest TEXT,\n\
              previous_scopes_json TEXT,\n\
              updated_at TEXT NOT NULL\n\
              );\n\
              CREATE TABLE IF NOT EXISTS stock_daily_close_gap (\n\
              code TEXT NOT NULL,\n\
              date TEXT NOT NULL,\n\
              PRIMARY KEY(code, date)\n\
              );\n\
              CREATE TABLE IF NOT EXISTS news_intel (\n\
              id INTEGER PRIMARY KEY AUTOINCREMENT,\n\
              query_id TEXT,\n\
              code TEXT NOT NULL,\n\
              name TEXT,\n\
              dimension TEXT,\n\
              query TEXT,\n\
              provider TEXT,\n\
              title TEXT NOT NULL,\n\
              snippet TEXT,\n\
              url TEXT NOT NULL UNIQUE,\n\
              source TEXT,\n\
              published_date TEXT,\n\
              fetched_at TEXT,\n\
              query_source TEXT,\n\
              requester_platform TEXT,\n\
              requester_user_id TEXT,\n\
              requester_user_name TEXT,\n\
              requester_chat_id TEXT,\n\
              requester_message_id TEXT,\n\
              requester_query TEXT\n\
              );\n\
              CREATE INDEX IF NOT EXISTS ix_news_code_pub ON news_intel(code, published_date);\n\
              CREATE INDEX IF NOT EXISTS ix_news_query_id ON news_intel(query_id);\n\
              CREATE INDEX IF NOT EXISTS ix_news_dimension ON news_intel(dimension);\n\
              CREATE INDEX IF NOT EXISTS ix_news_provider ON news_intel(provider);\n\
              CREATE INDEX IF NOT EXISTS ix_news_published_date ON news_intel(published_date);\n\
              CREATE INDEX IF NOT EXISTS ix_news_fetched_at ON news_intel(fetched_at);\n\
              CREATE INDEX IF NOT EXISTS ix_news_query_source ON news_intel(query_source);\n\
              CREATE TABLE IF NOT EXISTS fundamental_snapshot (\n\
              id INTEGER PRIMARY KEY AUTOINCREMENT,\n\
              query_id TEXT NOT NULL,\n\
              code TEXT NOT NULL,\n\
              payload TEXT NOT NULL,\n\
              source_chain TEXT,\n\
              coverage TEXT,\n\
              created_at TEXT\n\
              );\n\
              CREATE INDEX IF NOT EXISTS ix_fundamental_snapshot_query_code ON fundamental_snapshot(query_id, code);\n\
              CREATE INDEX IF NOT EXISTS ix_fundamental_snapshot_created ON fundamental_snapshot(created_at);\n\
              CREATE TABLE IF NOT EXISTS conversation_session_states (\n\
              session_id TEXT PRIMARY KEY,\n\
              selected_skill_ids_json TEXT NOT NULL,\n\
              created_at TEXT NOT NULL,\n\
              updated_at TEXT NOT NULL,\n\
              active_stock_code TEXT,\n\
              active_stock_canonical_id TEXT,\n\
              active_stock_asset_type TEXT,\n\
              active_stock_name TEXT,\n\
              active_stock_source_message_id INTEGER,\n\
              active_stock_updated_at TEXT,\n\
              state_version INTEGER NOT NULL DEFAULT 0,\n\
              session_generation TEXT,\n\
              last_accepted_user_message_id INTEGER\n\
              );\n\
              CREATE TABLE IF NOT EXISTS conversation_summaries (\n\
              id INTEGER PRIMARY KEY AUTOINCREMENT,\n\
              session_id TEXT NOT NULL UNIQUE,\n\
              summary TEXT NOT NULL,\n\
              covered_message_id INTEGER NOT NULL DEFAULT 0,\n\
              source_message_count INTEGER NOT NULL DEFAULT 0,\n\
              estimated_tokens INTEGER NOT NULL DEFAULT 0,\n\
              created_at TEXT,\n\
              updated_at TEXT\n\
              );\n\
              CREATE INDEX IF NOT EXISTS ix_conversation_summaries_session ON conversation_summaries(session_id);\n\
              CREATE INDEX IF NOT EXISTS ix_conversation_summaries_created ON conversation_summaries(created_at);\n\
              CREATE INDEX IF NOT EXISTS ix_conversation_summaries_updated ON conversation_summaries(updated_at);\n\
              CREATE TABLE IF NOT EXISTS agent_provider_turns (\n\
              id INTEGER PRIMARY KEY AUTOINCREMENT,\n\
              session_id TEXT NOT NULL,\n\
              run_id TEXT NOT NULL,\n\
              provider TEXT NOT NULL,\n\
              model TEXT NOT NULL,\n\
              anchor_user_message_id INTEGER NOT NULL,\n\
              anchor_assistant_message_id INTEGER NOT NULL,\n\
              messages_json TEXT NOT NULL,\n\
              contains_reasoning INTEGER NOT NULL DEFAULT 0,\n\
              contains_tool_calls INTEGER NOT NULL DEFAULT 0,\n\
              contains_thinking_blocks INTEGER NOT NULL DEFAULT 0,\n\
              must_roundtrip INTEGER NOT NULL DEFAULT 0,\n\
              estimated_tokens INTEGER NOT NULL DEFAULT 0,\n\
              created_at TEXT\n\
              );\n\
              CREATE INDEX IF NOT EXISTS ix_agent_provider_turns_session ON agent_provider_turns(session_id);\n\
              CREATE INDEX IF NOT EXISTS ix_agent_provider_turns_run ON agent_provider_turns(run_id);\n\
              CREATE INDEX IF NOT EXISTS ix_agent_provider_turns_provider ON agent_provider_turns(provider);\n\
              CREATE INDEX IF NOT EXISTS ix_agent_provider_turns_model ON agent_provider_turns(model);\n\
              CREATE INDEX IF NOT EXISTS ix_agent_provider_turns_anchor_user ON agent_provider_turns(anchor_user_message_id);\n\
              CREATE INDEX IF NOT EXISTS ix_agent_provider_turns_anchor_assistant ON agent_provider_turns(anchor_assistant_message_id);\n\
              CREATE INDEX IF NOT EXISTS ix_agent_provider_turns_must_roundtrip ON agent_provider_turns(must_roundtrip);\n\
              CREATE INDEX IF NOT EXISTS ix_agent_provider_turns_created ON agent_provider_turns(created_at);\n\
              CREATE INDEX IF NOT EXISTS ix_agent_provider_turn_bucket ON agent_provider_turns(session_id, provider, model, must_roundtrip);\n\
              CREATE TABLE IF NOT EXISTS skill_opinion_samples (\n\
              id INTEGER PRIMARY KEY AUTOINCREMENT,\n\
              analysis_history_id INTEGER NOT NULL REFERENCES analysis_history(id),\n\
              stock_code TEXT NOT NULL,\n\
              skill_id TEXT NOT NULL,\n\
              skill_version TEXT,\n\
              signal TEXT NOT NULL,\n\
              confidence REAL NOT NULL,\n\
              horizon TEXT,\n\
              data_quality_level TEXT,\n\
              opinion_created_at TEXT,\n\
              sample_schema_version TEXT NOT NULL,\n\
              created_at TEXT,\n\
              UNIQUE(analysis_history_id, skill_id, sample_schema_version)\n\
              );\n\
              CREATE INDEX IF NOT EXISTS ix_skill_opinion_sample_history ON skill_opinion_samples(analysis_history_id);\n\
              CREATE INDEX IF NOT EXISTS ix_skill_opinion_sample_stock ON skill_opinion_samples(stock_code);\n\
              CREATE INDEX IF NOT EXISTS ix_skill_opinion_sample_skill ON skill_opinion_samples(skill_id);\n\
              CREATE INDEX IF NOT EXISTS ix_skill_opinion_sample_skill_version ON skill_opinion_samples(skill_version);\n\
              CREATE INDEX IF NOT EXISTS ix_skill_opinion_sample_signal ON skill_opinion_samples(signal);\n\
              CREATE INDEX IF NOT EXISTS ix_skill_opinion_sample_horizon ON skill_opinion_samples(horizon);\n\
              CREATE INDEX IF NOT EXISTS ix_skill_opinion_sample_quality ON skill_opinion_samples(data_quality_level);\n\
              CREATE INDEX IF NOT EXISTS ix_skill_opinion_sample_opinion_created ON skill_opinion_samples(opinion_created_at);\n\
              CREATE INDEX IF NOT EXISTS ix_skill_opinion_sample_schema_version ON skill_opinion_samples(sample_schema_version);\n\
              CREATE INDEX IF NOT EXISTS ix_skill_opinion_sample_created ON skill_opinion_samples(created_at);\n\
              CREATE INDEX IF NOT EXISTS ix_skill_opinion_sample_skill_horizon_created ON skill_opinion_samples(skill_id, horizon, created_at);\n\
              CREATE INDEX IF NOT EXISTS ix_skill_opinion_sample_stock_created ON skill_opinion_samples(stock_code, created_at);\n\
              CREATE TABLE IF NOT EXISTS skill_opinion_outcomes (\n\
              id INTEGER PRIMARY KEY AUTOINCREMENT,\n\
              skill_opinion_sample_id INTEGER NOT NULL REFERENCES skill_opinion_samples(id) ON DELETE CASCADE,\n\
              horizon TEXT NOT NULL,\n\
              engine_version TEXT NOT NULL,\n\
              eval_status TEXT NOT NULL DEFAULT 'pending',\n\
              outcome TEXT,\n\
              direction_correct INTEGER,\n\
              unable_reason TEXT,\n\
              analysis_date TEXT,\n\
              start_trade_date TEXT,\n\
              end_trade_date TEXT,\n\
              start_price REAL,\n\
              end_close REAL,\n\
              stock_return_pct REAL,\n\
              directional_return_pct REAL,\n\
              created_at TEXT,\n\
              updated_at TEXT,\n\
              UNIQUE(skill_opinion_sample_id, horizon, engine_version),\n\
              CHECK (horizon IN ('1d', '3d', '5d', '10d')),\n\
              CHECK (eval_status IN ('pending', 'evaluated', 'observational', 'unable')),\n\
              CHECK (outcome IS NULL OR outcome IN ('hit', 'miss', 'observational')),\n\
              CHECK ((eval_status IN ('pending', 'unable') AND outcome IS NULL AND direction_correct IS NULL AND directional_return_pct IS NULL) OR (eval_status = 'observational' AND outcome = 'observational' AND direction_correct IS NULL AND directional_return_pct IS NULL) OR (eval_status = 'evaluated' AND outcome IN ('hit', 'miss') AND direction_correct IS NOT NULL AND directional_return_pct IS NOT NULL))\n\
              );\n\
              CREATE INDEX IF NOT EXISTS ix_skill_opinion_outcome_sample ON skill_opinion_outcomes(skill_opinion_sample_id);\n\
              CREATE INDEX IF NOT EXISTS ix_skill_opinion_outcome_horizon ON skill_opinion_outcomes(horizon);\n\
              CREATE INDEX IF NOT EXISTS ix_skill_opinion_outcome_engine ON skill_opinion_outcomes(engine_version);\n\
              CREATE INDEX IF NOT EXISTS ix_skill_opinion_outcome_status ON skill_opinion_outcomes(eval_status);\n\
              CREATE INDEX IF NOT EXISTS ix_skill_opinion_outcome_value ON skill_opinion_outcomes(outcome);\n\
              CREATE INDEX IF NOT EXISTS ix_skill_opinion_outcome_unable_reason ON skill_opinion_outcomes(unable_reason);\n\
              CREATE INDEX IF NOT EXISTS ix_skill_opinion_outcome_analysis_date ON skill_opinion_outcomes(analysis_date);\n\
              CREATE INDEX IF NOT EXISTS ix_skill_opinion_outcome_start_date ON skill_opinion_outcomes(start_trade_date);\n\
              CREATE INDEX IF NOT EXISTS ix_skill_opinion_outcome_end_date ON skill_opinion_outcomes(end_trade_date);\n\
              CREATE INDEX IF NOT EXISTS ix_skill_opinion_outcome_created ON skill_opinion_outcomes(created_at);\n\
              CREATE INDEX IF NOT EXISTS ix_skill_opinion_outcome_updated ON skill_opinion_outcomes(updated_at);\n\
              CREATE INDEX IF NOT EXISTS ix_skill_opinion_outcome_candidate ON skill_opinion_outcomes(engine_version, eval_status, updated_at);\n\
              CREATE INDEX IF NOT EXISTS ix_skill_opinion_outcome_horizon_status ON skill_opinion_outcomes(engine_version, horizon, eval_status);",
    },
    Migration {
        version: 11,
        name: "screening_saved_views_init",
        sql: "CREATE TABLE IF NOT EXISTS screening_saved_views (\n\
              id INTEGER PRIMARY KEY AUTOINCREMENT,\n\
              name TEXT NOT NULL,\n\
              strategy TEXT,\n\
              market TEXT,\n\
              params_json TEXT NOT NULL,\n\
              created_at TEXT,\n\
              updated_at TEXT\n\
              );\n\
              CREATE INDEX IF NOT EXISTS ix_screening_saved_views_created ON screening_saved_views(created_at);",
    },
    Migration {
        version: 12,
        name: "agent_custom_strategies_and_run_content",
        sql: "CREATE TABLE IF NOT EXISTS agent_custom_strategies (\n\
              name TEXT PRIMARY KEY,\n\
              yaml TEXT NOT NULL,\n\
              created_at TEXT NOT NULL\n\
              );\n\
              ALTER TABLE agent_runs ADD COLUMN content TEXT;",
    },
    Migration {
        version: 13,
        name: "llm_usage_called_at_utc",
        // Older builds stored Beijing local time as naive "YYYY-MM-DD HH:MM:SS".
        // Convert those rows to UTC RFC3339 so the frontend parses them correctly.
        sql: "UPDATE llm_usage\n\
              SET called_at = strftime('%Y-%m-%dT%H:%M:%SZ', called_at, '-8 hours')\n\
              WHERE length(called_at) = 19 AND substr(called_at, 11, 1) = ' ';",
    },
    Migration {
        version: 14,
        name: "market_history_fetched_at",
        // NULL is intentional: legacy rows have no known acquisition time.
        sql: "ALTER TABLE stock_daily ADD COLUMN fetched_at INTEGER;",
    },
];

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct AppliedMigration {
    pub version: u32,
    pub name: String,
}

#[derive(Clone)]
pub struct Database {
    path: PathBuf,
    connection: Arc<Mutex<Connection>>,
    owner_local: Arc<
        Mutex<std::collections::HashMap<std::any::TypeId, Arc<dyn std::any::Any + Send + Sync>>>,
    >,
}

impl std::fmt::Debug for Database {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Database")
            .field("path", &self.path)
            .finish_non_exhaustive()
    }
}

impl Database {
    pub fn open(path: impl AsRef<Path>) -> Result<Self> {
        let path = path.as_ref().to_path_buf();
        let connection = Connection::open(&path)?;
        connection.busy_timeout(Duration::from_secs(5))?;
        connection.pragma_update(None, "journal_mode", "WAL")?;
        connection.pragma_update(None, "foreign_keys", "ON")?;
        Ok(Self {
            path,
            connection: Arc::new(Mutex::new(connection)),
            owner_local: Arc::default(),
        })
    }

    pub fn in_memory() -> Result<Self> {
        let connection = Connection::open_in_memory()?;
        connection.busy_timeout(Duration::from_secs(5))?;
        Ok(Self {
            path: PathBuf::from(":memory:"),
            connection: Arc::new(Mutex::new(connection)),
            owner_local: Arc::default(),
        })
    }

    /// Initialize one typed, process-local control value per connection owner.
    /// Clones share it; separately opened databases do not. Failed initialization
    /// is not cached. The initializer is synchronous and must not re-enter this
    /// facility. Values must not retain this Database (directly or indirectly),
    /// since that would create a reference cycle.
    pub fn owner_local<T, E>(
        &self,
        initialize: impl FnOnce() -> std::result::Result<T, E>,
    ) -> std::result::Result<Arc<T>, E>
    where
        T: Send + Sync + 'static,
    {
        let mut values = self
            .owner_local
            .lock()
            .unwrap_or_else(|error| error.into_inner());
        let key = std::any::TypeId::of::<T>();
        if let Some(value) = values.get(&key) {
            return Ok(value
                .clone()
                .downcast::<T>()
                .expect("owner-local type matches key"));
        }
        let value = Arc::new(initialize()?);
        values.insert(key, value.clone());
        Ok(value)
    }

    pub fn path(&self) -> &Path {
        &self.path
    }

    pub fn connection(&self) -> Result<std::sync::MutexGuard<'_, Connection>> {
        self.connection.lock().map_err(|_| StorageError::Poisoned)
    }

    pub fn migrate(&self) -> Result<Vec<AppliedMigration>> {
        let mut conn = self.connection()?;
        conn.execute_batch(
            "CREATE TABLE IF NOT EXISTS schema_migrations (\n\
             version INTEGER PRIMARY KEY,\n\
             name TEXT NOT NULL,\n\
             applied_at INTEGER NOT NULL DEFAULT (strftime('%s','now'))\n\
             );",
        )?;
        let mut applied = Vec::new();
        for migration in MIGRATIONS {
            let exists: Option<i64> = conn
                .query_row(
                    "SELECT version FROM schema_migrations WHERE version = ?1",
                    [migration.version],
                    |row| row.get(0),
                )
                .optional()?;
            if exists.is_some() {
                continue;
            }
            let tx = conn.transaction()?;
            tx.execute_batch(migration.sql)?;
            tx.execute(
                "INSERT INTO schema_migrations(version, name) VALUES (?1, ?2)",
                (migration.version, migration.name),
            )?;
            tx.commit()?;
            applied.push(AppliedMigration {
                version: migration.version,
                name: migration.name.into(),
            });
        }
        Ok(applied)
    }

    /// Lists migrations that have not been recorded in `schema_migrations`
    /// yet. Read-only: does not create the ledger table.
    pub fn pending_migrations(&self) -> Result<Vec<(u32, String)>> {
        let conn = self.connection()?;
        let has_ledger: Option<String> = conn
            .query_row(
                "SELECT name FROM sqlite_master WHERE type = 'table' AND name = 'schema_migrations'",
                [],
                |row| row.get(0),
            )
            .optional()?;
        let mut applied = std::collections::BTreeSet::new();
        if has_ledger.is_some() {
            let mut stmt = conn.prepare("SELECT version FROM schema_migrations")?;
            let rows = stmt.query_map([], |row| row.get::<_, i64>(0))?;
            for version in rows {
                applied.insert(version? as u32);
            }
        }
        Ok(MIGRATIONS
            .iter()
            .filter(|migration| !applied.contains(&migration.version))
            .map(|migration| (migration.version, migration.name.to_owned()))
            .collect())
    }

    /// Startup-safe migration: checks integrity first, takes an online backup
    /// before applying pending migrations, and restores that backup if a
    /// migration fails so the database is never left half-migrated.
    ///
    /// In-memory databases skip backups and just migrate.
    pub fn migrate_with_backup(&self, backup_dir: Option<&Path>) -> Result<MigrationOutcome> {
        if self.path == Path::new(":memory:") {
            let applied = self.migrate()?;
            return Ok(MigrationOutcome {
                applied,
                backup_path: None,
            });
        }
        self.integrity_check()?;
        let pending = self.pending_migrations()?;
        if pending.is_empty() {
            return Ok(MigrationOutcome::default());
        }
        let base = backup_dir.map(Path::to_path_buf).unwrap_or_else(|| {
            self.path
                .parent()
                .filter(|parent| !parent.as_os_str().is_empty())
                .map(Path::to_path_buf)
                .unwrap_or_else(|| PathBuf::from("."))
                .join("backups")
        });
        std::fs::create_dir_all(&base)?;
        let stamp = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|duration| duration.as_millis())
            .unwrap_or(0);
        let mut backup_path = base.join(format!("pre-migrate-{stamp}.sqlite"));
        let mut suffix = 1u32;
        while backup_path.exists() {
            backup_path = base.join(format!("pre-migrate-{stamp}-{suffix}.sqlite"));
            suffix += 1;
        }
        self.backup_to(&backup_path)?;
        match self.migrate() {
            Ok(applied) => Ok(MigrationOutcome {
                applied,
                backup_path: Some(backup_path),
            }),
            Err(error) => {
                let message = error.to_string();
                match self.restore_from(&backup_path) {
                    Ok(()) => Err(StorageError::MigrationRolledBack {
                        message,
                        backup: backup_path.display().to_string(),
                    }),
                    Err(restore_error) => Err(StorageError::MigrationRestoreFailed {
                        message,
                        backup: backup_path.display().to_string(),
                        restore_error: restore_error.to_string(),
                    }),
                }
            }
        }
    }

    pub fn applied_migrations(&self) -> Result<Vec<AppliedMigration>> {
        let conn = self.connection()?;
        let mut stmt =
            conn.prepare("SELECT version, name FROM schema_migrations ORDER BY version ASC")?;
        let rows = stmt.query_map([], |row| {
            Ok(AppliedMigration {
                version: row.get(0)?,
                name: row.get(1)?,
            })
        })?;
        Ok(rows.collect::<rusqlite::Result<Vec<_>>>()?)
    }

    pub fn integrity_check(&self) -> Result<()> {
        let conn = self.connection()?;
        let result: String = conn.query_row("PRAGMA integrity_check", [], |row| row.get(0))?;
        if result == "ok" {
            Ok(())
        } else {
            Err(StorageError::Integrity(result))
        }
    }

    /// Writes a consistent online backup, then validates the copied database before publishing it.
    pub fn backup_to(&self, destination: impl AsRef<Path>) -> Result<PathBuf> {
        let destination = destination.as_ref().to_path_buf();
        let source = self.connection()?;
        let temp = destination.with_extension("sqlite.tmp");
        let _ = std::fs::remove_file(&temp);
        {
            let mut target = Connection::open(&temp)?;
            {
                let backup = rusqlite::backup::Backup::new(&source, &mut target)?;
                backup.run_to_completion(32, Duration::from_millis(10), None)?;
            }
            let check: String = target.query_row("PRAGMA integrity_check", [], |row| row.get(0))?;
            if check != "ok" {
                return Err(StorageError::Integrity(check));
            }
        }
        std::fs::rename(&temp, &destination)?;
        Ok(destination)
    }

    pub fn restore_from(&self, source: impl AsRef<Path>) -> Result<()> {
        let source = Connection::open(source)?;
        let check: String = source.query_row("PRAGMA integrity_check", [], |row| row.get(0))?;
        if check != "ok" {
            return Err(StorageError::Integrity(check));
        }
        let mut target = self.connection()?;
        {
            let backup = rusqlite::backup::Backup::new(&source, &mut target)?;
            backup.run_to_completion(32, Duration::from_millis(10), None)?;
        }
        let restored: String = target.query_row("PRAGMA integrity_check", [], |row| row.get(0))?;
        if restored != "ok" {
            return Err(StorageError::Integrity(restored));
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn owner_local_initializes_once_across_concurrent_clones() {
        let db = Database::in_memory().unwrap();
        let calls = Arc::new(std::sync::atomic::AtomicUsize::new(0));
        let barrier = Arc::new(std::sync::Barrier::new(9));
        let handles: Vec<_> = (0..8)
            .map(|_| {
                let db = db.clone();
                let calls = calls.clone();
                let barrier = barrier.clone();
                std::thread::spawn(move || {
                    barrier.wait();
                    db.owner_local(|| {
                        calls.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
                        Ok::<_, ()>(String::from("control"))
                    })
                    .unwrap()
                })
            })
            .collect();
        barrier.wait();
        let values: Vec<_> = handles
            .into_iter()
            .map(|handle| handle.join().unwrap())
            .collect();
        assert_eq!(calls.load(std::sync::atomic::Ordering::SeqCst), 1);
        assert!(values.iter().all(|value| Arc::ptr_eq(value, &values[0])));
    }

    #[test]
    fn owner_local_failure_is_retryable_and_storage_does_not_extend_owner_lifetime() {
        let db = Database::in_memory().unwrap();
        assert!(db.owner_local::<String, _>(|| Err("unavailable")).is_err());
        let value = db
            .owner_local(|| Ok::<_, ()>(String::from("retried")))
            .unwrap();
        let weak = Arc::downgrade(&value);
        let clone = db.clone();
        drop(value);
        drop(db);
        assert!(weak.upgrade().is_some());
        drop(clone);
        assert!(weak.upgrade().is_none());
    }

    #[test]
    fn independently_opened_connections_have_separate_owner_local_values() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("owners.sqlite");
        let first = Database::open(&path).unwrap();
        let second = Database::open(&path).unwrap();
        let a = first.owner_local(|| Ok::<_, ()>(1_u32)).unwrap();
        let b = second.owner_local(|| Ok::<_, ()>(2_u32)).unwrap();
        assert_eq!((*a, *b), (1, 2));
        assert!(!Arc::ptr_eq(&a, &b));
    }

    #[test]
    fn migrations_are_idempotent() {
        let db = Database::in_memory().unwrap();
        let first = db.migrate().unwrap();
        assert_eq!(first.len(), MIGRATIONS.len());
        let second = db.migrate().unwrap();
        assert!(second.is_empty());
    }

    #[test]
    fn backup_roundtrip_is_integrity_checked() {
        let dir = tempfile::tempdir().unwrap();
        let db = Database::open(dir.path().join("source.sqlite")).unwrap();
        db.migrate().unwrap();
        db.connection()
            .unwrap()
            .execute(
                "INSERT INTO dsa_runtime_meta(key, value) VALUES ('probe', 'ok')",
                [],
            )
            .unwrap();
        let backup = db.backup_to(dir.path().join("backup.sqlite")).unwrap();
        let restored = Database::open(dir.path().join("restored.sqlite")).unwrap();
        restored.restore_from(&backup).unwrap();
        let value: String = restored
            .connection()
            .unwrap()
            .query_row(
                "SELECT value FROM dsa_runtime_meta WHERE key='probe'",
                [],
                |row| row.get(0),
            )
            .unwrap();
        assert_eq!(value, "ok");
    }

    #[test]
    fn pending_migrations_tracks_ledger_without_writing() {
        let dir = tempfile::tempdir().unwrap();
        let db = Database::open(dir.path().join("fresh.sqlite")).unwrap();
        let pending = db.pending_migrations().unwrap();
        assert_eq!(pending.len(), MIGRATIONS.len());
        let conn = db.connection().unwrap();
        let ledger: i64 = conn
            .query_row(
                "SELECT COUNT(*) FROM sqlite_master WHERE type='table' AND name='schema_migrations'",
                [],
                |row| row.get(0),
            )
            .unwrap();
        assert_eq!(ledger, 0, "pending_migrations must not create the ledger");
        drop(conn);
        db.migrate().unwrap();
        assert!(db.pending_migrations().unwrap().is_empty());
    }

    #[test]
    fn migrate_with_backup_creates_backup_only_when_pending() {
        let dir = tempfile::tempdir().unwrap();
        let db_path = dir.path().join("app.sqlite");
        let db = Database::open(&db_path).unwrap();
        let backup_dir = dir.path().join("custom-backups");
        let outcome = db.migrate_with_backup(Some(&backup_dir)).unwrap();
        assert_eq!(outcome.applied.len(), MIGRATIONS.len());
        let backup = outcome.backup_path.expect("pending migrations need backup");
        assert!(backup.is_file());
        assert_eq!(backup.parent().unwrap(), backup_dir.as_path());
        assert!(
            backup
                .file_name()
                .unwrap()
                .to_string_lossy()
                .starts_with("pre-migrate-")
        );

        // Second start: no pending migrations, no new backup.
        let again = db.migrate_with_backup(Some(&backup_dir)).unwrap();
        assert!(again.applied.is_empty());
        assert!(again.backup_path.is_none());
    }

    #[test]
    fn migrate_with_backup_defaults_next_to_database() {
        let dir = tempfile::tempdir().unwrap();
        let db_path = dir.path().join("data").join("app.sqlite");
        std::fs::create_dir_all(db_path.parent().unwrap()).unwrap();
        let db = Database::open(&db_path).unwrap();
        let outcome = db.migrate_with_backup(None).unwrap();
        let backup = outcome.backup_path.unwrap();
        assert_eq!(
            backup.parent().unwrap(),
            db_path.parent().unwrap().join("backups").as_path()
        );
    }

    #[test]
    fn in_memory_migrate_with_backup_is_harmless() {
        let db = Database::in_memory().unwrap();
        let outcome = db
            .migrate_with_backup(Some(Path::new("/nonexistent/backups")))
            .unwrap();
        assert_eq!(outcome.applied.len(), MIGRATIONS.len());
        assert!(outcome.backup_path.is_none());
    }

    #[test]
    fn migrate_with_backup_restores_on_failure() {
        let dir = tempfile::tempdir().unwrap();
        let db_path = dir.path().join("broken.sqlite");
        {
            // Pre-existing database with a conflicting stock_daily table and a
            // marker row. Migration 3 will fail on the missing code/date columns.
            let conn = Connection::open(&db_path).unwrap();
            conn.execute_batch(
                "CREATE TABLE stock_daily (id INTEGER PRIMARY KEY);\n\
                 CREATE TABLE marker (value TEXT);\n\
                 INSERT INTO marker(value) VALUES ('before');",
            )
            .unwrap();
        }
        let db = Database::open(&db_path).unwrap();
        let backup_dir = dir.path().join("backups");
        let error = db.migrate_with_backup(Some(&backup_dir)).unwrap_err();
        let message = error.to_string();
        assert!(
            matches!(error, StorageError::MigrationRolledBack { .. }),
            "{message}"
        );
        assert!(
            message.contains("restored from pre-migration backup"),
            "{message}"
        );
        let backups: Vec<_> = std::fs::read_dir(&backup_dir).unwrap().flatten().collect();
        assert_eq!(backups.len(), 1);
        let conn = db.connection().unwrap();
        let marker: String = conn
            .query_row("SELECT value FROM marker", [], |row| row.get(0))
            .unwrap();
        assert_eq!(marker, "before");
        let ledger: i64 = conn
            .query_row(
                "SELECT COUNT(*) FROM sqlite_master WHERE type='table' AND name='schema_migrations'",
                [],
                |row| row.get(0),
            )
            .unwrap();
        assert_eq!(
            ledger, 0,
            "failed migration must be rolled back to pre-migrate state"
        );
    }
}
