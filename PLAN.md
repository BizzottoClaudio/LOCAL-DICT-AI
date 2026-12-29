# LOCAL-DICT-AI: piano di implementazione

Piano derivato da `REQUIREMENTS.md`. È passato per un confronto fra due agenti (due giri), una revisione avversaria da parte di un terzo agente (due giri) e le risposte dell'utente del 2026-12-28. Il progetto dei test è in `TEST-PLAN.md`. I programmi sono `local-dict-ai` (CLI) e `local-dict-ai-daemon` (daemon); il nome mostrato è Local Dict AI.

## Vincoli decisi dall'utente

- Uso solo sulle proprie macchine, senza account Apple Developer a pagamento: niente notarizzazione, niente installer.
- Macchine: Mac Apple Silicon (M4 Pro) e PC-HOME, Windows x64 con CPU AMD e GPU NVIDIA RTX 5070. Windows ARM64 è fuori ambito.
- Linux non è supportato né testato: la compilazione si ferma con un errore. Un porting è possibile in futuro.
- La keyword ferma l'ascolto solo quando chiude la frase (detta e seguita da una pausa).
- Dettatura in italiano con termini tecnici inglesi.
- Uso: interazioni vocali dentro le applicazioni. Un ascolto dura tipicamente 15–20 secondi e al più qualche minuto. Le dettature più lunghe non sono un obiettivo.

Conseguenza dell'ultimo vincolo: contano il tempo fra `listen` e l'inizio della cattura e il ritardo dello stop, non la resa su audio lungo.

## Decisioni

| Tema | Scelta | Motivo |
|---|---|---|
| Linguaggio | Rust, un workspace con due eseguibili | Su Windows il daemon deve essere sottosistema GUI (nessuna console) e la CLI sottosistema console |
| Runtime di inferenza | `transcribe-cpp` (binding Rust di transcribe.cpp, MIT), versione bloccata, dietro una feature di compilazione | È l'unico verificato con tutti e quattro i modelli su macOS (Metal) e Windows. La feature tiene veloci le build di test, che non compilano ggml |
| Astrazione motore | Un solo runtime, dietro un trait `Engine` | Serve al motore a copione dei test e come via d'uscita se transcribe.cpp si rivela immaturo |
| Nucleo della sessione | Macchina a stati pura (`evento -> stato + effetti`), senza I/O, con un solo proprietario dello stato del modello | Corse e casi limite diventano testabili senza microfono, socket né attese reali |
| IPC | Socket Unix su macOS, named pipe su Windows; JSON lines; una connessione per comando | HTTP su localhost esporrebbe il microfono a qualunque processo o pagina web |
| Contratto pubblico | La CLI. Il protocollo sul socket è privato, con versione intera | Si può cambiare il protocollo senza rompere i consumatori |
| Avvio al login | macOS: LaunchAgent per-utente che lancia `local-dict-ai-daemon` dentro un bundle `.app` minimale. Windows: chiave `HKCU\...\Run` | Un Windows Service gira in session 0 e non vede il microfono; su macOS il permesso microfono va a un bundle firmato |
| Cattura audio | `handy-recorder` dietro un trait `AudioSource`; ripiego su cpal + rubato | Rileva device perso, stallo e sospensione e legge lo stato del permesso; è giovane, si conferma nello spike 2 |
| Segmentazione | Silero VAD; il segmento si chiude per silenzio; un solo tetto di lunghezza a 30 s | Parakeet, Whisper e Qwen3-ASR non sono modelli streaming |
| Stop keyword | Ricerca nel testo di un singolo segmento chiuso per silenzio | Vedi "Regole di stop" |
| Concorrenza | Una sessione alla volta; la seconda fallisce subito con exit 4 e il chiamante ritenta | Un microfono, un modello in memoria |
| Modelli | Catalogo incorporato nel binario, download esplicito, un solo modello caricato | Nessun download a sorpresa al primo `listen` |
| Idle unload | Sì, configurabile, default 1 ora, 0 lo disattiva | Costa un timer; il wake è il `listen` successivo |

## Risposte alle questioni aperte dei requisiti

