
list:
  @just --list

flash:
  cd firmware && cargo run --release

# Everything CI checks (see .github/workflows/ci.yml).
check: fmt-check lint test firmware deny

# Format all code.
fmt:
  cargo fmt --all
  cd firmware && cargo fmt

fmt-check:
  cargo fmt --all --check
  cd firmware && cargo fmt --check

lint:
  cargo clippy --workspace --all-targets --all-features --locked -- -D warnings
  cd firmware && cargo clippy --release --locked -- -D warnings
  RUSTDOCFLAGS="-D warnings" cargo doc --workspace --no-deps --all-features --locked

test:
  cargo test --workspace --all-features --locked

firmware:
  cd firmware && cargo build --release --locked

# Flash and RAM used by the firmware (after `just firmware`).
size:
  scripts/firmware-size.sh

deny:
  cargo deny check
  cargo deny --manifest-path firmware/Cargo.toml check

# Install the CLI with the firmware built in (`magicbar usb flash`).
cli:
  cargo install --path cli --features flash --locked

# The web app: serve it locally (Chrome or Edge, for WebUSB) and open it.
web:
  cd web && trunk serve --open
