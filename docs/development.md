# Development

[mise](https://mise.jdx.dev) pins the toolchain and runs every task, here and in CI:

```sh
mise install       # Rust and Bun, at the versions mise.toml pins
mise run check     # rustfmt, clippy with warnings denied, and the tests
mise run web       # the web UI: format, types, lint, tests, and the contract fixtures
mise run msrv      # builds with the minimum supported Rust (1.91)
mise run budget    # at most 131 crates and a 10 MiB binary
mise run bench     # the latency, throughput, memory, and startup slopmax adds
mise run ui        # build the web UI the binary embeds
mise run build     # optimized release binary
mise run install   # the web UI, then slopmax into ~/.cargo/bin
mise run install-script  # lint install.sh and install the latest release with it, into a scratch directory
mise run demo      # a throwaway slopmax with fake accounts, for working on the dashboard
```

`crates/slopmax-daemon/tests/proxy.rs` runs the proxy end to end against mock providers.

The invariants the code relies on without checking at run time are held to tests in each crate's `prop_invariants.rs`: property tests with adversarial input (chunk boundaries anywhere, escaped and duplicate keys, any header spelling, any instant, any offset change), and exhaustive checks where the domain is small (every format pair, every short JSON-like text, every hourly clock change). `mise run test` runs them; `PROPTEST_CASES=10000` runs more cases. The arithmetic beneath them (dates, WebSocket frames, token counts) is proved for every input within stated bounds by [Kani](https://model-checking.github.io/kani/) harnesses in `kani_proofs.rs`, built only under `cargo kani`:

```sh
cargo install --locked kani-verifier && cargo kani setup   # once
mise run kani      # every proof harness, in slopmax-common, slopmax-net and slopmax-wire
``` [ARCHITECTURE.md](../ARCHITECTURE.md) maps the code, walks through adding a provider, an agent, or an API format, and lists the current numbers.

## Website

[slopmax.sh](https://slopmax.sh) is built from [`apps/slopmax`](https://github.com/KaBankz/krabby.dev/tree/master/apps/slopmax) in the krabby.dev repository. Its `/install` serves [install.sh](../install.sh) from `master` on every request, so a change to the script reaches everyone who installs as soon as it merges. The page repeats a few facts from here: the latency, binary size, and idle memory in [ARCHITECTURE.md](../ARCHITECTURE.md#performance), the routing strategies, and the `slopmax tailscale on` and `slopmax setup --hub` commands. Update it when those change.
