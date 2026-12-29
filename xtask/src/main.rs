//! Repository automation that needs no Python or Node runtime.
//!
//! Subcommands:
//!   audit                 gap report against docs/baseline (writes docs/acceptance/report.json)
//!   export-baseline       regenerate docs/baseline/*.json from an upstream checkout
//!   check-baseline        re-parse an upstream checkout and diff against docs/baseline
//!   gen-llm-providers     regenerate plugins/llm-* from the Rust provider table
//!   upstream-golden       re-run the frozen Python oracles (needs upstream + python3)

mod audit;
mod baseline;
mod llm;

use std::path::PathBuf;
use std::process::ExitCode;

fn usage() -> ! {
    eprintln!(
        "usage:\n  xtask audit [--repo <dir>] [--baseline <dir>] [--report <file>] [--strict]\n  xtask export-baseline <upstream> [out_dir]\n  xtask check-baseline <upstream> [baseline_dir]\n  xtask gen-llm-providers [--repo <dir>]\n  xtask upstream-golden <screening|backtest> [upstream]"
    );
    std::process::exit(2);
}

fn main() -> ExitCode {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let Some(command) = args.first().map(String::as_str) else {
        usage();
    };
    let rest = &args[1..];
    let result = match command {
        "audit" => audit::run(rest),
        "export-baseline" => cmd_export_baseline(rest),
        "check-baseline" => cmd_check_baseline(rest),
        "gen-llm-providers" => cmd_gen_llm_providers(rest),
        "upstream-golden" => cmd_upstream_golden(rest),
        _ => usage(),
    };
    match result {
        Ok(code) => code,
        Err(message) => {
            eprintln!("xtask: {message}");
            ExitCode::FAILURE
        }
    }
}

fn repo_root() -> PathBuf {
    // xtask lives in <repo>/xtask, so the checkout root is two levels up from the binary manifest.
    PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .parent()
        .expect("xtask sits inside the workspace")
        .to_path_buf()
}

fn cmd_export_baseline(args: &[String]) -> Result<ExitCode, String> {
    let Some(upstream) = args.first() else {
        usage();
    };
    let upstream = PathBuf::from(upstream);
    let out = args
        .get(1)
        .map(PathBuf::from)
        .unwrap_or_else(|| repo_root().join("docs/baseline"));
    baseline::export(&upstream, &out)?;
    Ok(ExitCode::SUCCESS)
}

fn cmd_check_baseline(args: &[String]) -> Result<ExitCode, String> {
    let Some(upstream) = args.first() else {
        usage();
    };
    let upstream = PathBuf::from(upstream);
    let committed = args
        .get(1)
        .map(PathBuf::from)
        .unwrap_or_else(|| repo_root().join("docs/baseline"));
    let drifted = baseline::diff(&upstream, &committed)?;
    if drifted.is_empty() {
        println!("baseline matches upstream checkout");
        Ok(ExitCode::SUCCESS)
    } else {
        for item in drifted {
            println!("drift: {item}");
        }
        eprintln!("baseline drift detected; re-run `xtask export-baseline`");
        Ok(ExitCode::FAILURE)
    }
}

fn cmd_gen_llm_providers(args: &[String]) -> Result<ExitCode, String> {
    let repo = match args {
        [] => repo_root(),
        [flag, dir] if flag == "--repo" => PathBuf::from(dir),
        _ => usage(),
    };
    llm::generate(&repo)?;
    Ok(ExitCode::SUCCESS)
}

/// Re-runs the frozen upstream Python oracles that produced the golden JSON
/// fixtures. Only needed when re-freezing against the upstream commit; the
/// normal `just verify` pipeline never calls this.
fn cmd_upstream_golden(args: &[String]) -> Result<ExitCode, String> {
    let Some(kind) = args.first() else {
        usage();
    };
    let (script, default_extras) = match kind.as_str() {
        "screening" => ("screening_golden.py", "PYTHONPATH=/tmp/pylibs"),
        "backtest" => ("backtest_golden.py", ""),
        _ => usage(),
    };
    let script = repo_root().join("xtask/oracles").join(script);
    let mut command = std::process::Command::new("python3");
    command.arg(&script).current_dir(repo_root());
    if !default_extras.is_empty() {
        let upstream = args
            .get(1)
            .cloned()
            .unwrap_or_else(|| "/tmp/opencode/daily_stock_analysis_upstream".to_owned());
        let pythonpath = format!("{default_extras}:{upstream}");
        command.env("PYTHONPATH", pythonpath);
    }
    let status = command
        .status()
        .map_err(|error| format!("failed to launch python3: {error}"))?;
    if status.success() {
        Ok(ExitCode::SUCCESS)
    } else {
        Err("upstream oracle failed".into())
    }
}
