# Latency test, December 2026

`just latency` runs a frame through the whole path on one PC: screen capture, NVENC, iroh, a simulated network, GPU
decoding, and a native window inside a GPUI window. It exists to settle design questions before the real thing is
built. The code in `spikes/latency` is throwaway.

Measured on Windows 11 with an RTX 5060 Laptop GPU, H.264, 1920x1080. Times run from the screen changing to the viewer's
GPU finishing the frame. The monitor's own delay and the time until its next refresh come on top.

## Results

Without a simulated delay, 60 fps at 30 Mbit/s, capturing the real screen:

| Stage | p50 | p95 |
|---|---|---|
| Screen change to captured | 0.1 ms | 0.2 ms |
| Captured to encoded | 1.7 ms | 1.9 ms |
| Encoded to received | 1.0 ms | 1.4 ms |
| Received to decode submitted | 0.3 ms | 0.5 ms |
| Decode submitted to GPU done | 1.0 ms | 1.8 ms |
| **Total** | **4.2 ms** | **5.3 ms** |

The target was 25 ms or less at p50, without the network.

With a test pattern, 20 ms round trip and 20% error correction. Totals include 10 ms of simulated travel. Runs lasted 4
to 5 seconds, so rare events are missing:

| Congestion control | Loss | Runs | Outcome |
|---|---|---|---|
| CUBIC, iroh's default | 0% | 1 | Every frame, 15 ms p50, 19 ms p95 |
| CUBIC | 1% and 5% | 3 | No frames after the first second |
| BBR | 0% to 5% | 7 | 4 runs clean at about 15 ms. 2 lost a quarter to a half of the frames, 1 spiked to 80 ms at p99 |
| Fixed window | 5% | 3 | Every frame, about 15 ms p50, 16 ms p95 |

## Decisions

- **Video goes in a native child window** placed on the GPUI window. It shows above GPUI's content with correct colors, so
  GPUI needs no patch.
- **Neither of iroh's controllers is good enough.** Zestrel needs its own, driven by the encoder's bitrate. The fixed
  window only proves that the rest works: on a real network it would crowd out everything else.
- **Error correction works.** At 5% loss it repaired hundreds of frames and no keyframe had to be sent again.

## Worth remembering

- iroh finds direct paths by itself and went around the simulated network at first. The test puts the host on IPv6 and the
  viewer on IPv4 to prevent that, and fails if it happens anyway.
- NVENC converts BGRA to limited-range BT.601. Tell the video processor, or colors shift.

## Not tested

- A connection with too little bandwidth, which is what the controller mostly has to handle
- Two real computers, Wi-Fi, or a relay
- AMD and Intel GPUs, Linux, HEVC, AV1, HDR
- A file copy during a session

# The real encoder, December 2026

`just speed` measures `crates/media`, which talks to the graphics card through Vulkan. Same PC, 1920x1080, H.264. The
window it opens and the encoder share one card, which two computers wouldn't:

| Stage | p50 | p95 |
|---|---|---|
| Encode, including conversion | 2.2 to 2.4 ms | 3.2 to 3.3 ms |
| Decode, until the card is done | 1.3 to 1.5 ms | 1.7 to 1.8 ms |
| Draw and hand to the window | 0.3 ms | 0.5 ms |
| **Together** | **4.0 to 4.1 ms** | **5.5 to 6.1 ms** |

- **The card's clock decides the encoder's speed.** The same program took 1.1 ms and 2.4 ms within a minute. With little
  to do, this laptop's card stays near 500 MHz and needs 2.4 ms. Encoding noise raises the clock, and takes 1.6 ms.
  Compare versions side by side, never with older numbers.
- Converting only changed areas gives exactly the same video as converting everything. It saved up to 0.4 ms, and nothing
  measurable at times.
- "Ultra low latency" is 1.4 ms slower than "low latency" on this card.
- AMD and Intel are untested. So are cards that decode into separate pictures.

## Linux

`just speed --host` on a desktop with an RTX 5080 and Hyprland, timing only the encoder. Finding out what changed happens
before that. It isn't in these numbers, and hasn't been measured:

| Screen | p50 | p95 |
|---|---|---|
| 1920x1080 | 0.95 ms | 1.00 ms |
| 5120x1440, sent as 4096x1152 | 2.39 ms | 2.54 ms |

Nothing is encoded while the screen stands still.

A whole session with host and viewer on that desktop, a development build without a session window: a terminal on a
1920x1080 monitor at 60 Hz changed its color, and the time ran until the decoded video had it. 60 of 60 changes arrived
with the right color, after 12 ms at p50 and 20 ms at p95. Showing the video would come on top.

# A whole session, December 2026

Two copies of the app on the same PC, a development build, sharing a 2560x1600 HDR screen at 60 fps. A window changes its
color, and the time runs until that color can be read from the video on the screen. That includes Windows' own delay for
showing both windows, which the numbers above don't:

| Way to the screen | p50 | p95 |
|---|---|---|
| Child window, used on Windows | 19 to 30 ms | 27 to 37 ms |
| Through memory, used on Linux | 40 to 57 ms | 53 to 69 ms |

A key pressed in the session window arrived on the other side after about 1 ms.

Not measured: a session between two real computers, the relay, a release build.