- **Durata dell'idle:** configurabile con `idle_unload_s`, default 1 ora, 0 lo disattiva.
- **Keyword nel testo:** rimossa di default insieme alla punteggiatura residua; `--keep-keyword` la conserva.
- **Streaming o solo finale:** testo finale su stdout di default; con `--format jsonl` un evento per ogni segmento chiuso. Niente parziali dentro il segmento: non sono richiesti.
- **Lingue:** italiano con termini inglesi come caso di test principale. Lingua di default `it` in configurazione per Whisper e Qwen3-ASR; Parakeet v3 la rileva da solo e ignora l'indicazione.

## Architettura

```
app chiamante -> local-dict-ai (CLI) -> socket locale -> local-dict-ai-daemon (daemon)
                                                   |- AudioSource: microfono | sorgente a copione
                                                   |- Vad + segmentatore
                                                   |- Engine: transcribe-cpp | motore a copione
                                                   |- matcher keyword
                                                   |- gestore modelli (catalogo, download, idle unload)
```

### Sessione di ascolto

- La cattura parte subito e l'audio viene bufferizzato mentre il modello carica. Il microfono è aperto solo durante la sessione.
- Microfono: di default il dispositivo di input predefinito del sistema, letto all'inizio di ogni sessione. In alternativa uno scelto fra quelli rilevati dal sistema:
  - `devices list` elenca id e nome di ogni dispositivo e indica il predefinito, senza aprire il microfono né chiedere il permesso, anche a sessione aperta; se il sistema audio non risponde entro 10 secondi dà exit 5, e intanto gli altri comandi funzionano;
  - `--device` e la chiave `device` in configurazione accettano l'id o, se nessuno coincide, il nome senza distinguere le maiuscole; `--device` vince;
  - un `--device` esplicito che non esiste, o che sparisce prima dell'apertura, dà exit 5 con l'elenco di quelli disponibili; un dispositivo preferito in configurazione che non è collegato fa ripiegare sul predefinito di sistema, con un avviso su stderr. Se è collegato ma non si apre, per esempio perché un'altra applicazione lo tiene in esclusiva, è un errore anche quello in configurazione;
  - un nome condiviso da più dispositivi dà sempre exit 5 con gli id fra cui scegliere;
  - l'elenco si legge a ogni sessione che sceglie un dispositivo: uno collegato dopo l'avvio del daemon si usa senza riavvio;
  - l'evento `ready` riporta il dispositivo effettivamente usato.
- Ogni sessione ha un id, scelto dal chiamante con `--session-id` o generato. `stop` e `cancel` possono indicarlo, così uno `stop` in ritardo non chiude la sessione di un'altra applicazione.
- Il daemon manda ogni segmento alla CLI appena è pronto, anche in modalità `text`. La CLI accumula: se il daemon muore o l'audio si guasta, il chiamante riceve comunque il testo dettato fino a quel punto, con un exit code di errore.
- Un guasto a sessione aperta (device perso, stallo, sospensione, errore del motore) chiude la sessione. Non si tenta il recupero su un altro device.
- I timeout di sessione si contano in campioni audio, non con l'orologio di sistema: si comportano allo stesso modo sui due sistemi e nei test.
- Tetto di durata di default 5 minuti, configurabile, attivo da M1.
- È parlato solo un segmento con testo; il resto è rumore. Finché non ce n'è uno conta `--no-speech-timeout`, dall'inizio della cattura; da lì in poi conta `--silence-timeout`, dalla fine dell'ultimo parlato, e il rumore non lo fa ripartire. I due non sono mai attivi insieme.
- Più cause insieme:
  - un limite che scade con un segmento aperto o ancora da trascrivere aspetta quel testo: può essere la keyword, che vince su tutto, o altro parlato, da cui il silenzio riparte;
  - fra tetto di durata e uno degli altri due conta quello che scade prima; a parità, l'altro;
  - `stop` e un guasto dell'audio che arrivano durante l'attesa sono la causa riportata; `cancel` e la fine dello stdin scartano il testo in ogni momento.
- Il modello inutilizzato si scarica dopo `idle_unload_s`, contati dalla fine dell'ultima sessione, o del caricamento se finisce dopo, con l'orologio che comprende le sospensioni. Al risveglio lo scaricamento può tardare fino a 10 secondi.
- Se il chiamante non legge l'output, il daemon annulla la sessione dopo un timeout di scrittura invece di bloccare la cattura.

