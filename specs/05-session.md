# 05: session state machine

Ownership: `crates/ldict-core/src/session.rs` (it may be split into submodules under `session/`). The module documentation is the contract.

## Tests

- Property tests over random input sequences, including late inputs, duplicates and inputs with non-current numbers, which check all the invariants listed in the module and those of `TEST-PLAN.md`.
- The generator must actually reach the interesting states (draining, loading in progress, model change): prove it by counting the visits, do not assume it.
- Named cases: `max_duration_default_applies_without_flag`, `max_duration_exits_7_with_partial_text`, `no_speech_timeout_fires_in_audio_time`, `no_speech_timer_disarms_only_on_nonempty_text`, `keyword_only_utterance_exits_0_with_empty_text`, `noise_only_session_exits_1`, `idle_fire_during_listen_start_never_unloads_in_session`, `idle_zero_disables_unload`, `jsonl_segments_concat_equals_end_text`, `short_keyword_segment_after_pause_emits_no_duplicate_text`, `stop_with_stale_session_id_is_rejected`.

## Done when

Checks of `specs/README.md` green and `cargo mutants` on the module with no surviving mutants, except for exclusions justified in the report.
