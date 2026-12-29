# LOCAL-DICT-AI: progetto dei test

Accompagna `PLAN.md`. Nasce dalla revisione avversaria del piano: ogni problema trovato lì ha qui il test che lo intercetta. Microfono reale, permessi di sistema e avvio al login non girano in CI, quindi la suite è costruita attorno a sostituti deterministici.

## Principi

- Nessuna attesa reale nei test veloci: il tempo avanza con i campioni della sorgente audio a copione.
- La logica sta in moduli puri (normalizzatore, matcher, segmentatore, macchina a stati) testati per proprietà; socket, pipe e processi reali hanno pochi test, con scadenze larghe.
- Ogni guasto ha un comportamento atteso scritto: testo parziale restituito, exit code, microfono chiuso, daemon riutilizzabile.
- La suite stessa viene verificata con mutation testing.
- I test sono tarati sull'uso previsto: ascolti di 15–20 secondi, al più qualche minuto. Non ci sono test specifici per sessioni più lunghe; il tetto di durata è coperto solo come regola (`max_duration_*`).

## Cuciture richieste da M1

| Cucitura | A cosa serve |
|---|---|
| Nucleo della sessione come macchina a stati pura | Test per proprietà su sequenze di eventi, senza I/O |
| `Clock` iniettato; timeout di sessione in campioni audio | Timeout, idle e watchdog senza attese reali |
| `AudioSource` a copione: WAV più guasti a un dato offset | Device perso, stallo, permesso negato |
| Trait `Vad`: probabilità a copione oppure Silero reale | Segmentazione deterministica |
| `Engine` a copione: testo per segmento, ritardo, errore, blocco fino all'annullamento | Guasti e corse del motore |
| Trasporto in memoria oltre a socket e pipe reali | Protocollo senza sistema operativo |
| `LOCAL_DICT_AI_HOME` e URL base del downloader sostituibile | Isolamento dei test e server di download locale |
| `ServiceManager` e `PermissionProbe` dietro trait | Logica di servizio e permessi senza launchd né registro |
| Daemon avviabile in primo piano con socket, motore e sorgente scelti da riga di comando | Test a scatola nera sui binari veri |

## Livello 1: moduli puri (macOS e Windows; a ogni push)

### Test per proprietà

**Normalizzatore** (stringhe Unicode arbitrarie)
- Idempotente.
- Produce solo `[a-z0-9 ]` con spazi singoli.
- Non cambia aggiungendo punteggiatura o maiuscole.
- Non va mai in panico.

**Matcher** (parole, keyword, partizione casuale in segmenti con motivo di chiusura)
- Lo stop scatta se e solo se un segmento chiuso per silenzio termina con la keyword su confine di parola.
- Non scatta mai su un taglio forzato.
- L'esito non dipende dai segmenti precedenti.
- La concatenazione dei segmenti emessi è uguale al testo finale.
- Senza `--keep-keyword` il testo finale è il flusso meno la keyword.

**Segmentatore** (sequenze di probabilità VAD e parametri)
- Segmenti ordinati e disgiunti.
- Ogni frame di parlato coperto una sola volta, tagli forzati compresi.
- Lunghezza entro il tetto.
- Risultato identico per qualunque spezzettamento dei blocchi in ingresso.

**Macchina a stati** (sequenze casuali di listen, stop, cancel, rimozione di un modello, disconnessione, segmento chiuso, decodifica riuscita o fallita, guasto della sorgente, timer, idle, caricamento riuscito o fallito, arresto)
- Al più una sessione attiva.
- Microfono aperto solo con sessione attiva.
- Ogni `listen` riceve esattamente un esito terminale e nulla dopo.
- Mai uno scaricamento del modello a sessione attiva.
- Mai la cancellazione del file di un modello usato dalla sessione, né prima dello scaricamento se il modello è in memoria o in caricamento.
- Si torna sempre a idle con i buffer liberati.

**Codec del protocollo**
- Andata e ritorno.
- Byte arbitrari e righe enormi non causano panico né memoria illimitata.
- Invarianza allo spezzettamento.

**Download**
- Per ogni punto di interruzione e ripresa, o il file finale ha l'hash giusto o non esiste.

### Casi nominati

