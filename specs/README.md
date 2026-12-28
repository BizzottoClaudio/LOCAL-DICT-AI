# Spec di lavoro

Ogni spec è un'unità assegnata a un solo agente. `PLAN.md` e `TEST-PLAN.md` restano la fonte: la spec dice solo che cosa fare, dove e quando è finita.

## Flusso

1. `git fetch`, poi branch `spec/NN-nome` da `origin/main`, nel proprio worktree.
2. Si toccano solo i file di competenza della spec. Se serve cambiare un'interfaccia comune (trait, tipi del protocollo, `Cargo.toml` del workspace oltre alle proprie dipendenze), ci si ferma e lo si scrive nel resoconto: decide l'orchestratore.
3. Commit piccoli, push del branch. Mai push su `main`, mai force push.
4. Prima di consegnare: `cargo fmt --all --check`, `cargo clippy --workspace --all-targets -- -D warnings`, `cargo test --workspace`.
5. L'orchestratore rivede, integra in `main` e fa push.

Il resoconto finale contiene: branch e SHA, comandi di verifica con esito, deviazioni dal piano, che cosa non è stato verificato.

Fuori dal repo, sempre: modelli GGUF, audio, corpus vocale, certificati e chiavi. Il codice e i commit sono in inglese, i documenti in italiano.

## Stato

| Spec | Macchina | Dipende da | Stato |
|---|---|---|---|
| 01 fondamenta | Mac | - | in corso |
| 02 spike permesso microfono | Mac | - | integrata; mancano le prove dell'utente |
| 03 spike runtime Windows | PC-HOME | - | in corso |
