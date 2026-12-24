//! Background recovery is independent of the user-driven mutation worker.
//! Keep only the running check and the latest directory requested by Files.
use crate::file_operations::{self, Directory};
use std::{
    io,
    sync::{Arc, Condvar, Mutex},
    thread,
};

#[derive(Default)]
struct Queue {
    running: Option<Directory>,
    pending: Option<Directory>,
    closed: bool,
}

impl Queue {
    fn request(&mut self, directory: &Directory) -> bool {
        if self.closed {
            return false;
        }
        if self.running.as_ref() == Some(directory) {
            self.pending = None;
            return false;
        }
        if self.pending.as_ref() == Some(directory) {
            return false;
        }
        self.pending = Some(directory.clone());
        true
    }
}

pub struct RecoveryWorker {
    state: Arc<(Mutex<Queue>, Condvar)>,
}

impl RecoveryWorker {
    pub fn start(trace: bool) -> io::Result<Self> {
        let state = Arc::new((Mutex::new(Queue::default()), Condvar::new()));
        let background = state.clone();
        thread::Builder::new()
            .name("veyra-folder-recovery".into())
            .spawn(move || {
                let (queue, wake) = &*background;
                loop {
                    let Ok(guard) = queue.lock() else { break };
                    let Ok(mut guard) =
                        wake.wait_while(guard, |q| !q.closed && q.pending.is_none())
                    else {
                        break;
                    };
                    if guard.closed {
                        break;
                    }
                    let Some(directory) = guard.pending.take() else {
                        continue;
                    };
                    guard.running = Some(directory.clone());
                    drop(guard);

                    if trace {
                        println!("files folder recovery started");
                    }
                    let result = file_operations::recover_folder_copies(&directory);
                    if trace {
                        match result {
                            Ok(report) => println!(
                                "files folder recovery removed={} busy={}",
                                report.removed, report.busy
                            ),
                            Err(outcome) => println!("files folder recovery error={outcome:?}"),
                        }
                    }
                    // Never hold the queue lock while doing filesystem work,
                    // logging, or waiting for the next open-directory signal.
                    let Ok(mut guard) = queue.lock() else { break };
                    guard.running = None;
                }
            })?;
        Ok(Self { state })
    }

    pub fn busy(&self) -> bool {
        let (queue, _) = &*self.state;
        queue.lock().map_or(true, |q| q.running.is_some() || q.pending.is_some())
    }

    pub fn request(&self, directory: &Directory) {
        let (queue, wake) = &*self.state;
        if queue.lock().is_ok_and(|mut state| state.request(directory)) {
            wake.notify_one();
        }
    }
}

impl Drop for RecoveryWorker {
    fn drop(&mut self) {
        let (queue, wake) = &*self.state;
        if let Ok(mut state) = queue.lock() {
            state.closed = true;
            state.pending = None;
            wake.notify_one();
        }
        // Do not join a filesystem thread on the Files UI/exit path.
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn queue_coalesces_rapid_navigation_and_duplicate_active_requests() {
        let stage = tempfile::tempdir().unwrap();
        let root = stage.path().canonicalize().unwrap();
        let observe = |s: &str| {
            let path = root.join(s);
            std::fs::create_dir(&path).unwrap();
            Directory::observed(root.clone(), vec![s.into()], &path.metadata().unwrap()).unwrap()
        };
        let first = observe("first");
        let second = observe("second");
        let last = observe("last");
        let mut queue = Queue {
            running: Some(first.clone()),
            ..Queue::default()
        };
        assert!(queue.request(&second));
        assert!(!queue.request(&second));
        assert!(queue.request(&last));
        assert_eq!(queue.pending, Some(last.clone()));
        assert!(!queue.request(&first));
        assert_eq!(queue.pending, None);
        queue.closed = true;
        assert!(!queue.request(&last));
    }
}
