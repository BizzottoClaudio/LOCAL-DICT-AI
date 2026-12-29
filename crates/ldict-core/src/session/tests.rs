//! Named cases. Each one plays the part of the daemon by hand.

use ldict_proto::ExitCode;

use super::*;

const MODEL: &str = "/models/a.gguf";
const LISTENER: ClientId = ClientId(1);
const OTHER: ClientId = ClientId(2);
const RUN: RunId = RunId(0);
const LOAD: LoadId = LoadId(0);
const HOUR: Duration = Duration::from_secs(60 * 60);

/// Samples in this many milliseconds.
fn ms(ms: u64) -> u64 {
    ms * 16
}

fn secs(secs: u64) -> u64 {
    ms(secs * 1000)
}

fn listen_from(client: ClientId) -> Listen {
    Listen {
        client,
        client_pid: 77,
        session_id: SessionId("s1".into()),
        started_at: Duration::from_secs(9),
        model: MODEL.into(),
        max_duration: None,
        no_speech_timeout: None,
        silence_timeout: None,
    }
}

fn listen() -> Listen {
    listen_from(LISTENER)
}

fn device() -> DeviceInfo {
    DeviceInfo {
        id: "mic0".into(),
        name: "Built-in".into(),
    }
}

fn started(run: RunId) -> Input {
    Input::AudioStarted {
        run,
        device: device(),
    }
}

fn advanced(captured_samples: u64) -> Input {
    Input::AudioAdvanced {
        run: RUN,
        captured_samples,
    }
}

fn opened() -> Input {
    Input::SegmentOpened { run: RUN }
}

fn closed(segment: u64) -> Input {
    closed_at(segment, 0)
}

/// The speech of the segment ends at this sample.
fn closed_at(segment: u64, speech_end: u64) -> Input {
    Input::SegmentClosed {
        run: RUN,
        segment: SegmentId(segment),
        close_reason: CloseReason::Silence,
        gap_ms: 100 + segment,
        speech_end,
    }
}

fn decoded(segment: u64, text: &str, keyword: Option<&str>) -> Input {
    Input::SegmentDecoded {
        run: RUN,
        segment: SegmentId(segment),
        text: text.into(),
        keyword: keyword.map(Into::into),
    }
}

fn decode_failed(segment: u64) -> Input {
    Input::DecodeFailed {
        load: LOAD,
        run: RUN,
        segment: SegmentId(segment),
        message: "boom".into(),
    }
}

fn audio_closed() -> Input {
    Input::AudioClosed { run: RUN }
}

fn audio_failed() -> Input {
    Input::AudioFailed {
        run: RUN,
        message: "device lost".into(),
    }
}

fn open_failed() -> Input {
    Input::AudioOpenFailed {
        run: RUN,
        error_kind: ErrorKind::MicDenied,
        message: "denied".into(),
    }
}

fn loaded() -> Input {
    Input::ModelLoaded { load: LOAD }
}

fn load_failed() -> Input {
    Input::ModelLoadFailed {
        load: LOAD,
        message: "no such file".into(),
    }
}

fn stop(session_id: Option<&str>) -> Input {
    Input::Stop {
        client: OTHER,
        session_id: session_id.map(|id| SessionId(id.into())),
    }
}

fn cancel(session_id: Option<&str>) -> Input {
    Input::Cancel {
        client: OTHER,
        session_id: session_id.map(|id| SessionId(id.into())),
    }
}

fn replied(result: Result<(), ErrorKind>) -> Effect {
    Effect::Reply {
        client: OTHER,
        result,
    }
}

fn sent(event: ListenEvent) -> Effect {
    Effect::Send {
        client: LISTENER,
        event,
    }
}

fn segment_sent(segment: u64, text: &str) -> Effect {
    sent(ListenEvent::Segment {
        text: text.into(),
        close_reason: CloseReason::Silence,
        gap_ms: 100 + segment,
    })
}

fn decode(segment: u64) -> Effect {
    Effect::Decode {
        run: RUN,
        segment: SegmentId(segment),
        close_reason: CloseReason::Silence,
    }
}

const STOP_CAPTURE: Effect = Effect::StopCapture { run: RUN };
const RELEASE: Effect = Effect::Release { run: RUN };

fn armed(idle: u64) -> Effect {
    Effect::ArmIdleTimer {
        idle: IdleId(idle),
        after: HOUR,
    }
}

/// The effects that end the session and keep its loaded model.
fn over(text: &str, reason: StopReason) -> Vec<Effect> {
    vec![end(LISTENER, text.into(), reason), RELEASE, armed(0)]
}

fn keyword(keyword: &str) -> StopReason {
    StopReason::Keyword {
        keyword: keyword.into(),
    }
}

/// The error kind of the `End` among these effects, and its text.
fn failure(effects: &[Effect]) -> (ErrorKind, &str) {
    match the_end(effects) {
        End {
            text,
            reason: StopReason::Error { error_kind, .. },
        } => (*error_kind, text),
        other => panic!("not a failure: {other:?}"),
    }
}

fn the_end(effects: &[Effect]) -> &End {
    let mut ends = effects.iter().filter_map(|effect| match effect {
        Effect::Send {
            event: ListenEvent::End(end),
            ..
        } => Some(end),
        _ => None,
    });
    let end = ends.next().expect("no End");
    assert_eq!(ends.next(), None);
    end
}

fn machine() -> Machine {
    Machine::new(SessionConfig::default())
}

