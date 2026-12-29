set windows-shell := ["powershell.exe", "-NoLogo", "-NoProfile", "-Command"]
set shell := ["bash", "-c"]

database := "docker compose -f .docker/mysql.compose.yaml"

hosted_target := "x86_64-unknown-linux-musl"

# The database tests share 20 connections and use up to 5 each.
export RUST_TEST_THREADS := "4"
export DATABASE_URL := env("DATABASE_URL", "mysql://root:root@127.0.0.1:13106/zestrel")

[private]
@default:
    just --list

[doc("Runs the desktop app")]
[group("develop")]
dev:
    cargo run --package zestrel

[doc("Runs the API at http://127.0.0.1:8090/, starting the database first")]
[group("develop")]
dev-server: db-up
    cargo run --package zestrel_server

[doc("Runs the relay at http://127.0.0.1:8091/")]
[group("develop")]
dev-relay:
    cargo run --package zestrel_relay

[doc("Runs the website at http://localhost:3000/ and reloads it on changes")]
[group("develop")]
[working-directory("website")]
dev-website: website-deps
    pnpm run dev

[private]
[working-directory("website")]
website-deps:
    pnpm install --frozen-lockfile

[doc("Redraws the pictures the app and the website share, and the banner in emails")]
[group("develop")]
[working-directory("website")]
artwork: website-deps
    node scripts/artwork.js

[doc("Writes every email to target/mail, to look at them in a browser")]
[group("develop")]
mail-preview:
    cargo test --package zestrel_server --lib -- --ignored --exact util::mail::tests::preview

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

[doc("Measures encoding, decoding and showing this screen, in ten seconds. --host only encodes")]
[group("check")]
speed *arguments:
    cargo run --release -p zestrel_media --example speed -- {{arguments}}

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

[doc("Builds the API and the relay as static programs that run on any x86-64 Linux server")]
[group("package")]
[linux]
build-hosted:
    rustup target add {{hosted_target}}
    cargo build --release --locked --target {{hosted_target}} --package zestrel_server --package zestrel_relay

[doc("Builds the website into website/dist")]
[group("package")]
[working-directory("website")]
build-website: website-deps
    pnpm run build

[doc("Installs what build-hosted and the deploy recipes need on Debian and Ubuntu")]
[group("release")]
[linux]
deploy-deps:
    sudo apt-get update
    sudo apt-get install --yes --no-install-recommends musl-tools lftp

[doc("Publishes the website. Needs FTP_HOST, FTP_USERNAME and LFTP_PASSWORD")]
[group("release")]
[linux]
deploy-website: build-website
    bash tools/deploy.sh website website/dist

[doc("Publishes the API and the relay, which restart themselves. Needs FTP_HOST, FTP_USERNAME and LFTP_PASSWORD")]
[group("release")]
[linux]
deploy-hosted: build-hosted
    bash tools/deploy.sh programs target/{{hosted_target}}/release/zestrel_server target/{{hosted_target}}/release/zestrel_relay
