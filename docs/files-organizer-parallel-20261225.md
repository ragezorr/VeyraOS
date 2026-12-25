# Files / Finder: parallel organizer & transfer stage

Five independent lanes requested by Андрей; integration/QA by root.

| Lane | Actual implementation | Verification gate |
|--|--|--|
| Tags | private generation-bearing filesystem identity labels, seven colors, assign/remove and visible dots | exact identity across rename/restart, replacement cannot inherit, both themes |
| Favorites | eight scoped directory pins, sidebar and manager, observed identity and exact record generation | restart, replacement refusal and unpin, both themes |
| Context menus | discoverable single-folder Trash, explicit Empty, recursive search, batch rename, tags and favorites | right-click and actual mutations only on verified fixtures; 1×/2× hit/render |
| Advanced search | max size, UTC inclusive calendar dates, hidden toggle and exact scoped reveal | invalid bounds, stale results, keyboard and both themes |
| Folder move | bounded manifest, verified data and metadata, durable visible quarantine/journal, no overwrite | real distinct scratch mounts, cancellation, crashes, both directions |

Safety: never write actual user files, devices or system settings during QA; private scratch and isolated nested graphics only. No ISO build, GitHub publication, native-machine boot acceptance, Dock or Control Center edits.

Limits: color labels are scoped to supported home filesystem identities and single selected item in the UI, not globally browsable tags; favorite scope follows observed home root (eight pins total with overflow reachable via manager Ctrl+Shift+B); hidden results explicitly reveal only the selected exact object; transfer fails closed on unsupported trees, permissions, attributes or identities, retains durable destination and recovery journal if cleanup cannot finish. A partial quarantine after destructive cleanup is not automatically restored over the original path.

## Results

Final locked offline workspace: **820 passed, 0 failed, 25 ignored**. Workspace build and native-DRM feature check succeeded. Actual nested GUI: 12 new light/dark theme scenarios (tags 2, favorites 2, context/Trash 4, search 2, transfers 2) passed. Earlier recursive-search and grouped Trash scenarios also passed both themes. Evidence under target/files-audit-20261225; individual lane docs preserve exact test entrypoints. Runtime preview PID 198052, Files PID 198071; 1000×670 desktop and 708×413 client mapped; actual Files SHA-256 matches latest compiled binary.

Usable actions:
- Right-click ordinary file or folder → Tags; Ctrl+Shift+G opens selected item.
- Right-click folder → Favorites; Ctrl+Shift+B opens manager. Pinned folders appear below Locations.
- Right-click blank area → recursive search; advanced Filter button supports max size, date range and hidden checkbox.
- Right-click folder → Trash; blank Trash context → Empty, then separate explicit confirmation.
- Ctrl+X then Ctrl+V (or copy then Ctrl+Shift+V) on distinct supported writable scratch filesystems; unsupported source trees are refused.
