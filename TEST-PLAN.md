# LOCAL-DICT-AI: test design

Companion to `PLAN.md`. It comes from the adversarial review of the plan: every problem found there has here the test that catches it. A real microphone, system permissions and start at login do not run in CI, so the suite is built around deterministic substitutes.

## Principles

- No real waits in the fast tests: time advances with the samples of the scripted audio source.
- The logic lives in pure modules (normalizer, matcher, segmenter, state machine) tested by properties; real sockets, pipes and processes have few tests, with generous deadlines.
- Every fault has a written expected behaviour: partial text returned, exit code, microphone closed, daemon reusable.
- The suite itself is verified with mutation testing.
- The tests are calibrated on the intended use: listening sessions of 15–20 seconds, at most a few minutes. There are no specific tests for longer sessions; the duration cap is covered only as a rule (`max_duration_*`).

## Seams required by M1

| Seam | What it is for |
|---|---|
| Session core as a pure state machine | Property tests on event sequences, without I/O |
| Injected `Clock`; session timeouts in audio samples | Timeouts, idle and watchdog without real waits |
| Scripted `AudioSource`: WAV plus faults at a given offset | Lost device, stall, permission denied |
| `Vad` trait: scripted probabilities or real Silero | Deterministic segmentation |
| Scripted `Engine`: text per segment, delay, error, block until cancellation | Engine faults and races |
| In-memory transport in addition to real socket and pipe | Protocol without an operating system |
| `LOCAL_DICT_AI_HOME` and replaceable base URL of the downloader | Test isolation and local download server |
| `ServiceManager` and `PermissionProbe` behind traits | Service and permission logic without launchd or registry |
| Daemon startable in the foreground with socket, engine and source chosen from the command line | Black-box tests on the real binaries |

## Level 1: pure modules (macOS and Windows; on every push)

### Property tests

**Normalizer** (arbitrary Unicode strings)
- Idempotent.
- Produces only `[a-z0-9 ]` with single spaces.
- Does not change when punctuation or uppercase letters are added.
- Never panics.

**Matcher** (words, keyword, random partition into segments with close reason)
- The stop fires if and only if a segment closed by silence ends with the keyword on a word boundary.
- It never fires on a forced cut.
- The outcome does not depend on the previous segments.
- The concatenation of the emitted segments is equal to the final text.
- Without `--keep-keyword` the final text is the stream minus the keyword.

**Segmenter** (sequences of VAD probabilities and parameters)
- Segments ordered and disjoint.
- Every speech frame covered only once, forced cuts included.
- Length within the cap.
- Identical result for any chunking of the input blocks.

**State machine** (random sequences of listen, stop, cancel, removal of a model, disconnection, segment closed, successful or failed decode, source fault, timer, idle, successful or failed load, shutdown)
- At most one active session.
- Microphone open only with an active session.
- Every `listen` receives exactly one terminal outcome and nothing afterwards.
- Never an unload of the model with a session active.
- Never the deletion of the file of a model used by the session, nor before the unload if the model is in memory or loading.
- It always returns to idle with the buffers freed.

**Protocol codec**
- Round trip.
- Arbitrary bytes and huge lines cause neither panic nor unbounded memory.
- Invariance to chunking.

**Download**
- For every point of interruption and resume, either the final file has the right hash or it does not exist.

### Named cases