| Area | Test |
|---|---|
| Segmenti corti | `short_keyword_segment_after_pause_emits_no_duplicate_text` |
| Stop | `keyword_at_tail_of_forced_cut_does_not_stop`; `keyword_mid_sentence_does_not_stop`; `keyword_split_by_pause_does_not_stop_and_stays_in_text`; `jsonl_segments_concat_equals_end_text` |
| Keyword | `keyword_empty_after_normalization_is_usage_error`; `apostrophe_and_hyphen_normalize_to_space`; `diacritics_fold_matches_both_ways`; `keyword_boost_off_by_default` |
| Taglio a 30 s | `forced_cut_picks_latest_vad_minimum_in_last_5s`; `forced_cut_has_no_overlap` |
| Exit code | tabella `exit_code_matrix` (ogni `stop_reason` × testo vuoto o no × formato); `keyword_only_utterance_exits_0_with_empty_text`; `noise_only_session_exits_1`; `max_duration_exits_7_with_partial_text` |
| Timeout | `max_duration_default_applies_without_flag`; `no_speech_timeout_fires_in_audio_time`; `no_speech_timer_disarms_only_on_nonempty_text`; `silence_timeout_counts_from_the_end_of_the_speech`; `noise_neither_starts_nor_restarts_the_silence_timeout`; `silence_decision_waits_for_the_text_of_a_segment_in_progress` |
| Limiti insieme | `the_text_decides_which_of_the_three_timeouts_comes_first`; `the_earlier_of_silence_and_max_duration_wins_in_the_same_block`; `stop_cancel_and_faults_win_over_a_silence_still_to_be_decided` |
| Idle | `idle_fire_during_listen_start_never_unloads_in_session`; `idle_zero_disables_unload` |
| Allucinazioni | `blocklisted_hallucination_segment_is_dropped` (se lo spike 3 introduce la lista) |
| Giunzione | file di riferimento `segment_join_punctuation` |
| Lingua | `default_language_from_config_reaches_engine` |

## Livello 2: daemon e CLI a scatola nera (macOS ARM e Windows x64; a ogni push)

Binari veri, motore e sorgente a copione, socket e pipe reali.

### Sessione e concorrenza

- `n_simultaneous_listens_exactly_one_ready_rest_busy`: 8 client sbloccati da una barriera, 200 iterazioni. Atteso: un solo `ready`, sette exit 4, nessun exit 3, sorgente aperta una volta.
  - Variante con caricamento del modello trattenuto.
  - Variante in cui il vincitore si disconnette subito: alla fine il daemon è idle e un nuovo `listen` riesce.
- `stop_with_stale_session_id_is_rejected`; `stop_without_session_exits_9`; `cancel_by_session_id_frees_orphan_session`.
- `ready_emitted_on_first_chunk_not_on_model_load`; `speech_during_model_load_is_transcribed`; `slow_first_chunk_delays_ready`.
- `permission_not_determined_exits_5_without_opening`.
- `blocked_client_is_cancelled_after_write_timeout_and_audio_keeps_flowing`.
- `stdout_closed_by_consumer_is_silent_cancel`, anche senza eventi in arrivo; `ctrl_c_cancels_and_exits_130` (su Windows con Ctrl+Break, che passa dallo stesso gestore).
- `silence_timeout_ends_the_session_with_its_text`, con un silenzio più lungo prima del parlato; `limits_that_expire_together_are_decided_by_the_text`.
- `--cancel-on-stdin-eof`: `end_of_stdin_cancels_the_session`, dopo più dati di quanti ne tenga una pipe; `stdin_closed_from_the_start_cancels_at_once`, con dispositivo nullo, file e pipe; `killed_caller_cancels_the_session`; `open_stdin_does_not_hold_the_end_of_the_session`; `stdin_is_not_read_without_the_option`; su Windows anche `console_does_not_hold_the_end_of_the_session` e `ctrl_z_in_the_console_cancels_the_session`.
- Idle: `idle_time_comes_from_the_configuration_and_zero_disables_it`; `session_that_starts_as_the_model_expires_loads_it_again`; `idle_time_starts_when_a_load_without_a_session_ends`; `clock_jump_forward_unloads_an_idle_model_and_does_not_touch_a_session`, che fa da sospensione.
- `stop_in_the_middle_of_a_sentence_returns_it`; `session_cancelled_before_the_opening_does_not_open_the_microphone`.
- `slow_closing_of_the_microphone_holds_the_next_opening_but_not_the_text`; `audio_is_freed_as_soon_as_no_segment_can_need_it`.
- Arresto: `listen_that_arrives_during_the_shutdown_is_refused_as_not_started` e `clients_in_the_queue_at_the_shutdown_get_an_answer` (exit 3); la sessione in corso termina con exit 70 e testo parziale.

### Iniezione di guasti