### Segmenti

- Chiusura per silenzio: soglia fissata dallo spike 3 (stima 500–700 ms), con un minimo di 400 ms in configurazione e 300 ms di pre-roll.
- Tetto a 30 s: taglio nel punto di minima probabilità VAD degli ultimi 5 s (a parità, il più recente), senza sovrapposizione.
- Ogni segmento è decodificato da solo. Niente contesto anteposto: duplicherebbe il testo, e Whisper e Qwen3-ASR non hanno timestamp di token per ritagliarlo.
- I segmenti si uniscono con uno spazio; la punteggiatura resta quella del modello.

### Regole di stop

- La keyword vale solo se sta per intero in coda a un singolo segmento chiuso per silenzio. Un taglio a 30 s non ferma mai l'ascolto.
- Il matcher non ha stato fra un segmento e l'altro. La keyword viene tolta prima di emettere il segmento, quindi i segmenti concatenati sono sempre uguali al testo finale.
- Normalizzazione: NFKC, minuscole, diacritici rimossi, punteggiatura e apostrofi sostituiti da uno spazio, spazi compattati. Match esatto su confini di parola.
- Una keyword che dopo la normalizzazione è vuota è un errore d'uso.
- Limiti noti, da documentare:
  - un'esitazione dentro la keyword più lunga della soglia di silenzio ("fine", pausa, "dettatura") non ferma, e le due parole restano nel testo;
  - una keyword a cavallo del taglio a 30 s non ferma;
  - il vocabolario può cambiare come il modello sente la keyword: con `--vocabulary documentazione` Qwen3-ASR scrive "fine dittatura" e non ferma (voce sintetica, Metal). Da misurare nello spike 3.
- Passare le keyword al modello come vocabolario preferito (`RunOptions::vocabulary`) è spento di default: può far "sentire" la keyword dove non c'è. Si attiva per famiglia di modello solo se lo spike 3 lo giustifica.

### Avvio, istanza unica e sicurezza

- macOS: directory del socket 0700, verificata a ogni avvio (proprietario, non symlink), `bind` con umask 077. Se il file socket esiste, il daemon prova a connettersi e lo rimuove solo se nessuno risponde.
- Windows: pipe creata con `FILE_FLAG_FIRST_PIPE_INSTANCE` e `PIPE_REJECT_REMOTE_CLIENTS`, DACL per il solo utente, sempre un'istanza in ascolto.
- Avvio dalla CLI: su macOS solo tramite `launchctl kickstart`, mai per fork, altrimenti il permesso microfono finisce attribuito al terminale. Su Windows processo staccato, senza handle ereditati, fuori dal job del chiamante quando possibile; la CLI ritenta la connessione con attesa crescente, per 20 secondi al massimo.
  - Lo avviano `listen`, `devices list` e `models`, salvo `--no-start`; `status`, `stop` e `cancel` mai.
  - Su macOS avviano solo il lavoro installato: senza installazione exit 3 con il comando da eseguire. Con `LOCAL_DICT_AI_HOME` impostata exit 3, perché il daemon installato userebbe un'altra directory.
  - Se il daemon si chiude subito, exit 3 con il motivo, letto dal log, e il percorso del log.
  - Se più CLI lo avviano insieme ne resta uno solo, e lo usano tutte.
- Permesso microfono: se lo stato è "non ancora deciso", `listen` esce con 5 e rimanda a `doctor`. Il prompt lo provoca `doctor`, mai a nome del terminale: fa avviare da launchd il programma del bundle installato, come lavoro a sé, che chiede e basta. Il processo che chiede può non vedere la risposta, e il daemon nemmeno: `doctor` la legge da processi nuovi, avviati allo stesso modo, e se è un sì riavvia il daemon.
- Aggiornamento: lo script di build ferma il daemon, sostituisce i file per rename e lo riavvia. Su macOS toglie il lavoro da launchd e lo ricarica: dopo un login launchd ricorda la firma del programma e rifiuta quello nuovo. `service restart` passa da launchctl o dal PID, non dal protocollo, così funziona anche contro un daemon vecchio.
- Arresto su macOS: la CLI chiede a launchd di mandare SIGTERM, aspetta la fine del processo per 5 secondi, poi SIGKILL. Il lavoro resta caricato.
- Arresto su Windows: la CLI scrive sulla pipe una riga fissa, fuori dal protocollo e uguale in ogni versione, e aspetta la fine del processo per 5 secondi; poi lo termina. Il PID lo dà il sistema, che sa chi ha creato la pipe, non un file; prima di chiedere o terminare si verifica che sia un `local-dict-ai-daemon.exe` di questo utente.

