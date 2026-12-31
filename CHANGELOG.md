# Changelog

All notable changes to Zestrel are written down here.

The format is based on [Keep a Changelog](https://keepachangelog.com/en/1.1.0/), and this project adheres to
[Semantic Versioning](https://semver.org/spec/v2.0.0.html).

## [Unreleased]

Games, and more say in who controls what.

### Added

- Games get the movement of your mouse. When one holds on to the pointer, yours is locked in the picture by itself.
  Ctrl+Alt+Shift+M does it by hand.
- Choose what to use of a computer: mouse and keyboard, only one of them, or neither. Zestrel remembers it for each
  computer, and you can change it during a session.
- Limit what a friend may use, for each of your computers. It applies at once, even during a session.
- Your own mouse goes first: while you move it, the one of your visitor waits. It can also pause their keyboard, or be
  turned off in the settings.
- The Info button, or Ctrl+Alt+Shift+I, shows how a session is going: a graph of the latency, the data going each way,
  resolutions, pictures per second, losses and graphics cards.
- Connect to Linux computers with KDE Plasma 6. Press "Allow in KDE" there once, then Approve, and KDE remembers it.
- Sound: you hear the other computer, with volume and mute in the bar of the session. Its owner can turn that off.
- The settings let you choose other keys for the shortcuts during a session.
- "Disconnect" in the menu of the icon beside the clock.
- A message tells you when somebody has disconnected from your computer.

### Changed

- The arrow on the sign that shows who is connected pushes it to the edge of the screen. It can also be hidden until the
  next connection.
- Closing the window keeps Zestrel running beside the clock on every computer. The settings can turn that off.
- Ctrl+Alt+Shift+K gives mouse and keyboard back on Windows too, also while a game holds on to the pointer.
- Friends with a limit can only connect to computers that have this version or a newer one.

### Fixed

- On KDE Plasma, closing the window no longer quits Zestrel.
- The latency is measured all the time, not only while you move the mouse.
- Keys held together, like F3 and F4 in Minecraft, stay together on Linux computers when the network pauses.
- On KDE Plasma, the window no longer has a thick border.

### Security

- Signing out, and `--uninstall --purge` on Linux, also take back what you allowed in KDE.

## [0.2.0-beta.4] - 2026-12-30

Portable versions leave nothing behind, and the Linux installer can remove everything.

### Added

- `--uninstall --purge` for the Linux installer, which also removes the settings and the sign-in.

### Changed

- Portable versions keep the settings and the sign-in in their own folder. Sign in once more after updating one. Don't
  give the folder to others: whoever has it is signed in as you.
- Uninstalling on Linux closes Zestrel first when it is still open.

## [0.2.0-beta.3] - 2026-12-30

A tidier look.

### Changed

- Everything is more compact, and what is selected is easier to read.
- The Linux installer downloads from zestrel.app.
- Portable versions no longer start when you sign in to the computer, unless you turn that on in the settings.

### Fixed

- A portable version no longer changes whether an installed one starts by itself.
- Pictures have smooth edges.

## [0.2.0-beta.2] - 2026-12-30

Better sessions over networks that hiccup.

### Fixed

- The picture no longer stays fuzzy after short hiccups of the network.
- A still picture becomes sharp on slow connections and large monitors too, and full pictures survive more lost packets.
- Keys are no longer repeated on Linux computers when the network stands still while they are pressed.
- On Hyprland, full screen no longer switches HDR off and on, which made monitors go dark for seconds.

## [0.2.0-beta.1] - 2026-12-30

Your own Windows computers can now be controlled at their login screen too. This part is new and little tested.

### Added

- The login screen, the lock screen and admin prompts of Windows, for your own computers. An admin turns this on once in the
  settings. Friends never see these screens.
- A Ctrl+Alt+Del button while you control a computer that allows it.

## [0.1.0] - 2026-12-30

The first release. It is an early version: sound, controllers, copying files, and the login screen and admin prompts of
Windows don't work yet. There is no download for macOS.

### Added

- See and control another computer, with its live screen, mouse, keyboard and a choice of monitors.
- Connect to computers with Windows, and to Linux computers whose desktop is Hyprland.
- Connect from Windows and from Linux. On Linux, the other computer also gets shortcuts such as Super+2, until
  Ctrl+Alt+Shift+K frees the keyboard.
- Low-latency H.264 video, encoded and decoded on the graphics card through Vulkan. Only the parts of the screen that
  changed are converted, and the quality adapts to the network. Only NVIDIA cards are tested so far.
- Encrypted connections straight from one computer to the other, with no ports to open, and a relay for networks that
  don't allow that.
- Accounts with a live list of your computers.
- Sign-in codes by email or from an authenticator app, for places you haven't signed in from in the last 90 days, and a
  way to reset a forgotten password.
- Friends, and a choice of which of your computers each of them may use.
- A small window that always shows who is connected, and ends the session with one click.
- Being reachable in the background: Zestrel starts when you sign in to the computer, and stays beside the clock when its
  window closes. Both this and letting others connect can be turned off.
- Installers for Windows as `setup.exe` and `.msi`, with a start menu shortcut and a service.
- `installer.sh` for Linux, with a `.desktop` file and a systemd user service. It needs no admin rights.
- Portable versions for Windows and Linux.
- Automatic updates, which are only installed when their signature is right.

[Unreleased]: https://github.com/Drew-Chase/zestrel/compare/v0.2.0-beta.4...HEAD
[0.2.0-beta.4]: https://github.com/Drew-Chase/zestrel/compare/v0.2.0-beta.3...v0.2.0-beta.4
[0.2.0-beta.3]: https://github.com/Drew-Chase/zestrel/compare/v0.2.0-beta.2...v0.2.0-beta.3
[0.2.0-beta.2]: https://github.com/Drew-Chase/zestrel/compare/v0.2.0-beta.1...v0.2.0-beta.2
[0.2.0-beta.1]: https://github.com/Drew-Chase/zestrel/compare/v0.1.0...v0.2.0-beta.1
[0.1.0]: https://github.com/Drew-Chase/zestrel/releases/tag/v0.1.0