/// A session capturing audio with its model loaded.
fn listening(listen: Listen) -> Machine {
    let mut machine = machine();
    machine.handle(Input::Listen(listen));
    machine.handle(started(RUN));
    machine.handle(loaded());
    machine
}

/// A session that has emitted `texts` and has nothing else to decode.
fn dictated(listen: Listen, texts: &[&str]) -> Machine {
    let mut machine = listening(listen);
    for (segment, text) in (0..).zip(texts) {
        machine.handle(opened());
        machine.handle(closed(segment));
        machine.handle(decoded(segment, text, None));
    }
    machine
}

fn model_state(machine: &Machine) -> ModelState {
    machine.snapshot().model
}

// Start of a session.

#[test]
fn capture_and_load_start_together() {
    let mut machine = machine();
    assert_eq!(
        machine.snapshot(),
        Snapshot {
            session: None,
            model: ModelState::Unloaded,
        }
    );

    assert_eq!(
        machine.handle(Input::Listen(listen())),
        [
            Effect::OpenAudio { run: RUN },
            Effect::LoadModel {
                load: LOAD,
                model: MODEL.into(),
            },
        ]
    );
    assert_eq!(
        machine.snapshot(),
        Snapshot {
            session: Some(ActiveSession {
                session_id: SessionId("s1".into()),
                client_pid: 77,
                started_at: Duration::from_secs(9),
            }),
            model: ModelState::Loading,
        }
    );

    let ready = sent(ListenEvent::Ready {
        session_id: SessionId("s1".into()),
        device: device(),
    });
    assert_eq!(machine.handle(started(RUN)), [ready]);
    assert_eq!(machine.handle(started(RUN)), []);
    assert_eq!(machine.handle(loaded()), [sent(ListenEvent::ModelReady)]);
    assert_eq!(machine.handle(loaded()), []);
    assert_eq!(model_state(&machine), ModelState::Loaded);
}

#[test]
fn speech_during_model_load_is_decoded_in_order_once_loaded() {
    let mut machine = machine();
    machine.handle(Input::Listen(listen()));
    machine.handle(started(RUN));
    assert_eq!(machine.handle(closed(0)), []);
    assert_eq!(machine.handle(closed(1)), []);
    // Nobody asked for this text yet.
    assert_eq!(machine.handle(decoded(0, "ciao", None)), []);
    assert_eq!(machine.handle(decode_failed(0)), []);

    assert_eq!(
        machine.handle(loaded()),
        [sent(ListenEvent::ModelReady), decode(0), decode(1)]
    );
    assert_eq!(machine.handle(closed(2)), [decode(2)]);
}

#[test]
fn loaded_model_is_reused() {
    let mut machine = dictated(listen(), &["ciao"]);
    machine.handle(cancel(None));
    assert_eq!(
        machine.handle(Input::Listen(listen())),
        [
            Effect::OpenAudio { run: RunId(1) },
            sent(ListenEvent::ModelReady),
        ]
    );
}

#[test]
fn load_survives_its_session_and_serves_the_next_one() {
    let mut machine = machine();
    machine.handle(Input::Listen(listen()));
    // Nothing is loaded, so there is no idle timer to arm.
    let effects = machine.handle(cancel(None));
    assert_eq!(failure(&effects), (ErrorKind::Cancelled, ""));
    assert_eq!(effects.last(), Some(&RELEASE));
    assert_eq!(model_state(&machine), ModelState::Loading);

    assert_eq!(
        machine.handle(Input::Listen(listen())),
        [Effect::OpenAudio { run: RunId(1) }]
    );
    assert_eq!(machine.handle(loaded()), [sent(ListenEvent::ModelReady)]);
}

#[test]
fn load_without_a_session_arms_the_idle_timer() {
    let mut machine = machine();
    machine.handle(Input::Listen(listen()));
    machine.handle(cancel(None));
    let stale = Input::ModelLoaded { load: LoadId(1) };
    assert_eq!(machine.handle(stale), []);
    assert_eq!(model_state(&machine), ModelState::Loading);

    assert_eq!(machine.handle(loaded()), [armed(0)]);
    assert_eq!(model_state(&machine), ModelState::Loaded);
}

#[test]
fn failed_load_without_a_session_leaves_no_model() {
    let mut machine = machine();
    machine.handle(Input::Listen(listen()));
    machine.handle(cancel(None));
    let stale = Input::ModelLoadFailed {
        load: LoadId(1),
        message: "late".into(),
    };
    assert_eq!(machine.handle(stale), []);
    assert_eq!(model_state(&machine), ModelState::Loading);

    assert_eq!(machine.handle(load_failed()), []);
    assert_eq!(model_state(&machine), ModelState::Unloaded);
}

#[test]
fn another_model_is_loaded_and_the_answer_of_the_first_load_is_ignored() {
    let other = || {
        Input::Listen(Listen {
            model: "/models/b.gguf".into(),
            ..listen()
        })
    };
    let load = |load| Effect::LoadModel {
        load: LoadId(load),
        model: "/models/b.gguf".into(),
    };

    // While the first is loading.
    let mut machine = machine();
    machine.handle(Input::Listen(listen()));
    machine.handle(cancel(None));
    assert_eq!(
        machine.handle(other()),
        [Effect::OpenAudio { run: RunId(1) }, load(1)]
    );
    assert_eq!(machine.handle(loaded()), []);
    assert_eq!(machine.handle(load_failed()), []);
    assert_eq!(model_state(&machine), ModelState::Loading);
    assert_eq!(
        machine.handle(Input::ModelLoaded { load: LoadId(1) }),
        [sent(ListenEvent::ModelReady)]
    );

    // While the first is loaded.
    let mut machine = listening(listen());
    machine.handle(cancel(None));
    assert_eq!(
        machine.handle(other()),
        [Effect::OpenAudio { run: RunId(1) }, load(1)]
    );
    assert_eq!(model_state(&machine), ModelState::Loading);
}

