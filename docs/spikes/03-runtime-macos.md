# Runtime su macOS con Metal

Misure del 2026-12-29 sul Mac di sviluppo, con `spikes/runtime/`, gli stessi modelli e brani di `02-runtime-windows.md`. Spec in `specs/09-motore-e-vad.md`.

## Conclusioni

- **Parakeet v3 è il più rapido**: 0,13 s per un brano di 15-19 s. Whisper Small 0,23 s, Turbo e Qwen3-ASR circa 0,65 s.
- **Il caricamento a caldo non si nota**: 0,1-0,25 s, prelettura compresa.
- **Su Metal non serve una decodifica di riscaldamento.** La prima in assoluto costa 0,2-0,3 s in più, contro i 9-18 s di Vulkan.
- **Il primo avvio di un eseguibile nuovo può richiedere circa 3,5 s**, spesi all'inizializzazione di Metal. Nel daemon li paga l'avvio, prima che si metta in ascolto, perché il VAD usa la stessa libreria: non ricadono su `listen`.
- **L'annullamento si comporta come su Windows**: Parakeet e Qwen3-ASR non si interrompono, Whisper solo dopo l'encoder, che con Turbo su Metal dura oltre 0,5 s.
- **Lo scaricamento restituisce tutta la memoria della GPU**, a differenza di Vulkan.

## Macchina

Apple M4 Pro (12 core, 24 GB), macOS 26.6.2, alimentazione di rete. `transcribe-cpp` 0.6.0 con la sola feature `metal`, compilato in 33 s con CMake di Homebrew; nessuna libreria da distribuire. Le applicazioni dell'utente erano aperte e un altro agente lavorava sulla macchina: carico medio fra 1,8 e 2,8 durante decodifiche e annullamenti, fino a 4,6 nella prova dopo inattività di Qwen3-ASR.

## Decodifica e caricamento

Q8_0, tempi in millisecondi, 25 decodifiche per modello (5 brani per 5 giri).

| Modello | Decodifica, mediana | p95 | Massimo | Prima decodifica nel processo | Prelettura, file in cache | Caricamento, file in cache | Ricaricamento nel processo |
|---|---|---|---|---|---|---|---|
| Parakeet v3 | 130 | 149 | 152 | 141 | 42 | 66 | 20 |
| Whisper Small | 225 | 245 | 246 | 259 | 15 | 66 | 23 |
| Whisper Large v3 Turbo | 646 | 720 | 762 | 681 | 45 | 85 | 31 |
| Qwen3-ASR 1.7B | 671 | 716 | 718 | 732 | 110 | 136 + 11 di sessione | 103 |

- Un giro precedente, con carico un po' più alto, dà mediane entro il 10%.
- Dopo 5 s di inattività le mediane salgono poco: 166, 271, 695, 707 ms (5 campioni ciascuna).
- Rispetto alla RTX 5070 con Vulkan, Parakeet è alla pari; gli altri sono da 1,7 a 4 volte più lenti.

## Primo uso in assoluto

Eseguibile copiato con un nome mai usato, in millisecondi.

| Modello | Caricamento, primo processo | secondo | Prima decodifica, primo processo | secondo |
|---|---|---|---|---|
| Parakeet v3 | 3507 | 58 | 453 | 140 |
| Whisper Small | 65 | 59 | 550 | 261 |
| Whisper Large v3 Turbo | 69 | 68 | 830 | 678 |
| Qwen3-ASR 1.7B | 136 | 129 | 958 | 723 |

I 3,5 s sono la compilazione degli shader di ggml alla prima inizializzazione di Metal, e non dipendono dal modello: è bastato caricare il VAD, che gira su CPU. Si sono ripetuti per ogni nuova build di `ldictd` (3,8 s, poi 0,06 s) e per una sua copia con un altro nome (3,5 s), non per le copie del programma di misura provate subito dopo la prima. Che cosa identifichi un eseguibile per la cache di Metal non è stato chiarito.

## Annullamento

Millisecondi fra la richiesta e il ritorno, mediana di dieci prove, brano da 15,8 s.

