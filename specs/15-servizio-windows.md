# 15: servizio Windows e avvio automatico

Seconda parte di M3, solo Windows. Competenza: `ldict`, `ldict-ipc` dove serve al processo, `ldictd` per lo stretto necessario, `docs/windows.md`. Il servizio macOS e `doctor` sono spec successive: su macOS e Linux `service` esce con 2 e su macOS rimanda a `scripts/macos/bundle.sh`.

## Da fare

- `ldict service install | uninstall | start | stop | restart`, senza diritti di amministratore.
  - `install`: valore in `HKCU\Software\Microsoft\Windows\CurrentVersion\Run` con il percorso assoluto, fra virgolette, di `ldictd.exe` accanto a `ldict.exe`; poi avvia. Ripetibile, e aggiorna il percorso se è cambiato.
  - `uninstall`: ferma il daemon e toglie solo il proprio valore. Configurazione, modelli e log restano.
  - `stop`: chiusura ordinata, con attesa limitata; se il daemon non risponde si termina il suo PID, dopo aver verificato che sia davvero il `ldictd` di questo utente. Deve funzionare anche con un daemon di un'altra versione di protocollo.
- Avvio automatico: se nessun daemon risponde, `listen`, `devices list` e `models` lo avviano e ritentano con attesa crescente e un limite complessivo. `status`, `stop` e `cancel` non avviano nulla. `--no-start` lo disattiva. Se il daemon si chiude subito, exit 3 con il motivo e il percorso del log.
- Processo staccato: nessuna console, nessun handle ereditato (chi legge lo stdout della CLI da una pipe deve vedere EOF quando la CLI esce), fuori dal job del chiamante quando è permesso; se non lo è, si avvia lo stesso.
- Più CLI che avviano insieme: un solo daemon sopravvive e tutte lo usano.
- `unsafe` solo in `ldict-ipc/src/windows/sys.rs`, se serve; preferire librerie sicure per il registro.

## Test

- Livello 2 su Windows, con `LDICT_HOME` temporaneo e un nome di valore del registro diverso da quello vero, che i test tolgono sempre: `autostart_from_cli_in_job`, `stdout_pipe_reaches_eof_after_autostart`, `n_simultaneous_autostarts_one_daemon`, daemon che si chiude subito, `stop` di un daemon bloccato e di uno con protocollo diverso, PID riusato da un altro processo, percorso con spazi, `install` ripetuto.
- Nessun test lascia processi o valori nel registro, nemmeno se fallisce.

## Fatta quando

Verifiche di `specs/README.md` verdi su Windows, CI a richiesta verde sui tre sistemi, livello 2 ripetuto 50 volte senza fallimenti. L'avvio vero al login è una prova dell'utente: scriverne i passi in `docs/windows.md`.
