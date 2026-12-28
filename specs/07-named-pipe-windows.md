# 07: named pipe di Windows

Macchina: PC-HOME. Competenza: `crates/ldict-ipc/src/windows.rs` (o sottomoduli sotto `windows/`), le feature di `windows-sys` in `crates/ldict-ipc/Cargo.toml`, `Cargo.lock` se serve, test in `crates/ldict-ipc/tests/` con nomi che iniziano per `windows_`. La documentazione del modulo e dei trait di `ldict-ipc` è il contratto; `MemoryTransport` ne è il riferimento.

## Test

- `pipe_created_with_reject_remote_and_first_instance`, `concurrent_clients_never_see_pipe_busy`, `two_daemons_race_exactly_one_survives` (anche fra processi, ripetuto).
- DACL letta dalla pipe reale: accesso al solo utente corrente.
- Il client verifica che la pipe appartenga all'utente corrente prima di scrivere, e apre con un livello di impersonificazione limitato.
- Timeout di scrittura, `shutdown` che sblocca un `read`, lettura bloccata che non blocca la scrittura, dati già scritti che arrivano prima della fine, client ucciso che chiude la connessione entro un secondo.
- Nome della pipe uguale per percorsi che differiscono solo per maiuscole.

L'`unsafe` resta confinato in questo modulo, con un commento `SAFETY` per blocco. Nessun buffer o `OVERLAPPED` può essere liberato con un'operazione ancora in corso.

## Fatta quando

Verifiche di `specs/README.md` verdi su Windows; i test di corsa ripetuti almeno 200 volte senza fallimenti.
