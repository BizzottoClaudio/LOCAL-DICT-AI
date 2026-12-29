# 09: motore reale e VAD

Macchina: Mac. Competenza: `crates/ldict-engine/src/transcribe.rs` (o sottomoduli), `crates/ldict-engine/assets/`, feature e dipendenze di `ldict-engine`, `build.rs` di `ldictd`, scelta di motore e VAD in `ldictd`; `docs/spikes/03-runtime-macos.md`. Fonte: `docs/spikes/02-runtime-windows.md`.

## Prima: misure sul Mac

Ripetere con Metal le misure di `spikes/runtime/`: decodifica, prima decodifica nel processo e in assoluto, caricamento a caldo e a freddo, annullamento, 200 cicli. Stessi modelli e brani, in `~/ldict-spike`, fuori dal repo. Lo svuotamento della cache che richiede `sudo` si salta e si annota.

## Poi: implementazione

- `transcribe-cpp = "=0.6.0"`; feature `metal`, `vulkan` e CPU; build normale dei test invariata, senza ggml.
- `TranscribeEngine`: prelettura sequenziale del file, lingua ignorata dai modelli che la rilevano da soli, annullamento dove il modello lo consente. Parakeet e Qwen3-ASR arrivano in fondo: aggiornare la documentazione di `Model::transcribe`. Verificare che nel daemon `cancel` risponda comunque subito e che la sessione successiva funzioni.
- Nessun testo trascritto negli errori né nei log della libreria nativa.
- Riscaldamento: prima decodifica fatta dove costa, senza rallentare `ready` né `cancel`. Se sul Mac non serve, lasciarlo solo a Vulkan.
- `SileroVad`: GGUF incorporato nel binario (circa 1 MB, unico modello ammesso nel repo, con licenza e hash), estratto al primo avvio in modo atomico e riverificato.
- Prova a modello reale, attivata da `LDICT_REAL_MODELS=<dir>` e altrimenti saltata in modo visibile: daemon vero, audio da WAV, CLI vera, keyword pronunciata da una voce sintetica italiana di macOS generata al momento.

## Fatta quando

Verifiche di `specs/README.md` verdi con e senza le feature reali sul Mac; build reale CPU provata in CI a richiesta su Windows e Metal su macOS, senza scaricare modelli; con Parakeet su Metal un WAV italiano chiuso dalla keyword dà il testo ed exit 0.
