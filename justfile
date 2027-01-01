check:
    bun run .github/check.ts

test:
    cargo fmt --check
    cargo clippy --all-targets -- -D warnings
    cargo test

look:
    COOK_LOOK=1 cargo test --lib looks_as
