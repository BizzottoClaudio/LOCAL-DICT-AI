# LDict su macOS

Il daemon gira dentro `~/Applications/LDict.app`, avviato da launchd al login. Solo così il permesso del microfono appartiene a LDict e non al terminale. Il bundle è firmato con un certificato creato sul posto, che resta lo stesso fra una build e l'altra: da lui dipende che macOS riconosca LDict dopo un aggiornamento.

Servono macOS 14.2 o successivo, le Command Line Tools, Rust e CMake (`brew install cmake`). Niente `sudo`.

## Prima dettatura

Dalla radice del repo, in Terminale:

1. **Installare.** macOS può notificare l'aggiunta di un elemento in background: va lasciato attivo.

   ```sh
   scripts/macos/bundle.sh install
   ```

2. **Dare il permesso.** Compare la richiesta di macOS a nome di LDict: accettarla entro due minuti.

   ```sh
   scripts/macos/bundle.sh authorize
   ```

   Atteso: `authorized`, poi `restarted`. Se la richiesta nomina un'altra app, rifiutarla e fermarsi.

3. **Scaricare il modello** (740 MB) e renderlo quello predefinito. Se il download si interrompe, lo stesso comando lo riprende. Non serve riavviare.

   ```sh
   ~/Applications/LDict.app/Contents/MacOS/ldict models pull parakeet-tdt-0.6b-v3
   ~/Applications/LDict.app/Contents/MacOS/ldict models default parakeet-tdt-0.6b-v3
   ```

   Gli altri modelli sono in `ldict models list`. Un GGUF scaricato a mano si indica con il percorso assoluto alla riga `model` di `~/Library/Application Support/ldict/config.toml`, seguita da `scripts/macos/bundle.sh restart`.

4. **Dettare**, chiudendo con la keyword e una pausa.

   ```sh
   ~/Applications/LDict.app/Contents/MacOS/ldict listen --stop-keyword "fine dettatura"
   ```

   Il testo esce su stdout. Con `--format jsonl` l'evento `ready` dice da quando il microfono ascolta e quale dispositivo usa: è quello di ingresso predefinito del sistema, salvo [sceglierne un altro](windows.md#scelta-del-microfono).

Microfono, lingua, vocabolario e GPU si configurano come in [windows.md](windows.md#configurazione), nel `config.toml` del punto 3.

Per scrivere solo `ldict`: `ln -s ~/Applications/LDict.app/Contents/MacOS/ldict` in una directory del `PATH`.

## Uso

| Comando di `scripts/macos/bundle.sh` | Che cosa fa |
|---|---|
| `update` | Ricompila, sostituisce il bundle e riavvia il daemon. Interrompe un'eventuale dettatura in corso |
| `restart` | Riavvia il daemon, per esempio dopo una modifica a `config.toml` o se è caduto |
| `permission` | Stampa lo stato del permesso, senza chiederlo |
| `uninstall` | Toglie tutto tranne configurazione, modelli e certificato |
| `purge` | Toglie anche il certificato: la build successiva sarà un'altra app per macOS e dovrà richiedere il permesso |

Per cancellare anche la decisione sul microfono, `tccutil reset Microphone local.ldict.daemon` **prima** di `uninstall`.

## Se qualcosa non va

| Sintomo | Rimedio |
|---|---|
| Exit 3, daemon non in esecuzione | `bundle.sh restart`, poi i log in `~/Library/Logs/ldict/` |
| Exit 5, accesso non ancora autorizzato | `bundle.sh authorize` |
| Exit 5, accesso negato | Impostazioni di Sistema, Privacy e sicurezza, Microfono, LDict |
| Exit 5, microfono inesistente o nome ambiguo | Il messaggio elenca quelli collegati, come `ldict devices list`: correggere `--device`, o `device` in `config.toml` |
| Exit 6 | `ldict models list`: il modello predefinito, segnato con `*`, deve essere scaricato. Se è un percorso, controllarlo in `config.toml`. Il messaggio può anche dire che il modello non supporta la lingua, o che la GPU di `config.toml` non esiste |
| Exit 8 | Microfono scollegato, riconfigurato o Mac sospeso durante la dettatura. Si riparte con un nuovo `listen` |
| `listen` non sente nulla | Controllare in `ready` quale microfono è in uso, il dispositivo di ingresso e il livello nelle impostazioni Suono |

## Sviluppo

- `cargo run -p ldictd --features microphone` funziona, ma il microfono è attribuito al terminale: il log lo segnala. Con `LDICT_HOME` diverso non interferisce con il daemon installato.
- Test su un microfono finto: `cargo test -p ldict-engine --features fake-microphone`.
- Test sul microfono vero, che non conserva l'audio e si dichiara `SKIPPED` se mancano dispositivo o permesso: `cargo test -p ldict-engine --features microphone --test microphone -- --ignored`. Usa il permesso del terminale. Con `lists_the_devices` in fondo chiede solo l'elenco dei dispositivi, senza aprirne.