| Area | Test |
|---|---|
| Short segments | `short_keyword_segment_after_pause_emits_no_duplicate_text` |
| Stop | `keyword_at_tail_of_forced_cut_does_not_stop`; `keyword_mid_sentence_does_not_stop`; `keyword_split_by_pause_does_not_stop_and_stays_in_text`; `jsonl_segments_concat_equals_end_text` |
| Keyword | `keyword_empty_after_normalization_is_usage_error`; `apostrophe_and_hyphen_normalize_to_space`; `diacritics_fold_matches_both_ways`; `keyword_boost_off_by_default` |
| Cut at 30 s | `forced_cut_picks_latest_vad_minimum_in_last_5s`; `forced_cut_has_no_overlap` |
| Exit code | `exit_code_matrix` table (every `stop_reason` × empty text or not × format); `keyword_only_utterance_exits_0_with_empty_text`; `noise_only_session_exits_1`; `max_duration_exits_7_with_partial_text` |
| Timeout | `max_duration_default_applies_without_flag`; `no_speech_timeout_fires_in_audio_time`; `no_speech_timer_disarms_only_on_nonempty_text`; `silence_timeout_counts_from_the_end_of_the_speech`; `noise_neither_starts_nor_restarts_the_silence_timeout`; `silence_decision_waits_for_the_text_of_a_segment_in_progress` |
| Limits together | `the_text_decides_which_of_the_three_timeouts_comes_first`; `the_earlier_of_silence_and_max_duration_wins_in_the_same_block`; `stop_cancel_and_faults_win_over_a_silence_still_to_be_decided` |
| Idle | `idle_fire_during_listen_start_never_unloads_in_session`; `idle_zero_disables_unload` |
| Hallucinations | `blocklisted_hallucination_segment_is_dropped` (if spike 3 introduces the list) |
| Joining | `segment_join_punctuation` reference file |
| Language | `default_language_from_config_reaches_engine` |

## Level 2: black-box daemon and CLI (macOS ARM and Windows x64; on every push)

Real binaries, scripted engine and source, real socket and pipe.

### Session and concurrency

- `n_simultaneous_listens_exactly_one_ready_rest_busy`: 8 clients released by a barrier, 200 iterations. Expected: only one `ready`, seven exit 4, no exit 3, source opened once.
  - Variant with the model load held back.
  - Variant in which the winner disconnects immediately: at the end the daemon is idle and a new `listen` succeeds.
- `stop_with_stale_session_id_is_rejected`; `stop_without_session_exits_9`; `cancel_by_session_id_frees_orphan_session`.
- `ready_emitted_on_first_chunk_not_on_model_load`; `speech_during_model_load_is_transcribed`; `slow_first_chunk_delays_ready`.
- `permission_not_determined_exits_5_without_opening`.
- `blocked_client_is_cancelled_after_write_timeout_and_audio_keeps_flowing`.
- `stdout_closed_by_consumer_is_silent_cancel`, also without events arriving; `ctrl_c_cancels_and_exits_130` (on Windows with Ctrl+Break, which goes through the same handler).
- `silence_timeout_ends_the_session_with_its_text`, with a longer silence before the speech; `limits_that_expire_together_are_decided_by_the_text`.
- `--cancel-on-stdin-eof`: `end_of_stdin_cancels_the_session`, after more data than a pipe holds; `stdin_closed_from_the_start_cancels_at_once`, with null device, file and pipe; `killed_caller_cancels_the_session`; `open_stdin_does_not_hold_the_end_of_the_session`; `stdin_is_not_read_without_the_option`; on Windows also `console_does_not_hold_the_end_of_the_session` and `ctrl_z_in_the_console_cancels_the_session`.
- Idle: `idle_time_comes_from_the_configuration_and_zero_disables_it`; `session_that_starts_as_the_model_expires_loads_it_again`; `idle_time_starts_when_a_load_without_a_session_ends`; `clock_jump_forward_unloads_an_idle_model_and_does_not_touch_a_session`, which stands in for suspension.
- `stop_in_the_middle_of_a_sentence_returns_it`; `session_cancelled_before_the_opening_does_not_open_the_microphone`.
- `slow_closing_of_the_microphone_holds_the_next_opening_but_not_the_text`; `audio_is_freed_as_soon_as_no_segment_can_need_it`.
- Shutdown: `listen_that_arrives_during_the_shutdown_is_refused_as_not_started` and `clients_in_the_queue_at_the_shutdown_get_an_answer` (exit 3); the current session ends with exit 70 and partial text.

### Fault injection

