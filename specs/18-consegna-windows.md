# 18: consegna su Windows e pagina per le applicazioni

Parte di M5 che non dipende da `doctor`. Competenza: `scripts/windows/`, `docs/`, `TEST-PLAN.md`, e i due test instabili qui sotto. Fuori ambito: `ldict service` e avvio automatico (spec 16), `doctor`, `scripts/macos/`.

## Da fare

- `scripts/windows/build.ps1`, l'equivalente di `bundle.sh`, senza diritti di amministratore:
  - `build`: compila `ldict.exe` e `ldictd.exe` in release con le feature di `docs/windows.md` (Vulkan e microfono) e produce uno zip con i due eseguibili, versione e commit. Errore chiaro se manca un prerequisito.
  - `install` e `update`: copiano i due file in una cartella stabile fuori dal repo (`%LOCALAPPDATA%\Programs\ldict`), così una pulizia di `target` non toglie il programma; fermano il daemon, sostituiscono per rename, riavviano. Se la nuova copia non risponde lo dicono e resta il modo di tornare indietro. Ripetibili, anche a daemon attivo. La registrazione all'avvio la fa solo `ldict service install`.
  - `uninstall`: toglie registrazione ed eseguibili; configurazione, modelli e log restano.
  - Cartelle di destinazione e dei dati sostituibili, per le prove.
- `docs/integrazione.md`, per chi chiama `ldict` da un'applicazione su macOS o Windows: esempio minimo, `text` contro `jsonl` con gli eventi, exit code e che cosa fare per ciascuno, `stop` e `cancel` con `--session`, fine per silenzio, `--cancel-on-stdin-eof` e pipe ereditate, UTF-8, contesa del microfono (exit 4). Esempi brevi in Node e in Python, eseguiti davvero contro il daemon a copione. Niente che non sia vero nel codice.
- Test instabili: `session_cancelled_before_the_opening…` e `commands_on_the_models…` contano sull'ordine di due connessioni; correggerli come quello della spec 17.

## Fatta quando

Verifiche di `specs/README.md` verdi e CI verde. `build` provato davvero su PC-HOME; `install`, `update` e `uninstall` provati con cartelle temporanee, senza registro. I passi dell'utente per passare dall'installazione attuale a quella nuova sono in `docs/windows.md`.
