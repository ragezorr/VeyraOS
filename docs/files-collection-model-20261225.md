# Finder inline collection model

Tags and Smart Folders are separate virtual Browser locations, keyed by tag color or the exact saved Smart Folder record identifier. The title is presentation only and does not change location identity. Browser history and tab state retain the collection location, not filesystem authority or stale result contents.

Each worker result carries a typed original tag proof or a search hit plus captured SearchScope. Collection entries have no ordinary Source, operation_dir, read_only_dir or watch directory; they cannot be passed through normal directory mutation handlers. Real raw filename, size, modification and type are exposed only for display. Duplicated basenames remain separate using an opaque NUL-prefixed, length-delimited raw parent/basename key with the collection navigation epoch. It cannot be interpreted as a filesystem component. Old row selections are never restored on tab switch or a new result generation.

Each navigation/refresh issues an opaque tab+epoch publication ticket; stale or duplicate publication is refused. Background refresh allocates a fresh ticket while retaining visible rows. An unchanged reply keeps the previous rows and their keys, without repaint or selection churn; a changed reply replaces the rows and uses a fresh epoch. Errors/limits are surfaced. Standard view mode and sorting preferences are keyed to the collection identity in memory and never written to the Home folder preference.

Opening/revealing a result requires the caller to revalidate the original collection-specific proof immediately before using the normal scoped file worker. Direct folder navigation and Reveal in Folder additionally enumerate the exact target directory into a temporary listing and compare the observed directory/source identities before committing history. A replaced target does not acquire directory mutation authority. An explicitly revealed hidden member may be appended to the listing only through the existing hidden-result validator, preserving other hidden rows' exclusion. Back returns to the collection location and reruns its query.

## Verification
`cargo test -p veyra-files --offline --locked model::tests`: 17 passed, 0 failed, including four new collection tests:
- distinct duplicate basenames and raw-byte filenames, real metadata sorting, no ordinary directory mutation authority, independent per-collection preference;
- stale async reply rejection, background unchanged results, independent tab identity, foreign-root proof refusal;
- exact folder opening, replacement refusal, Back to refreshed virtual location;
- exact parent reveal, explicit hidden result preserved across ordinary refresh, replacement refusal before navigation.

Model tests use disposable temp directories. Native graphical acceptance is coordinated separately. No ISO build, physical USB, GitHub push, user file changes or shared Dock/Control Center edits.
