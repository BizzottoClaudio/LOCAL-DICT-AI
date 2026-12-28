# Spike 1: permesso microfono su macOS

Provato il 2026-12-29 su Mac Apple Silicon, macOS 26.6.2 (25G83), solo Command Line Tools, Rust 1.97.0. Codice in `spikes/mic-macos/`.

**Esito parziale.** Un certificato self-signed, mai reso attendibile, dà a due build diverse la stessa identità di codice, e TCC attribuisce le richieste al bundle. Che il permesso concesso sopravviva davvero a una nuova build e a un riavvio lo può dire solo la prova dell'utente, descritta sotto.

## Che cosa c'è

- `micspiked`: daemon nel bundle `LDict Mic Spike.app`. Parte solo da launchd. Comandi: `status`, `request` (l'unico che mostra il prompt), `capture N`, `quit`. Se il permesso non è `authorized`, `capture` rifiuta senza aprire il microfono. Dei campioni tiene solo conteggio e livello.
- `micspike`: client. Se il daemon è fermo lo sveglia con `launchctl kickstart`. Exit code: 0 riuscito, 3 daemon irraggiungibile, 5 permesso mancante, 70 altro errore.
- `scripts/spike.sh`: `cert`, `build`, `compare`, `install`, `update`, `uninstall`, `purge`.

Tutto ciò che viene installato sta in `~/Applications/LDict Mic Spike.app`, `~/Library/LaunchAgents/local.ldict.micspike.plist`, `~/Library/Application Support/LDictMicSpike/` e `~/Library/Logs/LDictMicSpike/`.

## Verificato

| Che cosa | Prova |
|---|---|
| Il certificato self-signed firma senza essere attendibile per il sistema | `codesign --verify --strict` risponde `satisfies its Designated Requirement`; `find-identity` lo segnala comunque `CSSMERR_TP_NOT_TRUSTED` |
| Keychain di login e lista di ricerca dei keychain dell'utente non toccati | `security list-keychains` e `default-keychain` identici prima e dopo |
| Requisito designato stabile fra due build | `spike.sh compare A B`: cdhash diversi, stesso requisito `identifier "local.ldict.micspike" and certificate leaf = H"…"`, e ogni build soddisfa quello dell'altra |
| Con la firma ad hoc non è così | Stesso confronto con `MICSPIKE_IDENTITY=-`: il requisito è il cdhash, `DIFFERENT code identity` |
| Il processo è attribuito al bundle | Nel log di `tccd`: `AUTHREQ_SUBJECT … subject=local.ldict.micspike`. Il daemon risulta responsabile di sé stesso, con `ppid=1` |
| Lanciato da una shell sarebbe attribuito al terminale | `micspiked identity` eseguito da shell indica come responsabile l'app che ospita la shell |
| Con permesso non deciso `capture` non apre il microfono | Risposta `not_authorized`, exit 5, nessun prompt |
| Risveglio, aggiornamento per rename a job caricato, socket orfano dopo `kill -9` | Il client ritrova il daemon in tutti i casi e `status` riporta la build nuova |
| Disinstallazione completa | Dopo `purge`: nessun job, processo, bundle, plist, log o keychain |

`launchctl procinfo`, indicato dal piano, richiede root e qui non è stato usato. Lo sostituiscono il log di `tccd` e `responsibility_get_pid_responsible_for_pid`, un simbolo privato di macOS: va bene come prova, non va portato nel prodotto.

## Da verificare

- Il prompt compare quando lo chiede un agente senza interfaccia, con il nome e il testo giusti.
- La cattura vera: il codice compila e il calcolo del livello ha i suoi test, ma il microfono non è mai stato aperto.
- Il permesso resta dopo una nuova build e dopo un riavvio.
- La cattura funziona partendo da Terminale e da un'altra app.
- Il certificato Apple Development, solo se il self-signed non basta.

## Passi per l'utente

Dalla radice del repo, in Terminale:

```sh
cd spikes/mic-macos
C="$HOME/Library/Application Support/LDictMicSpike/bin/micspike"
```

macOS può notificare l'aggiunta di un elemento in background: va lasciato attivo.

1. **Installare la build A.**
   ```sh
   scripts/spike.sh cert && scripts/spike.sh build A && scripts/spike.sh install A
   "$C" status
   ```
   Atteso: `build=A`, `authorization=not_determined`. Se dice già altro, fermarsi e annotarlo.
2. **Concedere il permesso.** `"$C" request`, poi accettare il prompt entro 2 minuti. Deve nominare "LDict Mic Spike", non Terminale. Atteso: `authorization=authorized`.
3. **Catturare da Terminale.** `"$C" capture 3`, parlando. Atteso: `result=ok`, `rms_dbfs` finito e più alto che in silenzio. `all_zero` significa che il sistema consegna silenzio.
4. **Catturare da un'altra app.** Fermare il daemon con `"$C" quit`, poi in Editor Script eseguire:
   ```applescript
   do shell script "\"$HOME/Library/Application Support/LDictMicSpike/bin/micspike\" capture 3"
   ```
   Atteso: `result=ok` e nessun prompt a nome di Editor Script.
5. **Ricompilare.** Non rieseguire `cert` dopo un `purge`: il certificato deve restare lo stesso.
   ```sh
   scripts/spike.sh build B && scripts/spike.sh compare A B && scripts/spike.sh update B
   "$C" status; "$C" capture 3
   ```
   Atteso: `SAME code identity`, `build=B`, `authorization=authorized`, nessun prompt, `result=ok`.
6. **Riavviare il Mac**, rientrare, riaprire Terminale, ridefinire `C` e ripetere `"$C" status; "$C" capture 3`. Atteso: come al passo 5. Se non compare la riga `woke daemon`, il daemon era già partito al login.
7. **Ricompilare dopo il riavvio.** Come il passo 5 con `build C`, `compare B C`, `update C`. Prova anche lo sblocco del keychain, che al riavvio si chiude.
8. **Facoltativo, con privilegi:** `sudo launchctl procinfo <pid>`, con il pid preso da `status`.
9. **Pulire.** `tccutil reset Microphone local.ldict.micspike`, che cancella solo la decisione su questo bundle, poi `scripts/spike.sh purge`. In quest'ordine, così `tccutil` trova ancora il bundle.

| Passo | Atteso | Osservato | Esito |
|---|---|---|---|
| 1. Stato iniziale | `not_determined` | | |
| 2. Prompt a nome del bundle | `authorized` | | |
| 3. Cattura da Terminale | `ok`, livello plausibile | | |
| 4. Cattura da Editor Script | `ok`, nessun prompt | | |
| 5. Build B | `authorized`, nessun prompt | | |
| 6. Dopo il riavvio | `authorized`, nessun prompt | | |
| 7. Build C dopo il riavvio | `authorized`, nessun prompt | | |

Lo spike è superato se 2–7 danno l'esito atteso.

## Se il self-signed non basta

**Certificato Apple Development da Apple ID gratuito.** Serve Xcode, che su questo Mac non c'è. Da Xcode, nelle impostazioni degli account, si aggiunge l'Apple ID e si crea un certificato Apple Development. Poi:

```sh
tccutil reset Microphone local.ldict.micspike
security find-identity -v -p codesigning
export MICSPIKE_IDENTITY="Apple Development: …"
scripts/spike.sh build D && scripts/spike.sh install D
```

Si ripetono i passi 2–7. La chiave sta nel keychain di login, quindi `codesign` può chiedere il permesso di usarla. Secondo TN3127 il requisito predefinito si basa sul Common Name del certificato e sull'emittente Apple, non sull'hash del certificato: un rinnovo con lo stesso nome dovrebbe conservare l'identità. Non è stato provato.

**Piano B, se nessun certificato fa persistere il permesso.** Dopo ogni build l'utente riconcede il permesso:

1. lo script di build aggiorna il bundle e riavvia il daemon;
2. `doctor` legge lo stato dal daemon e, se è `not_determined`, gli fa mostrare il prompt;
3. se lo stato è `denied`, `doctor` rimanda a Impostazioni di Sistema, Privacy e sicurezza, Microfono, oppure a `tccutil reset Microphone <bundle id>` seguito da un nuovo `doctor`;
4. finché manca il permesso `listen` esce con 5, come già previsto.

Costa un clic per build sulle sole macchine di sviluppo e non cambia l'architettura.

## Conseguenze per M1 e M3

- **`ThrottleInterval` va abbassato nel plist.** Con il valore predefinito di 10 s, un daemon fermato o caduto poco dopo l'avvio torna su solo dopo circa 10 s (misurati 9,1–10,1 s). Con 1 il risveglio sta fra 0,03 e 1,1 s.
- **`launchctl kickstart` resta bloccato durante quell'attesa.** Il timeout della CLI sul socket va contato da quando `kickstart` ritorna.
- **Lo stato del permesso va letto prima di aprire il microfono.** Secondo la documentazione Apple, senza permesso la cattura consegna silenzio invece di un errore, e l'apertura a stato non deciso fa comparire il prompt.
- **`codesign --keychain` non basta da solo:** trova l'identità solo se il keychain è nella lista di ricerca. Lo script usa una `HOME` privata per la sola firma, così la lista dell'utente non cambia. Vale anche per lo script di build di M5.
- **Il certificato self-signed è l'identità.** Il requisito contiene l'hash del certificato: perdere il keychain equivale a cambiare app e a riconcedere il permesso. Lo script di M5 deve conservarlo fra una build e l'altra. La password sta in un file 0600 accanto al keychain: protegge dagli altri utenti, non dai processi dell'utente.
- Senza notarizzazione non serve l'hardened runtime. Se si attivasse, servirebbe anche l'entitlement `com.apple.security.device.audio-input`.

## Fonti

- [TN3127: Inside Code Signing: Requirements](https://developer.apple.com/documentation/technotes/tn3127-inside-code-signing-requirements)
- [authorizationStatus(for:)](https://developer.apple.com/documentation/avfoundation/avcapturedevice/authorizationstatus(for:)) e [requestAccess(for:completionHandler:)](https://developer.apple.com/documentation/avfoundation/avcapturedevice/requestaccess(for:completionhandler:))
- [NSMicrophoneUsageDescription](https://developer.apple.com/documentation/bundleresources/information-property-list/nsmicrophoneusagedescription)
- [Updating helper executables from earlier versions of macOS](https://developer.apple.com/documentation/servicemanagement/updating-helper-executables-from-earlier-versions-of-macos)
- Pagine man di `launchctl`, `launchd.plist`, `codesign`, `security`, `tccutil`
