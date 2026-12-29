# Usare Local Dict AI da un'applicazione

L'applicazione avvia `local-dict-ai listen`, che apre il microfono, aspetta la fine della dettatura, scrive il testo su stdout e termina. L'exit code dice com'è andata. L'interfaccia è solo questa: il protocollo fra `local-dict-ai` e il daemon è privato e cambia.

Local Dict AI va installato prima, come in [windows.md](windows.md) o [macos.md](macos.md). `local-dict-ai` non è nel `PATH`: l'applicazione usa il percorso completo.

| Sistema | Percorso |
|---|---|
| Windows | `%LOCALAPPDATA%\Programs\local-dict-ai\local-dict-ai.exe` |
| macOS | `~/Applications/LocalDictAI.app/Contents/MacOS/local-dict-ai` |

## Esempio minimo

```sh
local-dict-ai listen --stop-keyword "fine dettatura" --silence-timeout 3
```

Lo stesso in Python, con il testo finale e basta:

```python
import subprocess

CLI = "local-dict-ai"  # il percorso completo

result = subprocess.run(
    [CLI, "listen", "--stop-keyword", "fine dettatura", "--silence-timeout", "3"],
    stdout=subprocess.PIPE,
    stderr=subprocess.PIPE,
    encoding="utf-8",  # non quella del sistema
    creationflags=getattr(subprocess, "CREATE_NO_WINDOW", 0),  # Windows: nessuna console
)
if result.returncode in (0, 7, 8, 70):  # con 7, 8 e 70 il testo può essere parziale
    print(result.stdout.removesuffix("\n"))
if result.returncode != 0:
    print(result.returncode, result.stderr)
```

In Node, con gli eventi e la chiusura del microfono se l'applicazione cade:

```js
import { spawn } from "node:child_process";
import { once } from "node:events";
import { createInterface } from "node:readline";

const CLI = "local-dict-ai"; // il percorso completo

async function dictate(sessionId, onEvent) {
  const child = spawn(
    CLI,
    ["listen", "--format", "jsonl", "--session-id", sessionId,
      "--stop-keyword", "fine dettatura", "--silence-timeout", "3", "--cancel-on-stdin-eof"],
    // stdin è una pipe che resta aperta: non chiamare child.stdin.end().
    { stdio: ["pipe", "pipe", "inherit"], windowsHide: true },
  );
  let end = null;
  const read = async () => {
    for await (const line of createInterface({ input: child.stdout })) {
      const event = JSON.parse(line);
      if (event.event === "end") end = event;
      else onEvent(event);
    }
  };
  const [[code]] = await Promise.all([once(child, "close"), read()]);
  return { code, end }; // end è null se l'evento non è arrivato
}

const { code, end } = await dictate("mia-app-1", (event) => {
  if (event.event === "ready") console.log("parla ora:", event.device.name);
  if (event.event === "segment") console.log("...", event.text);
});
console.log(code, end?.stop_reason, end?.text);
```

## Testo o eventi

`--format text`, il default, scrive il testo finale tutto insieme, seguito da un a capo, oppure niente. `--format jsonl` scrive un oggetto JSON per riga, appena succede qualcosa:

```json
{"event":"model_ready"}
{"event":"ready","session_id":"mia-app-1","device":{"id":"scripted","name":"Scripted microphone"}}
{"event":"segment","text":"Perché è già così.","close_reason":"silence","gap_ms":0}
{"event":"end","text":"Perché è già così.","stop_reason":"keyword","keyword":"fine dettatura"}
```

| Evento | Significato |
|---|---|
| `ready` | Il microfono ascolta: da qui si può parlare. È il momento di dirlo all'utente. `device` è il microfono in uso |
| `model_ready` | Il modello è in memoria. Può arrivare prima o dopo `ready`: non serve aspettarlo, quello che si dice intanto viene trascritto dopo |
| `segment` | Una frase chiusa da una pausa (`close_reason` `silence`) o da altro, come i 30 secondi di lunghezza massima o la fine dell'ascolto (`forced`). La keyword è già stata tolta; una frase con la sola keyword non produce l'evento. `gap_ms` è il silenzio che la precede |
| `end` | La fine, sempre l'ultimo. `text` è il testo definitivo: i `segment` uniti da uno spazio, o vuoto se la sessione è stata annullata |

