use std::collections::{BTreeSet, HashMap, HashSet};

use marquee_db::entities::{episodes, media_external_ids, media_files};
use marquee_domain::EpisodeId;
use marquee_domain::parser::ParsedRelease;
use marquee_domain::quality::{
    QualityProfile, ReleaseEvaluation, ScoreContext, is_upgrade, score_release_with_context,
};
use marquee_integrations::indexers::RawRelease;

pub(crate) fn match_release_to_item_episodes(
    media_type: &str,
    parsed: &ParsedRelease,
    item_episodes: &[episodes::Model],
) -> (Vec<EpisodeId>, bool) {
    if item_episodes.is_empty() {
        return (Vec::new(), false);
    }

    let mut matched = BTreeSet::new();
    let mut is_season_pack = false;

    if let Some(s) = parsed.season {
        let ep_nums: Vec<i32> = if !parsed.episodes.is_empty() {
            parsed.episodes.clone()
        } else if let Some(ep) = parsed.episode {
            vec![ep]
        } else {
            Vec::new()
        };

        if !ep_nums.is_empty() {
            for ep_num in ep_nums {
                for ep in item_episodes {
                    if (ep.season_number == s && ep.episode_number == ep_num)
                        || (ep.scene_season_number == Some(s)
                            && ep.scene_episode_number == Some(ep_num))
                    {
                        matched.insert(ep.id);
                    }
                }
            }
        } else if parsed.is_batch {
            // Season pack matching all episodes in season `s`
            for ep in item_episodes {
                if ep.season_number == s || ep.scene_season_number == Some(s) {
                    matched.insert(ep.id);
                }
            }
            if !matched.is_empty() {
                is_season_pack = true;
            }
        }
    }

    if matched.is_empty()
        && let Some(ref air_date) = parsed.air_date
    {
        for ep in item_episodes {
            if ep.air_date.as_deref() == Some(air_date.as_str()) {
                matched.insert(ep.id);
            }
        }
    }

    if matched.is_empty()
        && (media_type == "anime" || parsed.season.is_none())
        && let Some(abs_start) = parsed.absolute_episode
    {
        let abs_end = parsed
            .absolute_episode_end
            .filter(|&end| end >= abs_start && end - abs_start <= 50)
            .unwrap_or(abs_start);
        if abs_end > abs_start || parsed.is_batch {
            is_season_pack = true;
        }
        for abs_num in abs_start..=abs_end {
            for ep in item_episodes {
                if ep.absolute_number == Some(abs_num) || ep.scene_absolute_number == Some(abs_num)
                {
                    matched.insert(ep.id);
                }
            }
        }
    }

    (matched.into_iter().map(EpisodeId::new).collect(), is_season_pack)
}

fn score_media_file(
    f: &media_files::Model,
    runtime_mins: Option<i32>,
    original_language: Option<&str>,
    profile: &QualityProfile,
    ruleset: &marquee_domain::quality::CompiledRuleset,
) -> ReleaseEvaluation {
    let name = f
        .original_filename
        .as_deref()
        .filter(|s| !s.trim().is_empty())
        .unwrap_or(&f.relative_path);
    let ctx = ScoreContext {
        size_bytes: u64::try_from(f.size_bytes).ok().filter(|&s| s > 0),
        runtime_mins,
        indexer_flags: &[],
        original_language,
        community_bad_groups: &[],
        seadex_match: None,
    };
    score_release_with_context(name, profile, ruleset, &ctx)
}

fn pick_best_eval<'a>(evals: impl Iterator<Item = &'a ReleaseEvaluation>) -> Option<&'a ReleaseEvaluation> {
    let mut best: Option<&ReleaseEvaluation> = None;
    for eval in evals {
        let better = match best {
            None => true,
            Some(prev) => {
                let r_new = eval.quality_rank.unwrap_or(usize::MAX);
                let r_old = prev.quality_rank.unwrap_or(usize::MAX);
                r_new < r_old || (r_new == r_old && eval.custom_format_score > prev.custom_format_score)
            }
        };
        if better {
            best = Some(eval);
        }
    }
    best
}