#[test]
fn second_listen_is_refused_even_while_draining() {
    let mut machine = listening(listen());
    let refused = [end(
        OTHER,
        String::new(),
        error(ErrorKind::Busy, "another session is in progress".into()),
    )];
    assert_eq!(machine.handle(Input::Listen(listen_from(OTHER))), refused);
    machine.handle(stop(None));
    assert_eq!(machine.handle(Input::Listen(listen_from(OTHER))), refused);

    // The refused client is not the one of the session.
    assert_eq!(machine.handle(Input::ClientGone { client: OTHER }), []);
    assert!(machine.snapshot().session.is_some());
}

// Stop and cancel.

#[test]
fn stop_returns_the_text_of_the_segment_that_was_open() {
    let mut machine = dictated(listen(), &["Ciao."]);
    machine.handle(opened());
    assert_eq!(machine.handle(stop(None)), [replied(Ok(())), STOP_CAPTURE]);
    // It is accepted again, and changes nothing.
    assert_eq!(machine.handle(stop(None)), [replied(Ok(()))]);
    assert_eq!(machine.handle(closed(1)), [decode(1)]);
    assert_eq!(machine.handle(audio_closed()), []);

    let mut expected = vec![segment_sent(1, "Come va?")];
    expected.extend(over("Ciao. Come va?", StopReason::Stop));
    assert_eq!(machine.handle(decoded(1, "Come va?", None)), expected);
    assert_eq!(machine.snapshot().session, None);
}

#[test]
fn stop_waits_for_the_capture_to_close() {
    let mut machine = dictated(listen(), &["ciao"]);
    machine.handle(closed(1));
    machine.handle(stop(None));
    // Everything known is decoded, but one more segment may come.
    assert_eq!(
        machine.handle(decoded(1, "mondo", None)),
        [segment_sent(1, "mondo")]
    );
    assert_eq!(
        machine.handle(audio_closed()),
        over("ciao mondo", StopReason::Stop)
    );
}

#[test]
fn stop_does_not_wait_for_a_model_that_has_nothing_to_decode() {
    let mut machine = machine();
    machine.handle(Input::Listen(listen()));
    machine.handle(stop(None));
    assert_eq!(
        machine.handle(audio_closed()),
        [end(LISTENER, String::new(), StopReason::Stop), RELEASE]
    );
    assert_eq!(model_state(&machine), ModelState::Loading);
}

#[test]
fn stop_with_stale_session_id_is_rejected() {
    let rejected = [replied(Err(ErrorKind::NoSession))];
    let mut machine = machine();
    assert_eq!(machine.handle(stop(None)), rejected);
    assert_eq!(machine.handle(cancel(None)), rejected);
    assert_eq!(machine.handle(stop(Some("s1"))), rejected);

    machine.handle(Input::Listen(listen()));
    assert_eq!(machine.handle(stop(Some("s0"))), rejected);
    assert_eq!(machine.handle(cancel(Some("s0"))), rejected);
    assert!(machine.snapshot().session.is_some());

    assert_eq!(
        machine.handle(stop(Some("s1"))),
        [replied(Ok(())), STOP_CAPTURE]
    );
}

#[test]
fn cancel_discards_the_text_in_any_phase() {
    for draining in [false, true] {
        let mut machine = dictated(listen(), &["ciao"]);
        machine.handle(closed(1));
        if draining {
            machine.handle(stop(None));
        }
        let effects = machine.handle(cancel(Some("s1")));
        assert_eq!(effects[0], replied(Ok(())));
        assert_eq!(failure(&effects), (ErrorKind::Cancelled, ""));
        assert_eq!(effects[2..], [RELEASE, armed(0)]);
        assert_eq!(the_end(&effects).exit_code(), ExitCode::Cancelled);

        // The engine answers too late.
        assert_eq!(machine.handle(decoded(1, "mondo", None)), []);
        assert_eq!(model_state(&machine), ModelState::Loaded);
    }
}

#[test]
fn losing_the_client_cancels_its_session() {
    let mut machine = dictated(listen(), &["ciao"]);
    assert_eq!(machine.handle(Input::ClientGone { client: OTHER }), []);
    let effects = machine.handle(Input::ClientGone { client: LISTENER });
    assert_eq!(failure(&effects), (ErrorKind::Cancelled, ""));
    assert_eq!(effects[1..], [RELEASE, armed(0)]);
}

#[test]
fn shutdown_returns_the_partial_text_and_refuses_later_sessions() {
    let mut machine = dictated(listen(), &["ciao"]);
    let effects = machine.handle(Input::Shutdown);
    assert_eq!(failure(&effects), (ErrorKind::Internal, "ciao"));
    assert_eq!(effects[1..], [RELEASE, armed(0)]);

    let refusal = machine.handle(Input::Listen(listen()));
    assert_eq!(refusal.len(), 1);
    assert_eq!(failure(&refusal), (ErrorKind::DaemonUnreachable, ""));
    assert_eq!(the_end(&refusal).exit_code(), ExitCode::Unavailable);
    assert_eq!(machine.snapshot().session, None);

    // The model is still accounted for.
    assert_eq!(machine.handle(Input::Shutdown), []);
    assert_eq!(model_state(&machine), ModelState::Loaded);
    assert_eq!(
        machine.handle(Input::IdleElapsed { idle: IdleId(0) }),
        [Effect::UnloadModel]
    );
}

