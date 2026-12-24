# Scoped nested session end (development demo)

The graphical power/logout commands do **not** invoke host power, sleep,
reboot, login, or process-termination services. This is a nested compositor
demo rather than an OS session manager. A confirmation is required before
the following backend starts:

- Any live unknown Wayland connection, registered external running/pending
  application, or pending external Spotlight launch blocks ending the session.
  Users must close such applications themselves; no signal is sent.
- Veyra-owned child PIDs are captured from their actual Child handles; an
  inherited point-to-point native endpoint (never an app_id claim or public
  IPC command) carries a unique Prepare/Commit/Cancel token. Notes saves
  unsaved text solely at Prepare and revalidates again at Commit; Files
  refuses while a copy, mutation, clipboard read, open, or recovery is in
  progress. Settings and Monitor acknowledge readiness.
- Commit happens only after every existing child has acknowledged Prepare
  (or has independently exited successfully). Normal successful child exit and
  disappearance of live Wayland connections are required. A refusal, invalid
  child generation, error, or 5-second timeout per phase cancels with a
  status; remaining children are never force-killed. If a child refuses in
  the Commit phase, another child may already have quit normally.
- Confirmed Shutdown ends only the nested process after the graceful check
  (exit 0). Logout returns to the compositor-local login demo without
  restarting the process. Restart is available only in the interactive
  development launcher: dedicated child exit 75 **and** exact fresh
  `VEYRA_NESTED_OUTCOME=restart` receipt, with the previous private socket
  and directory removed. The same executable is then started again, never
  a host command. A direct compositor Restart request is refused.

The event loop wakes at bounded 40 ms intervals only while the end request is
pending. This remains true under the opaque Ending screen, and there is no
session-end polling in normal, locked, suspended, or login idle states.

The pre-existing development harness's *external* Close/SIGTERM exit behavior
is independent of these confirmed graphical operations. It has not been changed.