| Guasto | Quando | Atteso |
|---|---|---|
| Device perso | Al campione N | Exit 8 con testo parziale, microfono chiuso, daemon riutilizzabile |
| Stallo della sorgente | A sessione aperta | Errore entro la soglia |
| Permesso negato | All'apertura | Exit 5 |
| Panico della sorgente | Alla chiusura del microfono | Testo restituito, sessione successiva regolare |
| Motore che si blocca | In decodifica | `cancel` torna entro un tempo limite misurato |
| Motore che va in errore o in panico | Sul segmento N | I segmenti prima di N arrivano al chiamante |
| Caricamento del modello fallito | All'avvio della sessione | Exit 6 |
| Daemon ucciso | In caricamento, ascolto, decodifica, chiusura | La CLI non resta appesa, stampa i segmenti ricevuti, exit 70; un nuovo daemon riparte pulito |
| CLI uccisa | In ogni stato | Microfono chiuso entro un secondo, anche su named pipe |
| Download interrotto | Connessione chiusa a metà, risposta 416, disco pieno, hash sbagliato | Nessun file finale corrotto |
| Salto dell'orologio in avanti | Da inattivo e a sessione aperta | Comportamento uguale sui due sistemi |

### Istanza unica, sicurezza, ciclo di vita

- `stale_socket_file_is_recovered`; `two_daemons_race_exactly_one_survives`.
- `socket_dir_is_0700_and_socket_0600`; `existing_0755_dir_is_tightened_at_startup` (macOS).
- `pipe_created_with_reject_remote_and_first_instance`; `concurrent_clients_never_see_pipe_busy` (Windows).
- Avvio automatico: `autostart_from_cli_in_job`, in un job che si può lasciare e in uno che non lo permette (Windows); `stdout_pipe_reaches_eof_after_autostart`; `n_simultaneous_autostarts_one_daemon`; `daemon_that_ends_at_once_exits_3_with_the_reason`; `only_some_commands_start_the_daemon`. Solo macOS: `without_installation_nothing_starts`; `installed_daemon_is_not_used_with_the_home_variable`; `autostart_during_a_shutdown_starts_another_daemon`; `missing_program_is_an_error_until_installed_again`.
- Servizio: `start_stop_and_restart`; `stop_ends_the_session_with_its_text`; `hung_daemon_is_terminated`; `hung_daemon_is_terminated_even_if_nobody_can_connect` e `stop_does_not_touch_a_process_that_is_not_the_daemon` (Windows); `install_can_be_repeated_and_uninstall_leaves_the_data`, da una cartella con spazi; `plist_has_not_changed` (macOS). Usano il registro e launchd veri, con nomi propri: sono `#[ignore]` e girano in CI.
- `listen_without_vad_model_reports_which_model`.
- Scelta del microfono: `default_device_is_system_default_at_session_start`; `devices_list_marks_system_default`; `explicit_device_by_id_or_name_is_used`; `explicit_missing_device_exits_5`; `configured_missing_device_falls_back_to_system_default`, che collega poi il dispositivo senza riavvio; `ambiguous_name_exits_5_with_the_ids`; `configured_device_that_does_not_open_is_an_error`; `explicit_device_that_disappears_before_the_opening_exits_5`; `configured_device_that_disappears_before_the_opening_falls_back`. Tutti controllano il dispositivo riportato da `ready`.
- Elenco dei microfoni lento: `slow_list_blocks_nothing_else`; `session_cancelled_during_a_slow_list_does_not_open_the_microphone`; `list_that_never_ends_does_not_hold_the_shutdown`.
- `rm_loaded_model_unloads_first`; `rm_during_session_is_busy`; `concurrent_pull_same_id_single_writer`; `relative_model_path_resolved_by_cli`; `hash_mismatch_leaves_no_final_file`.
- `pull_does_not_block_a_session`; `shutdown_during_pull_is_prompt_and_resumable`; `interrupted_pull_is_resumed_by_the_next_one`; `client_that_does_not_read_does_not_hold_its_download`; `setting_the_model_changes_nothing_else`.
- Lingua, vocabolario e GPU: `language_option_wins_over_the_configuration`; `vocabularies_add_up_with_the_options_first`; `unsupported_vocabulary_is_ignored_and_reported_once`; `unsupported_language_exits_6_and_keeps_the_model`; `language_is_ignored_by_the_models_that_detect_it`; `excessive_vocabularies_exit_2`; `log_has_no_vocabulary_even_when_debugging`; `status_tells_where_the_model_is_loaded`; `missing_gpu_exits_6_and_lists_the_others`.
- `doctor`: `doctor_with_nothing_wrong_exits_0_and_opens_nothing`; `each_problem_has_its_remedy_and_the_exit_code_of_listen`; `problems_do_not_hide_each_other`; `doctor_compares_the_configuration_with_the_one_in_use`; `doctor_without_a_daemon_tells_the_rest_and_writes_nothing`; `doctor_ends_with_a_hung_daemon_and_tells_the_rest`; `doctor_with_a_daemon_of_another_version_tells_the_rest`; `doctor_ends_when_the_audio_system_does_not_answer`. Il vocabolario è configurato in tutti, e non deve comparire.
  - Con il registro o launchd veri, `#[ignore]` e in CI: `doctor_tells_what_starts_at_login_and_changes_nothing` (Windows); `doctor_changes_nothing`, `doctor_tells_what_is_wrong_with_the_installation` (macOS).
  - Permesso su macOS, con uno script al posto di TCC: `consent_during_doctor_restarts_the_daemon`; `refusal_during_doctor_exits_5_and_tells_where_to_change_it`; `doctor_interrupted_during_the_request_leaves_nothing`; `request_that_cannot_be_made_is_reported`; `doctor_for_a_program_never_asks`; `doctor_finds_a_daemon_older_than_the_permission`.
