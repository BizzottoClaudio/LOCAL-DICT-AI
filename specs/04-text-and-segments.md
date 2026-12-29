# 04: normalizer, matcher, segmenter

Ownership: `crates/ldict-core/src/{normalize,matcher,segmenter}.rs`. The documentation of the three modules is the contract.

## Tests

- All the properties of `TEST-PLAN.md`, level 1, for the three modules, with `proptest`.
- Named cases that concern only these modules: `keyword_at_tail_of_forced_cut_does_not_stop`, `keyword_mid_sentence_does_not_stop`, `keyword_split_by_pause_does_not_stop_and_stays_in_text`, `keyword_empty_after_normalization_is_usage_error`, `apostrophe_and_hyphen_normalize_to_space`, `diacritics_fold_matches_both_ways`, `forced_cut_picks_latest_vad_minimum_in_last_5s`, `forced_cut_has_no_overlap`.
- Watch out for: removal of the keyword on the original text when NFKC or lowercasing change the length; NaN probabilities; cut on a segment whose tail is already silence; pre-roll after a cut.

## Done when

Checks of `specs/README.md` green and `cargo mutants` on the three files with no surviving mutants, except for exclusions justified in the report.
