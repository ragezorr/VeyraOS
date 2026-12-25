//! Graceful, two-phase end of this nested desktop. There are no process
//! signals, host-session operations, or shutdown commands here.
use super::*;
use crate::session_end::Action;
use veyra_ui::native_lifecycle::{Command, QuitAnswer};

const PHASE_TIMEOUT: Duration = Duration::from_secs(5);
const POLL: Duration = Duration::from_millis(40);
const FOREIGN: &str = "Закройте сторонние приложения и повторите попытку.";
const UNSUPERVISED: &str = "Перезапуск доступен только через программу запуска Veyra.";
const BUSY: &str = "Приложение ещё выполняет операцию. Дождитесь завершения и повторите попытку.";
const SAVE_FAILED: &str = "Не удалось сохранить изменения. Проверьте приложение и повторите попытку.";
const TIMEOUT: &str = "Приложение не ответило вовремя. Сеанс сохранён.";
const UNAVAILABLE: &str = "Не удалось безопасно завершить приложение. Сеанс сохранён.";

#[derive(Default)]
pub(super) struct Controller {
    peers: Vec<Client>,
    token: u64,
    pending: Option<Pending>,
    outcome: Option<Action>,
    failure: Option<&'static str>,
}

#[derive(Clone, Copy)]
struct Pending {
    action: Action,
    token: u64,
    pids: [Option<u32>; DesktopApp::COUNT],
    ready: [bool; DesktopApp::COUNT],
    phase: Phase,
    deadline: Instant,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Phase { Prepare, Commit }

impl State {
    pub(crate) fn record_session_peer(&mut self, client: Client) {
        // No hot frame-loop scans. Retire disconnected clients on new ingress
        // or when a confirmed end request actually needs to inspect them.
        self.session_end.peers.retain(|peer| peer.get_credentials(&self.display_handle).is_ok());
        self.session_end.peers.push(client);
    }

    fn session_has_foreign_client(&self, owned: &[Option<u32>; DesktopApp::COUNT]) -> bool {
        self.session_end.peers.iter()
            .filter_map(|peer| peer.get_credentials(&self.display_handle).ok())
            .any(|creds| !owned.contains(&Some(creds.pid as u32)))
            || self.external_dock.slots.iter().any(|slot| slot.activity())
            || self.spotlight_launch.is_some()
            || self.spotlight_external_opening.is_some()
    }

    pub(crate) fn request_session_end(&mut self, action: Action) -> Result<(), &'static str> {
        if self.session_end.pending.is_some() {
            return Err(BUSY);
        }
        self.session_end.failure = None;
        eprintln!("session end requested action={action:?}");
        if action == Action::Restart && self.native_policy.is_none() && std::env::var("VEYRA_NESTED_SUPERVISOR").as_deref() != Ok("1") {
            eprintln!("session end refused reason=unsupervised");
            return Err(UNSUPERVISED);
        }
        let Some(desktop) = self.desktop.as_mut() else {
            eprintln!("session end refused reason=unavailable");
            return Err(UNAVAILABLE);
        };
        self.dirty |= desktop.reap();
        // Secondary windows intentionally have no per-window quit IPC yet.
        // Explicitly refuse commit, rather than force terminating them.
        if desktop.has_extra_files() {
            eprintln!("session end refused reason=extra-files");
            return Err("Закройте дополнительные окна Файлов и повторите попытку.");
        }
        let pids = DesktopApp::ALL.map(|app| desktop.pid(app));
        if self.session_has_foreign_client(&pids) {
            eprintln!("session end refused reason=foreign-client");
            return Err(FOREIGN);
        }
        let desktop = self.desktop.as_mut().expect("desktop retained");
        if DesktopApp::ALL.into_iter().any(|app| desktop.owned(app) && !desktop.supports_lifecycle(app)) {
            eprintln!("session end refused reason=unavailable");
            return Err(UNAVAILABLE);
        }
        self.session_end.token = self.session_end.token.wrapping_add(1).max(1);
        let token = self.session_end.token;
        let pending = Pending {
            action, token, pids, ready: pids.map(|pid| pid.is_none()),
            phase: Phase::Prepare, deadline: Instant::now() + PHASE_TIMEOUT,
        };
        self.session_end.pending = Some(pending);
        self.session_end.outcome = None;
        for app in DesktopApp::ALL {
            if pids[app as usize].is_some()
                && desktop.native_command(app, Command::PrepareSessionQuit(token)).is_err()
            {
                self.fail_session_end("unavailable", UNAVAILABLE);
                return Err(UNAVAILABLE);
            }
        }
        self.dirty = true;
        Ok(())
    }

