# 08: daemon e CLI

Competenza: `crates/ldictd/`, `crates/ldict/`, `crates/ldict-engine/src/clock.rs` (solo `SystemClock`), dipendenze relative. Il resto è contratto: `session` decide, il daemon esegue gli effetti.

Fuori ambito: motore reale, VAD reale e microfono (spec successiva); avvio automatico, `service`, `doctor`, `devices`, `models` (M2-M3).

## Daemon

- Un solo thread possiede `Machine`; un solo thread possiede motore e modello. I blocchi nel caricamento, nell'apertura del microfono, in decodifica o in scrittura verso un client non fermano la macchina né la cattura.
- `cancel` libera la sessione anche con la decodifica bloccata; la sessione successiva parte pulita.
- Panico del motore: diventa `DecodeFailed`, il daemon resta utilizzabile.
- Client che non legge: annullato dopo il timeout di scrittura. Client che chiude la connessione: `ClientGone`.
- Audio liberato secondo `retained_from`; memoria limitata anche se il modello non finisce mai di caricare.
- Chiusura ordinata su richiesta del sistema, dove disponibile senza `unsafe`.
- `config.toml`: `model`, `language` (default `it`), `silence_ms`, `max_duration_s`. File assente: valori predefiniti. File non valido: errore chiaro, non valori predefiniti in silenzio.
- Log su file senza mai il testo trascritto, salvo livello debug attivato a mano.
- Modalità di prova in primo piano, dietro una feature di compilazione spenta di default: sorgente, VAD e motore a copione letti da un file, con cancelli comandabili dal test attraverso i processi e un registro osservabile di aperture del microfono e chiamate al motore. Un daemon normale non deve poterla attivare.

## CLI

- `listen`, `stop`, `cancel`, `status` con le opzioni previste per M1 in `PLAN.md`; `--model` reso assoluto dalla CLI; `status --format json`.
- Exit code di `ExitCode`, da ogni percorso, compresi errori d'uso e daemon che muore: in quel caso stampa i segmenti ricevuti ed esce con 70.
- In `text` solo il testo finale su stdout; diagnostica su stderr. UTF-8 senza BOM con qualunque code page e senza console. In `jsonl` ogni riga esce subito.
- stdout chiuso dal consumatore: annullamento silenzioso, anche mentre non ci sono eventi se il sistema lo consente. Ctrl+C: annullata.

## Test

Livello 2 di `TEST-PLAN.md`, sui binari veri, per tutto ciò che rientra in questo ambito: "Sessione e concorrenza", "Iniezione di guasti" (tranne i download), codifica dell'output, istanza unica. Un test per riga delle tabelle, con i nomi del piano. I test devono compilare anche su Windows; se la named pipe non è ancora in `main`, si eseguono dopo. Job di CI aggiornati se serve attivare la feature di prova.

## Fatta quando

Verifiche di `specs/README.md` verdi anche con la feature di prova accesa; `n_simultaneous_listens_exactly_one_ready_rest_busy` con le tre varianti; suite di livello 2 ripetuta 50 volte senza fallimenti su macOS.