// Keyword.

#[test]
fn keyword_only_utterance_exits_0_with_empty_text() {
    let mut machine = listening(listen());
    machine.handle(closed(0));
    let effects = machine.handle(decoded(0, "", Some("fine dettatura")));
    assert_eq!(effects, over("", keyword("fine dettatura")));
    assert_eq!(the_end(&effects).exit_code(), ExitCode::Success);
}

#[test]
fn keyword_drops_the_later_segments() {
    let mut machine = listening(listen());
    machine.handle(closed(0));
    machine.handle(closed(1));
    let mut expected = vec![segment_sent(0, "ciao")];
    expected.extend(over("ciao", keyword("fine")));
    assert_eq!(machine.handle(decoded(0, "ciao", Some("fine"))), expected);
    assert_eq!(machine.handle(decoded(1, "mondo", None)), []);
}

#[test]
fn keyword_found_while_draining_replaces_the_reason() {
    for cause in [stop(None), advanced(secs(300)), audio_failed()] {
        let mut machine = listening(listen());
        machine.handle(closed(0));
        machine.handle(cause);
        let effects = machine.handle(decoded(0, "", Some("fine")));
        assert_eq!(effects, over("", keyword("fine")));
        assert_eq!(the_end(&effects).exit_code(), ExitCode::Success);
    }
}

#[test]
fn short_keyword_segment_after_pause_emits_no_duplicate_text() {
    let mut machine = dictated(listen(), &["Ciao a tutti."]);
    machine.handle(opened());
    assert_eq!(machine.handle(closed(1)), [decode(1)]);
    // Only the end: the text that was already emitted is not repeated.
    assert_eq!(
        machine.handle(decoded(1, "", Some("fine"))),
        over("Ciao a tutti.", keyword("fine"))
    );
}

#[test]
fn jsonl_segments_concat_equals_end_text() {
    let mut machine = listening(listen());
    let mut effects = Vec::new();
    for (segment, text) in (0..).zip(["Uno.", "", "due,", "tre", ""]) {
        machine.handle(closed(segment));
        effects.extend(machine.handle(decoded(segment, text, None)));
    }
    // Neither duplicates nor segments closed twice count.
    effects.extend(machine.handle(decoded(3, "tre", None)));
    effects.extend(machine.handle(closed(3)));
    effects.extend(machine.handle(closed(5)));
    effects.extend(machine.handle(decoded(5, "quattro", Some("fine"))));

    let segments: Vec<&str> = effects
        .iter()
        .filter_map(|effect| match effect {
            Effect::Send {
                event: ListenEvent::Segment { text, .. },
                ..
            } => Some(text.as_str()),
            _ => None,
        })
        .collect();
    assert_eq!(segments, ["Uno.", "due,", "tre", "quattro"]);
    assert_eq!(the_end(&effects).text, "Uno. due, tre quattro");
}

// Timeouts.

#[test]
fn max_duration_default_applies_without_flag() {
    let mut machine = listening(listen());
    assert_eq!(machine.handle(advanced(secs(300) - 1)), []);
    assert_eq!(machine.handle(advanced(secs(300))), [STOP_CAPTURE]);

    let mut machine = Machine::new(SessionConfig {
        default_max_duration: Duration::from_secs(10),
        ..SessionConfig::default()
    });
    machine.handle(Input::Listen(listen()));
    assert_eq!(machine.handle(advanced(secs(10) - 1)), []);
    assert_eq!(machine.handle(advanced(secs(10))), [STOP_CAPTURE]);

    let mut machine = listening(Listen {
        max_duration: Some(Duration::from_secs(600)),
        ..listen()
    });
    assert_eq!(machine.handle(advanced(secs(600) - 1)), []);
    assert_eq!(machine.handle(advanced(secs(600))), [STOP_CAPTURE]);
}

#[test]
fn max_duration_exits_7_with_partial_text() {
    let mut machine = dictated(
        Listen {
            max_duration: Some(Duration::from_secs(20)),
            ..listen()
        },
        &["ciao"],
    );
    machine.handle(opened());
    assert_eq!(machine.handle(advanced(secs(21))), [STOP_CAPTURE]);
    assert_eq!(machine.handle(advanced(secs(22))), []);
    machine.handle(closed(1));
    machine.handle(audio_closed());
    // A later stop is accepted but is not the cause.
    machine.handle(stop(None));

    let effects = machine.handle(decoded(1, "mon", None));
    assert_eq!(effects[1..], over("ciao mon", StopReason::Timeout));
    assert_eq!(the_end(&effects).exit_code(), ExitCode::Truncated);
}

fn no_speech_after(seconds: u64) -> Listen {
    Listen {
        no_speech_timeout: Some(Duration::from_secs(seconds)),
        ..listen()
    }
}

#[test]
fn no_speech_timeout_fires_in_audio_time() {
    let mut machine = listening(no_speech_after(5));
    assert_eq!(machine.handle(advanced(secs(5) - 1)), []);
    // An older count does not move the time back, nor does it advance it.
    assert_eq!(machine.handle(advanced(1)), []);
    let effects = machine.handle(advanced(secs(5)));
    assert_eq!(effects, over("", StopReason::NoSpeech));
    assert_eq!(the_end(&effects).exit_code(), ExitCode::NoText);
}