`stop_reason` in `end`:

| Valore | Causa |
|---|---|
| `keyword` | Detta la keyword, riportata in `keyword` |
| `stop` | `local-dict-ai stop` |
| `silence` | Silenzio dopo il parlato, `--silence-timeout` |
| `no_speech` | Nessuno ha parlato, `--no-speech-timeout` |
| `timeout` | Durata massima, `--timeout`, o 5 minuti se non è configurata diversamente |
| `error` | Tutto il resto: `error_kind` è la categoria, `message` la spiegazione per una persona |

- `end` c'è anche quando la sessione non parte, per esempio con exit 3 o 4. Può mancare se gli argomenti sono sbagliati (exit 2) o se `local-dict-ai` viene terminato: decide sempre l'exit code.
- Avvisi e spiegazioni per una persona vanno su stderr, in inglese. Non sono un'interfaccia: non vanno interpretati.
- Gli eventi possono avere campi nuovi in futuro: ignorare quelli sconosciuti.

## Exit code

| Codice | Significato | Che cosa fare |
|---|---|---|
| 0 | Finito. Il testo è vuoto se è stata detta solo la keyword | Usare il testo |
| 1 | Nessun testo | Niente, o invitare a riprovare |
| 2 | Argomenti o `config.toml` non validi | Correggere: riprovare è inutile |
| 3 | Daemon non raggiungibile, o di un'altra versione | Non è partito nulla. Mostrare stderr: dice il motivo |
| 4 | Un'altra dettatura è in corso | Vedi [sotto](#microfono-occupato) |
| 5 | Microfono negato, assente o non trovato | Mostrare stderr: deve intervenire l'utente |
| 6 | Modello non scaricato o non utilizzabile | Mostrare stderr: deve intervenire l'utente |
| 7 | Raggiunta la durata massima | Usare il testo, avvisando che è troncato |
| 8 | Microfono perso durante la dettatura | Usare il testo, che è parziale e può essere vuoto; per continuare, un nuovo `listen` |
| 9 | Solo `stop` e `cancel`: la sessione non c'è, o è già finita | Di solito niente |
| 70 | Errore interno, o daemon chiuso a metà | Come 8 |
| 130 | Annullato | Niente: non c'è testo |

Con `--format text` stdout contiene qualcosa solo con 0, 7, 8 e 70.

`listen` avvia il daemon se non è in esecuzione, e aspetta che risponda, al massimo 20 secondi; `--no-start` lo impedisce. Su macOS deve essere installato, altrimenti exit 3 con il comando da eseguire.

## Finire una dettatura

Senza opzioni `listen` dura fino a `local-dict-ai stop` o alla durata massima. Le condizioni si possono combinare:

- **Keyword**, `--stop-keyword`, ripetibile: vale se chiude la frase ed è seguita da una pausa. Meglio due parole. Viene tolta dal testo, salvo `--keep-keyword`.
- **Silenzio**, `--silence-timeout 3`: 3 secondi dopo l'ultimo parlato. Non scatta se nessuno ha ancora parlato: per quello c'è `--no-speech-timeout 10`.
- **Durata**, `--timeout 60`.
- **Un pulsante**, da un altro processo:

  ```sh
  local-dict-ai stop --session mia-app-1      # finisce: listen scrive il testo
  local-dict-ai cancel --session mia-app-1    # annulla: listen esce con 130, senza testo
  ```

  Tornano appena la richiesta è accettata: il testo lo dà `listen`, che può metterci ancora un momento per trascrivere l'ultima frase. `--session` indica l'id dato con `--session-id`, che l'applicazione sceglie diverso ogni volta: così un comando in ritardo riceve exit 9 invece di chiudere la dettatura di qualcun altro. Senza `--session` si chiude quella in corso, di chiunque sia.

Terminare il processo `local-dict-ai` annulla la sessione e chiude il microfono; lo stesso se nessuno legge più il suo stdout.

## Se l'applicazione cade

`local-dict-ai` è un processo a sé: se l'applicazione cade può continuare ad ascoltare. Con `--cancel-on-stdin-eof` si annulla quando si chiude il suo stdin:

