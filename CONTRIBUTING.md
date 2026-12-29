# Contributing

```sh
cargo test
cargo clippy --all-targets -- -D warnings
scripts/build.sh aarch64-apple-darwin dist/doordie  # the small release build
docker build -t doordie .
```

The end-to-end tests in `tests/` run the real binary against a scripted API, so they need neither a key nor a network.

Every dependency makes the binary larger. Add one only if there is no reasonable way without it.

## Desktop app

`desktop` is a package of its own. It shows the web client that `doordie --serve` offers, with the program from this repository beside it.

```sh
cd desktop
npm ci
npm run sidecar  # after every change of the program
npm run build    # or: npm run dev
```

## Documentation

```sh
cd docs
npm ci
npm run dev
```

The animated images come from `docs/animations`. After a change, run `npm run animations` and commit the result.

## Release

1. Set the version in `Cargo.toml` and `desktop/Cargo.toml`, run `cargo check` in both folders to update each `Cargo.lock`, and commit all four.
2. Push the tag `vVERSION`.

The workflow `release.yml` builds all binaries and publishes to crates.io, npm, PyPI, GitHub Packages and GitHub Releases. If one of them fails, use "Re-run failed jobs".
