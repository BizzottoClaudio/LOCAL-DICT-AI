# Local Dict AI

Servizio locale di dettatura per macOS (Apple Silicon) e Windows: ascolta il microfono e restituisce il testo. La trascrizione avviene sul computer, senza mandare l'audio a nessuno.

È pensato per essere usato da altre applicazioni tramite la riga di comando; non ha un'interfaccia grafica.

```sh
local-dict-ai listen --stop-keyword "fine dettatura" --silence-timeout 3
```

Il comando apre il microfono, aspetta la fine della dettatura, scrive il testo su stdout e termina. L'exit code dice com'è andata.

## Che cosa fa

- **Fine dettatura** con una keyword scelta dall'applicazione, dopo un periodo di silenzio, a una durata massima (5 minuti se non indicata) o con `local-dict-ai stop`.
- **Testo o eventi**: solo il testo finale, oppure un oggetto JSON per riga (`--format jsonl`) con ogni frase appena è pronta.
- **Più modelli**, da scaricare: Parakeet TDT 0.6b v3 (suggerito), Whisper Small, Whisper Large v3 Turbo, Qwen3-ASR 1.7B. L'elenco è in `local-dict-ai models list`.
- **Daemon in background**, con avvio al login facoltativo. Il modello lascia la memoria dopo un'ora di inattività (configurabile).
- **Riservatezza**: l'audio resta in memoria e viene liberato a fine dettatura. La rete serve solo per scaricare i modelli e per gli aggiornamenti richiesti con `local-dict-ai update`.

È provato soprattutto sulla dettatura in italiano con termini tecnici inglesi, per interazioni brevi (15-20 secondi, al più qualche minuto). C'è una sola dettatura alla volta per utente. Linux non è supportato.

## Installazione

Si compila dai sorgenti. La guida completa, con requisiti, permessi, download del modello e risoluzione dei problemi, è per sistema:

- [macOS](docs/macos.md): macOS 14.2 o successivo.

  ```sh
  scripts/macos/bundle.sh install
  ```

- [Windows](docs/windows.md): x64, GPU con driver Vulkan.

  ```powershell
  powershell -ExecutionPolicy Bypass -File scripts\windows\build.ps1 install
  ```

Dopo l'installazione va scaricato un modello (circa 740 MB per Parakeet):

```sh
local-dict-ai models pull parakeet-tdt-0.6b-v3
local-dict-ai models default parakeet-tdt-0.6b-v3
```

`local-dict-ai` non viene aggiunto al `PATH`: le guide riportano il percorso completo. `local-dict-ai doctor` dice che cosa impedisce di dettare e come rimediare.

## Uso da un'applicazione

Opzioni, formato degli eventi, exit code ed esempi in Python e Node sono in [docs/integrazione.md](docs/integrazione.md).

## Com'è fatto

È scritto in Rust. `local-dict-ai` (la CLI) parla su un socket locale con `local-dict-ai-daemon`, che gestisce microfono, rilevamento della voce (Silero VAD) e trascrizione ([transcribe.cpp](https://github.com/handy-computer/transcribe.cpp), con Metal su macOS e Vulkan su Windows).

| Documento | Contenuto |
|---|---|
| [REQUIREMENTS.md](REQUIREMENTS.md) | Requisiti |
| [PLAN.md](PLAN.md) | Architettura, decisioni, contratto della CLI |
| [TEST-PLAN.md](TEST-PLAN.md) | Strategia dei test |
| [docs/release.md](docs/release.md) | Release e aggiornamento |
