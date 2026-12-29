set windows-shell := ["powershell.exe", "-NoLogo", "-NoProfile", "-Command"]
set shell := ["bash", "-c"]

database := "docker compose -f .docker/mysql.compose.yaml"

export DATABASE_URL := env("DATABASE_URL", "mysql://root:root@127.0.0.1:13106/zestrel")

[private]
@default:
    just --list

[doc("Runs the desktop app")]
[group("develop")]
dev:
    cargo run --package zestrel

[doc("Runs the API at http://127.0.0.1:8080/api/, starting the database first")]
[group("develop")]
dev-server: db-up
    cargo run --package zestrel_server

[doc("Starts the development database on port 13106")]
[group("develop")]
db-up:
    {{database}} up --detach --wait

[doc("Stops the development database and forgets its data")]
[group("develop")]
db-down:
    {{database}} down

[doc("Empties the development database")]
[group("develop")]
db-reset: db-down db-up

[doc("Installs the libraries needed to build on Debian and Ubuntu")]
[group("develop")]
[linux]
linux-deps:
    sudo apt-get update
    sudo apt-get install --yes --no-install-recommends build-essential pkg-config libfontconfig-dev libxcb1-dev libxkbcommon-dev libxkbcommon-x11-dev libwayland-dev

[doc("Removes build output")]
[group("develop")]
clean:
    cargo clean
    cargo clean --manifest-path spikes/latency/Cargo.toml

[doc("Formats the code")]
[group("check")]
fmt:
    cargo fmt --all

[doc("Fails when code isn't formatted")]
[group("check")]
fmt-check:
    cargo fmt --all -- --check

[doc("Lints every target and fails on warnings")]
[group("check")]
lint:
    cargo clippy --workspace --all-targets -- -D warnings

[doc("Tests every crate, or only the named one: just test zestrel_server. The server's tests need db-up")]
[group("check")]
test crate="":
    cargo test {{ if crate == "" { "--workspace" } else { "--package " + crate } }}

[doc("Runs everything CI checks. Needs Docker")]
[group("check")]
ci: fmt-check lint db-up test

[doc("Measures capture-to-display latency on this PC, needs FFmpeg's development files in FFMPEG_DIR")]
[group("check")]
[windows]
latency *arguments:
    $env:PATH = "$env:FFMPEG_DIR\bin;$env:PATH"; cargo run --release --manifest-path spikes/latency/Cargo.toml -- {{arguments}}

[doc("Builds the release desktop app")]
[group("package")]
build:
    cargo build --release --package zestrel

[doc("Builds the release API")]
[group("package")]
build-server:
    cargo build --release --package zestrel_server
