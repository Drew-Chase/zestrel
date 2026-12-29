# Zestrel

Low-latency remote desktop for Windows, macOS and Linux, made for gaming and remote work.

Every computer runs the same app, which can both host and connect. Sign in, and every computer on your account is there.
Connections go straight from one computer to the other and are encrypted end to end, with no ports to open.

> **Zestrel is in early development and has no installer yet.** Accounts, friends, and connecting to a Windows computer
> work when you build it yourself. Copying files, sound and controllers don't yet.

## Planned

| Feature | Status |
|---|---|
| Workspace, API skeleton, latency test | Done |
| Accounts, a live list of your computers, and the interface design | Done |
| Friends: choose which of your computers each may use | Done |
| Sign-in codes by email or authenticator app, for places you haven't used in 90 days | Done |
| Connecting to Windows computers: live screen, mouse, keyboard, several monitors | Done |
| The login screen and admin prompts of Windows | Next |
| Gaming: sound, controllers, raw mouse input, high refresh rates | Planned |
| Copying files in both directions | Planned |
| Linux hosting | Planned |
| Installers and automatic updates | Planned |
| macOS hosting | Planned |

Connecting *from* macOS and Linux is built in, but not tried on real computers yet.

## Letting others in

A Windows computer that's signed in can be reached by the other computers of the account, and by friends it's shared
with. Zestrel then starts with Windows and stays beside the clock when its window closes. While someone is connected, a
small window says who, and ends it with one click. Both can be turned off in the settings.

## Latency

In the first test, a 1080p frame took **4.2 ms** at the median from the screen changing to being ready on the viewer's GPU.
That is one PC talking to itself with an NVIDIA GPU, so a real network and the monitor add to it.
[docs/latency.md](docs/latency.md) has the details, including what went wrong.

## How it fits together

| Part | Folder | What it does |
|---|---|---|
| Desktop app | `apps/desktop` | The app on every computer, drawn with [GPUI](https://www.gpui.rs) |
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
```

`just` lists every command. The development database lives in memory, so `just db-down` empties it.

[.env.example](.env.example) describes the settings of the API and the relay, and
[docs/deployment.md](docs/deployment.md) how they and the website are published.
