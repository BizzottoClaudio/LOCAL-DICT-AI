# Release e aggiornamento

`ldict update` installa l'ultima [release su GitHub](https://github.com/BizzottoClaudio/LOCAL-DICT-AI/releases), se è più recente dei programmi installati. La release la compila e la pubblica `.github/workflows/release.yml`.

## Pubblicare una release

1. Aggiornare `version` in `Cargo.toml`, nella forma `X.Y.Z`, poi `cargo check --workspace`, che aggiorna `Cargo.lock`. Commit su `main` e CI verde.
2. Creare il tag con la stessa versione e farne il push:

   ```sh
   git tag v0.2.0
   git push origin v0.2.0
   ```

3. Il workflow «Release» controlla che tag e versione coincidano, compila i pacchetti per i due sistemi e pubblica la release quando sono pronti tutti. Se una parte fallisce non pubblica nulla.

- Un aggiornamento avviene solo verso una versione maggiore. Una release sbagliata si corregge pubblicandone un'altra con un numero più alto: toglierla non riporta indietro chi l'ha già installata.
- Lanciato a mano (`gh workflow run release.yml`), il workflow compila i pacchetti senza pubblicare: si scaricano dalla pagina dell'esecuzione.
- Le copie installate prima che esistesse `ldict update` vanno aggiornate un'ultima volta dai sorgenti, con `build.ps1 update` o `bundle.sh update`.

| File della release | Contenuto |
|---|---|
| `ldict-windows-x86_64.zip` | `ldict.exe`, `ldictd.exe`, `version.txt` |
| `ldict-macos-aarch64.zip` | `LDict.app` senza la firma definitiva, `bundle.sh` |
| `ldict-release.json` | Versione, e per ogni sistema file, dimensione e SHA-256 |

## Che cosa fa `ldict update`

1. Legge `ldict-release.json` dell'ultima release e si ferma se non è più recente. Con `--check` si ferma comunque qui.
2. Se è in corso una dettatura rifiuta, con exit 4.
3. Scarica il pacchetto nella cartella dei dati, sotto `updates`, ne verifica lo SHA-256 e prova che il nuovo `ldict` si esegua. Fin qui non è cambiato nulla, e Ctrl+C annulla.
4. Ferma il daemon, sostituisce i programmi, riavvia il daemon e controlla che risponda. Se non risponde rimette i programmi di prima, riavvia quelli ed esce con 70.

Configurazione, modelli, log e avvio al login non cambiano.

- **Windows.** Si aggiornano i programmi nella cartella di `ldict.exe`. Un programma in esecuzione non si può cancellare, quindi resta accanto un `ldict.exe.….replaced`: lo toglie l'aggiornamento successivo, o `build.ps1 uninstall`.
- **macOS.** Si aggiorna il bundle in cui si trova `ldict`, che deve essere installato. Lo fa lo script `bundle.sh` del pacchetto, che firma il nuovo bundle con il certificato creato su quel Mac: per questo il permesso del microfono resta. La chiave non lascia mai il Mac e nel repo non ci sono segreti. Se il certificato non c'è più ne crea un altro, avvisa, e macOS chiederà di nuovo il permesso.

LDict non cerca aggiornamenti da sé: si collega a GitHub solo quando si esegue `ldict update`, e non manda dati su chi lo usa.

L'autenticità si fonda su HTTPS e sull'account GitHub del progetto: lo SHA-256 è pubblicato accanto al pacchetto e protegge da un download guasto, non da chi potesse pubblicare una release.
