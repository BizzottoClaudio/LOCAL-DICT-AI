# 11: catalogo e download dei modelli

Prima parte di M2. Competenza: nuovo crate `crates/ldict-models/`, sua voce nel workspace. Nessun messaggio di protocollo, nessuna modifica a daemon e CLI: il collegamento è una spec successiva.

## Da fare

- Catalogo incorporato dei quattro modelli di `PLAN.md`: id, nome, URL con commit fissato, dimensione, SHA-256, licenza, lingue, backend minimo. Valori verificati alla fonte; punto di partenza `spikes/runtime/scripts/fetch-data.sh`.
- Archivio locale in una directory data dal chiamante: elenco con stato (assente, parziale, presente), percorso di un modello, rimozione.
- Download bloccante con avanzamento via callback e annullamento: file `.part`, ripresa con `Range`, gestione di 416 e di server che ignorano `Range`, spazio su disco verificato prima, hash sull'intero file, rename atomico. Un solo scrittore per id, anche fra processi; lock rilasciato se il processo muore.
- URL di base sostituibile solo dal codice, per i test. Solo HTTPS in produzione, redirect verso HTTP rifiutati, timeout di connessione e di stallo.
- Niente async; client HTTP piccolo e diffuso, con TLS che funzioni su macOS e Windows senza installazioni.

## Test

- Server HTTP locale a copione. Proprietà di `TEST-PLAN.md`: per ogni punto di interruzione e ripresa, o il file finale ha l'hash giusto o non esiste.
- `concurrent_pull_same_id_single_writer`, `hash_mismatch_leaves_no_final_file`, connessione chiusa a metà, 416, disco pieno (simulato), annullamento, `.part` più lungo del file, server che cambia contenuto fra una ripresa e l'altra.
- Prova reale su richiesta, saltata di default: scaricare un modello dal catalogo.

## Fatta quando

Verifiche di `specs/README.md` verdi su Windows, CI a richiesta verde sui tre sistemi, i quattro URL verificati con dimensione e hash dichiarati dalla fonte.