- `update`, con un server locale: `check_compares_with_the_latest_release_and_changes_nothing`; `unusable_descriptions_of_a_release_exit_6`; `releases_come_from_no_other_computer`; `unusable_packages_change_nothing` e `update_does_not_end_a_dictation` (Windows). Con la sostituzione vera, `#[ignore]` e in CI: `update_replaces_the_programs_and_restarts_the_daemon`, `update_that_does_not_start_goes_back` (Windows); `update_replaces_the_bundle_and_goes_back_if_it_does_not_start`, che controlla anche che la firma resti la stessa (macOS).
- `guardian_removes_only_the_jobs_of_its_test` (macOS): la pulizia dei test del servizio non deve mai chiamare `launchctl bootout` senza il nome di un lavoro, perché chiuderebbe la sessione dell'utente.
- `protocol_version_mismatch_exit_3`; `restart_works_against_older_protocol`.
- Snapshot dello schema JSON di ogni comando di interrogazione.

### Codifica dell'output su Windows

- `text_stdout_to_pipe_is_utf8_under_cp850_cp1252_and_no_console`: il motore a copione emette "perché è già più così, città 😀"; si confrontano i byte grezzi con l'UTF-8 atteso, senza BOM. Tre varianti: code page 850, code page 1252, processo senza console. Stesso controllo per `jsonl` e stderr.
- `accented_keyword_argument_roundtrip_on_windows`: `--stop-keyword "così è"` arriva intatto al matcher.

### Compilazione del motore reale

- Build con il motore reale (Metal su Mac, CPU su Windows) e un test di fumo senza modello.
- A richiesta: build Vulkan pulita su Windows con SDK fissato e verificato con hash. Non esegue nulla: i runner non hanno una GPU.

## Livello 3: modello reale, solo sulle macchine dell'utente

Attivato da `LOCAL_DICT_AI_REAL_MODELS=<dir>`, e con una registrazione propria da `LOCAL_DICT_AI_REAL_WAV=<file.wav>`, obbligatoria dove manca la voce italiana di macOS; lanciato a mano con uno script che salva un report per milestone, su Mac e su PC-HOME (CPU e GPU).

### Corpus

Il corpus è la voce dell'utente: non va nel repo né su runner ospitati.

- Circa 20–30 minuti di dettatura reale in italiano con termini inglesi, in brani da 15–20 s, ciascuno chiuso dalla keyword, più due o tre brani di 2–3 minuti. Il corpus negativo è lo stesso audio con le code tagliate.
- Minimo di registrazioni reali:
  - 60 keyword, almeno 20 per forma (detta da sola dopo una pausa; in coda alla frase);
  - registrate con il microfono predefinito del sistema, in due sessioni distinte; se l'utente usa anche un secondo microfono, almeno 20 anche con quello;
  - 10 frasi con la keyword a metà;
  - 10 quasi-keyword ("alla fine della dettatura", "fine settimana");
  - 5–10 keyword con esitazione interna;
  - clip di rumore senza parlato (tosse, tastiera).
- Le varianti sintetiche (pause da 300 a 1200 ms, rumore, guadagno) e le voci TTS servono a testare la soglia di silenzio e la normalizzazione. Non contano nella stima degli stop mancati: la stessa registrazione incollata dopo dieci clip diverse è una prova sola.

