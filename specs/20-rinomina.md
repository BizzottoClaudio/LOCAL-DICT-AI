# 20: rinomina in `local-dict-ai`

Piano, da confermare: nessuna sostituzione è ancora fatta. Su tutti e due i sistemi, Mac e PC-HOME. Dipende da 19. Competenza: tutto il repo tranne `spikes/`, `docs/spikes/` e le spec 01-19, che sono storia e restano come sono.

Rivisto da un agente avversario il 29/12/2026.

## Assunzioni

- L'utente ha accettato con un "ok" generico l'ambito proposto: si rinomina **tutto ciò che si vede** (comandi, cartelle, bundle, etichette, registro, pipe, socket, variabili d'ambiente, script, documenti, messaggi). Restano invariati i nomi interni dei crate libreria: `ldict-core`, `ldict-engine`, `ldict-ipc`, `ldict-models`, `ldict-proto`, e quindi i loro moduli e i `use ldict_…`.
- **Nessuna compatibilità con i nomi vecchi.** L'unica installazione esistente è quella dell'utente, sulle sue due macchine. Il codice e gli script conoscono solo i nomi nuovi: niente migrazione automatica, niente variabili vecchie riconosciute, niente avvisi su installazioni vecchie. Il passaggio delle due installazioni è una procedura a mano, una volta sola (vedi sotto).
- I nomi qui sotto sono una proposta; quelli da confermare sono in fondo.
- Il protocollo privato e gli exit code non cambiano. Cambia l'indirizzo del daemon, quindi una CLI nuova non vede un daemon vecchio: per questo la vecchia installazione si toglie prima di installare la nuova.

## Nomi

| Cosa | Oggi | Dopo |
|---|---|---|
| CLI | `ldict`, `ldict.exe` | `local-dict-ai`, `local-dict-ai.exe` |
| Daemon | `ldictd`, `ldictd.exe` | `local-dict-ai-daemon`, `local-dict-ai-daemon.exe` |
| Pacchetti cargo degli eseguibili | `crates/ldict`, `crates/ldictd` | `crates/local-dict-ai`, `crates/local-dict-ai-daemon` (vedi scelta 2) |
| Nome mostrato (richiesta del microfono, Impostazioni, messaggi) | LDict | Local Dict AI |
| Cartella dati (`paths::APP`) | `ldict` | `local-dict-ai` |
| Log del daemon | `ldictd.log` | `daemon.log` |
| Socket e lock | `<data>/run/ldictd.sock`, `ldictd.lock` | `<data>/run/daemon.sock`, `daemon.lock` |
| Variabili d'ambiente | `LDICT_…` | `LOCAL_DICT_AI_…`, tutte, anche quelle solo dei test |

macOS:

| Cosa | Oggi | Dopo |
|---|---|---|
| Bundle | `~/Applications/LDict.app` | `~/Applications/LocalDictAI.app` |
| `CFBundleName`, `CFBundleDisplayName` | `LDict`, assente | `Local Dict AI` |
| Etichetta launchd e `CFBundleIdentifier` | `local.ldict.daemon` | `local.local-dict-ai.daemon` |
| Identificatore della CLI firmata | `local.ldict.daemon.cli` | `local.local-dict-ai.daemon.cli` |
| Dati e `config.toml` | `~/Library/Application Support/ldict` | `~/Library/Application Support/local-dict-ai` |
| Log | `~/Library/Logs/ldict` | `~/Library/Logs/local-dict-ai` |
| Certificato | `…/ldict-signing`, CN `LDict Signing` | `…/local-dict-ai-signing`, CN `Local Dict AI Signing` |
| Lavori dei test | `local.ldict.test.…` | `local.local-dict-ai.test.…` |

Windows:

| Cosa | Oggi | Dopo |
|---|---|---|
| Programmi | `%LOCALAPPDATA%\Programs\ldict` | `%LOCALAPPDATA%\Programs\local-dict-ai` |
| Dati, modelli, log | `%LOCALAPPDATA%\ldict` | `%LOCALAPPDATA%\local-dict-ai` |
| `config.toml` | `%APPDATA%\ldict\config.toml` | `%APPDATA%\local-dict-ai\config.toml` |
| Valore in `HKCU\…\Run` | `ldict` | `local-dict-ai` |
| Valori dei test | `ldict-test-…` | `local-dict-ai-test-…` |
| Named pipe | `\\.\pipe\ldictd-<hash>` | `\\.\pipe\local-dict-ai-<hash>` |
| Processo verificato prima di fermarlo (`windows/stop.rs`) | `ldictd.exe` | `local-dict-ai-daemon.exe` |

## Limiti di lunghezza

Conti in byte UTF-8, ricontrollati dal revisore.

- **Socket Unix su macOS**: `sun_path` è di 104 byte con lo zero finale; qui si tiene come massimo 103.
  - `/Users/<utente>/Library/Application Support/local-dict-ai/run/daemon.sock`: 65 + utente, ci stanno nomi utente fino a 38 byte. Con `local-dict-ai-daemon.sock` sarebbe 79 + utente, solo fino a 24: per questo il socket si chiama `daemon.sock`.
  - Test del servizio (`service_macos.rs`): con il prefisso attuale allungato in `local-dict-ai è & ` si arriverebbe a 101 byte, a 2 dal limite. Il prefisso diventa `lda è & ` (91 byte), che conserva i caratteri non ASCII e lo spazio.
  - Un test calcola il socket per un utente di 38 byte con `Paths::resolve` e `UnixTransport::new` e controlla che stia nei 103.
- **Comando in `HKCU\…\Run`**: `LONGEST_COMMAND` è 260 unità UTF-16; il comando è di 73 + utente.
- **Percorsi Windows** (`MAX_PATH`): il più lungo, il `.part` di Whisper Large, è di 82 + utente.
- **Named pipe**: 256 caratteri; la più lunga, con `-guard`, è di 61.
- **Nome del processo su macOS**: il kernel lo tronca a 16 caratteri, `local-dict-ai-daemon` ne ha 20. In `docs/macos.md` la prova "Daemon ucciso" usa `pkill -9 -f '/Contents/MacOS/local-dict-ai-daemon$'` invece di `pkill -x`.
- `CFBundleName`: `Local Dict AI` ha 13 caratteri, sotto i 15 consigliati.

## Da fare, in quest'ordine

Ogni passo è un commit, con le verifiche di `specs/README.md` verdi.

1. **Nomi in un posto solo.** Costanti in `ldict-proto`, da cui dipendono tutti quelli che scrivono messaggi con il nome (`ldict-engine` compreso): nome della CLI, del daemon, nome mostrato. Etichetta e valore Run come costante unica nei moduli del servizio. I messaggi e i rimedi (`run \`ldict models pull …\``, "allow LDict") prendono il nome da lì. Nessun cambio di comportamento.
2. **Rinomina** del codice, dei test e dei dati attesi (`installed.plist`; l'hash della pipe in `windows/tests.rs` cambia solo nel prefisso), degli script (`bundle.sh`, `build.ps1`) e di `ci.yml`.
   - Se si rinominano i pacchetti cambiano anche `-p`, `--features ldictd/…` e `CARGO_BIN_EXE_…`. `service.rs` cerca `] process <id>: ` nel log, quindi non dipende dal target dei log.
   - In PowerShell una proprietà con il trattino va fra virgolette: `$run.'local-dict-ai'`, altrimenti è un errore di sintassi (`build.ps1`, `docs/windows.md`).
3. **Guardia dei test launchd.** `GUARDIAN` toglie solo i lavori `gui/[0-9]*/local.ldict.test.?*`. Il prefisso diventa una `macro_rules!` che restituisce il letterale (`concat!` non accetta costanti), usata sia per l'etichetta sia nel `case` della guardia, così non possono divergere. Un test verifica che la guardia rifiuti `local.local-dict-ai.daemon`. Questi test restano `#[ignore]` e girano solo in CI.
4. **Documenti**: `PLAN.md` (togliere "nomi provvisori" e il punto aperto "Nomi definitivi"; contratto della CLI, percorsi, variabili), `TEST-PLAN.md`, `docs/macos.md`, `docs/windows.md`, `docs/integrazione.md`, `specs/README.md`. In `docs/macos.md` la nota sui test del servizio dice che girano solo in CI, senza spiegare come lanciarli in locale.
5. **Passaggio delle installazioni dell'utente**, vedi sotto.

## Passaggio delle installazioni dell'utente

Una volta sola, a mano, sulle due macchine. I passi 1-2 si fanno **con gli script della versione vecchia**, prima del `git pull` che porta la rinomina. Se il pull è già fatto, si usano quelli del commit precedente da un worktree a parte (`git worktree add ../ldict-old <commit>`, poi `../ldict-old/scripts/…`). Copiare lo script da solo non basta: ricava il repo dalla propria posizione.

### Mac

1. Facoltativo, per togliere "LDict" dall'elenco del microfono: `tccutil reset Microphone local.ldict.daemon`. Va fatto finché il bundle vecchio esiste.
2. `scripts/macos/bundle.sh purge`. Toglie il lavoro con la sua etichetta, il bundle, il socket, i log e il certificato vecchio, e lascia configurazione e modelli. Chiudere prima le applicazioni che stanno dettando.
3. `mv ~/Library/Application\ Support/ldict ~/Library/Application\ Support/local-dict-ai`
4. `git pull`, poi `scripts/macos/bundle.sh install` e `scripts/macos/bundle.sh authorize`. Il permesso del microfono va dato di nuovo, perché è legato all'identificatore del bundle. Il certificato nuovo viene creato da `install`.
5. Aggiornare il percorso nelle applicazioni chiamanti, ed eventualmente il collegamento nel `PATH`: `~/Applications/LocalDictAI.app/Contents/MacOS/local-dict-ai`.

Se `bundle.sh purge` vecchio non fosse disponibile, il minimo a mano è `launchctl bootout gui/$(id -u)/local.ldict.daemon`, **sempre con l'etichetta**: senza, chiude la sessione con tutte le applicazioni. Poi si cancellano `~/Library/LaunchAgents/local.ldict.daemon.plist` e `~/Applications/LDict.app`.

### PC-HOME

1. `scripts\windows\build.ps1 uninstall`. Ferma il daemon, toglie il valore Run se era di quella copia, toglie i programmi e lascia dati e configurazione.
2. `Rename-Item "$env:LOCALAPPDATA\ldict" local-dict-ai` e `Rename-Item "$env:APPDATA\ldict" local-dict-ai`.
3. `git pull`, poi `scripts\windows\build.ps1 install` e, per l'avvio al login, `local-dict-ai.exe service install`. Defender potrebbe bloccare il programma con il nome nuovo (`os error 225`): `docs/windows.md` dice come consentirlo.
4. Aggiornare il percorso nelle applicazioni chiamanti: `%LOCALAPPDATA%\Programs\local-dict-ai\local-dict-ai.exe`.

Su tutte e due: `config.toml` resta valido, a meno che `model` contenga un percorso assoluto dentro la cartella vecchia; `doctor` lo segnala come modello mancante.

## Test

- Quelli di oggi con i nomi nuovi, più il test della lunghezza del socket e quello della guardia.
- I test che caricano lavori veri in launchd girano solo in CI, mai sul Mac dell'utente, come oggi.
- Prove dell'utente, dopo il passaggio:
  - Mac: richiesta del microfono a nome di Local Dict AI; dettatura; riavvio e permesso ancora presente; `bundle.sh update` senza nuova richiesta; un'applicazione chiamante; checklist di `docs/macos.md`.
  - PC-HOME: avvio al login (disconnessione e rientro); dettatura; un'applicazione chiamante; checklist di `docs/windows.md`.
  - Da guardare sul Mac: quale nome mostrano la richiesta del microfono, Privacy e sicurezza ed Elementi login, se `Local Dict AI` o `LocalDictAI`, il nome del file. Se compare il nome del file, si può passare a `Local Dict AI.app`.

## Fatta quando

Verifiche di `specs/README.md` verdi e CI verde sui due sistemi. `git grep -n -E 'ldict|LDict|LDICT'` (con le maiuscole, così `LocalDictAI` non conta) trova solo i nomi dei crate libreria, `spikes/`, `docs/spikes/` e le spec 01-19. Passaggio e prove dell'utente fatti sulle due macchine.

## Scelte che spettano all'utente

1. **Nomi esatti**: comandi `local-dict-ai` e `local-dict-ai-daemon`; `LocalDictAI.app` (o `Local Dict AI.app`); nome mostrato "Local Dict AI"; etichetta `local.local-dict-ai.daemon`.
2. **Pacchetti cargo dei due eseguibili.** Consigliato: rinominarli come i programmi (`-p local-dict-ai-daemon`, `--features local-dict-ai-daemon/metal`). In alternativa restano `ldict`/`ldictd` con `[[bin]] name = …`: meno modifiche, ma nei comandi di sviluppo restano i nomi vecchi.
3. **Branch aperti.** `t3/aggiornamento-tramite-release-github` (`ldict update`, con `ldict-release.json`, gli zip e `LDICT_UPDATE_URL`) e `t3/scelta-e-cambio-del-modello` toccano gli stessi file. Consigliato: integrarli prima e rinominare dopo, così la rinomina copre anche i loro nomi e i conflitti si risolvono una volta sola.
