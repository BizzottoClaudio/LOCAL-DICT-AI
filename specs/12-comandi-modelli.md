# 12: comandi dei modelli

Seconda parte di M2: collega `ldict-models` a daemon e CLI. Competenza: `ldict-proto`, `ldictd`, `ldict`, e in `ldict-models` solo ciò che il collegamento richiede. Fuori ambito: GPU, `--vocabulary`, `--language`, `doctor`.

## Da fare

- `ldict models list | pull <id> | rm <id> | default <id>`, eseguiti dal daemon su `<data>/models`. `list` e l'avanzamento di `pull` accettano `--format json`. `PROTOCOL_VERSION` sale.
- `listen --model` e `model` in `config.toml` accettano un id del catalogo o un percorso. Un valore uguale a un id è un id; ogni altro valore è un percorso, che la CLI rende assoluto. Id non scaricato: exit 6, con il comando `pull` da eseguire nel messaggio. Mai un download implicito.
- `pull`: non blocca sessioni né altri comandi. Chiudere la connessione o Ctrl+C lo annulla e conserva il `.part`; lo stesso allo spegnimento del daemon, che non deve attendere la rete. Un client che non legge non lo blocca.
- `rm`: scarica prima il modello dalla memoria se è quello caricato. Se lo usa una sessione, o è in corso un `pull` dello stesso id, è occupato. Vale anche fra la fine di una sessione e lo scaricamento per inattività, e durante un caricamento.
- `default <id>`: solo se scaricato. Modifica `config.toml` in modo atomico conservando commenti e altre chiavi, e vale dalla sessione successiva senza riavvio.
- Exit code: id sconosciuto 2, occupato 4, download fallito o modello non scaricato 6, annullato 130. Aggiornare la tabella di `PLAN.md` dove serve.
- Aggiornare `docs/macos.md`: il passo del modello diventa `ldict models pull` e `ldict models default`.

## Test

- Livello 2 con server HTTP locale; l'indirizzo si cambia solo con la feature `scripted`, mai da configurazione o ambiente in una build normale.
- `rm_loaded_model_unloads_first`, `rm_during_session_is_busy`, `relative_model_path_resolved_by_cli`, `pull_does_not_block_a_session`, `shutdown_during_pull_is_prompt_and_resumable`, due `pull` dello stesso id, client bloccato, rete muta, hash errato, commenti conservati da `default`.
- Lo stato del modello resta di un solo proprietario: se cambia la `Machine` di `ldict-core`, aggiornarne le proprietà.

## Fatta quando

Verifiche di `specs/README.md` verdi su Windows, CI a richiesta verde sui tre sistemi, livello 2 ripetuto 50 volte senza fallimenti, prova reale con la feature `transcribe-cpp`: `pull` di Whisper Small, `default`, sessione con `--wav`, `rm`.
