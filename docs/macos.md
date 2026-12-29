# Local Dict AI su macOS

Il daemon gira dentro `~/Applications/LocalDictAI.app`, avviato da launchd al login e, se non è in esecuzione, dal primo comando che ne ha bisogno. Solo così il permesso del microfono appartiene a Local Dict AI e non al terminale. Il bundle è firmato con un certificato creato sul posto, che resta lo stesso fra una build e l'altra: da lui dipende che macOS riconosca Local Dict AI dopo un aggiornamento.

Servono macOS 14.2 o successivo, le Command Line Tools, Rust e CMake (`brew install cmake`). Niente `sudo`.

## Prima dettatura

Dalla radice del repo, in Terminale:

1. **Installare.** macOS può notificare l'aggiunta di un elemento in background: va lasciato attivo.

   ```sh
   scripts/macos/bundle.sh install
   ```

2. **Dare il permesso.** Compare la richiesta di macOS a nome di Local Dict AI: accettarla entro due minuti.

   ```sh
   ~/Applications/LocalDictAI.app/Contents/MacOS/local-dict-ai doctor
   ```

   Atteso, alla riga `permission`: `authorized`. Manca ancora il modello, al punto 3. Se la richiesta nomina un'altra app, rifiutarla e fermarsi.

3. **Scaricare il modello** (740 MB) e renderlo quello predefinito: è Parakeet v3, quello che l'installazione suggerisce. Se il download si interrompe, lo stesso comando lo riprende. Non serve riavviare.

   ```sh
   ~/Applications/LocalDictAI.app/Contents/MacOS/local-dict-ai models pull parakeet-tdt-0.6b-v3
   ~/Applications/LocalDictAI.app/Contents/MacOS/local-dict-ai models default parakeet-tdt-0.6b-v3
   ```

   Gli altri modelli sono in `local-dict-ai models list`. Un GGUF scaricato a mano si indica con il percorso assoluto alla riga `model` di `~/Library/Application Support/local-dict-ai/config.toml`, seguita da `local-dict-ai service restart`.

4. **Dettare**, chiudendo con la keyword e una pausa.

   ```sh
   ~/Applications/LocalDictAI.app/Contents/MacOS/local-dict-ai listen --stop-keyword "fine dettatura"
   ```

   Il testo esce su stdout. Con `--format jsonl` l'evento `ready` dice da quando il microfono ascolta e quale dispositivo usa: è quello di ingresso predefinito del sistema, salvo [sceglierne un altro](windows.md#scelta-del-microfono).