#[test]
fn no_speech_timer_disarms_only_on_nonempty_text() {
    let mut machine = listening(no_speech_after(5));
    machine.handle(opened());
    machine.handle(closed(0));
    machine.handle(decoded(0, "", None));
    assert_eq!(
        machine.handle(advanced(secs(5))),
        over("", StopReason::NoSpeech)
    );

    let mut machine = dictated(no_speech_after(5), &["ciao"]);
    assert_eq!(machine.handle(advanced(secs(5))), []);
    assert_eq!(machine.handle(advanced(secs(299))), []);
}

#[test]
fn no_speech_decision_waits_for_the_text_of_a_segment_in_progress() {
    let waiting = || {
        let mut machine = listening(no_speech_after(5));
        machine.handle(opened());
        assert_eq!(machine.handle(advanced(secs(5))), []);
        assert_eq!(machine.handle(closed(0)), [decode(0)]);
        assert_eq!(machine.handle(advanced(secs(6))), []);
        // An old count of samples does not undo the expiry.
        assert_eq!(machine.handle(advanced(secs(1))), []);
        machine
    };
    assert_eq!(
        waiting().handle(decoded(0, "", None)),
        over("", StopReason::NoSpeech)
    );

    let mut machine = waiting();
    assert_eq!(
        machine.handle(decoded(0, "ciao", None)),
        [segment_sent(0, "ciao")]
    );
    assert_eq!(machine.handle(advanced(secs(7))), []);

    // Another segment is open when the empty text arrives.
    let mut machine = waiting();
    machine.handle(opened());
    assert_eq!(machine.handle(decoded(0, "", None)), []);
    machine.handle(closed(1));
    assert_eq!(
        machine.handle(decoded(1, "", None)),
        over("", StopReason::NoSpeech)
    );
}

#[test]
fn the_shorter_timeout_wins_when_both_expire_in_the_same_block() {
    let timeouts = |no_speech, max| Listen {
        no_speech_timeout: Some(Duration::from_secs(no_speech)),
        max_duration: Some(Duration::from_secs(max)),
        ..listen()
    };
    for no_speech in [4, 5] {
        assert_eq!(
            listening(timeouts(no_speech, 5)).handle(advanced(secs(9))),
            over("", StopReason::NoSpeech)
        );
    }
    let mut machine = listening(timeouts(6, 5));
    assert_eq!(machine.handle(advanced(secs(9))), [STOP_CAPTURE]);
    assert_eq!(
        machine.handle(audio_closed()),
        over("", StopReason::Timeout)
    );
}

#[test]
fn no_speech_expired_before_max_duration_is_the_reason_if_the_text_is_empty() {
    let listen = || Listen {
        max_duration: Some(Duration::from_secs(10)),
        ..no_speech_after(5)
    };
    // Expired in distinct blocks of audio, or in the same one.
    for blocks in [&[5, 7, 10][..], &[10]] {
        let draining = || {
            let mut machine = listening(listen());
            machine.handle(opened());
            machine.handle(closed(0));
            let effects: Vec<_> = blocks
                .iter()
                .flat_map(|at| machine.handle(advanced(secs(*at))))
                .collect();
            assert_eq!(effects, [STOP_CAPTURE]);
            machine.handle(audio_closed());
            machine
        };
        assert_eq!(
            draining().handle(decoded(0, "", None)),
            over("", StopReason::NoSpeech)
        );
        assert_eq!(
            draining().handle(decoded(0, "ciao", None))[1..],
            over("ciao", StopReason::Timeout)
        );
    }

    // Without a no-speech timeout there is nothing else to report.
    let mut machine = listening(Listen {
        no_speech_timeout: None,
        ..listen()
    });
    machine.handle(advanced(secs(10)));
    assert_eq!(
        machine.handle(audio_closed()),
        over("", StopReason::Timeout)
    );

    // A stop is a cause of its own.
    let mut machine = listening(listen());
    machine.handle(opened());
    machine.handle(advanced(secs(6)));
    machine.handle(stop(None));
    assert_eq!(machine.handle(audio_closed()), over("", StopReason::Stop));
}

fn silence_after(seconds: u64) -> Listen {
    Listen {
        silence_timeout: Some(Duration::from_secs(seconds)),
        ..listen()
    }
}

#[test]
fn silence_timeout_counts_from_the_end_of_the_speech() {
    let mut machine = listening(silence_after(2));
    // Nobody has spoken yet.
    assert_eq!(machine.handle(advanced(secs(10))), []);
    machine.handle(opened());
    machine.handle(closed_at(0, secs(11)));
    machine.handle(decoded(0, "ciao", None));
    assert_eq!(machine.handle(advanced(secs(13) - 1)), []);
    let effects = machine.handle(advanced(secs(13)));
    assert_eq!(effects, over("ciao", StopReason::Silence));
    assert_eq!(the_end(&effects).exit_code(), ExitCode::Success);

    // Without the option, silence ends nothing.
    let mut machine = dictated(listen(), &["ciao"]);
    assert_eq!(machine.handle(advanced(secs(299))), []);
}

