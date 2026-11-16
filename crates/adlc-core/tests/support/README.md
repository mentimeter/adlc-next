# Linux test disk use

Each top-level file in `tests/` links a separate integration test binary. Shared helpers do not make it one binary.
Linux normally copies debug info into each executable. The restored Serve test exposed that build cost,
not a Serve process or scratch-folder leak.

[Issue #198's diagnostic run](https://github.com/mentimeter/adlc-next/actions/runs/43712111288) measured cold builds
on `ubuntu-latest`, after the normal Rust setup, clippy, nextest `--no-run`, and nextest. All values below are MiB,
rounded to the nearest MiB. Binary totals count only this crate's integration tests, using Cargo fingerprints.

| Variant | `target` after `--no-run` | Free disk | Core test binaries | Binary total |
|---|---:|---:|---:|---:|
| A: Serve vector loop | 8,318 | 5,572 | 34 | 2,997 |
| B: same binary, no-op test | 8,272 | 5,613 | 34 | 2,951 |
| C: full third-party debug info | 13,757 | 128 | 31 (incomplete) | 5,059 |
| D: unpacked debug info | 4,941 | 8,949 | 34 | 1,430 |
| E: workspace line tables only | 5,973 | 7,917 | 34 | 1,936 |

C failed with `No space left on device` before running any tests. `target/tmp` was 4 KiB in every variant before
execution. After the whole suite it was about 637 MiB for A and 636 MiB for B. The loop added about 46 MiB to linked
artifacts, but only about 1.4 MiB to suite scratch data. The current dependency line-table setting already prevents
the original failure; unpacked debug info adds 3,377 MiB of build headroom without dropping workspace debug info.

[The Linux-only Cargo flag](../../../../.cargo/config.toml) keeps debug info in `.dwo` files next to compilation
objects. Keep those files when debugging: copying only an executable loses its full debug information. macOS and
Windows keep their defaults. Stable Cargo profiles cannot scope `split-debuginfo` by OS, so this uses a target flag
instead of a global dev-profile setting. It applies to Linux builds with debug info, including custom profiles;
the normal release profile still generates no debug info. Existing third-party line-table limits remain unchanged.
Setting `RUSTFLAGS` or `CARGO_ENCODED_RUSTFLAGS` replaces this flag rather than merging it, so the disk saving is lost.

Prefer adding cases to an existing test binary when practical. Do not remove Serve coverage to save disk. `Serve`
kills and waits for its child when dropped; scratch repositories remain under `target/tmp` for inspection.