| Modello | Durata piena | Richiesta al 10% | al 25% | al 50% | al 75% | al 90% |
|---|---|---|---|---|---|---|
| Parakeet v3 | 129 | non si interrompe | | | | |
| Whisper Small | 242 | 101 | 66 | 3 | 2 | 0 |
| Whisper Large v3 Turbo | 664 | 510 | 410 | 244 | 81 | 1 |
| Qwen3-ASR 1.7B | 760 | non si interrompe | | | | |

La sessione resta utilizzabile. Il daemon risponde comunque subito a `cancel`; la sessione successiva attende al più la fine della decodifica.

## 200 cicli carica, trascrivi, scarica

Valori in MiB dopo lo scaricamento.

| Modello | Residente, ciclo 1 -> 200 | Memoria GPU libera, ciclo 1 -> 200 | Trascrizioni diverse |
|---|---|---|---|
| Parakeet v3 | 188 -> 204 (ferma dal ciclo 30) | 18185 -> 18185 | 1 |
| Whisper Small | 117 -> 145 | 18185 -> 18185 | 1 |
| Whisper Large v3 Turbo | 119 -> 158 (ferma dal ciclo 30) | 18185 -> 18185 | 1 |
| Qwen3-ASR 1.7B | 142 -> 164 | 18185 -> 18185 | 1 |

Whisper Small cresce ancora di circa 1 MiB ogni 30 cicli alla fine della prova: trascurabile, ma non è fermo. I cicli hanno girato insieme a compilazioni, quindi i loro tempi non sono riportati.

## VAD

Silero su CPU, a blocchi di 30 ms: 37 ms per 18,6 s di audio, blocco peggiore 0,3 ms. Il numero di thread non cambia nulla.

## Osservazioni per lo spike 3

Voce sintetica Alice, "…per i colleghi, fine dettatura" detto senza pausa: Parakeet e Qwen3-ASR riconoscono la keyword, Whisper Turbo scrive "fine dittatura" e Small "fine d'ettatura", quindi non si fermano. Dopo una pausa la riconoscono tutti e quattro.

Su rumore o silenzio di durata fino a 1 s Parakeet non scrive nulla; Turbo scrive "Grazie." o "Grazie a tutti.", Small "Sottotitoli e revisione a cura di QTSS", Qwen3-ASR "sì". Conta solo se il VAD li lascia passare.

## Non provato

| Che cosa | Perché |
|---|---|
| Caricamento con file non in cache | `purge` richiede `sudo`: escluso dalla spec |
| Cache degli shader dopo un riavvio o un aggiornamento di macOS | Richiede di riavviare la macchina |
| GPU dopo la sospensione | Riservato all'utente |
| Uso a batteria o in risparmio energetico | Il Mac era collegato alla rete |

## Ripetere le misure

```sh
export SPIKE_DATA=~/ldict-spike      # fuori dal repo, circa 5 GB
cd spikes/runtime
bash scripts/fetch-data.sh           # modelli e audio, con hash verificati
CARGO_TARGET_DIR=$SPIKE_DATA/target-metal cargo build --release --locked --features metal
bash scripts/measure.sh metal bench parakeet   # bench, idle, cancel, cycles
python3 scripts/summarize.py $SPIKE_DATA/results
```

## Prova da un capo all'altro

`ldictd` e `ldict` veri, motore e VAD veri, audio da un WAV generato al momento con la voce Alice di macOS. Prova ogni GGUF della cartella e stampa tempi e trascrizioni:

```sh
LDICT_REAL_MODELS=~/ldict-spike/models cargo test --workspace \
  --features ldictd/scripted,ldictd/metal --test blackbox real_models
```

Senza la variabile i test scrivono `SKIPPED`. A mano, con un proprio WAV mono a 16 kHz e due terminali, dopo `cargo build --workspace` con le stesse feature:

```sh
# Il daemon si ferma alla fine di stdin: Ctrl+D.
LDICT_HOME=/tmp/ldict-prova target/debug/ldictd --wav dettatura.wav
# Nell'altro terminale.
LDICT_HOME=/tmp/ldict-prova target/debug/ldict listen --stop-keyword "fine dettatura" --model <percorso assoluto>.gguf
```