    pub(crate) fn session_end_pending(&self) -> bool {
        self.session_end.pending.is_some()
    }
    pub(crate) fn session_end_timeout(&self) -> Option<Duration> {
        self.session_end_pending().then_some(POLL)
    }
    pub(crate) fn take_session_end_failure(&mut self) -> Option<&'static str> {
        self.session_end.failure.take()
    }
    pub(crate) fn session_end_outcome(&self) -> Option<Action> {
        self.session_end.outcome
    }
    pub(crate) fn complete_native_logout(&mut self){self.session_end.outcome=Some(Action::Logout);self.running=false;}
    pub(crate) fn take_native_session_end(&mut self) -> Option<Action> {
        if self.native_policy.is_some() {self.session_end.outcome.take()} else {None}
    }
    pub(crate) fn take_session_end_logout(&mut self) -> bool {
        if self.session_end.outcome == Some(Action::Logout) {
            self.session_end.outcome = None;
            true
        } else { false }
    }

    fn fail_session_end(&mut self, reason: &'static str, message: &'static str) {
        if let Some(pending) = self.session_end.pending.take()
            && let Some(desktop) = &mut self.desktop
        {
            for app in DesktopApp::ALL {
                if desktop.pid(app).is_some() && desktop.pid(app) == pending.pids[app as usize] {
                    // Best effort: a timeout never causes a signal or force
                    // exit, even if the child cannot consume this packet.
                    let _ = desktop.native_command(app,Command::CancelSessionQuit(pending.token));
                }
            }
        }
        self.session_end.failure = Some(message);
        self.dirty = true;
        eprintln!("session end refused reason={reason}");
    }

    pub(super) fn tick_session_end(&mut self) {
        let Some(mut pending) = self.session_end.pending else { return; };
        if self.session_has_foreign_client(&pending.pids) {
            self.fail_session_end("foreign-client", FOREIGN);
            return;
        }
        if Instant::now() >= pending.deadline {
            self.fail_session_end("timeout", TIMEOUT);
            return;
        }
        let Some(desktop) = &mut self.desktop else {
            self.fail_session_end("unavailable", UNAVAILABLE);
            return;
        };
        self.dirty |= desktop.reap();
        let mut all_exited = true;
        for app in DesktopApp::ALL {
            let index = app as usize;
            let Some(pid) = pending.pids[index] else {
                if desktop.owned(app) {
                    self.fail_session_end("new-client", UNAVAILABLE);
                    return;
                }
                continue;
            };
            if !desktop.owned(app) {
                if desktop.session_child_exit(app, pid) != Some(true) {
                    self.fail_session_end("client-exit-failed", UNAVAILABLE);
                    return;
                }
                pending.ready[index] = true;
                continue;
            }
            if desktop.pid(app) != Some(pid) {
                self.fail_session_end("client-changed", UNAVAILABLE);
                return;
            }
            all_exited = false;
            match desktop.session_quit_answer(app,pending.token) {
                Ok(Some(QuitAnswer::Ready)) => pending.ready[index] = true,
                Ok(Some(QuitAnswer::SaveFailed)) => {
                    self.fail_session_end("save-failed", SAVE_FAILED);
                    return;
                }
                Ok(Some(QuitAnswer::Busy)) => {
                    self.fail_session_end("busy", BUSY);
                    return;
                }
                Ok(None) => (),
                Err(_) => {
                    // A just-exited peer can race its reply channel. Reap
                    // again on the next bounded session tick, never signal it.
                }
            }
        }
        if all_exited {
            // Require all native connections to actually disconnect too. A
            // cached credential is not a termination authorization.
            if self.session_end.peers.iter().any(|peer| peer.get_credentials(&self.display_handle).is_ok()) {
                self.session_end.pending = Some(pending);
                return;
            }
            self.session_end.pending = None;
            self.session_end.outcome = Some(pending.action);
            self.dirty = true;
            eprintln!("session end completed action={:?}",pending.action);
            if pending.action != Action::Logout && self.native_policy.is_none() {
                self.running = false;
            }
            return;
        }
        if pending.phase == Phase::Prepare && pending.ready.into_iter().all(|ready| ready) {
            for app in DesktopApp::ALL {
                if desktop.owned(app)
                    && desktop.native_command(app,Command::CommitSessionQuit(pending.token)).is_err()
                {
                    self.fail_session_end("unavailable", UNAVAILABLE);
                    return;
                }
            }
            pending.phase = Phase::Commit;
            pending.deadline = Instant::now() + PHASE_TIMEOUT;
            eprintln!("session end commit action={:?}",pending.action);
        }
        self.session_end.pending = Some(pending);
    }
}