#[test]
fn noise_neither_starts_nor_restarts_the_silence_timeout() {
    let mut machine = listening(silence_after(3));
    machine.handle(closed_at(0, secs(1)));
    machine.handle(decoded(0, "", None));
    assert_eq!(machine.handle(advanced(secs(9))), []);

    machine.handle(closed_at(1, secs(10)));
    machine.handle(decoded(1, "ciao", None));
    machine.handle(closed_at(2, secs(12)));
    machine.handle(decoded(2, "", None));
    assert_eq!(machine.handle(advanced(secs(13) - 1)), []);
    assert_eq!(
        machine.handle(advanced(secs(13))),
        over("ciao", StopReason::Silence)
    );
}

#[test]
fn silence_decision_waits_for_the_text_of_a_segment_in_progress() {
    let waiting = || {
        let mut machine = listening(silence_after(2));
        machine.handle(closed_at(0, secs(1)));
        machine.handle(decoded(0, "ciao", None));
        machine.handle(opened());
        assert_eq!(machine.handle(advanced(secs(3))), []);
        assert_eq!(machine.handle(closed_at(1, secs(4))), [decode(1)]);
        assert_eq!(machine.handle(advanced(secs(5))), []);
        machine
    };
    // Noise: the silence was over long ago.
    assert_eq!(
        waiting().handle(decoded(1, "", None)),
        over("ciao", StopReason::Silence)
    );
    assert_eq!(
        waiting().handle(decoded(1, "", Some("fine"))),
        over("ciao", keyword("fine"))
    );

    // More speech: the count starts again from its end.
    let mut machine = waiting();
    assert_eq!(
        machine.handle(decoded(1, "mondo", None)),
        [segment_sent(1, "mondo")]
    );
    assert_eq!(machine.handle(advanced(secs(6) - 1)), []);
    assert_eq!(
        machine.handle(advanced(secs(6))),
        over("ciao mondo", StopReason::Silence)
    );
}

#[test]
fn silence_that_expired_before_the_text_came_ends_the_session_with_it() {
    let mut machine = listening(silence_after(2));
    machine.handle(closed_at(0, secs(1)));
    assert_eq!(machine.handle(advanced(secs(9))), []);
    let effects = machine.handle(decoded(0, "ciao", None));
    assert_eq!(effects[0], segment_sent(0, "ciao"));
    assert_eq!(effects[1..], over("ciao", StopReason::Silence));
}

#[test]
fn stop_cancel_and_faults_win_over_a_silence_still_to_be_decided() {
    let waiting = || {
        let mut machine = listening(silence_after(2));
        machine.handle(closed_at(0, secs(1)));
        machine.handle(advanced(secs(5)));
        machine
    };
    let fault = error(ErrorKind::AudioFault, "device lost".into());
    for (cause, reason) in [(stop(None), StopReason::Stop), (audio_failed(), fault)] {
        let mut machine = waiting();
        machine.handle(cause);
        machine.handle(audio_closed());
        assert_eq!(
            machine.handle(decoded(0, "ciao", None))[1..],
            over("ciao", reason)
        );
    }
    let effects = waiting().handle(cancel(None));
    assert_eq!(failure(&effects), (ErrorKind::Cancelled, ""));
}

#[test]
fn the_earlier_of_silence_and_max_duration_wins_in_the_same_block() {
    let after_speech = |max| {
        let mut machine = listening(Listen {
            max_duration: Some(Duration::from_secs(max)),
            ..silence_after(3)
        });
        machine.handle(closed_at(0, secs(2)));
        machine.handle(decoded(0, "ciao", None));
        machine
    };
    for max in [5, 6] {
        assert_eq!(
            after_speech(max).handle(advanced(secs(9))),
            over("ciao", StopReason::Silence)
        );
    }
    let mut machine = after_speech(4);
    assert_eq!(machine.handle(advanced(secs(9))), [STOP_CAPTURE]);
    assert_eq!(
        machine.handle(audio_closed()),
        over("ciao", StopReason::Timeout)
    );
}

#[test]
fn the_text_decides_which_of_the_three_timeouts_comes_first() {
    let draining = |speech_end| {
        let mut machine = listening(Listen {
            max_duration: Some(Duration::from_secs(10)),
            no_speech_timeout: Some(Duration::from_secs(5)),
            ..silence_after(3)
        });
        machine.handle(closed_at(0, speech_end));
        assert_eq!(machine.handle(advanced(secs(10))), [STOP_CAPTURE]);
        assert_eq!(machine.handle(audio_closed()), []);
        machine
    };
    for (speech_end, text, keyword_found, reason) in [
        (4, "", None, StopReason::NoSpeech),
        (4, "ciao", None, StopReason::Silence),
        (7, "ciao", None, StopReason::Silence),
        (8, "ciao", None, StopReason::Timeout),
        (4, "ciao", Some("fine"), keyword("fine")),
    ] {
        let effects = draining(secs(speech_end)).handle(decoded(0, text, keyword_found));
        assert_eq!(the_end(&effects).reason, reason, "{speech_end}, {text}");
        assert_eq!(the_end(&effects).text, text);
    }
}

#[test]
fn noise_only_session_exits_1() {
    let mut machine = listening(listen());
    machine.handle(closed(0));
    assert_eq!(machine.handle(decoded(0, "", None)), []);
    machine.handle(stop(None));
    let effects = machine.handle(audio_closed());
    assert_eq!(effects, over("", StopReason::Stop));
    assert_eq!(the_end(&effects).exit_code(), ExitCode::NoText);
}

// Failures.

