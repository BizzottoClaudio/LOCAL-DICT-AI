# 10: microfono reale e bundle macOS

Macchina: Mac. Competenza: `crates/ldict-engine/src/microphone.rs`, sua feature e dipendenza, scelta della sorgente in `ldictd`, `scripts/macos/`, `docs/macos.md`. Fonti: `docs/spikes/01-microfono-macos.md`, `spikes/mic-macos/`, sezione cattura di `docs/spikes/02-runtime-windows.md`.

## Microfono

- `handy-recorder = "=0.1.2"` dietro `AudioSource`, dispositivo predefinito di sistema letto a ogni apertura, mono 16 kHz.
- Il permesso si legge prima di aprire e non si provoca mai il prompt. Su Windows, interruttore della privacy disattivato: `PermissionDenied`.
- Device perso, stallo e sospensione diventano `AudioFault`. Alla chiusura il dispositivo è davvero chiuso e il sink non viene più chiamato, anche se il `Drop` arriva durante un guasto.
- I test con hardware sono saltati in modo visibile se manca il dispositivo o il permesso.

## Bundle

- Script per build, firma, installazione, aggiornamento per rename e disinstallazione di `ldictd` in un bundle `.app` con LaunchAgent, derivati da `spike.sh`: `ThrottleInterval` 1, certificato in keychain dedicato conservato fra le build, `HOME` privata per la firma. Identificatori diversi da quelli dello spike, che l'utente può avere installato: non toccarlo.
- Il daemon fuori dal bundle funziona per lo sviluppo, ma avvisa nel log che il permesso sarebbe attribuito al terminale.
- Comando esplicito per far mostrare il prompt al daemon, minimo e separato da `listen`: anticipa la parte di `doctor` che serve a M1. Se richiede un nuovo messaggio di protocollo, proporlo nel resoconto e usare intanto un meccanismo locale allo script.
- `docs/macos.md`: installazione e prima dettatura in pochi passi.

Non provocare il prompt, non toccare TCC, keychain di login, fiducia di sistema; niente `sudo`. Alla fine disinstallare ciò che si è installato.

## Fatta quando

Verifiche di `specs/README.md` verdi con e senza la feature `microphone` sul Mac, compilazione su Windows in CI a richiesta, ciclo installa/aggiorna/disinstalla provato, passi per l'utente scritti.
