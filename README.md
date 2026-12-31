# Zestrel

Low-latency remote desktop for Windows, macOS and Linux, made for gaming and remote work.

Every computer runs the same app, which can both host and connect. Sign in, and every computer on your account is there.
Connections go straight from one computer to the other and are encrypted end to end, with no ports to open.

> **Zestrel is in early development.** Accounts, friends, and connecting to a Windows computer work.
> Linux computers running Hyprland or KDE Plasma can be connected to, but that is new and little used.
> Copying files and controllers don't work yet.

## Installing

Get it at [zestrel.app/download](https://zestrel.app/download/). What changed is in the [changelog](https://zestrel.app/changelog/).

**Windows:** run the file ending in `setup.exe`. Windows warns about an unknown publisher, because Zestrel isn't signed yet.

**Linux:**

```sh
curl -fsSL https://zestrel.app/install.sh | sh
```

Both start Zestrel in the background when you sign in and keep it up to date. The portable versions need no installation
and only start by themselves if you turn that on.

To remove everything on Linux, with settings and sign-in:

```sh
curl -fsSL https://zestrel.app/install.sh | sh -s -- --uninstall --purge
```

[docs/releasing.md](docs/releasing.md) says what goes where, and how releases are made.

## Planned

| Feature | Status |
|---|---|
| Workspace, API skeleton, latency test | Done |
| Accounts, a live list of your computers, and the interface design | Done |
| Friends: choose which of your computers each may use | Done |
| Sign-in codes by email or authenticator app, for places you haven't used in 90 days | Done |
| Connecting to Windows computers: live screen, mouse, keyboard, several monitors | Done |
| Connecting to Linux computers with Hyprland | Built, being tested |
| Connecting to Linux computers with KDE Plasma | Built, being tested |
| Connecting to other Linux desktops, and X11 | Planned |
| The login screen and admin prompts of Windows | Planned |
| Gaming: sound and raw mouse input | Built, being tested |
| Gaming: controllers, high refresh rates | Planned |
| Copying files in both directions | Planned |
| Installers, portable versions and automatic updates | Built, being tested |
| macOS hosting | Planned |

Connecting *from* Linux works on Hyprland and KDE Plasma. The other computer gets every key, also shortcuts such as Super+2. Press
Ctrl+Alt+Shift+K, or the keys you chose in the settings, to use the keyboard on your own desktop again, and click the picture to give it back. Connecting *from*
macOS is on hold. Its code is there, but it is neither checked automatically nor tried on a real computer yet.

## Linux

A Linux computer can be connected to when it runs KDE Plasma 6 on Wayland, or a Wayland desktop that offers
`ext-image-copy-capture`, `wlr-virtual-pointer` and `virtual-keyboard`, as Hyprland does. On other desktops, the app only
connects to others, and the settings say so.

KDE wants to be asked. Press "Allow in KDE" in Zestrel once, then Approve in KDE's window, and leave its box ticked. All
monitors are shared. A portable copy may have to ask again when it's started in another way, because KDE only recognizes
installed programs. Signing out takes the permission back, and so does `--uninstall --purge`.

- The graphics card has to encode H.264 through Vulkan.
- If a firewall blocks incoming connections, Zestrel uses the relay. Nothing has to be opened.
- The icon beside the clock needs a panel that shows such icons. Without one, start Zestrel again to open its window.

## Letting others in

A computer that's signed in can be reached by the other computers of the account, and by friends it's shared with.
Zestrel then starts when you sign in to the computer, and stays beside the clock when its window closes. While someone is
connected, a small window says who, and ends it with one click. Both can be turned off in the settings.

## Latency

In the first test, a 1080p frame took **4.2 ms** at the median from the screen changing to being ready on the viewer's GPU.
That is one PC talking to itself with an NVIDIA GPU, so a real network and the monitor add to it.
[docs/latency.md](docs/latency.md) has the details, including what went wrong.

## How it fits together

| Part | Folder | What it does |
|---|---|---|
| Desktop app | `apps/desktop` | The app on every computer, drawn with [GPUI](https://www.gpui.rs) |
| Service | `apps/service` | Starts the app and the system host on Windows, and installs updates |
| System host | `apps/host` | Shows the login screen and admin prompts of Windows to your own computers |
| Server | `apps/server` | A JSON API for accounts, computers and friends, with [Actix](https://actix.rs) and MySQL |
| Relay | `apps/relay` | Passes encrypted traffic along when two computers can't connect directly |
| Website | `website` | [zestrel.app](https://zestrel.app) |
| Session | `crates/session` | Watching and controlling a computer, from both sides |
| Network | `crates/net` | Connections between computers, and video that adapts to them |
| Media | `crates/media` | Captures, encodes, decodes and shows the screen |
| Client | `crates/client` | How the app talks to the server |
| Protocol | `crates/protocol` | Messages the two share |
| Brand | `crates/brand` | Product name and app ID |
| Hosting | `crates/hosting` | Restarts the server and the relay after an upload |
| Update | `crates/update` | Finds, checks and installs new versions |
| System | `crates/system` | What the app, the service and the system host agree on, on Windows |
| Packager | `tools/packager` | Builds the installers and signs releases |

The server only introduces computers to each other. [iroh](https://www.iroh.computer) connects them directly, falling
back to a self-hosted relay when a network blocks that.

## Building

You need Rust (the toolchain is pinned in `rust-toolchain.toml`), [just](https://just.systems), and Docker for the
development database. Windows also needs the MSVC C++ build tools. On Debian and Ubuntu, `just linux-deps` installs the
system libraries.

```sh
just dev-server   # the API at http://127.0.0.1:8090/, with its database
just dev-relay    # the relay at http://127.0.0.1:8091/
just dev-website  # the website at http://localhost:3000/, needs Node.js and pnpm
just dev          # the desktop app
just ci           # every check
just latency      # the latency test: Windows, an NVIDIA GPU, and FFmpeg's development files in FFMPEG_DIR
just package      # the installers and the portable version for this system
```

`just` lists every command. The development database lives in memory, so `just db-down` empties it.

[.env.example](.env.example) describes the settings of the API and the relay, and
[docs/deployment.md](docs/deployment.md) how they and the website are published.
