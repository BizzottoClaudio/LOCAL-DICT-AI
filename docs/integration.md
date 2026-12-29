# Using Local Dict AI from an application

The application starts `local-dict-ai listen`, which opens the microphone, waits for the dictation to end, writes the text to stdout and exits. The exit code says how it went. This is the whole interface: the protocol between `local-dict-ai` and the daemon is private and changes.

Local Dict AI must be installed first, as described in [windows.md](windows.md) or [macos.md](macos.md). `local-dict-ai` is not in the `PATH`: the application uses the full path.

| System | Path |
|---|---|
| Windows | `%LOCALAPPDATA%\Programs\local-dict-ai\local-dict-ai.exe` |
| macOS | `~/Applications/LocalDictAI.app/Contents/MacOS/local-dict-ai` |

## Minimal example

```sh
local-dict-ai listen --stop-keyword "end dictation" --silence-timeout 3
```

The same in Python, with just the final text:

```python
import subprocess

CLI = "local-dict-ai"  # the full path

result = subprocess.run(
    [CLI, "listen", "--stop-keyword", "end dictation", "--silence-timeout", "3"],
    stdout=subprocess.PIPE,
    stderr=subprocess.PIPE,
    encoding="utf-8",  # not the system one
    creationflags=getattr(subprocess, "CREATE_NO_WINDOW", 0),  # Windows: no console
)
if result.returncode in (0, 7, 8, 70):  # with 7, 8 and 70 the text may be partial
    print(result.stdout.removesuffix("\n"))
if result.returncode != 0:
    print(result.returncode, result.stderr)
```

In Node, with the events and with the microphone closing if the application crashes:

```js
import { spawn } from "node:child_process";
import { once } from "node:events";
import { createInterface } from "node:readline";

const CLI = "local-dict-ai"; // the full path

async function dictate(sessionId, onEvent) {
  const child = spawn(
    CLI,
    ["listen", "--format", "jsonl", "--session-id", sessionId,
      "--stop-keyword", "end dictation", "--silence-timeout", "3", "--cancel-on-stdin-eof"],
    // stdin is a pipe that stays open: do not call child.stdin.end().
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
  return { code, end }; // end is null if the event did not arrive
}

const { code, end } = await dictate("my-app-1", (event) => {
  if (event.event === "ready") console.log("speak now:", event.device.name);
  if (event.event === "segment") console.log("...", event.text);
});
console.log(code, end?.stop_reason, end?.text);
```

## Text or events

`--format text`, the default, writes the final text all at once, followed by a newline, or nothing. `--format jsonl` writes one JSON object per line, as soon as something happens:

```json
{"event":"model_ready"}
{"event":"ready","session_id":"my-app-1","device":{"id":"scripted","name":"Scripted microphone"}}
{"event":"segment","text":"It was already like that.","close_reason":"silence","gap_ms":0}
{"event":"end","text":"It was already like that.","stop_reason":"keyword","keyword":"end dictation"}
```

| Event | Meaning |
|---|---|
| `ready` | The microphone is listening: from here on you can speak. This is the moment to tell the user. `device` is the microphone in use |
| `model_ready` | The model is in memory. It can arrive before or after `ready`: there is no need to wait for it, what is said in the meantime is transcribed afterwards |
| `segment` | A sentence closed by a pause (`close_reason` `silence`) or by something else, such as the 30 seconds of maximum length or the end of listening (`forced`). The keyword has already been removed; a sentence with only the keyword does not produce the event. `gap_ms` is the silence that precedes it |
| `end` | The end, always the last one. `text` is the definitive text: the `segment`s joined by a space, or empty if the session was cancelled |

`stop_reason` in `end`:

| Value | Cause |
|---|---|
| `keyword` | The keyword was said, reported in `keyword` |
| `stop` | `local-dict-ai stop` |
| `silence` | Silence after speech, `--silence-timeout` |
| `no_speech` | Nobody spoke, `--no-speech-timeout` |
| `timeout` | Maximum duration, `--timeout`, or 5 minutes if not configured otherwise |
| `error` | Everything else: `error_kind` is the category, `message` the explanation for a person |

- `end` is there even when the session does not start, for example with exit 3 or 4. It can be missing if the arguments are wrong (exit 2) or if `local-dict-ai` is terminated: the exit code always decides.
- Warnings and explanations for a person go to stderr, in English. They are not an interface: they must not be interpreted.
- Events may have new fields in the future: ignore the unknown ones.

## Exit code

