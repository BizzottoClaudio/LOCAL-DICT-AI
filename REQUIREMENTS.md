# LOCAL-DICT-AI: requisiti

Servizio locale di dettatura: ascolta il microfono e trascrive. È pensato per essere usato da altre applicazioni tramite CLI; da solo ha poca utilità.

## Requisiti

### Uso previsto
- Gestire interazioni vocali dentro le applicazioni.
- Un ascolto dura tipicamente 15–20 secondi e al più qualche minuto.
- Le dettature molto più lunghe non sono un obiettivo: se funzionano bene, ma non vanno ottimizzate né testate in modo specifico.

### Piattaforme
- macOS ARM (Apple Silicon).
- Windows.

### Modelli vocali
- La trascrizione avviene in locale.
- Si può scegliere tra più modelli, scaricabili, in modo simile a MacWhisper.
- Parakeet v3 è il primo modello di riferimento. Altri esempi, presi da MacWhisper: Whisper Small, Whisper Large v3 Turbo, Qwen3-ASR 1.7B.

### Servizio in background
- Può partire all'accensione del computer, sia su Windows sia su macOS.
- Rimane attivo in background.

### CLI
- Tutte le funzioni sono accessibili da CLI, perché i consumatori sono altre applicazioni.
- La CLI espone una funzione per gestire l'ascolto, che accetta parametri extra opzionali.
- L'avvio dell'ascolto è sempre programmatico, mai vocale.

### Interruzione tramite keyword
- L'ascolto si interrompe da solo quando viene pronunciata una keyword di stop.
- Le keyword sono configurabili per progetto: ogni applicazione può usare le proprie.
- La lista di keyword si passa come parametro alla funzione di ascolto.

## Da valutare

### Stato di idle
- Dopo un certo numero di ore senza utilizzo, il modello viene rimosso dalla RAM.
- Il servizio resta attivo e ricarica il modello quando arriva un evento di wake.

## Fuori ambito
- Ascolto o registrazione di call.
- Distinzione tra chi parla (speaker recognition / diarization).

## Questioni aperte
- Durata dell'inattività prima dell'idle, e se debba essere configurabile.
- Se la keyword di stop vada esclusa dal testo trascritto.
- Se il testo vada restituito in streaming durante l'ascolto o solo alla fine.
- Lingue da supportare.
