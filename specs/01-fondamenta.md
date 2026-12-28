# 01: fondamenta

Fissare le interfacce su cui lavoreranno in parallelo gli agenti dell'ondata 1. Non implementare la logica.

## Struttura

| Crate | Contenuto |
|---|---|
| `crates/ldict-core` | Logica pura, senza I/O: moduli `normalize`, `matcher`, `segmenter`, `session` |
| `crates/ldict-proto` | Messaggi del protocollo privato (JSON lines, versione intera), eventi, `stop_reason`, exit code; modulo `codec` |
| `crates/ldict-ipc` | Trait di trasporto, versione in memoria, moduli `unix` e `windows` |
| `crates/ldict-engine` | Trait `Engine`, `Vad`, `AudioSource`, `Clock` e versioni a copione; implementazioni reali dietro feature spente di default |
| `crates/ldictd` | Daemon |
| `crates/ldict` | CLI |

## Da fare

- Trait e tipi pubblici completi e documentati, comprese le firme dei moduli puri e `evento -> stato + effetti` della sessione. Devono coprire M1 e non impedire M2-M4, senza aggiungere API speculative.
- Implementazioni a copione di `Engine`, `Vad`, `AudioSource`, `Clock` e trasporto in memoria funzionanti e testate: servono a tutti gli altri.
- Mappa `stop_reason`/errore/testo -> exit code implementata, con il test `exit_code_matrix`.
- Il resto compila come stub esplicito (`todo!()`), senza test finti.
- Toolchain fissata in `rust-toolchain.toml`, `.gitignore`, `.gitattributes` (LF).
- CI GitHub Actions: Linux (fmt, clippy, test) a ogni push; macOS ARM e Windows x64 (clippy, test) solo su `main` e a richiesta, perché il repo è privato e quei minuti costano di più.

## Fatta quando

Verifiche locali verdi, CI Linux verde sul branch, esecuzione a richiesta verde su macOS e Windows. Un agente può scrivere ciascuno fra: normalize+matcher+segmenter, session, codec+unix, windows, senza toccare i file degli altri.
