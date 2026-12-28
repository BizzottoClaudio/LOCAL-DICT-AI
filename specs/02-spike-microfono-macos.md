# 02: spike permesso microfono su macOS

Spike 1 di `PLAN.md`. File di competenza: `spikes/mic-macos/`, `docs/spikes/01-microfono-macos.md`. Crate separato dal workspace.

## Da fare

- Daemon minimo in Rust che legge lo stato del permesso, lo richiede solo su comando, apre il microfono e riporta il numero di campioni e il livello. Nessun audio salvato.
- Script riproducibili: bundle `.app` minimale con `NSMicrophoneUsageDescription`, firma, LaunchAgent, avvio con `launchctl kickstart`, disinstallazione completa.
- Certificato self-signed di lunga durata in un keychain dedicato, fuori dal repo. Non cambiare le impostazioni di fiducia del sistema né il keychain di login.
- Verificare ciò che si può senza l'utente: requisito designato stabile fra due build diverse, attribuzione del processo al bundle (`launchctl procinfo`, se non richiede privilegi).
- Scrivere nel documento i passi esatti per l'utente: accettare il prompt, ricompilare, riavviare, provare da Terminale e da un'altra app. Mettere una tabella di esiti da compilare.

Non toccare il database TCC, non usare `sudo`, non riavviare la macchina, non provocare il prompt: lo farà l'utente.

## Fatta quando

Gli script funzionano dall'installazione alla disinstallazione, il documento distingue verificato e da verificare, e il piano B è scritto.
