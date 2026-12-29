# LDict su Windows

Windows x64 con una GPU che ha un driver Vulkan. Il daemon è un normale processo dell'utente: lo avvia il primo comando che ne ha bisogno e, se lo si installa, il login. Nessun passo chiede diritti di amministratore, salvo installare i requisiti che mancano.

## Requisiti

- Rust (`rustup`), Visual Studio Build Tools 2022 con «Sviluppo di applicazioni desktop con C++», che comprende CMake.
- Vulkan SDK **1.4.350.0**, non una versione successiva: potrebbe non compilare gli shader di transcribe.cpp. Così si copiano solo i file, senza toccare il sistema:

  ```powershell
  winget install --id KhronosGroup.VulkanSDK -e -v 1.4.350.0 --override "--root C:\VulkanSDK\1.4.350.0 --accept-licenses --default-answer --confirm-command install copy_only=1"
  ```

## Prima dettatura

In PowerShell, dalla radice del repo:

1. **Compilare** (circa 5 minuti la prima volta). Le due variabili valgono solo per questa finestra; la seconda serve se `cmake` non è nel `PATH`.

   ```powershell
   $env:VULKAN_SDK = "C:\VulkanSDK\1.4.350.0"
   $env:PATH += ";${env:ProgramFiles(x86)}\Microsoft Visual Studio\2022\BuildTools\Common7\IDE\CommonExtensions\Microsoft\CMake\CMake\bin"
   cargo build --release --locked --features ldictd/vulkan,ldictd/microphone
   ```

2. **Installare il servizio.** Avvia il daemon, ora e a ogni login. Non apre finestre. Il passo è facoltativo: `listen`, `devices list` e `models` avviano comunque il daemon se non è in esecuzione, salvo `--no-start`.

   ```powershell
   target\release\ldict.exe service install
   target\release\ldict.exe status
   ```

3. **Scaricare il modello** (740 MB) e renderlo quello predefinito. Se il download si interrompe, lo stesso comando lo riprende. Gli altri modelli sono in `ldict models list`.

   ```powershell
   target\release\ldict.exe models pull parakeet-tdt-0.6b-v3
   target\release\ldict.exe models default parakeet-tdt-0.6b-v3
   ```

