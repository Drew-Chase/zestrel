# Login screen and admin prompts on Windows

A proposal. Nothing here is built yet.

## Why they don't work today

Windows shows the login screen, the lock screen and admin prompts on a desktop of their own, which only the system itself
may see and use. Zestrel runs as the signed-in user, so capturing fails there (`follow_desktop` in
`crates/media/src/windows/capture.rs`) and the picture stands still until the prompt is gone. `SendInput` doesn't reach
windows of administrators either. After a restart nobody is signed in, so Zestrel doesn't run at all.

Something has to run as SYSTEM in the session in front of the computer. The question is what it takes orders from.

## Two ways

**A. A system helper for the app.** The app keeps the connection and passes input on to a small helper.
Less work, but any program of the user could take the app's place, or change the app while it runs, and tell the helper to
press "Yes" on an admin prompt. Zestrel would then be a way around admin prompts for every bad program on that computer.
It also doesn't help after a restart.

**B. A host of its own, run by the service.** The connection ends in the system's process, so only a computer that proved
its key can send input. Programs on the computer have nothing to talk to. It works after a restart too.
More work, and network data is read by a process with every right. That part is Rust, and only computers the server
announced get past the handshake.

B is recommended.

## How B works

- `zestrel_service` starts `zestrel_host.exe` as SYSTEM in the session in front of the computer, and again in the new one
  when that changes. It uses `ThisComputer` and `Host` from `crates/session` as they are, and follows the desktop for
  capture and for input.
- It has its own key and sign-in, in a folder under `ProgramData` that only the system and admins can read. The API ties
  them to the computer's entry, so the list still shows one computer, and removing it signs out both.
- **Off at first.** A switch in the settings turns it on, with one admin prompt. Without that, someone with an ordinary
  Windows account could link a shared PC to their own Zestrel account, and watch the others.
- The app stops hosting while the system's host does it. It still connects to other computers.
- The host tells the app who is connected, for the indicator. The app can ask it to end the session, and nothing else.
  Where no app runs, such as at the login screen, the host shows the indicator itself, and ends the session if it can't.
- **Friends never see these screens.** Their picture pauses and their input is dropped until the prompt or login is over.
- Ctrl+Alt+Del gets a button for the viewer. Windows only allows it if the policy `SoftwareSASGeneration` permits
  services, so the switch turns that on too, and off again if it was off before.
- Copying files stays in the app, as the signed-in user, and is impossible at the login screen.

## What else changes

| Part | Change |
|---|---|
| `crates/protocol`, `apps/server` | A second key and token for a computer, and which of the two hosts. Older apps go on as before |
| `crates/session` | Input follows the desktop, a pause for friends, and a new message for Ctrl+Alt+Del |
| `apps/desktop` | The switch, the indicator for guests of the host, the button for Ctrl+Alt+Del |
| Installers, `crates/update` | One more program, which is ended for updates only when nobody is connected |

## Testing

GitHub's computers have no graphics card that can encode, so this needs a real PC and an admin who approves the test
builds. To try: lock and unlock, approve and refuse a prompt, sign in after a restart, switch users, a friend's session
during a prompt, and an ordinary program that tries to give the host orders.