#[test]
fn microphone_that_does_not_open_ends_the_session() {
    let mut machine = listening(listen());
    let effects = machine.handle(open_failed());
    assert_eq!(
        effects,
        over("", error(ErrorKind::MicDenied, "denied".into()))
    );
    assert_eq!(the_end(&effects).exit_code(), ExitCode::Microphone);

    // After a stop there is nothing left to capture anyway.
    let mut machine = listening(listen());
    machine.handle(stop(None));
    assert_eq!(machine.handle(open_failed()), over("", StopReason::Stop));
}

#[test]
fn audio_fault_returns_everything_captured_before_it() {
    let mut machine = dictated(listen(), &["ciao"]);
    machine.handle(closed(1));
    // The capture is already closed: nobody has to stop it.
    assert_eq!(machine.handle(audio_failed()), []);
    assert_eq!(machine.handle(stop(None)), [replied(Ok(()))]);
    let effects = machine.handle(decoded(1, "mondo", None));
    assert_eq!(
        effects[1..],
        over(
            "ciao mondo",
            error(ErrorKind::AudioFault, "device lost".into())
        )
    );
    assert_eq!(the_end(&effects).exit_code(), ExitCode::AudioFault);
}

#[test]
fn audio_fault_while_draining_is_just_the_end_of_the_audio() {
    let mut machine = dictated(listen(), &["ciao"]);
    machine.handle(stop(None));
    assert_eq!(
        machine.handle(audio_failed()),
        over("ciao", StopReason::Stop)
    );
}

#[test]
fn capture_that_closes_by_itself_is_a_fault() {
    let mut machine = dictated(listen(), &["ciao"]);
    let effects = machine.handle(audio_closed());
    assert_eq!(failure(&effects), (ErrorKind::AudioFault, "ciao"));
}

#[test]
fn decode_failure_returns_the_partial_text_and_unloads_the_model() {
    for draining in [false, true] {
        let mut machine = dictated(listen(), &["ciao"]);
        machine.handle(closed(1));
        machine.handle(closed(2));
        if draining {
            machine.handle(stop(None));
        }
        let effects = machine.handle(decode_failed(1));
        assert_eq!(
            effects,
            [
                end(
                    LISTENER,
                    "ciao".into(),
                    error(ErrorKind::Engine, "boom".into())
                ),
                RELEASE,
                Effect::UnloadModel,
            ]
        );
        assert_eq!(the_end(&effects).exit_code(), ExitCode::Internal);
        assert_eq!(model_state(&machine), ModelState::Unloaded);

        // The next session loads it again.
        assert!(
            machine
                .handle(Input::Listen(listen()))
                .contains(&Effect::LoadModel {
                    load: LoadId(1),
                    model: MODEL.into(),
                })
        );
    }
}

/// The ways a session can end while the engine is still busy with it.
fn ended_during_a_decode() -> [Machine; 2] {
    [cancel(None), decoded(0, "", Some("fine"))].map(|ending| {
        let mut machine = listening(listen());
        machine.handle(closed(0));
        machine.handle(closed(1));
        machine.handle(ending);
        assert_eq!(machine.snapshot().session, None);
        machine
    })
}

#[test]
fn decode_failure_after_the_session_unloads_the_model() {
    for mut machine in ended_during_a_decode() {
        assert_eq!(machine.handle(decode_failed(1)), [Effect::UnloadModel]);
        assert_eq!(model_state(&machine), ModelState::Unloaded);
        assert_eq!(machine.handle(decode_failed(1)), []);
        assert_eq!(machine.handle(Input::IdleElapsed { idle: IdleId(0) }), []);

        // The next session gets a fresh model, which an old failure does not
        // touch, neither while it loads nor later.
        assert_eq!(
            machine.handle(Input::Listen(listen())),
            [
                Effect::OpenAudio { run: RunId(1) },
                Effect::LoadModel {
                    load: LoadId(1),
                    model: MODEL.into(),
                },
            ]
        );
        assert_eq!(machine.handle(decode_failed(1)), []);
        machine.handle(Input::ModelLoaded { load: LoadId(1) });
        assert_eq!(machine.handle(decode_failed(1)), []);
        machine.handle(cancel(None));
        assert_eq!(machine.handle(decode_failed(1)), []);
        assert_eq!(model_state(&machine), ModelState::Loaded);
    }
}

#[test]
fn decode_failure_of_the_previous_session_ends_the_one_using_the_same_model() {
    for mut machine in ended_during_a_decode() {
        machine.handle(Input::Listen(listen_from(OTHER)));
        let run = RunId(1);
        machine.handle(Input::SegmentClosed {
            run,
            segment: SegmentId(0),
            close_reason: CloseReason::Silence,
            gap_ms: 0,
            speech_end: 0,
        });
        machine.handle(Input::SegmentDecoded {
            run,
            segment: SegmentId(0),
            text: "ciao".into(),
            keyword: None,
        });
        assert_eq!(
            machine.handle(decode_failed(1)),
            [
                end(
                    OTHER,
                    "ciao".into(),
                    error(ErrorKind::Engine, "boom".into())
                ),
                Effect::Release { run },
                Effect::UnloadModel,
            ]
        );
        assert_eq!(model_state(&machine), ModelState::Unloaded);
    }
}

#[test]
fn failed_load_ends_the_session_in_any_phase() {
    for draining in [false, true] {
        let mut machine = machine();
        machine.handle(Input::Listen(listen()));
        machine.handle(closed(0));
        if draining {
            machine.handle(stop(None));
            machine.handle(audio_closed());
        }
        let effects = machine.handle(load_failed());
        assert_eq!(
            effects,
            [
                end(
                    LISTENER,
                    String::new(),
                    error(ErrorKind::ModelUnavailable, "no such file".into())
                ),
                RELEASE,
            ]
        );
        assert_eq!(the_end(&effects).exit_code(), ExitCode::Model);
        assert_eq!(model_state(&machine), ModelState::Unloaded);
    }
}

