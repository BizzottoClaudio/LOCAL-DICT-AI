# 16: servizio macOS e avvio automatico

Terza parte di M3, solo macOS. Competenza: `ldict` (`service`, avvio automatico), `ldict-ipc` solo dove serve, `scripts/macos/bundle.sh`, `docs/macos.md`, CI. Fuori ambito: `doctor`, protocollo, comportamento su Windows.

## Da fare

- `ldict service install | uninstall | start | stop | restart` su macOS, senza `sudo`, con gli stessi esiti di Windows (`PLAN.md`, "Contratto della CLI").
  - `install` scrive il LaunchAgent per il bundle in cui si trova `ldict`, lo carica e avvia il daemon. Ripetibile; aggiorna il plist se è cambiato. Fuori da un bundle `.app` rifiuta con un messaggio che rimanda a `scripts/macos/bundle.sh install`: un daemon avviato altrove userebbe il permesso di un'altra app.
  - `uninstall` ferma il daemon e toglie solo il LaunchAgent. Bundle, configurazione, modelli e log restano.
  - `stop` passa da launchd, non dal protocollo, con attesa limitata; se il daemon non esce lo si termina. Il lavoro resta caricato. Funziona anche con un daemon di un'altra versione di protocollo.
  - `start` e `restart` senza installazione: errore chiaro.
- Avvio automatico come su Windows (`listen`, `devices list`, `models`; mai `status`, `stop`, `cancel`; `--no-start`), solo con `launchctl kickstart` del lavoro installato, mai per fork. Non installato: exit 3 con il comando da eseguire. Daemon che si chiude subito: exit 3 con motivo e percorso del log.
- Con `LDICT_HOME` impostata il lavoro installato servirebbe un'altra directory: la CLI non lo avvia e lo dice.
- La logica comune con Windows (attesa, motivo dal log) si condivide, non si copia.
- Un solo posto che sa com'è fatto il plist: `bundle.sh` tiene compilazione, firma, sostituzione e permesso, e per il resto chiama `ldict service`. I suoi comandi e il plist prodotto non cambiano per chi ha già installato: `update` deve funzionare su un'installazione fatta con la versione attuale.

## Test

- Livello 2 su macOS con launchd vero, etichetta diversa da quella installata, bundle, `HOME` e `LDICT_HOME` temporanei: installazione ripetuta, percorso con spazi, avvio automatico, più CLI insieme e un solo daemon, `stop` di un daemon bloccato e di uno con protocollo diverso, daemon che si chiude subito, `uninstall` che lascia i dati, `LDICT_HOME`, EOF sulla pipe di stdout.
- Nessun test lascia lavori in launchd, processi o file, nemmeno se fallisce. Se lanciarli disturba chi usa il Mac (notifiche di elementi in background), sono `#[ignore]` e girano in CI, come quelli di Windows.

## Fatta quando

Verifiche di `specs/README.md` verdi su macOS, CI verde sui due sistemi, test del servizio ripetuti 50 volte senza fallimenti in CI o sul Mac. `PLAN.md`, `TEST-PLAN.md` e `docs/macos.md` aggiornati, con i passi delle prove dell'utente: aggiornamento dell'installazione, login, daemon ucciso che riparte al `listen` successivo.