| Fault | When | Expected |
|---|---|---|
| Lost device | At sample N | Exit 8 with partial text, microphone closed, daemon reusable |
| Source stall | With a session open | Error within the threshold |
| Permission denied | At opening | Exit 5 |
| Source panic | When closing the microphone | Text returned, next session regular |
| Engine that hangs | While decoding | `cancel` returns within a measured time limit |
| Engine that errors or panics | On segment N | The segments before N reach the caller |
| Model load failed | At session start | Exit 6 |
| Daemon killed | While loading, listening, decoding, closing | The CLI does not stay hanging, prints the segments received, exit 70; a new daemon restarts clean |
| CLI killed | In every state | Microphone closed within one second, on named pipes too |
| Download interrupted | Connection closed halfway, 416 response, disk full, wrong hash | No corrupted final file |
| Clock jumping forward | While inactive and with a session open | Same behaviour on both systems |

### Single instance, security, life cycle

- `stale_socket_file_is_recovered`; `two_daemons_race_exactly_one_survives`.
- `socket_dir_is_0700_and_socket_0600`; `existing_0755_dir_is_tightened_at_startup` (macOS).
- `pipe_created_with_reject_remote_and_first_instance`; `concurrent_clients_never_see_pipe_busy` (Windows).
- Automatic start: `autostart_from_cli_in_job`, in a job that can be left and in one that does not allow it (Windows); `stdout_pipe_reaches_eof_after_autostart`; `n_simultaneous_autostarts_one_daemon`; `daemon_that_ends_at_once_exits_3_with_the_reason`; `only_some_commands_start_the_daemon`. macOS only: `without_installation_nothing_starts`; `installed_daemon_is_not_used_with_the_home_variable`; `autostart_during_a_shutdown_starts_another_daemon`; `missing_program_is_an_error_until_installed_again`.
- Service: `start_stop_and_restart`; `stop_ends_the_session_with_its_text`; `hung_daemon_is_terminated`; `hung_daemon_is_terminated_even_if_nobody_can_connect` and `stop_does_not_touch_a_process_that_is_not_the_daemon` (Windows); `install_can_be_repeated_and_uninstall_leaves_the_data`, from a folder with spaces; `plist_has_not_changed` (macOS). They use the real registry and launchd, with names of their own: they are `#[ignore]` and run in CI.
- `listen_without_vad_model_reports_which_model`.
- Microphone choice: `default_device_is_system_default_at_session_start`; `devices_list_marks_system_default`; `explicit_device_by_id_or_name_is_used`; `explicit_missing_device_exits_5`; `configured_missing_device_falls_back_to_system_default`, which then connects the device without a restart; `ambiguous_name_exits_5_with_the_ids`; `configured_device_that_does_not_open_is_an_error`; `explicit_device_that_disappears_before_the_opening_exits_5`; `configured_device_that_disappears_before_the_opening_falls_back`. All of them check the device reported by `ready`.
- Slow microphone list: `slow_list_blocks_nothing_else`; `session_cancelled_during_a_slow_list_does_not_open_the_microphone`; `list_that_never_ends_does_not_hold_the_shutdown`.
- `rm_loaded_model_unloads_first`; `rm_during_session_is_busy`; `concurrent_pull_same_id_single_writer`; `relative_model_path_resolved_by_cli`; `hash_mismatch_leaves_no_final_file`.
- `pull_does_not_block_a_session`; `shutdown_during_pull_is_prompt_and_resumable`; `interrupted_pull_is_resumed_by_the_next_one`; `client_that_does_not_read_does_not_hold_its_download`; `setting_the_model_changes_nothing_else`.
- Language, vocabulary and GPU: `language_option_wins_over_the_configuration`; `vocabularies_add_up_with_the_options_first`; `unsupported_vocabulary_is_ignored_and_reported_once`; `unsupported_language_exits_6_and_keeps_the_model`; `language_is_ignored_by_the_models_that_detect_it`; `excessive_vocabularies_exit_2`; `log_has_no_vocabulary_even_when_debugging`; `status_tells_where_the_model_is_loaded`; `missing_gpu_exits_6_and_lists_the_others`.
- `doctor`: `doctor_with_nothing_wrong_exits_0_and_opens_nothing`; `each_problem_has_its_remedy_and_the_exit_code_of_listen`; `problems_do_not_hide_each_other`; `doctor_compares_the_configuration_with_the_one_in_use`; `doctor_without_a_daemon_tells_the_rest_and_writes_nothing`; `doctor_ends_with_a_hung_daemon_and_tells_the_rest`; `doctor_with_a_daemon_of_another_version_tells_the_rest`; `doctor_ends_when_the_audio_system_does_not_answer`. The vocabulary is configured in all of them, and must not appear.
  - With the real registry or launchd, `#[ignore]` and in CI: `doctor_tells_what_starts_at_login_and_changes_nothing` (Windows); `doctor_changes_nothing`, `doctor_tells_what_is_wrong_with_the_installation` (macOS).
  - Permission on macOS, with a script in place of TCC: `consent_during_doctor_restarts_the_daemon`; `refusal_during_doctor_exits_5_and_tells_where_to_change_it`; `doctor_interrupted_during_the_request_leaves_nothing`; `request_that_cannot_be_made_is_reported`; `doctor_for_a_program_never_asks`; `doctor_finds_a_daemon_older_than_the_permission`.
