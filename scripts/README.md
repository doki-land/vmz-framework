# scripts/

Root automation for **build**, **CI publish**, and **dev sync** only.

**Not** for conformance / product test logic. Those live next to the code:

| Kind                       | Where                                                   | How to run                              |
|----------------------------|---------------------------------------------------------|-----------------------------------------|
| Node / CLI / N-API drivers | `packages/runtimes/vmz/tests/` (+ `tests/conformance/`) | `pnpm --filter vmz test`, `pnpm verify` |
| Example / graph tests      | `packages/examples/*/tests`, `*.vmz.test.json`          | `vmz test`, `pnpm test:examples`        |
| Rust crate tests           | `packages/compilers/*/tests` or `#[cfg(test)]`          | `cargo test -p <crate>`                 |

## Layout

```text
scripts/
  build/   napi + post-tsc asset copy
  ci/      npm publish (publish-npm.yml) / Actions status
  dev/     editor TextMate sync + tidy (deps/git/tags) + local path overlay check
  test/    tiny shared helpers only (expect, TS-from-JS resolve hook)
```

`pnpm tidy` → `dev/tidy.mjs` (deps / git gc / tag sync). Not the same as bare `pnpm prune`.
`pnpm check:overlay` → `dev/check-local-overlay.mjs` (proves the git-ignored `[patch]` paths resolve locally).
`pnpm ci:status` → `ci/status.mjs` (GitHub Actions runs/jobs for current or `--branch` / `--sha` / `--run`).

## npm placeholder (0.0.0)

Name claim before Trusted Publisher releases — delegated to `@doki-land/nifty` (non-`private` workspace packages):

```bash
pnpm placeholder          # nifty publish --placeholder --dry-run
pnpm placeholder:publish  # publish missing workspace packages @0.0.0
pnpm placeholder:trust    # configure Trusted Publisher (npmTotpSecret in .secrets/nifty.json)
```

Local secrets (gitignored): `.secrets/nifty.json` with `npmToken`, `npmTotpSecret` and optional `npmOtp`.
nifty does not read npm secrets from process env.

Conformance and product-test suites live next to the code (see the table above); `scripts/` stays build / CI / dev
automation.