| Code | Meaning | What to do |
|---|---|---|
| 0 | Finished. The text is empty if only the keyword was said | Use the text |
| 1 | No text | Nothing, or invite the user to try again |
| 2 | Invalid arguments or `config.toml` | Fix them: retrying is pointless |
| 3 | Daemon unreachable, or of another version | Nothing started. Show stderr: it says why |
| 4 | Another dictation is in progress | See [below](#microphone-busy) |
| 5 | Microphone denied, absent or not found | Show stderr: the user must act |
| 6 | Model not downloaded or not usable | Show stderr: the user must act |
| 7 | Maximum duration reached | Use the text, warning that it is truncated |
| 8 | Microphone lost during dictation | Use the text, which is partial and may be empty; to continue, a new `listen` |
| 9 | Only `stop` and `cancel`: the session does not exist, or has already ended | Usually nothing |
| 70 | Internal error, or daemon closed midway | Like 8 |
| 130 | Cancelled | Nothing: there is no text |

With `--format text` stdout contains something only with 0, 7, 8 and 70.

`listen` starts the daemon if it is not running, and waits for it to answer, at most 20 seconds; `--no-start` prevents this. On macOS it must be installed, otherwise exit 3 with the command to run.

## Ending a dictation

Without options `listen` lasts until `local-dict-ai stop` or the maximum duration. The conditions can be combined:

- **Keyword**, `--stop-keyword`, repeatable: it counts if it closes the sentence and is followed by a pause. Two words are better. It is removed from the text, unless `--keep-keyword`.
- **Silence**, `--silence-timeout 3`: 3 seconds after the last speech. It does not trigger if nobody has spoken yet: for that there is `--no-speech-timeout 10`.
- **Duration**, `--timeout 60`.
- **A button**, from another process:

  ```sh
  local-dict-ai stop --session my-app-1      # finishes: listen writes the text
  local-dict-ai cancel --session my-app-1    # cancels: listen exits with 130, without text
  ```

  They return as soon as the request is accepted: the text comes from `listen`, which may still take a moment to transcribe the last sentence. `--session` indicates the id given with `--session-id`, which the application chooses differently each time: this way a late command receives exit 9 instead of closing someone else's dictation. Without `--session` the one in progress is closed, whoever it belongs to.

Terminating the `local-dict-ai` process cancels the session and closes the microphone; the same happens if nobody reads its stdout any more.

## If the application crashes

`local-dict-ai` is a process of its own: if the application crashes it can keep listening. With `--cancel-on-stdin-eof` it cancels itself when its stdin is closed:

- the application gives it a **pipe** as stdin, writes nothing to it and keeps it open as long as it wants the text. When the application ends, however it ends, the system closes it;
- with a stdin that is already closed or empty (`/dev/null`, `NUL`) the cancellation is immediate;
- no other process must inherit the end of the pipe that stays with the application, or it would keep it open. Node and Python do not pass it to the processes they start afterwards; elsewhere it must be checked: on Windows the handle must not be inheritable, on macOS `FD_CLOEXEC` is needed.

In Python the pipe is obtained with `Popen`, reading stdout directly: `communicate()` would close stdin immediately.

```python
import subprocess

CLI = "local-dict-ai"  # the full path

listen = subprocess.Popen(
    [CLI, "listen", "--stop-keyword", "end dictation", "--cancel-on-stdin-eof"],
    stdin=subprocess.PIPE,
    stdout=subprocess.PIPE,
    encoding="utf-8",
    creationflags=getattr(subprocess, "CREATE_NO_WINDOW", 0),
)
text = listen.stdout.read()
print(listen.wait(), text)
```

## Text in UTF-8

Stdout and stderr are UTF-8 without BOM, whatever the language or the system code page. On Windows many libraries assume another encoding: it must be specified, like `encoding="utf-8"` in the examples. Node already uses UTF-8. Lines end with `\n`, on Windows too.

## Microphone busy

There is only one dictation at a time per user, across all applications. Whoever comes second does not wait: it immediately receives exit 4, and the dictation in progress does not notice. It is best to tell the user, or to retry after one second a limited number of times. It is not a good idea to close the dictation in progress with `stop` or `cancel` without `--session`: it may belong to another application.

`local-dict-ai status --format json` says who is dictating:

```json
{"session":{"id":"my-app-1","client_pid":4711,"age_ms":2150},"model":"loaded","model_device":"CPU"}
```

`session` is `null` if the microphone is free, `client_pid` is the `local-dict-ai listen` process. Another one can slip in between the answer and your own `listen`: exit 4 must be handled anyway.

## If the dictation does not start

`local-dict-ai doctor --format json` says why, without opening the microphone and without asking for permissions. It gives exit 0 if dictation is possible, otherwise the code that `listen` would give, and it answers even when the daemon is stopped. It may take a few seconds.

```json
{"checks":[{"check":"model","status":"problem","message":"whisper-small is not downloaded","remedy":"run `local-dict-ai models pull whisper-small`","error_kind":"model_unavailable"}],"paths":{"configuration":"…","models":"…","log":"…"}}
```

`checks` always has all the entries, only one here: `versions`, `daemon`, `autostart`, `configuration`, `permission`, `microphone`, `model`, `gpu`, `paths`. `status` is `ok`, `warning` (dictation is still possible), `problem` or `unknown`. `message` and `remedy` are to be shown to the user, not interpreted: they may change.

## Updates

Local Dict AI does not update itself: an application can check and offer it to the user.

```sh
local-dict-ai update --check --format json
```

```json
{"state":"available","installed":"0.2.0","latest":"0.3.0"}
```

`state` is `available` or `up_to_date`. The check connects to GitHub: it is best done rarely, for example once a day, and never before a dictation.

`local-dict-ai update --format json` installs the new version, after the user's consent. It writes one line for each step of the download progress and finally the result:

```json
{"state":"downloading","bytes":1048576,"total_bytes":25165824}
{"state":"updated","installed":"0.3.0","latest":"0.3.0"}
```

| Code | Meaning |
|---|---|
| 0 | Updated, or already up to date |
| 3 | macOS: the daemon is not installed |
| 4 | A dictation, or another update, is in progress: retry later |
| 6 | Release unreachable or not usable: nothing changed |
| 70 | The new version did not start and the previous one is back, or internal error: show stderr |

[How it works](release.md).