pub(crate) struct UpgradeTargetContext<'a> {
    pub matched_ep_ids: &'a [EpisodeId],
    pub existing_files: &'a [media_files::Model],
    pub file_ep_map: &'a HashMap<i64, Vec<i64>>,
    pub target_ep_mon: &'a HashMap<i64, bool>,
    pub runtime_mins: Option<i32>,
    pub original_language: Option<&'a str>,
    pub profile: &'a QualityProfile,
    pub ruleset: &'a marquee_domain::quality::CompiledRuleset,
}

pub(crate) fn evaluate_upgrade_over_target(
    cand_eval: &ReleaseEvaluation,
    target_ctx: &UpgradeTargetContext<'_>,
) -> (bool, bool, Option<String>) {
    let matched_ep_ids = target_ctx.matched_ep_ids;
    let existing_files = target_ctx.existing_files;
    let file_ep_map = target_ctx.file_ep_map;
    let target_ep_mon = target_ctx.target_ep_mon;
    let runtime_mins = target_ctx.runtime_mins;
    let original_language = target_ctx.original_language;
    let profile = target_ctx.profile;
    let ruleset = target_ctx.ruleset;
    if matched_ep_ids.is_empty() {
        if existing_files.is_empty() {
            return (true, false, None);
        }
        let evals: Vec<ReleaseEvaluation> = existing_files
            .iter()
            .map(|f| score_media_file(f, runtime_mins, original_language, profile, ruleset))
            .collect();
        if let Some(best_cur) = pick_best_eval(evals.iter()) {
            let decision = is_upgrade(best_cur, cand_eval, profile);
            if decision.should_upgrade {
                return (true, true, None);
            }
            return (false, false, Some(decision.reason));
        }
        return (true, false, None);
    }

    let monitored_matched: Vec<i64> = matched_ep_ids
        .iter()
        .map(|e| e.as_i64())
        .filter(|eid| target_ep_mon.get(eid).copied().unwrap_or(true))
        .collect();
    let check_eps: Vec<i64> = if monitored_matched.is_empty() {
        matched_ep_ids.iter().map(|e| e.as_i64()).collect()
    } else {
        monitored_matched
    };

    let matched_set: HashSet<i64> = check_eps.iter().copied().collect();
    let mut file_evals: HashMap<i64, ReleaseEvaluation> = HashMap::new();
    let mut ep_files: HashMap<i64, Vec<i64>> = HashMap::new();
    for f in existing_files {
        if let Some(f_eps) = file_ep_map.get(&f.id) {
            let overlaps = f_eps.iter().any(|eid| matched_set.contains(eid));
            if overlaps {
                file_evals.insert(
                    f.id,
                    score_media_file(f, runtime_mins, original_language, profile, ruleset),
                );
                for &eid in f_eps {
                    if matched_set.contains(&eid) {
                        ep_files.entry(eid).or_default().push(f.id);
                    }
                }
            }
        }
    }

    let cand_rank = cand_eval.quality_rank.unwrap_or(usize::MAX);
    let mut any_missing = false;
    let mut any_upgraded = false;
    let mut last_reason: Option<String> = None;

    for eid in check_eps {
        let Some(fids) = ep_files.get(&eid) else {
            any_missing = true;
            continue;
        };
        let Some(best_cur) = pick_best_eval(fids.iter().filter_map(|fid| file_evals.get(fid))) else {
            any_missing = true;
            continue;
        };
        let decision = is_upgrade(best_cur, cand_eval, profile);
        if decision.should_upgrade {
            any_upgraded = true;
            continue;
        }
        let cur_rank = best_cur.quality_rank.unwrap_or(usize::MAX);
        let is_downgrade = cand_rank > cur_rank
            || (cand_rank == cur_rank
                && cand_eval.custom_format_score < best_cur.custom_format_score);
        if is_downgrade {
            return (
                false,
                false,
                Some(format!("Would downgrade existing episode: {}", decision.reason)),
            );
        }
        last_reason = Some(decision.reason);
    }

    if any_missing || any_upgraded {
        (true, any_upgraded, None)
    } else {
        (
            false,
            false,
            last_reason.or_else(|| Some("Existing episode files already meet target".to_string())),
        )
    }
}

pub(crate) fn is_candidate_upgrade_over_target(
    cand_eval: &ReleaseEvaluation,
    target_ctx: &UpgradeTargetContext<'_>,
) -> bool {
    evaluate_upgrade_over_target(cand_eval, target_ctx).0
}