### Criteri, fissati dopo lo spike 3

- Stop mancati: al più x su n keyword reali.
- Falsi stop: zero sul corpus negativo, sulle frasi con keyword a metà e sulle quasi-keyword.
- Nessun testo inventato sulle clip di rumore.
- WER entro tolleranza per modello.
- Latenze, che per ascolti brevi sono la misura principale: p95 del ritardo di stop; tempo fra `listen` e `ready` a modello caldo e a freddo.
- Tenuta: 200 sessioni brevi consecutive e 200 cicli carica, trascrivi, scarica, con memoria stabile; GPU utilizzabile dopo la sospensione.

## Verifica della suite: mutation testing

- `cargo-mutants` solo su normalizzatore, matcher, segmentatore e macchina a stati.
- Criterio: zero mutanti non catturati, salvo una lista di esclusioni in cui ognuna ha un motivo scritto. Guardia numerica: almeno il 90% dei mutanti validi catturati.
- Cadenza: a fine milestone e settimanale.

## Checklist manuale

1. macOS: il prompt del permesso è attribuito al bundle (`launchctl procinfo`) e il permesso sopravvive a riavvio, nuova build e sostituzione del bundle.
2. Revoca del permesso a daemon attivo: exit 5.
3. Avvio al login su entrambi i sistemi; il daemon riparte dopo essere stato ucciso.
4. Dettatura reale con stop su keyword con il microfono predefinito di sistema; poi con un altro dispositivo scelto con `--device`, e cambiando il predefinito di sistema fra una sessione e l'altra.
5. Scollegare il device e sospendere la macchina a sessione aperta.
6. Windows: interruttore privacy del microfono disattivato; Smart App Control con binari non firmati; GPU scelta mostrata da `doctor`.
7. Aggiornamento dei binari con il daemon in esecuzione.
8. Windows, `scripts/windows/build.ps1` con `LOCAL_DICT_AI_HOME` e `-Destination` temporanei, senza toccare il registro: `install` due volte, con il daemon di un'altra cartella in esecuzione; `update` con un `local-dict-ai-daemon.exe` che non parte e con un `config.toml` sbagliato, poi `rollback`; `update` e `uninstall` con una dettatura in corso; alla fine restano solo i dati.
9. `local-dict-ai update` da una release vera, sui due sistemi; su macOS il permesso del microfono deve restare.
10. Esempi di `docs/integrazione.md` eseguiti contro il daemon a copione.

## Dove gira cosa

| Dove | Cosa |
|---|---|
| macOS ARM e Windows x64 ospitati, a ogni push | clippy, livello 1 e livello 2; fmt su macOS |
| Ospitati, settimanale o a richiesta | Build Vulkan pulita, mutation testing, proprietà con molti casi |
| Solo macchine dell'utente | Livello 3 e checklist manuale |

- Il repo è pubblico: i runner ospitati standard sono gratuiti (dalla documentazione GitHub citata dal revisore, non ricontrollata).
- Le macchine dell'utente sono il Mac di sviluppo (M4 Pro) e PC-HOME, raggiungibile da T3 Code. Su entrambe girano anche i livelli 1 e 2 durante lo sviluppo, senza aspettare la CI.
- Il corpus vocale e i GGUF restano fuori dal repo, in una directory indicata da variabile d'ambiente.

## Criteri di uscita per milestone

| Milestone | Test che entrano | Criterio di uscita |
|---|---|---|
| M0 | Corpus e script di misura | Soglie numeriche fissate; piano B dello spike 1 scritto; misure dello spike 2 raccolte |
| M1 | Cuciture; livello 1 completo; livello 2 su sessione, concorrenza, guasti, istanza unica, permessi del socket, UTF-8 | CI verde sui due sistemi; criterio di mutation testing; livello 3 sopra soglia con Parakeet; voci 1, 4, 5 della checklist |
| M2 | Ciclo di vita dei modelli, proprietà del download, selezione GPU | Livello 3 sui quattro modelli, su CPU e GPU |
| M3 | Avvio automatico, versione di protocollo, schema JSON dei comandi | Voci 2, 3, 6, 7 della checklist |
| M4 | Idle unload con orologio finto, `--silence-timeout`, `--cancel-on-stdin-eof` | CI verde; livello 3 ripetuto |
| M5 | Voci da 8 a 10 della checklist | Checklist completa sui binari consegnati |
