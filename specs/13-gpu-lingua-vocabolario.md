# 13: GPU su Windows, lingua e vocabolario

Ultima parte di M2. Competenza: `ldict-engine` (motore), `ldict-proto`, `ldictd`, `ldict`, documentazione e CI relative. Fuori ambito: servizio, `doctor`, scelta del microfono.

## Da fare

- **Vulkan:** `ldictd` con la feature `vulkan` gira sulla RTX 5070 con i quattro modelli. Riscaldamento al caricamento già in `transcribe.rs`: verificarlo con la cache degli shader del driver vuota e piena.
- **Scelta della GPU:** chiave `gpu` in `config.toml`. Assente: scelta automatica con ripiego su CPU. `"off"`: CPU. Altrimenti il nome del dispositivo: se non esiste, exit 6 con l'elenco di quelli disponibili. `status` mostra su quale dispositivo è caricato il modello, anche in JSON.
- **Lingua:** `listen --language <codice>`, che vince su `language` in configurazione. Lingua non supportata dal modello: exit 6, con il motivo; oggi dà 70. Parakeet la ignora.
- **Vocabolario:** `listen --vocabulary <termine>`, ripetibile, e chiave `vocabulary` in configurazione; i due elenchi si sommano. Un modello che non lo supporta lo ignora e lo segnala una volta su stderr, senza cambiare exit code. Le keyword di stop non vi entrano mai da sole. I termini sono contenuto dell'utente: mai nei log. Limiti di numero e lunghezza ragionevoli, exit 2 se superati.
- `PROTOCOL_VERSION` sale. Le opzioni valgono per la sessione e non ricaricano il modello.
- `docs/windows.md`: requisiti, build con Vulkan, avvio a mano del daemon, modello, prima dettatura, problemi comuni. Come `docs/macos.md`, breve.
- CI: build Vulkan pulita su Windows, solo su richiesta, con SDK fissato alla 1.4.350.0 e verificato con hash. Se sui runner non è praticabile, dirlo e lasciar perdere.

## Test

- Livello 2: precedenza fra opzioni e configurazione, somma dei vocabolari, vocabolario ignorato, lingua rifiutata, termini assenti dai log, GPU inesistente.
- A richiesta su PC-HOME: `real_models` anche su Windows. Il WAV si indica con una variabile d'ambiente, perché mancano voci italiane di sistema.
- Misure su Vulkan per i quattro modelli attraverso il daemon: caricamento, prima decodifica, mediana e p95, 50 cicli di carica, trascrivi, scarica con memoria della GPU. Verificare che cosa fa davvero il vocabolario su ogni famiglia. In coda a `docs/spikes/02-runtime-windows.md`.

## Fatta quando

Verifiche di `specs/README.md` verdi su Windows, anche con la feature `vulkan`; CI a richiesta verde sui tre sistemi; livello 2 ripetuto 50 volte senza fallimenti; prova reale con i quattro modelli su GPU.
