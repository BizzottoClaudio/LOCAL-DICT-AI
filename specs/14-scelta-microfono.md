# 14: scelta del microfono

Prima parte di M3, indipendente dal servizio. Competenza: `ldict-engine` (audio e microfono), `ldict-proto`, `ldictd`, `ldict`, documentazione relativa. Fuori ambito: `service`, `doctor`, avvio automatico.

## Da fare

- `ldict devices list`, con `--format json`: id, nome e predefinito di sistema. Risponde il daemon, senza aprire il microfono né provocare la richiesta di permesso, anche a sessione aperta. Un sistema audio lento o bloccato non blocca gli altri comandi.
- `listen --device <id|nome>`: prima l'id, poi il nome senza distinguere le maiuscole. Dispositivo inesistente: exit 5 con l'elenco di quelli disponibili. Nome condiviso da più dispositivi: exit 5 con gli id fra cui scegliere, mai una scelta silenziosa.
- Chiave `device` in `config.toml`, stesso formato. Se non è collegato si ripiega sul predefinito di sistema, con un avviso su stderr. `--device` vince.
- L'evento `ready` riporta il dispositivo davvero usato. L'elenco si legge a ogni sessione: un dispositivo collegato dopo l'avvio del daemon si usa senza riavvio.
- Il dispositivo che sparisce fra la scelta e l'apertura dà exit 5, non un ripiego se era stato chiesto con `--device`.
- `PROTOCOL_VERSION` sale. Aggiornare `PLAN.md`, `docs/macos.md`, `docs/windows.md`.

## Test

- Livello 2 con più dispositivi a copione: precedenze, ripiego, nome ambiguo, dispositivo inesistente, collegato dopo l'avvio, sparito prima dell'apertura, elenco lento durante una sessione.
- `fake-microphone` di `handy-recorder` per l'adattatore vero, dove lo consente.
- Prova reale su PC-HOME: solo `devices list`, senza aprire il microfono.

## Fatta quando

Verifiche di `specs/README.md` verdi su Windows, CI a richiesta verde sui tre sistemi, livello 2 ripetuto 50 volte senza fallimenti.
