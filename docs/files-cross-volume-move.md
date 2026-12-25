# Verified, recoverable cross-volume regular-file moves

Historical regular-file milestone: folder moves are now covered by [verified cross-volume folder movement](files-cross-volume-folder-move.md). The original checks and limitations below describe the earlier slice.

The implementation in `crates/veyra-files/src/volume_move.rs` extends the existing
copy worker. No privileged service, formatting, host power action or actual
physical media operation is performed by the tests.

## Scope

Only explicitly requested moves of ordinary regular files. The source and
destination must be independently authorized, writable endpoints. A whole move
batch is rejected before publication if it contains a folder, special node,
stale source, duplicate, hard link, unsupported extended metadata/ACL, set-id
mode, or cooperatively locked file. Folder **copies** are unchanged. Cross-volume
folder move, per-volume deletion/recovery UI, FAT/exFAT/NTFS physical-media
acceptance and shutdown/power-loss hardware tests remain separate work.

Regular files preserve bytes, owner and group where representable, mode and
exact mtime; original atime is requested but ordinary reads can update atime on
filesystems without O_NOATIME. If required metadata, no-replace publication, or
private source-recovery directory cannot be represented by a particular
filesystem, fail closed. The destination may already contain a confirmed copy,
but the original is not removed. No chmod/elevation of source permissions, no
recursive removal of originals, no automatic cleanup of unknown recovery data.

## Transaction boundaries

1. Revalidate source/destination endpoint and directory identities, including
   mount incarnation and effective write/search permissions. Acquire an
   advisory exclusive file lock; reject unsupported source metadata and
   hard-links. Preflight all regular files in the batch before the first copy.
2. Existing streaming copy publishes the complete verified object only with
   `RENAME_NOREPLACE`, synchronizes the destination file and directory, and
   returns the exact published inode stamp and staged SHA-256 digest.
3. Re-read exact source/destination bytes and verify the digest, stamp, source
   owner and metadata; preserve the destination mode, group and mtime,
   synchronize them, and reverify content. Abort safely if incompatible.
4. Create an owner-only (0700) **visible** `Veyra Move Recovery-<128-bit-id>`
   directory as a sibling in the source parent. Inside are `original/` and
   `RECOVERY.txt`, created no-replace with both directory entries and the journal
   synchronized before any source pathname mutation. The original raw filename
   remains physically representable, and the record includes its hex bytes,
   expected SHA-256, source/destination path and restoration instructions.
5. Revalidate source identity and exact version, destination version, recovery
   directory and journal. Atomically rename the source entry into the private
   `original/` directory no-replace, revalidate the quarantined exact inode,
   synchronize both parent directories, and independently hash source and
   destination again.
6. Immediately recheck pinned endpoint identities, journal, file stamps and
   cancellation before unlinking **only the quarantined file entry**. Source
   removal counts as moved only after synchronization succeeds. Existing
   destination names are never replaced; after publication a failed move
   retains the confirmed copy. Do not retry automatically.
7. On cancellation/interruption/error before unlink, attempt an exact no-replace
   restoration into the original directory. If the original name is occupied,
   source directory replaced, or restoration cannot be verified, leave the
   visible recovery folder and report its full path, without deleting anything
   from it. Empty successful recovery structures are removed only by exact
   inode checks and rmdir, never recursive cleanup.

After an actual process crash, the recovery record and the exact original are
discoverable in Files (if quarantine had been committed). Do not auto-delete
a recovery folder on startup. Inspect the destination and the `original/`
subfolder, then copy the raw file name back to the intended original directory
without overwriting an occupant. Recovery instructions are in Russian and
English in `RECOVERY.txt`; if original/ is empty, the move may have finished or
never isolated the source. The caller should expose recovery path prominently,
not claim a move completed when counters differ.

Linux offers no single atomic cross-filesystem move against arbitrary
noncooperating processes with the same UID. The final deletion boundary is
protected by private same-parent quarantine, open inodes, extensive repeated
identity/metadata/digest validation, and advisory locking, but unrelated
writers may still mutate/delete a path concurrently. Cancel is honored up to
the irreversible unlink boundary; after that, the verified destination is
already durable. A failed source fsync after unlink is reported as unverified,
not a confirmed move. This is not a claim of physical-media flush/power-loss
guarantees from sandbox testing.

## API and evidence

`volume_transfer::Worker::request(Clipboard { cut:true, .. }, Endpoint)`
requests explicit move; `cut:false` uses ordinary copy. The result's `moving`
distinguishes mode, `copied` counts confirmed publications (including ones from
an incomplete move), `moved` counts confirmed durable original removals,
`total` is requested top-level entries, `failure` records stop reason and
`recovery: Option<PathBuf>` names any visible retained recovery location. A
complete move requires `moved == copied == total`, no failure, and no recovery
path. Clear the clipboard only when the same initiating generation is still
owned and the whole move succeeded. Do not expose foreign cut hints for
storage-source cut; publish ordinary copy externally and keep the exact move
intent inside Files. Folder Cut and cross-volume folder move must remain
blocked.

Actual two-filesystem scratch tests:
`cargo test -p veyra-files --locked --offline volume_transfer -- --nocapture`
passed 15, failed 0, ignored 2 (existing manual large copy and a child test
invoked by its parent). Includes ordinary and raw non-UTF8 moves,
byte/mode/mtime checks, collision and mixed-folder preflight, actual
source-read-only directory, hard-link, advisory lock and xattr refusal,
destination modification after publication, cancellation and exact restoration,
occupied original name retaining visible recovery, process exit 77 after
synchronized quarantine and later manual restoration. Existing four routine
copy-engine tests passed. The UI smoke `tests/files_volume_move_smoke.py` is
prepared for root integration; execution requires the main UI wiring.
