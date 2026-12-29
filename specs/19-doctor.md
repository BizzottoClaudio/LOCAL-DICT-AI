# 19: `ldict doctor`

Chiude M3, su tutti e due i sistemi. Competenza: `ldict`, `ldict-proto` e `ldictd` per quanto serve al resoconto, `scripts/macos/bundle.sh` (permesso), `docs/macos.md`, `docs/windows.md`.

## Da fare

- `ldict doctor` controlla, in quest'ordine, e per ogni voce dice esito e rimedio: versioni di CLI e daemon, daemon raggiungibile, registrato all'avvio e dal percorso giusto, configurazione valida, permesso del microfono, microfono che verrebbe usato, modello predefinito presente, GPU che verrebbe usata o CPU, percorsi di configurazione, modelli e log.
  - Le voci non si nascondono a vicenda: con il daemon fermo o di un'altra versione, o con la configurazione sbagliata, si dice comunque tutto quello che si può sapere.
  - Una voce che non si può controllare è "sconosciuta", non "a posto".
  - Non apre il microfono, non carica modelli, non avvia né riavvia il daemon, salvo quanto segue sul permesso. Finisce sempre, anche se una parte non risponde.
- Permesso su macOS, se non ancora deciso: `doctor` fa comparire la richiesta a nome di LDict, mai del terminale, aspetta la risposta e riavvia il daemon. Va tenuto conto che il processo che chiede può non vedere la risposta: lo vede un processo nuovo (`cmd_authorize` in `bundle.sh`). Negato: dice dove si cambia. Dopo questa spec la logica sta in un posto solo e `bundle.sh authorize` la richiama. Con `--format json`, o senza un terminale, `doctor` non provoca mai la richiesta e dice come farla.
- Exit code: 0 se si può dettare, avvisi compresi; altrimenti quello che darebbe `listen` per il primo problema. Da scrivere in `PLAN.md`.
- `--format json`: un oggetto con le voci, stabile e documentato, adatto alle applicazioni.
- Il resoconto non contiene testo dettato né termini del vocabolario.
- `status --format json`, se manca: era previsto in M3.

## Test

- Livello 2 con daemon a copione: ogni problema da solo e più insieme, daemon fermo, bloccato, di un'altra versione; permesso nei tre stati e consenso dato durante l'attesa, senza TCC vero; JSON; nessuna apertura del microfono.
- Su macOS e Windows veri: `doctor` in sola lettura.

## Fatta quando

Verifiche di `specs/README.md` verdi e CI verde sui due sistemi. I messaggi di exit 5 e i documenti rimandano a `doctor` solo per ciò che sa fare.
