# RUMBLE: start here

The rules for this project are in `AGENTS.md`, next to this file. If they don't appear below,
open `AGENTS.md` and read all of it before you do anything else.

The five that matter most:

1. RUMBLE is the host. Everything it does today keeps working.
2. Never change, move, overwrite or delete the user's original audio files, and never test on
   real projects or samples.
3. Work on a git branch, one feature per commit. No git repository? Ask before you start.
4. After every step run `cargo fmt --check`, `cargo clippy --locked --all-targets -- -D warnings`
   and `cargo test --locked`. Never weaken a test to make it pass.
5. Before you copy code from another app, tell the owner its license and show a plan.

Merging EssentialKit? Section 8 of `AGENTS.md` is about it. Its `kit_builder.rs` can delete the
user's sample folders, so none of that file may come into RUMBLE.

@./AGENTS.md
