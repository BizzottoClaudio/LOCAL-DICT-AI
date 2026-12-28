# 03: spike runtime su Windows

Parte Windows dello spike 2 di `PLAN.md`, su PC-HOME. File di competenza: `spikes/runtime/`, `docs/spikes/02-runtime-windows.md`. Crate separato dal workspace; sarà riusato sul Mac, quindi codice portabile.

## Da fare

- Rilevare hardware e strumenti presenti. Installare con winget solo ciò che manca e serve (Rust, Build Tools, CMake, LLVM, Vulkan SDK, CUDA Toolkit), annotando le versioni. Non aggiornare driver. Se serve una conferma UAC che non arriva, proseguire con il resto e segnalarlo.
- Build di `transcribe-cpp` in CPU, Vulkan e CUDA. Annotare versione, comandi, errori e rimedi.
- Programma di misura, con uscita JSON: caricamento a freddo, decodifica di brani da circa 15-20 s, latenza di annullamento, memoria su 200 cicli carica/trascrivi/scarica, dispositivi GPU visti e scelto.
- Misurare i quattro modelli del piano, un backend alla volta. Audio: voce italiana sintetica o clip con licenza libera; vale per i tempi, non per la qualità. Modelli e audio fuori dal repo.
- Provare la cattura con `handy-recorder`: compilazione, elenco dispositivi, dispositivo predefinito, tempo fino al primo blocco. Nessun audio salvato.

Non sospendere né riavviare la macchina e non chiudere applicazioni dell'utente: sospensione e distacco del microfono vanno nel documento come passi per l'utente.

## Fatta quando

Il documento riporta le misure con i comandi per ripeterle e propone il backend GPU per Windows, la versione da bloccare e il giudizio su `handy-recorder`. Ciò che non è stato possibile provare è elencato con il motivo.
