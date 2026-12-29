# 17: idle unload, silenzio finale, stdin

M4, su tutti e due i sistemi. Competenza: `ldict-core`, `ldict-proto`, `ldictd`, `ldict` (`listen` e argomenti), `docs/windows.md` per configurazione e opzioni. Fuori ambito: `service`, avvio automatico, `bundle.sh`, `doctor`: ci lavora la spec 16.

Prima di cominciare controllare che cosa esiste già: si completa, non si rifà.

## Da fare

- **Idle unload.** Il modello si scarica dalla memoria dopo un periodo senza sessioni; default 1 ora, 0 lo disattiva, chiave in `config.toml`. Il conteggio usa l'orologio che comprende le sospensioni. Mai durante una sessione o un caricamento; il `listen` successivo ricarica. `status` mostra che il modello non è carico.
- **`--silence-timeout <s>`.** Chiude la sessione, con il testo, dopo N secondi di silenzio successivi al parlato. Non scatta prima che qualcuno abbia parlato: quello è `--no-speech-timeout`. Il motivo della chiusura è distinguibile in `jsonl`.
- **`--cancel-on-stdin-eof`.** Annulla la sessione quando si chiude lo stdin della CLI, quindi anche se l'applicazione chiamante cade. Senza l'opzione lo stdin non si legge. I dati ricevuti si scartano. Stdin già chiuso all'avvio: annullamento immediato, senza lasciare la sessione aperta. Su Windows deve valere per pipe, file e console, senza bloccare l'uscita della CLI.
- Interazioni definite e provate: keyword, `stop`, `cancel` e i tre limiti che scattano insieme.
- `PROTOCOL_VERSION` sale solo se il protocollo cambia. `PLAN.md` e `TEST-PLAN.md` aggiornati.

## Test

- `ldict-core`: tabella e proprietà estese ai nuovi casi; mutation testing su `ldict-core` senza mutanti non catturati.
- Livello 2 con orologio finto: scadenza dell'idle, 0, sessione che inizia allo scadere, sospensione, ricarica; silenzio con e senza parlato prima; stdin chiuso, chiuso subito, chiamante ucciso, stdin mai chiuso con uscita normale.

## Fatta quando

Verifiche di `specs/README.md` verdi su Windows, CI verde sui due sistemi, test nuovi ripetuti 50 volte senza fallimenti.