### Riservatezza e percorsi

- L'audio vive solo in memoria e viene liberato a fine sessione. Nessun file temporaneo, nessuna cronologia. I log non contengono il testo trascritto, salvo livello debug attivato a mano, né mai i termini del vocabolario.
- Modelli, `config.toml` e log sotto `~/Library/Application Support/local-dict-ai/` e `~/Library/Logs/local-dict-ai/` su macOS, `%LOCALAPPDATA%\local-dict-ai\` e `%APPDATA%\local-dict-ai\` su Windows. La radice si può spostare con `LOCAL_DICT_AI_HOME`.

## Contratto della CLI

```
local-dict-ai listen [--stop-keyword <testo>]...   ripetibile
                     [--session-id <id>]
                     [--model <id|percorso.gguf>] [--language <codice>]
                     [--vocabulary <termine>]...   ripetibile
                     [--timeout <s>] [--no-speech-timeout <s>] [--silence-timeout <s>]
                     [--format text|jsonl] [--keep-keyword] [--device <id|nome>]
                     [--cancel-on-stdin-eof] [--no-start]
local-dict-ai stop   [--session <id>]
local-dict-ai cancel [--session <id>]
local-dict-ai status
local-dict-ai devices list [--no-start]
local-dict-ai models list | pull <id> | rm <id> | default <id>  [--no-start]
local-dict-ai service install | uninstall | start | stop | restart
local-dict-ai config path
local-dict-ai logs path
local-dict-ai doctor [--format text|json]
local-dict-ai update [--check] [--format text|json]
```

- `stop` chiude la sessione e fa restituire il testo al chiamante di `listen`; `cancel` la scarta.
- `service`: ogni comando si può ripetere; `start` a daemon attivo e `stop` a daemon fermo danno exit 0. `install` registra il daemon accanto a `local-dict-ai` per l'avvio al login e lo avvia se non è già attivo; `uninstall` lo ferma e lascia programmi, configurazione, modelli e log. Un arresto o una registrazione non riusciti danno 70.
  - Se non c'è un modello con cui dettare, `install` dice su stderr come scaricarlo. A chi non ne ha mai scelto uno suggerisce Parakeet v3, come `doctor` e `listen`; non scarica nulla da sé.
  - Windows: `install` scrive il percorso di `local-dict-ai-daemon.exe` nel registro.
  - macOS: `install` scrive il LaunchAgent, e se è cambiato lo ricarica, riavviando il daemon. Fuori da un bundle `.app` esce con 2 e rimanda a `scripts/macos/bundle.sh install`. `start` e `restart` senza installazione danno 3. Con `LOCAL_DICT_AI_HOME` impostata tutti i comandi escono con 2.
- `--timeout` è la durata massima; `--no-speech-timeout` chiude se nessuno inizia a parlare; `--silence-timeout` chiude, con il testo, dopo N secondi di silenzio successivi al parlato, e mai prima della pausa che chiude un segmento.
- `--cancel-on-stdin-eof` annulla la sessione (exit 130) alla fine dello stdin, quindi anche se il chiamante cade: il chiamante tiene aperta la pipe finché gli serve il testo. I dati ricevuti si scartano. Uno stdin già chiuso, vuoto o assente annulla subito. Senza l'opzione lo stdin non si legge.
- `--language` vince su `language` in configurazione. Una lingua che il modello non supporta dà exit 6 senza scaricarlo dalla memoria; Parakeet la ignora. Il controllo si può fare solo a modello carico, quindi `ready` può precedere l'errore.
- `--vocabulary` passa al modello i termini tecnici da preferire; si somma a `vocabulary` in configurazione, con i termini della riga di comando per primi. Al massimo 100 termini in tutto, di 50 caratteri, senza `<`, `>`, `[`, `]`, che nei modelli delimitano i token di controllo: altrimenti exit 2. Un modello che non lo supporta lo ignora e lo dice su stderr; quelli del catalogo lo supportano tutti.
- `gpu` in configurazione: assente, scelta automatica con ripiego su CPU; `"off"`, CPU; altrimenti il nome della GPU, e se non esiste exit 6 con l'elenco di quelle disponibili.
- `devices list` scrive una riga per dispositivo, con il nome, l'id e `*` accanto al predefinito; con `--format json` un array di oggetti `{"id", "name", "default"}`, vuoto se non c'è alcun microfono.
- `config path` e `logs path` scrivono il percorso del file, anche se non esiste ancora, senza contattare il daemon.
- I comandi di interrogazione (`status`, `devices list`, `models list`, `doctor`, avanzamento di `pull`) accettano `--format json`. Quello di `pull` è un oggetto per riga su stdout; in formato testo l'avanzamento va su stderr.
- `--model` e `model` in configurazione: un valore uguale a un id del catalogo è un id, ogni altro valore è un percorso. Un modello non scaricato dà exit 6 con il comando `pull` da eseguire: nessun comando scarica da sé.
- `models pull` riprende un download interrotto e verifica un modello già presente. Ctrl+C o la chiusura della connessione lo annullano; un client che non legge l'avanzamento no.
- `models rm` toglie il modello dalla memoria, se serve, poi dal disco. È occupato se lo usa la sessione in corso o se è in corso un altro comando sullo stesso modello; se è in corso un caricamento, ne aspetta la fine.
- `models default` accetta solo un modello scaricato, cambia la sola chiave `model` di `config.toml` e vale dalla sessione successiva, senza riavvio.
- `doctor` controlla, in quest'ordine: versioni, daemon, avvio al login, configurazione, permesso del microfono, microfono, modello predefinito, GPU, percorsi. Ogni voce è `ok`, `warning`, `problem` o `unknown`, con il rimedio, e nessuna ne nasconde un'altra: ciò che il daemon non dice, perché è fermo, bloccato o di un'altra versione, lo dice `local-dict-ai-daemon --examine`, eseguito per l'occasione. Non apre il microfono, non carica modelli, non avvia né riavvia il daemon, salvo dopo il consenso al microfono, e finisce sempre.
  - Exit code: quello che darebbe `listen` per il primo `problem`; senza problemi, quello della prima voce `unknown` che potrebbe impedire di dettare; altrimenti 0, anche con `warning`. Un daemon fermo che `listen` può avviare è un `warning`.
  - `--format json` scrive un oggetto `{"checks": [{"check", "status", "message", "remedy", "error_kind"}], "paths": {"configuration", "models", "log"}}`, con ogni voce una volta sola e nell'ordine detto. `message` e `remedy` sono per le persone e possono cambiare. La forma è documentata in `crates/ldict-proto/src/doctor.rs`.
  - Su macOS il permesso si chiede solo in formato testo e con stdin, stdout e stderr su un terminale; altrimenti `doctor` dice come fare. Né testo dettato né termini del vocabolario compaiono mai.
- `update` installa l'ultima release su GitHub, se la sua versione è maggiore, e riavvia il daemon; `--check` dice solo se c'è. È l'unico comando che cerca aggiornamenti, e solo quando lo si esegue. `docs/release.md`.
  - Rifiuta con 4 durante una dettatura. Una release non raggiungibile o non utilizzabile dà 6, senza cambiare nulla. Se il nuovo daemon non risponde tornano i programmi di prima, ed è 70.
  - macOS: solo dal bundle installato, altrimenti gli errori di `service`. Firma con il certificato locale, così il permesso del microfono resta.
  - `--format json`: righe di avanzamento come `pull`, poi `{"state", "installed", "latest"}`, con `state` `up_to_date`, `available` o `updated`.
- `status` mostra id, PID del client ed età della sessione in corso, e il dispositivo su cui è caricato il modello (`model_device`).
- L'output è sempre UTF-8 senza BOM, qualunque sia la code page della console.

Eventi di `listen --format jsonl`:

| Evento | Quando | Campi principali |
|---|---|---|
| `model_ready` | Modello carico | |
| `ready` | Primo blocco audio ricevuto: da qui il parlato viene catturato | `session_id`, `device` |
| `segment` | Segmento chiuso e trascritto | `text`, `close_reason` (`silence`, `forced`), `gap_ms` |
| `end` | Fine sessione | `text` (autoritativo), `stop_reason`, `keyword`, `error_kind` |

`stop_reason`: `keyword`, `stop`, `silence`, `no_speech`, `timeout`, `error`.

| Exit code | Significato | Testo su stdout |
|---|---|---|
| 0 | Sessione o comando conclusi | Sì (vuoto solo se è stata detta soltanto la keyword) |
| 1 | Nessun testo: testo finale vuoto e stop non dovuto a keyword | No |
| 2 | Uso errato, id di modello sconosciuto, vocabolario oltre i limiti, `config.toml` non valido | No |
| 3 | Daemon irraggiungibile o in chiusura, o protocollo non allineato: non è partito nulla, si può ritentare | No |
| 4 | Occupato: altra sessione in corso, modello in uso o altro comando sullo stesso modello | No |
| 5 | Microfono negato, non ancora autorizzato, assente o ambiguo, o elenco dei microfoni non disponibile | No |
| 6 | Modello non disponibile (non scaricato o non caricabile, lingua non supportata, GPU inesistente), o download fallito, anche di una release | No |
| 7 | Troncato alla durata massima | Sì, parziale |
| 8 | Guasto audio a sessione aperta | Sì, parziale |
| 9 | `stop` o `cancel` senza sessione corrispondente | No |
| 70 | Errore interno, compreso il daemon che muore o si chiude a sessione aperta o durante un comando | Sì, parziale |
| 130 | Annullato | No |

## Modelli

Dimensioni e WER vengono dalle schede di transcribe.cpp v0.6.0, ricontrollate dal revisore. Pesi GGUF su `huggingface.co/handy-computer`.

| Modello | Dimensione (Q8_0) | Licenza | WER italiano (FLEURS) |
|---|---|---|---|
| Parakeet TDT 0.6b v3 | 740 MB | CC-BY-4.0 | 3,02% |
| Whisper Small | 270 MB | Apache-2.0 | 7,97% |
| Whisper Large v3 Turbo | 886 MB | MIT | 2,77% |
| Qwen3-ASR 1.7B | 2,19 GB | Apache-2.0 | 2,68% |

- Catalogo: id, URL con commit fissato, dimensione, SHA-256, licenza, lingue, backend minimo. Una quantizzazione per modello.
- Il modello VAD (Silero v6.2, 1 MB) è un GGUF separato: viaggia dentro il binario e viene estratto al primo avvio.
- Download eseguito dal daemon con avanzamento, ripresa, file `.part`, rename atomico, verifica dell'hash e un solo scrittore per id.
- `models rm` scarica prima il modello dalla memoria. I percorsi relativi di `--model` li rende assoluti la CLI.

## Milestone

### M0: tre spike

1. **Permesso microfono su macOS.** Daemon minimo in un bundle `.app` firmato, lanciato da LaunchAgent e risvegliato da Terminale e da un'altra app. Si prova un certificato self-signed di lunga durata, poi un certificato Apple Development da Apple ID gratuito.
   - Superato se il permesso è attribuito al bundle (`launchctl procinfo`) e sopravvive a riavvio e a una nuova build.
   - Piano B se nessun certificato lo fa persistere: si riconcede il permesso con `doctor` dopo ogni build.
   - Bundle e LaunchAgent dello spike restano il modo di eseguire il daemon su macOS già da M1.
2. **Runtime e cattura.**
   - Build con Metal su Mac; su PC-HOME build CPU, Vulkan (versione del Vulkan SDK fissata; oggi la [#343](https://github.com/handy-computer/transcribe.cpp/issues/343) rompe la build pulita) e CUDA, documentato solo per Linux ma [riportato funzionante su Windows](https://github.com/handy-computer/transcribe.cpp/issues/241).
   - Misure sui quattro modelli: tempo fra `listen` e `ready` a modello caldo e a freddo, tempo di decodifica, caricamento a freddo, latenza di annullamento, memoria su 200 cicli carica, trascrivi, scarica, GPU dopo la sospensione, scelta della GPU se è presente anche una grafica integrata.
   - Cattura con `handy-recorder`, staccando il device e sospendendo la macchina a sessione aperta.
   - Produce: backend GPU per Windows e versione di `transcribe-cpp` da bloccare.
   - Esito su Windows: Vulkan (SDK 1.4.350.0) e `transcribe-cpp` 0.6.0. Il file del modello va letto in sequenza prima del caricamento; la prima decodifica in assoluto su Vulkan dura 9-18 s e va fatta quando si installa o si cambia modello; Parakeet e Qwen3-ASR non si interrompono a metà decodifica.
3. **Qualità e stop in italiano.** Corpus descritto in `TEST-PLAN.md`: circa 20–30 minuti di dettatura reale in brani da 15–20 secondi, conservati come corpus di regressione.
   - Produce: modello di default, soglia di silenzio scelta insieme alla latenza di stop, necessità di una lista di blocco per le allucinazioni di Whisper, durata minima di parlato, boosting acceso o spento per famiglia di modello.
   - I criteri sono scritti come "x errori su n registrazioni reali", non come percentuali.

### M1: fetta verticale su entrambi i sistemi

- Nucleo a stati puro con tutte le cuciture di test.
- `listen` con stop su keyword, id di sessione, `--timeout` e `--no-speech-timeout`, testo finale ed eventi `jsonl`.
- `stop`, `cancel`, `status`; rifiuto se occupato.
- Guasti a sessione aperta con testo parziale e relativi exit code.
- Istanza unica, socket orfano, permessi del socket, VAD incorporato, output UTF-8.
- macOS: daemon nel bundle con LaunchAgent. Windows: CPU con Parakeet v3.
- Microfono: solo il predefinito di sistema.
- Modello caricato da un GGUF scaricato a mano.

Fatta quando: CI verde sui due sistemi; criterio di mutation testing soddisfatto sui moduli puri; suite a modello reale sopra le soglie dello spike 3 con Parakeet su Mac e PC-HOME; voci 1, 4 e 5 della checklist manuale.

### M2: modelli e GPU

Catalogo, `models list|pull|rm|default`, ciclo di vita dei file, i quattro modelli, GPU su Windows con il backend scelto nello spike 2, selezione del device GPU in configurazione, `--vocabulary`, lingua di default.

### M3: servizio

`service install|uninstall|start|stop|restart`, avvio al login, avvio automatico dalla CLI, `doctor`, scelta del microfono (`devices list`, `--device`, dispositivo preferito in configurazione), `--format json` sui comandi di interrogazione, versione di protocollo, aggiornamento dei binari a daemon attivo.

### M4: rifiniture

Idle unload, `--silence-timeout`, `--cancel-on-stdin-eof`.

### M5: consegna sulle proprie macchine

Script di build che produce il bundle `.app` firmato e lo zip Windows, pagina di documentazione per le applicazioni chiamanti, checklist manuale ripetuta sui binari consegnati.

## Rischi

| Rischio | Verifica |
|---|---|
| Permesso microfono macOS non persistente senza identità di firma stabile | Spike 1. Che un certificato self-signed basti è un'assunzione non verificata |
| transcribe.cpp ha otto mesi, è 0.x, ha un solo manutentore di fatto e la build Vulkan pulita oggi è rotta | Spike 2; versione bloccata; trait `Engine`; M1 su Windows in CPU |
| Falsi stop quando la keyword chiude davvero una frase dettata; mancati stop su keyword corte o con esitazione | Spike 3; consigliare keyword di due parole nella lingua parlata, per esempio "fine dettatura" |
| Whisper che inventa testo su rumori brevi (tosse, tastiera) | Spike 3 su clip di rumore; lista di blocco e durata minima di parlato |
| Qualità su italiano con termini inglesi | Spike 3; `--vocabulary` |
| Pesi ospitati da una sola organizzazione Hugging Face | Hash e commit bloccati; copia d'archivio dei quattro GGUF |

## Punti ancora aperti

- Cattura audio: `handy-recorder` 0.1.2 adottato con riserva (`docs/spikes/02-runtime-windows.md`); manca la prova con un microfono fisico, il ripiego resta cpal + rubato.
- Modello di default: Parakeet v3 come da requisiti, salvo esito dello spike 3.
