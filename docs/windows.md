# LDict su Windows

Windows x64 con una GPU che ha un driver Vulkan. Per ora il daemon si avvia a mano: niente servizio né avvio al login. Nessun passo chiede diritti di amministratore, salvo installare i requisiti che mancano.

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

2. **Avviare il daemon.** Non apre finestre e resta attivo fino a `Stop-Process -Name ldictd` o alla disconnessione.

   ```powershell
   Start-Process target\release\ldictd.exe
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

## Configurazione

`%APPDATA%\ldict\config.toml`, tutto facoltativo. Dopo una modifica il daemon va riavviato.

```toml
device = "Microfono (USB Audio)"              # nome o id; senza, il predefinito di sistema
language = "it"                               # Whisper e Qwen3-ASR; Parakeet la rileva da solo
vocabulary = ["pull request", "Kubernetes"]   # termini da preferire, i più importanti per primi
gpu = "NVIDIA GeForce RTX 5070"               # "off" per la CPU; senza, la scelta è automatica
```

`--device`, `--language` e `--vocabulary` valgono per una sola dettatura. Il vocabolario aiuta Whisper e Qwen3-ASR, poco o nulla Parakeet. `ldict status` dice su quale dispositivo è caricato il modello.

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

I log sono in `%LOCALAPPDATA%\ldict\logs`.

| Sintomo | Rimedio |
|---|---|
| Build: `VULKAN_SDK is not set` | Impostarla nella finestra in cui si compila |
| Build: CMake non trovato | Il `PATH` del passo 1; con Visual Studio completo la cartella è `Community` o `Professional` sotto `Program Files` |
| Build: `failed to remove file` su `ldictd.exe` | Il daemon è in esecuzione: `Stop-Process -Name ldictd` |
| Exit 3, daemon non in esecuzione | Passo 2; se si chiude subito, il motivo è nel log |
| Exit 5 | Impostazioni, Privacy e sicurezza, Microfono: consentire l'accesso alle app desktop. Controllare che ci sia un dispositivo di ingresso. Se il microfono scelto non esiste o il suo nome è ambiguo, il messaggio elenca quelli collegati |
| Exit 6 | Il messaggio dice se il modello non è scaricato, se non supporta la lingua o se la GPU di `config.toml` non esiste, con l'elenco di quelle disponibili |
| Decodifiche di secondi, `status` dice `CPU` | La GPU non è utilizzabile o non ha memoria libera: chiudere ciò che la occupa e riavviare il daemon |
| Dopo molti cambi di modello la memoria video non torna libera | Fino a circa 1,2 GB resta al processo: riavviare il daemon |

## Sviluppo

- Elenco dei microfoni dal sistema vero, senza aprirne: `cargo test -p ldict-engine --features microphone --test microphone -- --ignored lists_the_devices --nocapture`.
- Senza Vulkan: `--features ldictd/transcribe-cpp`, solo CPU. Senza motore, per i test: `--features ldictd/scripted`.
- Modelli reali, con una propria registrazione in italiano, WAV mono a 16 kHz, e accanto un `.txt` con lo stesso nome e la trascrizione. Le ultime due parole fanno da keyword:

  ```powershell
  $env:LDICT_REAL_MODELS = "C:\ldict-spike\models"; $env:LDICT_REAL_WAV = "C:\registrazioni\prova.wav"
  cargo test -p ldictd --features ldictd/scripted,ldictd/vulkan --test blackbox real_models -- --nocapture
  ```
