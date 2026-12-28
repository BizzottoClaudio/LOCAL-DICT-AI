# 04: normalizzatore, matcher, segmentatore

Competenza: `crates/ldict-core/src/{normalize,matcher,segmenter}.rs`. La documentazione dei tre moduli è il contratto.

## Test

- Tutte le proprietà di `TEST-PLAN.md`, livello 1, per i tre moduli, con `proptest`.
- Casi nominati che riguardano solo questi moduli: `keyword_at_tail_of_forced_cut_does_not_stop`, `keyword_mid_sentence_does_not_stop`, `keyword_split_by_pause_does_not_stop_and_stays_in_text`, `keyword_empty_after_normalization_is_usage_error`, `apostrophe_and_hyphen_normalize_to_space`, `diacritics_fold_matches_both_ways`, `forced_cut_picks_latest_vad_minimum_in_last_5s`, `forced_cut_has_no_overlap`.
- Attenzione a: rimozione della keyword sul testo originale quando NFKC o le minuscole cambiano la lunghezza; probabilità NaN; cut su un segmento la cui coda è già silenzio; pre-roll dopo un taglio.

## Fatta quando

Verifiche di `specs/README.md` verdi e `cargo mutants` sui tre file senza mutanti sopravvissuti, salvo esclusioni motivate nel resoconto.