// Idle unload.

#[test]
fn unused_model_is_unloaded_when_its_timer_expires() {
    let mut machine = listening(listen());
    machine.handle(cancel(None));
    machine.handle(Input::Listen(listen()));
    let effects = machine.handle(cancel(None));
    assert_eq!(effects.last(), Some(&armed(1)));

    // The timer of the first pause was replaced.
    assert_eq!(machine.handle(Input::IdleElapsed { idle: IdleId(0) }), []);
    assert_eq!(model_state(&machine), ModelState::Loaded);
    assert_eq!(
        machine.handle(Input::IdleElapsed { idle: IdleId(1) }),
        [Effect::UnloadModel]
    );
    assert_eq!(model_state(&machine), ModelState::Unloaded);
    assert_eq!(machine.handle(Input::IdleElapsed { idle: IdleId(1) }), []);
}

#[test]
fn idle_fire_during_listen_start_never_unloads_in_session() {
    let mut machine = listening(listen());
    machine.handle(cancel(None));
    // The timer fires while this `listen` is on its way.
    machine.handle(Input::Listen(listen()));
    assert_eq!(machine.handle(Input::IdleElapsed { idle: IdleId(0) }), []);
    assert_eq!(model_state(&machine), ModelState::Loaded);
    let closed = Input::SegmentClosed {
        run: RunId(1),
        segment: SegmentId(0),
        close_reason: CloseReason::Silence,
        gap_ms: 0,
        speech_end: 0,
    };
    assert!(matches!(
        machine.handle(closed)[..],
        [Effect::Decode { .. }]
    ));
}

#[test]
fn idle_zero_disables_unload() {
    for idle_unload_after in [None, Some(Duration::ZERO)] {
        let mut machine = Machine::new(SessionConfig {
            idle_unload_after,
            ..SessionConfig::default()
        });
        machine.handle(Input::Listen(listen()));
        machine.handle(loaded());
        let effects = machine.handle(cancel(None));
        assert_eq!(effects.last(), Some(&RELEASE));
        assert_eq!(machine.handle(Input::IdleElapsed { idle: IdleId(0) }), []);
        assert_eq!(model_state(&machine), ModelState::Loaded);
    }
}

// Removal of a model.

fn remove(model: &str) -> Input {
    Input::RemoveModel {
        client: OTHER,
        model: model.into(),
    }
}

fn removed(model: &str) -> Effect {
    Effect::RemoveModel {
        client: OTHER,
        model: model.into(),
    }
}

#[test]
fn model_in_memory_is_unloaded_before_its_file_is_removed() {
    let mut machine = dictated(listen(), &["ciao"]);
    machine.handle(cancel(None));
    assert_eq!(
        machine.handle(remove(MODEL)),
        [Effect::UnloadModel, removed(MODEL)]
    );
    assert_eq!(model_state(&machine), ModelState::Unloaded);
    // The timer armed at the end of the session has nothing left to do.
    assert_eq!(machine.handle(Input::IdleElapsed { idle: IdleId(0) }), []);
}

#[test]
fn model_loading_for_nobody_is_unloaded_before_its_file_is_removed() {
    let mut machine = machine();
    machine.handle(Input::Listen(listen()));
    machine.handle(cancel(None));
    assert_eq!(model_state(&machine), ModelState::Loading);
    assert_eq!(
        machine.handle(remove(MODEL)),
        [Effect::UnloadModel, removed(MODEL)]
    );
    assert_eq!(machine.handle(loaded()), []);
    assert_eq!(model_state(&machine), ModelState::Unloaded);

    // The next session does not count on that load.
    let effects = machine.handle(Input::Listen(listen()));
    let load = Effect::LoadModel {
        load: LoadId(1),
        model: MODEL.into(),
    };
    assert!(effects.contains(&load), "{effects:?}");
}

#[test]
fn model_of_a_session_is_not_removed_in_any_phase() {
    let mut loading = machine();
    loading.handle(Input::Listen(listen()));
    let mut draining = listening(listen());
    draining.handle(stop(None));
    for mut machine in [loading, listening(listen()), draining] {
        assert_eq!(
            machine.handle(remove(MODEL)),
            [replied(Err(ErrorKind::Busy))]
        );
        assert_eq!(
            machine.handle(remove("/models/b.gguf")),
            [removed("/models/b.gguf")]
        );
        assert!(machine.snapshot().session.is_some());
    }
}

#[test]
fn unused_model_is_removed_without_touching_the_one_in_memory() {
    let mut machine = dictated(listen(), &[]);
    machine.handle(cancel(None));
    assert_eq!(
        machine.handle(remove("/models/b.gguf")),
        [removed("/models/b.gguf")]
    );
    assert_eq!(model_state(&machine), ModelState::Loaded);
}

#[test]
fn nothing_is_removed_after_the_shutdown() {
    let mut machine = machine();
    assert!(!machine.is_shutting_down());
    machine.handle(Input::Shutdown);
    assert!(machine.is_shutting_down());
    assert_eq!(
        machine.handle(remove(MODEL)),
        [replied(Err(ErrorKind::DaemonUnreachable))]
    );
}