pub(super) fn looks_like_tv_release(parsed: &ParsedRelease, categories: &[i32]) -> bool {
    if parsed.season.is_some()
        || parsed.episode.is_some()
        || !parsed.episodes.is_empty()
        || parsed.air_date.is_some()
        || parsed.is_batch
    {
        return true;
    }
    if !categories.is_empty() {
        let has_tv = categories.iter().any(|c| (5000..6000).contains(c));
        let has_movie = categories.iter().any(|c| (2000..3000).contains(c));
        if has_tv && !has_movie {
            return true;
        }
    }
    false
}

#[derive(Debug, Default)]
pub(super) struct ItemExternalIds {
    pub(super) tmdb_ids: Vec<i32>,
    pub(super) tvdb_ids: Vec<i32>,
    pub(super) imdb_ids: Vec<String>,
}

impl ItemExternalIds {
    pub(super) fn from_rows(rows: &[media_external_ids::Model]) -> Self {
        let mut out = Self::default();
        for ext in rows {
            match ext.provider.as_str() {
                "tmdb_movie" | "tmdb_tv" => {
                    if let Ok(v) = ext.external_id.trim().parse::<i32>() {
                        out.tmdb_ids.push(v);
                    }
                }
                "tvdb" => {
                    if let Ok(v) = ext.external_id.trim().parse::<i32>() {
                        out.tvdb_ids.push(v);
                    }
                }
                "imdb" => {
                    if let Some(norm) = normalize_imdb_id(&ext.external_id) {
                        out.imdb_ids.push(norm);
                    }
                }
                _ => {}
            }
        }
        out
    }
}

#[derive(Debug, Default)]
pub(super) struct ExternalIdLookup {
    pub(super) tmdb: HashMap<i32, Vec<i64>>,
    pub(super) tvdb: HashMap<i32, Vec<i64>>,
    pub(super) imdb: HashMap<String, Vec<i64>>,
}

impl ExternalIdLookup {
    pub(super) fn find_matches(&self, rel: &RawRelease) -> HashSet<i64> {
        let mut out = HashSet::new();
        if let Some(v) = rel.tmdb_id
            && let Some(ids) = self.tmdb.get(&v)
        {
            out.extend(ids.iter().copied());
        }
        if let Some(v) = rel.tvdb_id
            && let Some(ids) = self.tvdb.get(&v)
        {
            out.extend(ids.iter().copied());
        }
        if let Some(ref raw_imdb) = rel.imdb_id
            && let Some(norm) = normalize_imdb_id(raw_imdb)
            && let Some(ids) = self.imdb.get(&norm)
        {
            out.extend(ids.iter().copied());
        }
        out
    }
}

fn normalize_imdb_id(raw: &str) -> Option<String> {
    let trimmed = raw.trim().to_ascii_lowercase();
    let digits = trimmed.strip_prefix("tt").unwrap_or(&trimmed).trim_start_matches('0');
    if digits.is_empty() || !digits.chars().all(|c| c.is_ascii_digit()) {
        return None;
    }
    Some(digits.to_string())
}

pub(super) fn release_external_id_matches(item: &ItemExternalIds, rel: &RawRelease) -> Option<bool> {
    let mut compared = false;
    let mut any_match = false;
    if let Some(ref raw_imdb) = rel.imdb_id
        && let Some(norm) = normalize_imdb_id(raw_imdb)
        && !item.imdb_ids.is_empty()
    {
        compared = true;
        if item.imdb_ids.iter().any(|x| x == &norm) {
            any_match = true;
        }
    }
    if let Some(v) = rel.tmdb_id
        && !item.tmdb_ids.is_empty()
    {
        compared = true;
        if item.tmdb_ids.contains(&v) {
            any_match = true;
        }
    }
    if let Some(v) = rel.tvdb_id
        && !item.tvdb_ids.is_empty()
    {
        compared = true;
        if item.tvdb_ids.contains(&v) {
            any_match = true;
        }
    }
    if !compared {
        None
    } else {
        Some(any_match)
    }
}

pub(super) fn normalize_match_title(raw: &str) -> String {
    raw.split(|c: char| !c.is_alphanumeric())
        .filter(|s| !s.is_empty())
        .map(|s| s.to_ascii_lowercase())
        .collect::<Vec<_>>()
        .join(" ")
}
