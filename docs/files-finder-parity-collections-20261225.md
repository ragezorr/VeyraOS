# Finder collection and sidebar behavior parity — 25 December

Reference: [Apple macOS 27 tags](https://support.apple.com/en-ie/guide/mac-help/mchlp15236/27/mac/27), [Smart Folders](https://support.apple.com/en-lamr/guide/mac-help/mchlp2804/mac), [Sidebar](https://support.apple.com/en-qa/guide/mac-help/mchl83c9e8b8/mac), [Scroll bars](https://support.apple.com/en-ie/guide/mac-help/mchlp1225/27/mac/27). User specifically objected to modal tag results and always-visible sidebar scrollbar.

- Tag and saved smart queries now navigate to virtual locations inside normal Finder content. Standard view/sort and independent tab history; Back/Forward restore a fresh query, F5 refreshes, active visible pages refresh every ~5s without repainting identical results. No modal result cards.
- Sidebar selected tag/smart row, clipped scrolling; overlay scrollbar hides after 950ms, collapsible groups, exact hit and display geometry, real selection and antialiased text on both scales.
- Collection rows have distinct opaque identity (including duplicate names from different parents) plus typed scoped proof. Ordinary mutation authority is absent. File opening uses original validated source, folder open/reveal validates source and parent before history commit, Quick Look uses observed source. Context menu offers open, Quick Look and reveal; mutate in actual source folder.
- Active-only, bounded search; partial/error indicated, selected path available in footer; no filesystem scan on ordinary window idle. No actual global Spotlight index: scoped home collections.
- Existing user scope: no build of ISO, no physical device operations, no GitHub push, no Dock/Control Center edits. Disposable test fixtures only.
