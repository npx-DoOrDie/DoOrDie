# Contributing

```sh
cargo test
cargo clippy --all-targets -- -D warnings
scripts/build.sh aarch64-apple-darwin dist/doordie  # the small release build
docker build -t doordie .
```

The end-to-end tests in `tests/` run the real binary against a scripted API, so they need neither a key nor a network.

Every dependency makes the binary larger. Add one only if there is no reasonable way without it.

## Documentation

```sh
cd docs
npm ci
npm run dev
```

The animated images come from `docs/animations`. After a change, run `npm run animations` and commit the result.

## Release

1. Set the version in `Cargo.toml`, run `cargo check` to update `Cargo.lock`, and commit both.
2. Push the tag `vVERSION`.

The workflow `release.yml` builds all binaries and publishes to crates.io, npm, PyPI, GitHub Packages and GitHub Releases. If one of them fails, use "Re-run failed jobs".
