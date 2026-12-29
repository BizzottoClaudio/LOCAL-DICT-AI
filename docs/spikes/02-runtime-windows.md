# Spike 2, parte Windows: runtime e cattura

Misure del 2026-12-29 su PC-HOME. Programma in `spikes/runtime/`, spec in `specs/03-spike-runtime-windows.md`.

## Proposta

- **Backend GPU su Windows: Vulkan.** A regime è alla pari con CUDA (più veloce su Whisper Small, equivalente sugli altri), parte prima in ogni processo e non richiede di distribuire circa 740 MB di DLL NVIDIA.
- **Versione da bloccare: `transcribe-cpp = "=0.6.0"`**, compilato con Vulkan SDK 1.4.350.0, la stessa versione usata dalla CI del progetto.
- **Cattura: `handy-recorder = "=0.1.2"`, confermato con riserva.** Compila e si comporta bene, ma qui c'era solo un microfono virtuale: mancano la prova con un microfono fisico, il distacco e la sospensione.

Vulkan e 0.6.0 richiedono tre accorgimenti nel daemon:

1. **Leggere il file del modello in sequenza prima di caricarlo.** Senza, un caricamento a file non in cache può durare da pochi secondi a oltre due minuti. Con la prelettura, su Vulkan, resta fra 0,8 e 4 s in totale.
2. **Fare una decodifica di riscaldamento quando si installa o si cambia modello** (`models pull`, `models default`). La prima decodifica in assoluto su Vulkan dura 9-18 s, perché il driver compila gli shader.
3. **Non contare sull'annullamento con Parakeet e Qwen3-ASR.** Il daemon deve scartare il risultato e rispondere subito a `cancel`, lasciando finire la decodifica in sottofondo.

## Macchina e strumenti

| Voce | Valore |
|---|---|
| CPU, RAM | AMD Ryzen 7 5700G (8 core, AVX2), 64 GB |
| GPU | NVIDIA RTX 5070 12 GB, driver 621.47 (non modificato) |
| Sistema | Windows 11 Pro 10.0.26300, Defender attivo |
| Già presenti | Rust 1.99.1, VS Build Tools 2022 17.14 (MSVC 14.44, con CMake 3.31, Ninja e LLVM), CUDA 12.1 |
| Installati con winget | Vulkan SDK 1.4.350.0, CUDA Toolkit 12.9 |

- Vulkan SDK: installato in `C:\VulkanSDK\1.4.350.0` con `copy_only=1`, quindi senza elevazione e senza variabili d'ambiente globali.
- CUDA 12.9: solo i sottopacchetti di compilazione, senza driver; ha chiesto la conferma UAC. L'installer ha spostato la variabile di sistema `CUDA_PATH` dalla 12.1 alla 12.9. La 12.1 è rimasta installata.
- La grafica integrata del 5700G non è esposta né da Windows né da Vulkan: si vede solo la RTX 5070, ed è quella che `Backend::Auto` sceglie.

## Build di `transcribe-cpp` 0.6.0

| Backend | Esito | Tempo da zero | Eseguibile | DLL aggiuntive |
|---|---|---|---|---|
| CPU | Riuscita al primo colpo | 3 min 37 s | 7 MB | nessuna |
| Vulkan | Riuscita dopo un rimedio di link | 4 min 25 s (3 min 15 s con Ninja) | 50 MB | `vulkan-1.dll`, fornita dal driver |
| CUDA | Riuscita dopo quattro rimedi | 9 min 47 s, solo per la 5070 | 49 MB | `cublasLt64_12.dll` (638 MB), `cublas64_12.dll` (98 MB), `cudart64_12.dll` |

Tutti gli eseguibili richiedono anche il runtime Visual C++.

