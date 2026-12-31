check:
    bun run .github/check.ts

test:
    cargo fmt --check
    cargo clippy --all-targets -- -D warnings
    cargo test