- l'applicazione gli dà una **pipe** come stdin, non ci scrive nulla e la tiene aperta finché vuole il testo. Quando l'applicazione termina, comunque termini, il sistema la chiude;
- con uno stdin già chiuso o vuoto (`/dev/null`, `NUL`) l'annullamento è immediato;
- nessun altro processo deve ereditare il capo della pipe che resta all'applicazione, o la terrebbe aperta. Node e Python non lo passano ai processi che avviano dopo; altrove va controllato: in Windows l'handle non deve essere ereditabile, in macOS serve `FD_CLOEXEC`.

In Python la pipe si ottiene con `Popen`, leggendo stdout direttamente: `communicate()` chiuderebbe subito lo stdin.

```python
import subprocess

CLI = "local-dict-ai"  # il percorso completo

listen = subprocess.Popen(
    [CLI, "listen", "--stop-keyword", "fine dettatura", "--cancel-on-stdin-eof"],
    stdin=subprocess.PIPE,
    stdout=subprocess.PIPE,
    encoding="utf-8",
    creationflags=getattr(subprocess, "CREATE_NO_WINDOW", 0),
)
text = listen.stdout.read()
print(listen.wait(), text)
```

## Testo in UTF-8

Stdout e stderr sono UTF-8 senza BOM, qualunque sia la lingua o la code page del sistema. Su Windows molte librerie presumono un'altra codifica: va indicata, come `encoding="utf-8"` negli esempi. Node usa già UTF-8. Le righe finiscono con `\n`, anche su Windows.

## Microfono occupato

C'è una sola dettatura alla volta per utente, fra tutte le applicazioni. Chi arriva secondo non aspetta: riceve subito exit 4, e la dettatura in corso non se ne accorge. Conviene dirlo all'utente, o riprovare dopo un secondo per un numero limitato di volte. Non conviene chiudere la dettatura in corso con `stop` o `cancel` senza `--session`: può essere di un'altra applicazione.

`local-dict-ai status --format json` dice chi sta dettando:

```json
{"session":{"id":"mia-app-1","client_pid":4711,"age_ms":2150},"model":"loaded","model_device":"CPU"}
```

`session` è `null` se il microfono è libero, `client_pid` è il processo `local-dict-ai listen`. Fra la risposta e il proprio `listen` può inserirsi un altro: exit 4 va gestito comunque.

## Se la dettatura non parte

`local-dict-ai doctor --format json` dice perché, senza aprire il microfono e senza chiedere permessi. Dà exit 0 se si può dettare, altrimenti il codice che darebbe `listen`, e risponde anche a daemon fermo. Può metterci qualche secondo.

```json
{"checks":[{"check":"model","status":"problem","message":"whisper-small is not downloaded","remedy":"run `local-dict-ai models pull whisper-small`","error_kind":"model_unavailable"}],"paths":{"configuration":"…","models":"…","log":"…"}}
```

`checks` ha sempre tutte le voci, qui una sola: `versions`, `daemon`, `autostart`, `configuration`, `permission`, `microphone`, `model`, `gpu`, `paths`. `status` è `ok`, `warning` (si può dettare lo stesso), `problem` o `unknown`. `message` e `remedy` sono da mostrare all'utente, non da interpretare: possono cambiare.

## Aggiornamenti

Local Dict AI non si aggiorna da solo: un'applicazione può controllare e proporlo all'utente.

```sh
local-dict-ai update --check --format json
```

```json
{"state":"available","installed":"0.2.0","latest":"0.3.0"}
```

`state` è `available` o `up_to_date`. Il controllo si collega a GitHub: conviene farlo di rado, per esempio una volta al giorno, e mai prima di una dettatura.

`local-dict-ai update --format json` installa la nuova versione, dopo il consenso dell'utente. Scrive una riga per ogni avanzamento del download e infine il risultato:

```json
{"state":"downloading","bytes":1048576,"total_bytes":25165824}
{"state":"updated","installed":"0.3.0","latest":"0.3.0"}
```

| Codice | Significato |
|---|---|
| 0 | Aggiornato, o già aggiornato |
| 3 | macOS: il daemon non è installato |
| 4 | È in corso una dettatura, o un altro aggiornamento: riprovare più tardi |
| 6 | Release non raggiungibile o non utilizzabile: non è cambiato nulla |
| 70 | La nuova versione non è partita ed è tornata quella di prima, o errore interno: mostrare stderr |

[Come funziona](release.md).
