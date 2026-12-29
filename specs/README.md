# Spec di lavoro

Ogni spec è un'unità assegnata a un solo agente. `PLAN.md` e `TEST-PLAN.md` restano la fonte: la spec dice solo che cosa fare, dove e quando è finita.

## Flusso

1. `git fetch`, poi branch `spec/NN-nome` da `origin/main`, nel proprio worktree.
2. Si toccano solo i file di competenza della spec. Se serve cambiare un'interfaccia comune (trait, tipi del protocollo, `Cargo.toml` del workspace oltre alle proprie dipendenze), ci si ferma e lo si scrive nel resoconto: decide l'orchestratore.
3. Commit piccoli, push del branch. Mai push su `main`, mai force push.
4. Prima di consegnare: `cargo fmt --all --check`, `cargo clippy --workspace --all-targets -- -D warnings`, `cargo test --workspace`.
5. L'orchestratore rivede, integra in `main` e fa push.

Per la CI: `GH_TOKEN=$(gh auth token -u BizzottoClaudio) gh …`, senza cambiare l'account attivo. macOS e Windows girano a ogni push; motore reale e build Vulkan a richiesta, con `gh workflow run ci.yml --ref <branch>`.

Il resoconto finale contiene: branch e SHA, comandi di verifica con esito, deviazioni dal piano, che cosa non è stato verificato.

I test che caricano lavori veri in launchd girano solo in CI, mai sul Mac dell'utente: `launchctl bootout gui/<uid>/` senza etichetta chiude l'intera sessione con tutte le applicazioni, ed è successo il 29/12/2026.

Fuori dal repo, sempre: modelli GGUF, audio, corpus vocale, certificati e chiavi. Il codice e i commit sono in inglese, i documenti in italiano.

## Stato

| Spec | Macchina | Dipende da | Stato |
|---|---|---|---|
| 01 fondamenta | Mac | - | integrata |
| 02 spike permesso microfono | Mac | - | integrata; superato: il permesso resta dopo aggiornamento e riavvio (29/12/2026) |
| 03 spike runtime Windows | PC-HOME | - | integrata; mancano le prove dell'utente |
| 04 normalizzatore, matcher, segmentatore | Mac | 01 | integrata |
| 05 macchina a stati | Mac | 01 | integrata |
| 06 codec e socket Unix | Mac | 01 | integrata |
| 07 named pipe Windows | PC-HOME | 01 | integrata |
| 08 daemon e CLI | Mac | 04, 05, 06 | integrata |
| 08b correzioni daemon | PC-HOME | 08 | integrata |
| 09 motore e VAD | Mac | 03, 08 | integrata |
| 10 microfono e bundle macOS | Mac | 02, 03, 08 | integrata; dettatura reale, aggiornamento e riavvio riusciti il 29/12/2026; manca la checklist |
| 11 catalogo e download | PC-HOME | 03 | integrata |
| 12 comandi dei modelli | PC-HOME | 09, 11 | integrata |
| 13 GPU, lingua e vocabolario | PC-HOME | 12 | integrata |
| 14 scelta del microfono | PC-HOME | 10, 13 | integrata |
| 15 servizio Windows e avvio automatico | PC-HOME | 12, 14 | integrata; `service install` reale da provare, Defender può bloccarlo |
| 16 servizio macOS e avvio automatico | Mac | 15 | integrata; mancano le prove dell'utente in `docs/macos.md` |
| 17 idle unload, silenzio finale, stdin | PC-HOME | 15 | integrata |
| 18 consegna su Windows e pagina per le applicazioni | PC-HOME | 17 | integrata; installazione reale da provare |
| 19 comando `doctor` | Mac | 16, 17 | integrata; mancano le prove dell'utente |
| 20 rinomina in `local-dict-ai` | PC-HOME | 19 | integrata; installata sul Mac, mancano il passaggio di PC-HOME e le prove dell'utente |