- `update`, with a local server: `check_compares_with_the_latest_release_and_changes_nothing`; `unusable_descriptions_of_a_release_exit_6`; `releases_come_from_no_other_computer`; `unusable_packages_change_nothing` and `update_does_not_end_a_dictation` (Windows). With the real replacement, `#[ignore]` and in CI: `update_replaces_the_programs_and_restarts_the_daemon`, `update_that_does_not_start_goes_back` (Windows); `update_replaces_the_bundle_and_goes_back_if_it_does_not_start`, which also checks that the signature stays the same (macOS).
- `guardian_removes_only_the_jobs_of_its_test` (macOS): the cleanup of the service tests must never call `launchctl bootout` without a job name, because it would close the user's session.
- `protocol_version_mismatch_exit_3`; `restart_works_against_older_protocol`.
- Snapshot of the JSON schema of every query command.

### Output encoding on Windows

- `text_stdout_to_pipe_is_utf8_under_cp850_cp1252_and_no_console`: the scripted engine emits "perché è già più così, città 😀"; the raw bytes are compared with the expected UTF-8, without BOM. Three variants: code page 850, code page 1252, process without a console. Same check for `jsonl` and stderr.
- `accented_keyword_argument_roundtrip_on_windows`: `--stop-keyword "così è"` reaches the matcher intact.

### Compiling the real engine

- Build with the real engine (Metal on Mac, CPU on Windows) and a smoke test without a model.
- On request: clean Vulkan build on Windows with the SDK pinned and verified by hash. It runs nothing: the runners have no GPU.

## Level 3: real model, only on the user's machines

Enabled by `LOCAL_DICT_AI_REAL_MODELS=<dir>`, and with one's own recording by `LOCAL_DICT_AI_REAL_WAV=<file.wav>`, mandatory where the macOS Italian voice is missing; launched by hand with a script that saves a report per milestone, on Mac and on PC-HOME (CPU and GPU).

### Corpus

The corpus is the user's voice: it goes neither into the repo nor onto hosted runners.

- About 20–30 minutes of real dictation in Italian with English terms, in passages of 15–20 s, each closed by the keyword, plus two or three passages of 2–3 minutes. The negative corpus is the same audio with the tails cut off.
- Minimum of real recordings:
  - 60 keywords, at least 20 per form (spoken alone after a pause; at the tail of the sentence);
  - recorded with the system's default microphone, in two distinct sessions; if the user also uses a second microphone, at least 20 with that one too;
  - 10 sentences with the keyword in the middle;
  - 10 near-keywords ("alla fine della dettatura", "fine settimana");
  - 5–10 keywords with internal hesitation;
  - noise clips without speech (cough, keyboard).
