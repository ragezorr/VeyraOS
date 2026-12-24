# Atomic folder copy experiment (Linux, not integrated)

Veyra's existing single-file path publishes an unnamed, complete file. Linux does not provide unnamed directories. This separate crate copies into a private staging tree and publishes it with a single no-clobber `renameat2(RENAME_NOREPLACE)`. The final name does not appear until publication. An unsupported no-clobber rename is an error, not an excuse to overwrite. Traversal rejects symlinks, special files, cross-device subtrees and repeated directory identities. The copy has normalized private permissions; metadata, hard-link relationships, ACLs and sparse layout are not preserved.

## Targeted crash recovery

- Copy and recovery open the same mode-0700, same-device namespace under an owned destination parent not writable by group/other. Exclusive advisory `flock` on its directory inode serializes copies and prevents recovery touching live transactions. A busy recovery returns without scanning.
- Random 128-bit transaction names come from the Linux random device. A regular single-link private marker records the schema version, staging state, UID, name, and device/inode pairs of the namespace, transaction directory and tree. The marker and parent directory chain are synchronized before populating the tree.
- Recovery opens entries from the pinned namespace without following symlinks, validates exact marker contents and shape of the transaction, then checks that the tree entries have expected ownership, permissions and type. It ignores invalid, unknown and symlink entries. It removes only verified unpublished transactions, and does not read a final path from the marker.
- Crash before a complete marker can leave an empty or unrecognized transaction. A crash after publication can leave a marker without a staging tree. Both are intentionally retained for inspection rather than guessed at. The test only proves recovery from a process kill after copying staged data and before publication, not these other crash points.

## Limits before release

Trusted, quiescent source/destination only. The wrapper resolves caller-selected ancestor paths normally; integrate with Files' verified root and parent handles and detect source mutation before shipping. Locks coordinate this crate's operations, not an adversarial process running under the same UID. Recheck identity immediately before cleanup, but this is not proof against concurrent same-UID path substitution or mount changes. Add same-device mount handling, cancellation and I/O limits before release. Linux permissions/umask must permit the stated private modes. Visibility atomicity is not power-loss durability of the final name: the destination parent is not synchronized after rename. A release API should explicitly report published-but-durability-unknown without allowing retry/rollback to destroy completed data.

## Offline verification

```sh
cargo fmt --manifest-path experiments/folder-copy/Cargo.toml -- --check
cargo test --locked --offline --manifest-path experiments/folder-copy/Cargo.toml
cargo clippy --locked --offline --manifest-path experiments/folder-copy/Cargo.toml --all-targets -- -D warnings
```

The parent test launches a dedicated test-binary child in a private temporary directory, waits for its matching readiness/PID and verifies staged bytes, confirms recovery is busy while the child is alive, then sends SIGKILL only via the Child handle and checks the actual exit signal. Before and after the crash the final directory is absent; targeted recovery removes the one proven stage and keeps malformed, unmarked, unrelated and symlink entries intact. The ignored child helper is intentionally executed only by this parent test.
