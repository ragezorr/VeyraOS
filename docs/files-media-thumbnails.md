# Real media thumbnails in Files (Arch Linux, nested desktop)

In **grid** view with the approved Colloid icon pack, a visible PDF can show
its first rendered page; MP4, MOV, M4V, WebM or MKV can show a representative
frame, chosen by FFmpeg from the first up to 12 decoded video frames. These
are real file contents, not new type icons, covers or fake previews. A black
frame or blank first page is possible when that is the content. Quick Look,
the List, Trash, offscreen entries and system glyphs are unchanged. The
normal PNG/JPEG decoder and artwork fallback retain their previous behavior.

A host `/usr/bin/ffmpeg` and `/usr/bin/bwrap` are required for video. PDF
uses `/usr/bin/pdftoppm` (Arch's *poppler*) inside the same sandbox. For
this development checkout only, if the distro binary is absent, the three
approved Arch package artifacts below are looked up under a single fixed
directory, **not** through PATH, an environment override or an input document.
Nothing is installed in the login session or system package database.

## Development PDF pack / provenance

Location in this checkout:
`target/veyra-tools/arch-poppler-26.12.0-1-x86_64/`. The executable must be
a Veyra Files build in the sibling `target/debug` or `target/release` profile;
a distribution install uses the distro renderer instead. This directory is a
local build artifact, not embedded in the binary. A full `cargo clean` or
moving just the executable removes access to the pack. Restore only the
following three regular files from the exact official packages, or use
system Poppler. No runtime download, unpacking, shell, package installation or
general helper selection exists.

| Exact package (Arch extra/x86_64) | SHA-256 of official .pkg.tar.zst | Signer fingerprint |
|---|---|---|
| poppler 26.12.0-1 | cf8013acb8a1ceed842fbb340080c85d1114957765e0a90696cea54512ae2649 | 262A58EC6C51F7EA395B2E2DFDC3040B92ACA748 |
| gpgmepp 2.2.0-1 | d0e2be1c05328d397b3d4b7a4e89b4eefdaf3caf23c364bb08ae4037f7aefb28 | 1519D5ABA65BF6FC2B73C7567A4E76095D8A52E4 |

Provenance on this workstation: SHA-256 matched the Arch sync database;
both detached signatures verified with the Arch-packaged keyring. Extraction
was into a private temporary directory, with no install scripts. Copy the
actual regular library objects under the recorded SONAMEs, not symlinks.
Upstream source and licenses are those of [Poppler](https://poppler.freedesktop.org/)
and [GpgME++](https://www.gnupg.org/software/gpgme/). Their signed upstream
Arch packages, not Veyra, are authoritative for provenance and notices.

| Member (in the signed package) | Target basename | Bytes | SHA-256 of payload |
|---|---|---:|---|
| usr/bin/pdftoppm | pdftoppm | 39376 | 916a3d18d9ae41398c471e8752653decbccfb513618d8b7c8fabce74d3bb0fd8 |
| usr/lib/libpoppler.so.167.0.0 | libpoppler.so.167 | 4288832 | 5e51915d1acb34f214316038684fff4ea188f1b81eebab07b6ad67bfc7dc4e6f |
| usr/lib/libgpgmepp.so.7.2.0 | libgpgmepp.so.7 | 432176 | 60c766c49e56887ed91c3c7bdd03ad8230cce40dc27465e14184873f167ae17f |

These hashes are pins, not an automatic update mechanism. When userspace or
the ABI changes, the renderer may fail and leave the ordinary type icon.
Prefer a maintained distro Poppler wherever available. A future pack update
requires rechecking signatures, sizes, payload pins and visual gates.

## Worker and boundaries

* One bounded worker. It does not crawl directories, cache on disk, log
  filenames or poll idle files. Existing 32-item visible queue and 4 MiB
  cache + 4 MiB visible pixel reservation are unchanged (not total RSS).
* The authorized listing snapshot is reopened descriptor-relative, without
  following symlinks; the regular inode and metadata must still match after
  decode. PDF ≤32 MiB, video ≤256 MiB, recognized container signature,
  maximum output 256×256 pixels; malformed media, special files, unsupported
  codecs and unavailable tools use approved type artwork. A file edited
  externally is looked up from the next refreshed listing, not from a
  per-frame background scan.
* The sandbox gets only the pinned input, read-only distro libs and, for
  PDF, distro fonts/CMaps. It has no host home, neighboring file paths,
  display, session sockets or network route. It runs one fixed decoder,
  without a controlling terminal. No browser, document JS, playlists,
  media-supplied filter graph, nested URL resolution or auto-opening.
* Optional development artifacts are verified against fixed size and hash
  on first use, then held as immutable sealed RAM files. Each PDF invocation
  reads separate cursors into private read-only sandbox files; paths to
  mutable project executables are never executed. About 4.76 MB of verified
  payload is retained after first use in this fallback, not at startup.
* Per child: 1 GiB virtual address-space ceiling (not a memory measurement),
  2 CPU seconds, 2.4s wall deadline; stdout physically limited to 197632 bytes
  with grow/shrink seals. Small implementation-defined deviations due to
  scheduling are possible. Changing visible requests or closing Files wakes
  the waiting worker via fd and kills/reaps its obsolete helper process;
  generation checks also reject stale results. No extra polling while idle.

## Recheck

`cargo test --locked --offline -p veyra-files thumbnails::` covers the raster
parser and limits, cache, source identity, a digest mismatch, symlink refusal,
immutability, generation change and real child termination.

`tests/file_media_thumbnail_smoke.py --pack /absolute/approved/colloid --theme light --scale 1`
runs on authenticated private Xvfb (set `VEYRA_TEST_XVFB=1` via `xvfb-run`).
Repeat at 2× and dark. It verifies physical Files buffers, portrait page one's
distinct color (a differently colored second page must never appear),
a landscape representative frame (not frame zero), source preservation,
and invalid/symlink fallback. `--expect-pdf icon` checks an explicitly
unavailable/mismatched backend; the PDF slot is compared against the same
slot containing a malformed PDF. Without the optional renderer there is no
claim of PDF rasterization.
