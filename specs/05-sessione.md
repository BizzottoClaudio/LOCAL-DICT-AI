# 05: macchina a stati della sessione

Competenza: `crates/ldict-core/src/session.rs` (si può dividere in sottomoduli sotto `session/`). La documentazione del modulo è il contratto.

## Test

- Test per proprietà su sequenze casuali di input, compresi input tardivi, duplicati e con numeri non correnti, che controllano tutti gli invarianti elencati nel modulo e quelli di `TEST-PLAN.md`.
- Il generatore deve raggiungere davvero gli stati interessanti (drenaggio, caricamento in corso, cambio modello): dimostrarlo contando le visite, non supporlo.
- Casi nominati: `max_duration_default_applies_without_flag`, `max_duration_exits_7_with_partial_text`, `no_speech_timeout_fires_in_audio_time`, `no_speech_timer_disarms_only_on_nonempty_text`, `keyword_only_utterance_exits_0_with_empty_text`, `noise_only_session_exits_1`, `idle_fire_during_listen_start_never_unloads_in_session`, `idle_zero_disables_unload`, `jsonl_segments_concat_equals_end_text`, `short_keyword_segment_after_pause_emits_no_duplicate_text`, `stop_with_stale_session_id_is_rejected`.

## Fatta quando

Verifiche di `specs/README.md` verdi e `cargo mutants` sul modulo senza mutanti sopravvissuti, salvo esclusioni motivate nel resoconto.
