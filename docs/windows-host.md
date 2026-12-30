# Login screen and admin prompts on Windows

Windows shows the login screen, the lock screen and admin prompts on a desktop of their own, which only the system itself
may see and use. After a restart nobody is signed in, so the app doesn't run at all. The app alone can't help there: its
picture stands still until the prompt is gone.

So a Windows computer can have a second host, `zestrel_host.exe`. It runs as SYSTEM in the session in front of the
computer, and sees what the monitor shows. It's off until an admin allows it.

## Why a host, and not a helper for the app

Any program of the user could take the app's place, or change the app while it runs, and tell a helper to press "Yes" on an
admin prompt. Zestrel would then be a way around admin prompts for every bad program on that computer.

With a host of its own, the connection ends in the system's process. Only a computer that the server announced and that
proved its key can send input. Programs on the computer can't tell it to do anything but end a session.

## Who gets which host

- **The account's own computers** get the system host, if it runs. If not, the app hosts them as before.
- **Friends always get the app.** Nothing they send ever reaches the process with every right, and they never see a login
  screen or an admin prompt.
- One visitor at a time still holds: with somebody else in the other host, the server says that the computer is taken.

The server decides this in `apps/server/src/util/presence.rs`, and the system host refuses other accounts once more.

## Turning it on and off

1. The app gets a ticket with `POST /host/ticket`. It works once, for five minutes.
2. It starts `zestrel_host.exe --allow <ticket>` as an admin, so Windows asks.
3. The host makes a key and signs the ticket with it. `POST /host` answers with a sign-in of its own, tied to this
   computer's entry in the list.
4. Key and sign-in go to `HKLM\Software\Zestrel\Host`, which only the system and admins can read. The value `SystemHost`
   beside it names the computer, for the service and the app.

It has to be an admin. Otherwise someone with an ordinary Windows account could link a shared PC to their own Zestrel
account, and watch the others.

Turning it off needs no admin: the app sends `DELETE /host`, the server signs the host out, and the host forgets its key.
"Let others connect" turns it off too. So do signing out and removing the computer from the list. Uninstalling runs
`zestrel_host.exe --forget`.

## Running it

`apps/service/src/host.rs` looks every few seconds, and when another user comes to the front. It starts the host with the
service's own rights in that session, again after 20 seconds if it ended, and ends it before updates. A job object makes
sure that it never outlives the service. Its log is `Program Files\Zestrel\update\host.log`.

## Showing who is connected

The host tells the app over the pipe `\\.\pipe\zestrel-host-<session>`, and the app shows its usual window. The app can
answer only two things: whether it shows that window, and that the session should end. The host checks that the program at
the other end is `zestrel.exe` from its own folder.

At the login screen, during prompts, and when no app shows it for three seconds, the host shows a sign of its own
(`apps/host/src/sign.rs`). If that doesn't work, the session ends.

## Ctrl+Alt+Del

The viewer has a button for it, because Windows keeps these keys for itself. Windows only listens to services here, so the
host asks the service through an event that only the system can use. The policy `SoftwareSASGeneration` has to permit
services. Turning the host on does that, and forgetting it brings back what was there before.

## Copying files

Will stay in the app, as the signed-in user, and be impossible at the login screen.

## Trying it

`cargo run -p zestrel_host` runs a development build as yourself, without admin prompts and beside an installed copy. Its
entries are in `HKCU\Software\Zestrel Dev`. The switch is in the settings of a development build of the app. This covers
everything but the login screen and prompts.

GitHub's computers have no graphics card that can encode, so the rest needs a real PC. To try: lock and unlock, approve
and refuse a prompt, sign in after a restart, switch users, a friend's session during a prompt, and an ordinary program
that tries to give the host orders.
