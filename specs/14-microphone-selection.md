# 14: microphone selection

First part of M3, independent of the service. Ownership: `ldict-engine` (audio and microphone), `ldict-proto`, `ldictd`, `ldict`, related documentation. Out of scope: `service`, `doctor`, autostart.

## To do

- `ldict devices list`, with `--format json`: id, name and system default. The daemon answers, without opening the microphone or triggering the permission request, even with a session open. A slow or blocked audio system does not block other commands.
- `listen --device <id|name>`: first the id, then the name case-insensitively. Nonexistent device: exit 5 with the list of available ones. Name shared by several devices: exit 5 with the ids to choose from, never a silent choice.
- `device` key in `config.toml`, same format. If it is not connected, fall back to the system default, with a warning on stderr. `--device` wins.
- The `ready` event reports the device actually used. The list is read at every session: a device connected after the daemon started can be used without restart.
- A device that disappears between selection and opening gives exit 5, not a fallback if it had been requested with `--device`.
- `PROTOCOL_VERSION` goes up. Update `PLAN.md`, `docs/macos.md`, `docs/windows.md`.

## Tests

- Level 2 with several scripted devices: precedences, fallback, ambiguous name, nonexistent device, connected after start, disappeared before opening, slow listing during a session.
- `fake-microphone` of `handy-recorder` for the real adapter, where it allows it.
- Real test on PC-HOME: `devices list` only, without opening the microphone.

## Done when

Checks of `specs/README.md` green on Windows, on-demand CI green on the three systems, level 2 repeated 50 times without failures.