4. **Dettare**, chiudendo con la keyword e una pausa.

   ```powershell
   target\release\ldict.exe listen --stop-keyword "fine dettatura"
   ```

   Il testo esce su stdout. Il microfono è quello di ingresso predefinito del sistema, salvo [sceglierne un altro](#scelta-del-microfono). La primissima dettatura con ogni modello, e la prima dopo un aggiornamento del driver, può far aspettare il testo 10-20 secondi: il driver compila gli shader.

## Servizio

| Comando | Effetto |
|---|---|
| `ldict service install` | Registra `ldictd.exe`, quello accanto a `ldict.exe`, per l'avvio al login, e lo avvia. Si può ripetere |
| `ldict service uninstall` | Toglie l'avvio al login e ferma il daemon. Configurazione, modelli e log restano |
| `ldict service start`, `stop`, `restart` | Avvia, ferma, riavvia |

- Non è un servizio di Windows, che non vedrebbe il microfono, ma il valore `ldict` in `HKCU\Software\Microsoft\Windows\CurrentVersion\Run`. Se il daemon viene disattivato in Gestione attività, App di avvio, `install` non lo riattiva: va riattivato lì.
- `stop` chiude una sessione in corso restituendo il testo dettato fino a quel punto. Se il daemon non reagisce entro 5 secondi viene terminato.
- Dopo aver spostato i programmi: `service install` dalla nuova posizione, poi `service restart`.
- Per aggiornarli: `service stop`, sostituire i file o ricompilare, `service start`.

### Prova dell'avvio al login

1. `ldict service install`, poi `ldict status`: exit 0.
2. Disconnettersi e rientrare, senza lanciare alcun comando `ldict`.
3. Dopo un minuto, `Get-Process ldictd | Select-Object Id, Path, StartTime`: un solo processo, con il percorso giusto, avviato dopo il login. Non deve essere apparsa alcuna finestra.
4. `ldict listen --no-start --stop-keyword "fine dettatura"`: deve funzionare, microfono compreso.
5. Ripetere i passi 2-4 dopo un riavvio del PC.
6. `ldict service uninstall`, disconnettersi e rientrare: `ldict status` deve dare exit 3.

## Configurazione

`%APPDATA%\ldict\config.toml`, tutto facoltativo. Dopo una modifica: `ldict service restart`.

```toml
device = "Microfono (USB Audio)"              # nome o id; senza, il predefinito di sistema
language = "it"                               # Whisper e Qwen3-ASR; Parakeet la rileva da solo
vocabulary = ["pull request", "Kubernetes"]   # termini da preferire, i più importanti per primi
gpu = "NVIDIA GeForce RTX 5070"               # "off" per la CPU; senza, la scelta è automatica
idle_unload_s = 3600                          # secondi senza dettature dopo cui il modello lascia la memoria; 0 = mai
```

`--device`, `--language` e `--vocabulary` valgono per una sola dettatura. Il vocabolario aiuta Whisper e Qwen3-ASR, poco o nulla Parakeet. `ldict status` dice su quale dispositivo è caricato il modello, o che non è caricato (`not loaded`): la dettatura successiva lo ricarica, e intanto l'audio viene già registrato.

## Fine della dettatura

Oltre alla keyword e a `ldict stop`:

| Opzione di `listen` | Effetto |
|---|---|
| `--silence-timeout 3` | Chiude, con il testo, dopo 3 secondi di silenzio successivi al parlato |
| `--no-speech-timeout 10` | Chiude se nessuno parla entro 10 secondi |
| `--timeout 60` | Durata massima, exit 7 se la raggiunge; senza, 5 minuti |
| `--cancel-on-stdin-eof` | Annulla, exit 130, quando si chiude lo stdin |

- Con `--format jsonl` il motivo è `stop_reason` nell'evento `end`: `silence`, `no_speech`, `timeout`.
- `--cancel-on-stdin-eof` serve alle applicazioni che avviano `ldict`: gli danno una pipe come stdin e la tengono aperta, così se cadono il microfono si chiude. La pipe non deve essere ereditata da altri processi, che la terrebbero aperta. Con lo stdin vuoto (`NUL`) l'annullamento è immediato; in una console lo provoca Ctrl+Z seguito da Invio.

## Scelta del microfono

```powershell
target\release\ldict.exe devices list                      # nome e id; * è il predefinito di sistema
target\release\ldict.exe listen --device "Microfono (USB Audio)" --stop-keyword "fine dettatura"
```

- Il nome va scritto per intero, le maiuscole non contano. Se due microfoni hanno lo stesso nome serve l'id.
- `--device` vale per una sola dettatura e pretende quel microfono: se manca, exit 5 con l'elenco di quelli collegati.
- `device` in `config.toml` è una preferenza: se il microfono non è collegato si usa il predefinito di sistema, con un avviso su stderr. Appena lo si ricollega torna in uso, senza riavviare il daemon.
- Con `--format jsonl` l'evento `ready` dice quale microfono è in uso.

## Se qualcosa non va

Per primo `ldict doctor`: dice che cosa impedisce di dettare e come rimediare, senza cambiare nulla. Dà exit 0 se si può dettare.

I log sono in `%LOCALAPPDATA%\ldict\logs`.

| Sintomo | Rimedio |
|---|---|
| Build: `VULKAN_SDK is not set` | Impostarla nella finestra in cui si compila |
| Build: CMake non trovato | Il `PATH` del passo 1; con Visual Studio completo la cartella è `Community` o `Professional` sotto `Program Files` |
| Build: `failed to remove file` su `ldictd.exe` | Il daemon è in esecuzione: `ldict service stop` |
| Exit 3, `the daemon is not running` | `status`, `stop`, `cancel` e `--no-start` non avviano il daemon: `ldict service start` |
| Exit 3, `the daemon ended at once` | Il messaggio dice il motivo, per esempio un errore in `config.toml`, e dov'è il log |
| Exit 3, `cannot start …` con `os error 225` | Microsoft Defender ha bloccato `ldictd.exe`: i dettagli sono in Sicurezza di Windows, Cronologia protezione. È successo durante i test del servizio, con `Behavior:Win32/Persistence.A!ml`: i programmi non sono firmati e si registrano per l'avvio al login. Se consentirlo lo decide chi usa il PC |
| Exit 3, `the peer speaks protocol version` | È in esecuzione il daemon di un'altra versione: `ldict service restart` |
| `service stop`: `is not the daemon of this user` | Un altro programma risponde al posto del daemon e non viene toccato: il messaggio dice quale |
| Exit 5 | `ldict doctor` dice quale di questi casi è. Impostazioni, Privacy e sicurezza, Microfono: consentire l'accesso alle app desktop. Controllare che ci sia un dispositivo di ingresso. Se il microfono scelto non esiste o il suo nome è ambiguo, il messaggio elenca quelli collegati |
| Exit 6 | Il messaggio dice se il modello non è scaricato, se non supporta la lingua o se la GPU di `config.toml` non esiste, con l'elenco di quelle disponibili |
| Decodifiche di secondi, `status` dice `CPU` | La GPU non è utilizzabile o non ha memoria libera: chiudere ciò che la occupa, poi `ldict service restart` |
| Dopo molti cambi di modello la memoria video non torna libera | Fino a circa 1,2 GB resta al processo: `ldict service restart` |

## Sviluppo

- Elenco dei microfoni dal sistema vero, senza aprirne: `cargo test -p ldict-engine --features microphone --test microphone -- --ignored lists_the_devices --nocapture`.
- I test del servizio scrivono in `HKCU\...\Run` un valore `ldict-test-…` e lo tolgono; il nome viene dalla variabile `LDICT_RUN_VALUE`, che serve solo a questo. Non toccano il servizio installato. Sono esclusi di default e girano nella CI; per lanciarli: `cargo test -p ldictd --features ldictd/scripted --test blackbox service:: -- --ignored`. Sul proprio PC possono far intervenire Defender, che poi blocca `target\debug\ldictd.exe` e fa fallire anche gli altri test con `os error 225`.
- Senza Vulkan: `--features ldictd/transcribe-cpp`, solo CPU. Senza motore, per i test: `--features ldictd/scripted`.
- Modelli reali, con una propria registrazione in italiano, WAV mono a 16 kHz, e accanto un `.txt` con lo stesso nome e la trascrizione. Le ultime due parole fanno da keyword:

  ```powershell
  $env:LDICT_REAL_MODELS = "C:\ldict-spike\models"; $env:LDICT_REAL_WAV = "C:\registrazioni\prova.wav"
  cargo test -p ldictd --features ldictd/scripted,ldictd/vulkan --test blackbox real_models -- --nocapture
  ```
