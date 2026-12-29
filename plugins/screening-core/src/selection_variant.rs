//! Bounded near-score sampling for per-run screening variants.
//!
//! Ported from upstream `src/services/screening/selection_variant.py`.

use sha2::{Digest, Sha256};

use crate::models::Pick;

#[derive(Debug, Clone, Default)]
pub struct SelectionVariant {
    pub picks: Vec<Pick>,
    pub applied: bool,
    pub pool_size: usize,
    pub rotated_slots: usize,
}

fn variant_key(seed: &str, period: &str, code: &str) -> Vec<u8> {
    let mut hasher = Sha256::new();
    hasher.update(seed.as_bytes());
    hasher.update([0u8]);
    hasher.update(period.as_bytes());
    hasher.update([0u8]);
    hasher.update(code.as_bytes());
    hasher.finalize().to_vec()
}

fn rerank(picks: &mut [Pick]) {
    for (index, pick) in picks.iter_mut().enumerate() {
        pick.rank = index as i64 + 1;
    }
}

fn was_post_analyzed(pick: &Pick, analyzer_names: Option<&[String]>) -> bool {
    match analyzer_names {
        None => !pick
            .post_analysis_status
            .values()
            .any(|status| status == "skipped"),
        Some(names) => names.iter().all(|analyzer| {
            pick.post_analysis_status
                .get(analyzer)
                .is_some_and(|status| status == "completed")
        }),
    }
}

/// Sample output slots among candidates with comparable final scores.
///
/// The leading half of the original Top-N and candidates that materially
/// outperform the cutoff remain protected. Without a seed the original pick
/// ordering is preserved and a strict Top-N slice is returned.
#[allow(clippy::too_many_arguments)]
pub fn apply_seeded_selection_variant(
    picks: Vec<Pick>,
    max_output: usize,
    seed: &str,
    period: &str,
    max_score_gap: f64,
    rotation_ratio: f64,
    analyzer_names: Option<&[String]>,
) -> SelectionVariant {
    let normalized_seed = seed.trim();
    let output_count = max_output.min(picks.len());
    if output_count == 0 {
        return SelectionVariant::default();
    }
    if normalized_seed.is_empty() || output_count < 2 || picks.len() <= output_count {
        let mut kept: Vec<Pick> = picks.into_iter().take(output_count).collect();
        rerank(&mut kept);
        return SelectionVariant {
            picks: kept,
            applied: false,
            pool_size: 0,
            rotated_slots: 0,
        };
    }

    let ordered: Vec<Pick> = picks;
    let cutoff_score = ordered[output_count - 1].final_score;
    let score_gap = max_score_gap.max(0.0);
    let minimum_score = cutoff_score - score_gap;
    let quality_protected: Vec<&Pick> = ordered[..output_count]
        .iter()
        .filter(|pick| pick.final_score > cutoff_score + score_gap)
        .collect();
    let remaining_slots = output_count - quality_protected.len();
    let requested_ratio = rotation_ratio.max(0.0);
    if requested_ratio == 0.0 {
        let mut kept: Vec<Pick> = ordered[..output_count].to_vec();
        rerank(&mut kept);
        return SelectionVariant {
            picks: kept,
            applied: false,
            pool_size: 0,
            rotated_slots: 0,
        };
    }
    let max_tail_slots = (output_count / 2).max(1);
    // Python's round() is banker's rounding; replicate with py_round semantics.
    let ratio_slots = crate::normalize::py_round(output_count as f64 * requested_ratio, 0) as usize;
    let rotation_slots = remaining_slots
        .min(max_tail_slots)
        .min(ratio_slots.max(1));

    let quality_protected_codes: Vec<&str> =
        quality_protected.iter().map(|p| p.code.as_str()).collect();
    let unprotected: Vec<&Pick> = ordered
        .iter()
        .filter(|pick| !quality_protected_codes.contains(&pick.code.as_str()))
        .collect();
    let position_protected_count = remaining_slots - rotation_slots;
    let position_protected: Vec<&Pick> = unprotected
        .iter()
        .take(position_protected_count)
        .copied()
        .collect();
    let position_protected_codes: Vec<&str> =
        position_protected.iter().map(|p| p.code.as_str()).collect();

    let pool: Vec<&Pick> = ordered
        .iter()
        .filter(|pick| {
            !quality_protected_codes.contains(&pick.code.as_str())
                && !position_protected_codes.contains(&pick.code.as_str())
                && pick.final_score >= minimum_score
                && was_post_analyzed(pick, analyzer_names)
        })
        .collect();
    if pool.len() <= rotation_slots {
        let mut kept: Vec<Pick> = ordered[..output_count].to_vec();
        rerank(&mut kept);
        return SelectionVariant {
            picks: kept,
            applied: false,
            pool_size: pool.len(),
            rotated_slots: 0,
        };
    }

    let mut varied_pool: Vec<&Pick> = pool.clone();
    varied_pool.sort_by(|a, b| {
        variant_key(normalized_seed, period, &a.code)
            .cmp(&variant_key(normalized_seed, period, &b.code))
    });
    let chosen_codes: Vec<&str> = varied_pool
        .iter()
        .take(rotation_slots)
        .map(|p| p.code.as_str())
        .collect();
    let chosen_tail: Vec<&Pick> = pool
        .iter()
        .copied()
        .filter(|pick| chosen_codes.contains(&pick.code.as_str()))
        .collect();

    let mut selected_codes: Vec<&str> = Vec::new();
    for pick in quality_protected.iter().chain(position_protected.iter()).chain(chosen_tail.iter()) {
        if !selected_codes.contains(&pick.code.as_str()) {
            selected_codes.push(pick.code.as_str());
        }
    }
    let mut selected: Vec<Pick> = ordered
        .iter()
        .filter(|pick| selected_codes.contains(&pick.code.as_str()))
        .take(output_count)
        .cloned()
        .collect();
    let base_codes: Vec<&str> = ordered[..output_count].iter().map(|p| p.code.as_str()).collect();
    let changed_count = selected
        .iter()
        .filter(|pick| !base_codes.contains(&pick.code.as_str()))
        .count();
    rerank(&mut selected);
    SelectionVariant {
        picks: selected,
        applied: changed_count > 0,
        pool_size: pool.len(),
        rotated_slots: changed_count,
    }
}
