//! Files multi-selection uses raw IDs in the visible order; labels never become paths.
use super::*;
use file_operations::{FileBatch, MAX_COPY_FILES};

impl App {
    pub(super) fn selected_file_batch(&self) -> Option<FileBatch> {
        let n = self.selection.len();
        if !(2..=MAX_COPY_FILES).contains(&n) {
            return None;
        }
        let mut chosen = self
            .visible()
            .into_iter()
            .map(|i| &self.browser.entries[i])
            .filter(|entry| self.selection.contains(&entry.key));
        if self.browser.in_trash() {
            let entries = chosen
                .map(|entry| entry.trash.clone())
                .collect::<Option<Vec<_>>>()?;
            let root = self.browser.root_path()?.to_owned();
            (entries.len() == n).then_some(FileBatch::Restore { root, entries })
        } else {
            let from = self.browser.operation_dir.clone()?;
            let sources = chosen
                .by_ref()
                .map(|entry| entry.source.as_ref().filter(|s| s.can_copy_file()).cloned())
                .collect::<Option<Vec<_>>>()?;
            (sources.len() == n).then_some(FileBatch::Trash { from, sources })
        }
    }

    pub(super) fn submit_file_batch(&mut self, batch: FileBatch) {
        if self.mutation_pending.is_some() || self.copy_group.is_some() {
            return;
        }
        self.queue_mutation(
            Operation::FileBatch(Box::new(batch.clone())),
            MutationIntent::FileBatch {
                batch: Box::new(batch),
                generation: self.clipboard_generation,
            },
        );
    }

    pub(super) fn finish_file_batch(
        &mut self,
        batch: FileBatch,
        generation: u64,
        reply: file_operations::Reply,
    ) {
        let done = reply.batch_done;
        let total = batch.count();
        let need_check = reply.outcome == Outcome::NeedsVerification;
        let (action, label) = match &batch {
            FileBatch::Move { from, sources, .. } => {
                if (done > 0 || need_check)
                    && self.clipboard_generation == generation
                    && matches!(&self.clipboard, Some(FilesClipboard::Batch(current)) if current.directory == *from && current.sources == *sources)
                {
                    // Keep each unconfirmed item available for an explicit retry. Never
                    // re-queue a job automatically, and never replace a later Copy.
                    match &sources[done..] {
                        [] => {
                            self.clipboard = None;
                            self.clear_owned_file_offer();
                        }
                        [source] => {
                            self.clipboard = Some(FilesClipboard::Single(ClipboardEntry {
                                directory: from.clone(),
                                source: source.clone(),
                                generation,
                            }));
                            self.refresh_remaining_file_offer();
                        }
                        remaining => {
                            self.clipboard = Some(FilesClipboard::Batch(BatchClipboard {
                                directory: from.clone(),
                                sources: remaining.to_vec(),
                            }));
                            self.refresh_remaining_file_offer();
                        }
                    }
                }
                ("move", "Перемещено")
            }
            FileBatch::Trash { .. } => ("trash", "В корзине"),
            FileBatch::Restore { .. } => ("restore", "Возвращено"),
        };
        match &batch {
            FileBatch::Move { from, sources, .. } | FileBatch::Trash { from, sources }
                if self.browser.operation_dir.as_ref() == Some(from) =>
            {
                for source in &sources[..done] {
                    self.browser.record_departed(source);
                }
                if need_check && let Some(source) = sources.get(done) {
                    self.browser.invalidate_source(source);
                }
            }
            FileBatch::Restore { entries, .. } if self.browser.in_trash() => {
                for entry in &entries[..done] {
                    self.browser.record_restored(entry);
                }
            }
            _ => {}
        }
        if self.browser.in_trash()
            && (need_check || matches!(batch, FileBatch::Trash { .. }) && done > 0)
        {
            self.trash_list_requested = true;
            self.trash_list_warning |= need_check;
        }
        let displayed = self.browser.operation_dir.as_ref();
        let added = reply
            .batch_published
            .into_iter()
            .filter(|item| Some(&item.destination) == displayed)
            .map(|item| item.entry)
            .collect();
        self.browser.record_copied_batch(added);
        self.reset_transfer_view();
        self.reconcile_selection();
        self.set_scroll(self.scroll);
        self.mutation_notice = None;
        let partial = done != total;
        let mut message = format!("{label}: {done} из {total}");
        if partial {
            message.push_str(match reply.outcome {
                Outcome::AlreadyExists => " · имя уже занято",
                Outcome::CrossDevice => " · другой диск",
                Outcome::DirectoryChanged | Outcome::SourceChanged => " · источник изменился",
                Outcome::PermissionDenied => " · нет доступа",
                Outcome::NeedsVerification => " · проверьте результат",
                _ => " · операция остановлена",
            });
        }
        self.copy_summary = Some((message, partial));
        if self.trace {
            println!(
                "files batch {action} confirmed={done} total={total} outcome={:?}",
                reply.outcome
            );
        }
        self.dirty = true;
    }
}