- The synthetic variants (pauses from 300 to 1200 ms, noise, gain) and the TTS voices serve to test the silence threshold and the normalization. They do not count in the estimate of missed stops: the same recording pasted after ten different clips is a single trial.

### Criteria, set after spike 3

- Missed stops: at most x out of n real keywords.
- False stops: zero on the negative corpus, on the sentences with the keyword in the middle and on the near-keywords.
- No invented text on the noise clips.
- WER within tolerance per model.
- Latencies, which for short listening sessions are the main measure: p95 of the stop delay; time between `listen` and `ready` with a warm and a cold model.
- Endurance: 200 consecutive short sessions and 200 load, transcribe, unload cycles, with stable memory; GPU usable after suspension.

## Verification of the suite: mutation testing

- `cargo-mutants` only on normalizer, matcher, segmenter and state machine.
- Criterion: zero uncaught mutants, except for a list of exclusions in which each one has a written reason. Numeric guard: at least 90% of the valid mutants caught.
- Frequency: at the end of a milestone and weekly.

## Manual checklist

1. macOS: the permission prompt is attributed to the bundle (`launchctl procinfo`) and the permission survives a reboot, a new build and replacement of the bundle.
2. Revoking the permission with the daemon running: exit 5.
3. Start at login on both systems; the daemon restarts after being killed.
4. Real dictation with stop on keyword with the system's default microphone; then with another device chosen with `--device`, and changing the system default between one session and the next.
5. Unplug the device and suspend the machine with a session open.
6. Windows: microphone privacy switch turned off; Smart App Control with unsigned binaries; chosen GPU shown by `doctor`.
7. Updating the binaries with the daemon running.
8. Windows, `scripts/windows/build.ps1` with temporary `LOCAL_DICT_AI_HOME` and `-Destination`, without touching the registry: `install` twice, with the daemon of another folder running; `update` with a `local-dict-ai-daemon.exe` that does not start and with a wrong `config.toml`, then `rollback`; `update` and `uninstall` with a dictation in progress; at the end only the data remains.
9. `local-dict-ai update` from a real release, on both systems; on macOS the microphone permission must stay.
10. Examples from `docs/integration.md` run against the scripted daemon.

## What runs where

| Where | What |
|---|---|
| Hosted macOS ARM and Windows x64, on every push | clippy, level 1 and level 2; fmt on macOS |
| Hosted, weekly or on request | Clean Vulkan build, mutation testing, properties with many cases |
| Only the user's machines | Level 3 and manual checklist |

- The repo is public: standard hosted runners are free (from the GitHub documentation cited by the reviewer, not rechecked).
- The user's machines are the development Mac (M4 Pro) and PC-HOME, reachable from T3 Code. Levels 1 and 2 also run on both during development, without waiting for CI.
- The voice corpus and the GGUFs stay outside the repo, in a directory given by an environment variable.

## Exit criteria per milestone

| Milestone | Tests that come in | Exit criterion |
|---|---|---|
| M0 | Corpus and measurement scripts | Numeric thresholds set; plan B of spike 1 written; spike 2 measurements collected |
| M1 | Seams; complete level 1; level 2 on session, concurrency, faults, single instance, socket permissions, UTF-8 | CI green on both systems; mutation testing criterion; level 3 above threshold with Parakeet; items 1, 4, 5 of the checklist |
| M2 | Model life cycle, download properties, GPU selection | Level 3 on the four models, on CPU and GPU |
| M3 | Automatic start, protocol version, JSON schema of the commands | Items 2, 3, 6, 7 of the checklist |
| M4 | Idle unload with a fake clock, `--silence-timeout`, `--cancel-on-stdin-eof` | CI green; level 3 repeated |
| M5 | Items 8 to 10 of the checklist | Complete checklist on the delivered binaries |
