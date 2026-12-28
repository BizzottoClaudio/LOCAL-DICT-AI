# 06: codec e socket Unix

Competenza: `crates/ldict-proto/src/codec.rs`, `crates/ldict-ipc/src/unix.rs`, test in `crates/ldict-ipc/tests/` con nomi che iniziano per `unix_`. La documentazione dei moduli e dei trait di `ldict-ipc` è il contratto; `MemoryTransport` ne è il riferimento.

## Test

- Codec: andata e ritorno, byte arbitrari, righe enormi con memoria limitata, invarianza allo spezzettamento, versione diversa riconosciuta anche con `body` ignoto. Il testo dei messaggi non finisce mai negli errori.
- Socket: `stale_socket_file_is_recovered`, `two_daemons_race_exactly_one_survives` (anche fra processi e con un socket orfano presente, ripetuto), `socket_dir_is_0700_and_socket_0600`, `existing_0755_dir_is_tightened_at_startup`, directory che è un symlink o di altri rifiutata.
- Timeout di scrittura, `shutdown` che sblocca un `read`, dati già scritti che arrivano prima della fine, `BrokenPipe` invece di SIGPIPE, percorso oltre il limite di lunghezza di `sockaddr_un` con errore chiaro.

## Fatta quando

Verifiche di `specs/README.md` verdi su macOS e in CI Linux; i test di corsa ripetuti almeno 200 volte senza fallimenti.