Microfono, lingua, vocabolario e GPU si configurano come in [windows.md](windows.md#configurazione), nel `config.toml` del punto 3.

Per scrivere solo `local-dict-ai`: `ln -s ~/Applications/LocalDictAI.app/Contents/MacOS/local-dict-ai` in una directory del `PATH`.

## Uso

`listen`, `devices list` e `models` avviano il daemon se non è in esecuzione, salvo `--no-start`; `status`, `stop` e `cancel` no.

| Comando | Che cosa fa |
|---|---|
| `local-dict-ai service install` | Registra il daemon del bundle in cui si trova `local-dict-ai` per l'avvio al login, e lo avvia. Si può ripetere, per esempio dopo aver spostato il bundle |
| `local-dict-ai service uninstall` | Toglie l'avvio al login e ferma il daemon. Bundle, configurazione, modelli e log restano |
| `local-dict-ai service start`, `stop`, `restart` | Avvia, ferma, riavvia. `restart` serve dopo una modifica a `config.toml` |

`local-dict-ai doctor` dice che cosa impedisce di dettare e come rimediare: versioni, daemon, avvio al login, configurazione, permesso, microfono, modello, GPU e percorsi dei file. Non cambia nulla, salvo chiedere il permesso del microfono se macOS non l'ha ancora fatto; con `--format json`, o senza un terminale, non chiede nemmeno quello. Dà exit 0 se si può dettare, altrimenti il codice che darebbe `listen`.

- `stop` chiude una dettatura in corso restituendo il testo fino a quel punto. Se il daemon non reagisce entro 5 secondi viene terminato.
- Il daemon fermato riparte al primo comando che ne ha bisogno, o al login: per impedirlo, `uninstall`.
- Con `LOCAL_DICT_AI_HOME` impostata questi comandi rifiutano e nessun altro avvia il daemon: quello installato userebbe un'altra directory.

### Aggiornare

Senza sorgenti né compilatore, dall'ultima [release](release.md):

```sh
local-dict-ai update --check   # dice soltanto se ce n'è una più recente
local-dict-ai update
```

Il permesso del microfono resta. Se la nuova versione non parte, torna da sola quella di prima. Durante una dettatura rifiuta, con exit 4.

Anche la prima installazione può partire da una release, senza Rust né CMake. Va scaricata con `curl`: macOS blocca i programmi non notarizzati scaricati dal browser. Poi si riprende dal passo 2 della prima dettatura.

```sh
cd "$(mktemp -d)"
curl -fLO https://github.com/BizzottoClaudio/LOCAL-DICT-AI/releases/latest/download/local-dict-ai-macos-aarch64.zip
unzip -q local-dict-ai-macos-aarch64.zip
./bundle.sh install
```

### Script

Il resto lo fa lo script del repo, o quello del pacchetto di una release:

| Comando di `scripts/macos/bundle.sh` | Che cosa fa |
|---|---|
| `update` | Ricompila, sostituisce il bundle e riavvia il daemon; se non risponde, rimette il bundle di prima. Interrompe un'eventuale dettatura in corso |
| `restart` | Come `local-dict-ai service restart` |
| `authorize` | Come `local-dict-ai doctor`: chiede il permesso, se macOS non l'ha ancora fatto |
| `permission` | Come `local-dict-ai doctor`, senza chiedere il permesso |
| `uninstall` | Toglie tutto tranne configurazione, modelli e certificato |
| `purge` | Toglie anche il certificato: la build successiva sarà un'altra app per macOS e dovrà richiedere il permesso |

Per cancellare anche la decisione sul microfono, `tccutil reset Microphone local.local-dict-ai.daemon` **prima** di `uninstall`.

## Se qualcosa non va

Per primo `local-dict-ai doctor`.

| Sintomo | Rimedio |
|---|---|
| `update`: `there is no release` | Non è ancora stata pubblicata una release |
| `update`: `the new version does not start` | Il motivo è nello stesso messaggio. Se è `config.toml`, correggerlo e ripetere; la versione di prima è già tornata al suo posto |
| Exit 3, `the daemon is not running` | `status`, `stop`, `cancel` e `--no-start` non avviano il daemon: `local-dict-ai service start` |
| Exit 3, `the daemon is not installed` | Eseguire il comando indicato dal messaggio |
| Exit 3, `the daemon ended at once` | Il messaggio dice il motivo, per esempio un errore in `config.toml`, e dov'è il log. Senza motivo, vedere anche `launchd.log` nella stessa cartella |
| Exit 3, `OS_REASON_CODESIGNING` | Il programma è stato sostituito senza ricaricare il lavoro: `local-dict-ai service install` |
| Exit 3, `launchd does not start the daemon` | Il programma mancava o non si poteva eseguire e launchd aspetta a riprovare: `local-dict-ai service install` |
| Exit 3, `the peer speaks protocol version` | È in esecuzione il daemon di un'altra versione: `local-dict-ai service restart` |
| `service install`: `launchd refuses …` | Controllare che Local Dict AI sia attivo in Impostazioni di Sistema, Generali, Elementi login ed estensioni |
| Exit 5, accesso non ancora autorizzato | `local-dict-ai doctor` in un terminale, e accettare la richiesta |
| Exit 5 anche se il permesso è già stato dato | Il daemon è partito prima del consenso: `local-dict-ai service restart` |
| Exit 5, accesso negato | Impostazioni di Sistema, Privacy e sicurezza, Microfono, Local Dict AI |
| Exit 5, microfono inesistente o nome ambiguo | Il messaggio elenca quelli collegati, come `local-dict-ai devices list`: correggere `--device`, o `device` in `config.toml` |
| Exit 6 | `local-dict-ai models list`: il modello predefinito, segnato con `*`, deve essere scaricato. Se è un percorso, controllarlo in `config.toml`. Il messaggio può anche dire che il modello non supporta la lingua, o che la GPU di `config.toml` non esiste |
| Exit 8 | Microfono scollegato, riconfigurato o Mac sospeso durante la dettatura. Si riparte con un nuovo `listen` |
| `listen` non sente nulla | Controllare in `ready` quale microfono è in uso, il dispositivo di ingresso e il livello nelle impostazioni Suono |

## Prove del servizio

Da fare sull'installazione vera; `local-dict-ai` è `~/Applications/LocalDictAI.app/Contents/MacOS/local-dict-ai`.

1. **Aggiornamento** di un'installazione esistente: `scripts/macos/bundle.sh update`. Atteso: `updated`. Poi `local-dict-ai doctor`: `permission` è `authorized`, senza nuove richieste. Una dettatura deve funzionare. Ripetere come primo aggiornamento dopo un login: solo allora launchd controlla la firma.
2. **Login.** Disconnettersi e rientrare senza lanciare comandi `local-dict-ai`. Dopo un minuto `local-dict-ai status` deve dare exit 0 e `local-dict-ai listen --no-start --stop-keyword "fine dettatura"` deve funzionare, microfono compreso. Ripetere dopo un riavvio del Mac.
3. **Daemon ucciso.** `pkill -9 -f '/Contents/MacOS/local-dict-ai-daemon$'`, poi `local-dict-ai status`: exit 3. Poi `local-dict-ai listen --stop-keyword "fine dettatura"`: riparte da solo, con il permesso di Local Dict AI e nessuna richiesta a nome del terminale. Ripetere da un'altra applicazione.
4. **Arresto.** `local-dict-ai service stop` durante una dettatura: `listen` stampa il testo dettato ed esce con 70.
5. **Disinstallazione.** `local-dict-ai service uninstall`, uscire e rientrare: `local-dict-ai status` dà exit 3 e `local-dict-ai listen` dice come installare. `local-dict-ai service install` rimette tutto com'era.
6. **Aggiornamento da una release.** `local-dict-ai update`, anche come primo comando dopo un login. Atteso: `updated to local-dict-ai …`, nessun avviso sul certificato, e una dettatura che funziona senza nuove richieste.
7. **Diagnosi.** `local-dict-ai doctor`: exit 0 e nessun `PROBLEM`, con il microfono e la GPU attesi. Ripetere con il daemon fermo (`local-dict-ai service stop`): `daemon` è `warning` e il daemon resta fermo.

## Sviluppo

- `cargo run -p local-dict-ai-daemon --features microphone` funziona, ma il microfono è attribuito al terminale: il log lo segnala. Con `LOCAL_DICT_AI_HOME` diverso non interferisce con il daemon installato.
- I test del servizio caricano in launchd lavori `local.local-dict-ai.test.…`, con bundle e `HOME` temporanei in `/private/tmp`, e li tolgono anche se falliscono; il nome viene dalla variabile `LOCAL_DICT_AI_LAUNCHD_LABEL`, che serve solo a questo. Non toccano il daemon installato. Sono esclusi di default e girano solo nella CI, mai su un Mac in uso.
- Test su un microfono finto: `cargo test -p ldict-engine --features fake-microphone`.
- Test sul microfono vero, che non conserva l'audio e si dichiara `SKIPPED` se mancano dispositivo o permesso: `cargo test -p ldict-engine --features microphone --test microphone -- --ignored`. Usa il permesso del terminale. Con `lists_the_devices` in fondo chiede solo l'elenco dei dispositivi, senza aprirne.