| Problema | Rimedio |
|---|---|
| Vulkan: `LNK1181: cannot open input file 'vulkan-1.lib'`. La build statica nomina la libreria ma non dice dove si trova | `build.rs` del nostro crate aggiunge `%VULKAN_SDK%\Lib`. **Servirà identico in `ldictd`** |
| CUDA: 85 simboli non risolti. Il manifest di link non elenca le librerie CUDA ([#79](https://github.com/handy-computer/transcribe.cpp/issues/79)) | `build.rs` aggiunge `cudart`, `cublas`, `cublasLt`, `cuda` |
| CUDA: `unsupported Microsoft Visual Studio version`. Con due toolkit, CMake unisce nvcc 12.9 agli header della 12.1 | Fissare `CUDAToolkit_ROOT` e mettere `v12.9\bin` in testa al `PATH` |
| CUDA: `The CUDA Toolkit v12.9 directory '' does not exist` | La shell era precedente all'installazione: aprirne una nuova |
| CUDA: il generatore Visual Studio compila i file `.cu` uno alla volta | Generatore Ninja, dentro `vcvars64.bat` |

La [#343](https://github.com/handy-computer/transcribe.cpp/issues/343) **non si presenta con l'SDK 1.4.350.0**. Dipende da una modifica di glslang che non è inclusa in nessun SDK LunarG fino all'1.4.370.0, il più recente. Colpisce chi usa uno shaderc più nuovo e potrà colpire i prossimi SDK: la versione va tenuta fissa finché transcribe.cpp non aggiorna ggml.

## Misure

Quantizzazione Q8_0. Cinque brani italiani di FLEURS da 15,1 a 18,6 s (CC-BY-4.0). Lingua `it` per Whisper e Qwen3-ASR, nessuna per Parakeet. Tempi in millisecondi.

Durante le misure erano aperte le applicazioni dell'utente, che occupavano a tratti uno o più core. La parte di decodifica token per token passa dalla CPU e ne risente: **differenze sotto il 20-30% fra i backend non sono significative**. Dove ci sono due valori, sono le mediane di due giri separati.

### Decodifica e avvio

| Modello | Backend | Decodifica, mediana | Massimo | Prima decodifica nel processo | Caricamento, file in cache |
|---|---|---|---|---|---|
| Parakeet v3 | Vulkan | 168 / 188 | 434 | 173 / 272 | 897 / 1225 |
| | CUDA | 140 / 177 | 282 | 562 / 621 | 774 / 809 |
| | CPU | 1334 | 1723 | 1564 | 299 |
| Whisper Small | Vulkan | 137 / 135 | 194 | 197 / 224 | 795 / 595 |
| | CUDA | 261 / 266 | 579 | 711 / 643 | 518 / 383 |
| | CPU | 2270 | 3035 | 2192 | 68 |
| Whisper Large v3 Turbo | Vulkan | 162 / 193 | 334 | 226 / 210 | 1028 / 1023 |
| | CUDA | 166 / 186 | 362 | 723 / 540 | 1149 / 929 |
| | CPU | 9898 | 10861 | 9820 | 117 |
| Qwen3-ASR 1.7B | Vulkan | 332 / 310 | 590 | 395 / 449 | 2506 / 2887 |
| | CUDA | 411 / 352 | 672 | 815 / 931 | 2221 / 2764 |
| | CPU | 6814 | 9423 | 9868 | 265 |

- Campioni: 25 decodifiche per giro su GPU; su CPU 15 per Parakeet, 10 per Small, 5 per Turbo e Qwen3-ASR, in un giro solo.
- Su GPU ogni modello decodifica un brano in meno di 0,6 s, quindi la scelta del modello può basarsi sulla qualità.
- Su CPU è utilizzabile Parakeet (1,3 s), che è quanto prevede M1. Turbo e Qwen3-ASR (7-10 s) no.
- Il caricamento su CPU è breve perché i pesi restano mappati dal file.
- Dopo 5 s di inattività la decodifica non rallenta in modo misurabile. Pause più lunghe non sono state provate.
- Le trascrizioni dei tre backend coincidono, tranne una virgola in un brano con Qwen3-ASR.

### Primo uso in assoluto

Eseguibile mai visto dal driver, prima decodifica:

| Modello | Vulkan, primo processo | Vulkan, secondo | CUDA, primo processo | CUDA, secondo |
|---|---|---|---|---|
| Parakeet v3 | 15.824 | 163 | 15.350 | 5.282 |
| Whisper Small | 11.603 | 170 | 2.377 | 593 |
| Whisper Large v3 Turbo | 9.267 | 208 | 551 | 532 |
| Qwen3-ASR 1.7B | 17.595 | 496 | 1.672 | 830 |

Su Vulkan il costo si ripete per ogni modello. La cache è del driver ed è legata al nome dell'eseguibile: ha retto a un binario modificato e a un cambio di cartella, non a un cambio di nome. È probabile che si azzeri aggiornando il driver, ma non è stato provato. I valori CUDA sono una misura sola, e i 5,3 s di Parakeet non si sono ripetuti in seguito (0,6 s).

### Caricamento con file non in cache

È il caso del primo `listen` dopo l'accensione. Il file è stato tolto dalla cache di Windows prima di ogni prova.

| Modello | Senza prelettura, valori osservati (s) | Con prelettura: lettura + caricamento (s) |
|---|---|---|
| Parakeet v3 | 1,4 - 49 | 1,2 - 1,7 |
| Whisper Small | 0,7 - 19 | 0,8 - 0,9 |
| Whisper Large v3 Turbo | 1,7 - 46 | 1,4 - 1,8 |
| Qwen3-ASR 1.7B | 3,4 - 125 | 3,7 - 3,9 |

Su Windows transcribe.cpp 0.6.0 legge i pesi per la GPU a blocchi di 4 KB: 188.000 letture per Parakeet. La causa è descritta nella [PR #267](https://github.com/handy-computer/transcribe.cpp/pull/267), ancora aperta, che indica anche l'effetto di Defender. Vale sia per Vulkan sia per CUDA. Una lettura sequenziale dello stesso file va a circa 1,6 GB/s. Gli intervalli senza prelettura uniscono prove su entrambi i backend; quelli con prelettura sono di Vulkan.

### Annullamento

Tempo fra la richiesta e il ritorno della decodifica, dieci prove per punto, brano da 15,8 s:

| Modello | Backend | Durata piena | Richiesta al 10% | al 25% | al 50% e oltre |
|---|---|---|---|---|---|
| Whisper Small | Vulkan | 161 | 23 | 3 | 2-3 |
| | CUDA | 224 | 18 | 4 | 3-4 |
| Whisper Large v3 Turbo | Vulkan | 183 | 73 | 48 | 2-4 |
| | CUDA | 185 | 50 | 29 | 2-3 |
| Parakeet v3 | tutti | 139-163 (CPU 1172) | non si interrompe | non si interrompe | non si interrompe |
| Qwen3-ASR 1.7B | Vulkan, CUDA | 368, 494 | non si interrompe | non si interrompe | non si interrompe |

Parakeet e Qwen3-ASR dichiarano `Feature::Cancellation`, ma controllano la richiesta solo all'inizio: la decodifica arriva in fondo e restituisce il testo. Su GPU significa aspettare al più la durata di una decodifica, su CPU oltre un secondo. Whisper non si interrompe durante l'encoder. La sessione resta utilizzabile dopo un annullamento.

### Memoria su 200 cicli carica, trascrivi, scarica

Nessuna crescita proporzionale ai cicli in nessuna delle otto combinazioni provate, e trascrizione identica in tutti i 200 cicli. Valori in MiB dopo lo scaricamento del modello.

| Modello | Backend | Memoria impegnata, ciclo 1 -> 200 | Residente, ciclo 1 -> 200 | Memoria video libera, ciclo 1 -> 200 |
|---|---|---|---|---|
| Parakeet v3 | Vulkan | 312 -> 1411 (fermo dal ciclo 20) | 81 -> 158 | 11355 -> 10257 (ferma dal ciclo 20) |
| Whisper Small | Vulkan | 362 -> 476 | 89 -> 180 | 11326 -> 11217 |
| Whisper Large v3 Turbo | Vulkan | 353 -> 493 | 87 -> 120 | 11324 -> 11221 |
| Qwen3-ASR 1.7B | Vulkan | 361 -> 437 | 89 -> 149 | 11324 -> 11313 |
| Parakeet v3 | CUDA | 1030 -> 1039 | 554 -> 563 | 11018 -> 11018 |
| Whisper Small | CUDA | 990 -> 876 | 515 -> 531 | 11018 -> 11018 |
| Whisper Large v3 Turbo | CUDA | 939 -> 888 | 515 -> 527 | 11018 -> 11018 |
| Parakeet v3 | CPU | 3 -> 11 | 10 -> 18 | - |

- **Lo scaricamento non restituisce tutto.** Finché il processo vive restano impegnati circa 0,35 GB con Vulkan e 1 GB con CUDA.
- **Con Parakeet su Vulkan resta talvolta occupata anche memoria video**, a gradini di circa 340 MiB e poi stabile: 1,1 GB nel giro da 200; 336 MiB in 5 processi su 6 da 25 cicli; nulla in due prove da 12 e 40 cicli. Causa non individuata. Per l'idle unload di M4: se serve recuperare tutta la memoria, il modo sicuro è terminare il processo.
- I cicli hanno girato insieme ad altri carichi, quindi i loro tempi non sono riportati.

## Cattura con `handy-recorder` 0.1.2

| Prova | Esito |
|---|---|
| Compilazione | Riuscita senza interventi (richiede Rust 1.88) |
| Elenco dispositivi | 24 ms; un solo ingresso, `HitPaw Virtual Audio Input`, segnalato come predefinito, con id stabile |
| Permesso microfono | `Granted`, letto senza prompt |
| Dalla richiesta al primo blocco | mediana 67-83 ms, massimo 104 ms, su 15 aperture |
| Lo stesso, caricando Parakeet in parallelo | mediana 80 ms, massimo 83 ms; il modello è pronto dopo 0,7-1,0 s |
| Apertura, arresto, chiusura | circa 26-43 ms, 5-15 ms, 2-3 ms |
| Conversione da 44,1 kHz stereo a 16 kHz mono | Corretta, nessun campione perso |
| Dispositivo inesistente | `DeviceUnavailable`, subito |

`ready` arriva quindi in circa 0,1 s sia a modello caldo sia a freddo, perché la cattura non aspetta il modello. Il valore è di un dispositivo virtuale, che produceva silenzio digitale: un microfono USB o Bluetooth può essere più lento.

Giudizio: adottarlo, dietro il trait `AudioSource`. Tipi di errore, chiusura e avviso di guasto corrispondono a ciò che serve al piano. Il rischio è la giovane età (prima versione dell'ottobre 2026, poco usato) e la dipendenza da un fork di cpal, `handy-cpal`: versione bloccata e cpal + rubato come ripiego. I timeout sono fissi: 10 s senza audio all'apertura, 5 s per uno stallo.

## Non provato

| Che cosa | Perché |
|---|---|
| Microfono fisico | Non ce n'era uno collegato |
| Distacco del microfono e sospensione a sessione aperta | Riservati all'utente dalla spec; passi qui sotto |
| GPU dopo la sospensione | Come sopra |
| Scelta della GPU con grafica integrata attiva | Quella del 5700G non è esposta; attivarla richiede il BIOS e un riavvio |
| Azzeramento della cache shader con un nuovo driver | I driver non andavano aggiornati |
| CUDA 13.x, SDK Vulkan successivi all'1.4.350.0 | Si sono usate le versioni della CI di transcribe.cpp |
| Qualità della trascrizione | Compito dello spike 3 |
| 200 cicli con Qwen3-ASR su CUDA; annullamento su CPU per Whisper e Qwen3-ASR | Tralasciati per i tempi lunghi |

### Passi per l'utente

Da Git Bash, con `D` uguale alla cartella dei dati. Il programma non salva audio.

1. **Microfono fisico.** Collegarlo, impostarlo come predefinito, poi `$D/target-cpu/release/runtime-spike capture`. Atteso: `first_chunk_ms` sotto 300 ms e `digitally_silent_chunks` vicino a zero.
2. **Distacco.** `$D/target-cpu/release/runtime-spike capture --runs 1 --hold-s 30`, e staccare il microfono dopo qualche secondo. Atteso: `end_reason` con `RecorderFailed` e `DeviceLost`, e `failure.after_first_chunk_ms` poco dopo il distacco.
3. **Sospensione a sessione aperta.** Stesso comando con `--hold-s 120`; sospendere, riattivare dopo un minuto. Atteso: `RecorderFailed` con `Stalled` (o `DeviceLost`), non un blocco.
4. **GPU dopo la sospensione.** `$D/target-vulkan/release/runtime-spike bench --backend vulkan --model $D/models/parakeet-tdt-0.6b-v3-Q8_0.gguf --runs 1 --idle-ms 60000 $D/audio/10017639081645832204.wav`; sospendere durante la pausa di un minuto e riattivare. Atteso: JSON completo. Un errore o un arresto anomalo significa che il daemon deve ricaricare il modello al risveglio.

## Ripetere le misure

```sh
export SPIKE_DATA=C:/ldict-spike          # fuori dal repo, circa 7 GB
cd spikes/runtime
bash scripts/fetch-data.sh                # modelli e audio, con hash verificati
cmd //c 'scripts\build-windows.cmd vulkan'   # oppure cpu, cuda
bash scripts/measure.sh vulkan bench parakeet
python scripts/summarize.py $SPIKE_DATA/results
```

- `measure.sh <cpu|vulkan|cuda> <bench|cold|idle|cancel|cycles> <parakeet|small|turbo|qwen>`. Per CUDA serve `v12.9\bin` nel `PATH`. `RUNS` e `CYCLES` cambiano il numero di ripetizioni.
- Il primo uso in assoluto si ripete copiando l'eseguibile con un nome nuovo.
- Installazione degli SDK, da PowerShell:

```powershell
winget install --id KhronosGroup.VulkanSDK -e -v 1.4.350.0 --override "--root C:\VulkanSDK\1.4.350.0 --accept-licenses --default-answer --confirm-command install copy_only=1"
# Solo per confrontare CUDA; non serve al prodotto. Chiede la conferma UAC.
winget install --id Nvidia.CUDA -e -v 12.9 --override "-s -n nvcc_12.9 cudart_12.9 cublas_12.9 cublas_dev_12.9 nvml_dev_12.9 thrust_12.9 visual_studio_integration_12.9"
```
