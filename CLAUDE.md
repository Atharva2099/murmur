# Murmur repo

## Keep builds small and clean

The Mac this is built on is short of disk. These rules apply to every session and every agent; put them in the brief of any agent that builds.

- **Release only.** Build and test with `--release`. No debug builds: they add over 1 GB and are not needed.
- **One build folder per app:** `reader/target` and `murmur/target`. Do not make a new `CARGO_TARGET_DIR` for each agent or task. `cargo build` does not touch the packaged `Murmur Reader.app`; only `install.sh` replaces it, so check that the app is not open before running that.
- **If a changed copy of the code must be built** (a reviewer's experiment), all such copies share one folder, `<scratchpad>/target`, and it is cleared when that task ends.
- **One build at a time.** Never run two compiles together. `reader/.cargo/config.toml` limits a build to 4 of the 8 cores; do not raise it.
- **Clean up before handing over**, and whenever `target` passes 1.2 GB (`install.sh` also does this by itself):
  - `cargo clean --release` in the app's folder, then build once. A fresh reader build is about 450 MB and takes about 2 minutes; running the tests brings it to about 800 MB, because they need their own copy of every library.
  - `cargo clean --target-dir <scratchpad>/target` for the shared experiment folder.
  - Delete your own large test files: copied PDFs, test libraries, audio.
- **Never run a plain `cargo clean` in `reader/`:** it also deletes the packaged app the user may be using.
- **Only clear build output and files you made.** Never the library in `~/Library/Application Support`, `reader/samples`, or anything outside this repo and the scratchpad. If a delete is blocked, give the user the command instead of working around it.
- **Report the size** of `target` and the free disk space when a milestone is handed over, and say so before starting anything that needs more than 1 GB.
