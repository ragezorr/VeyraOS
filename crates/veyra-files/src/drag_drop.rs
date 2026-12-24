//! Same-window Finder-style drop gestures. Own the gesture; capture identities
//! before dragging. Files' clipboard and keyboard copy/paste remain independent.
use super::*;
use file_operations::{DropDestination, DropFavorite, DropRequest, MAX_COPY_FILES};

const DRAG_DISTANCE: f64 = 7.0;

fn past_threshold(origin: (f64, f64), point: (f64, f64)) -> bool {
    let dx = point.0 - origin.0;
    let dy = point.1 - origin.1;
    dx.is_finite() && dy.is_finite() && dx * dx + dy * dy >= DRAG_DISTANCE * DRAG_DISTANCE
}

struct Gesture {
    origin: (f64, f64),
    serial: u32,
    pointer: (f64, f64),
    key: ItemId,
    from: file_operations::Directory,
    sources: Vec<file_operations::Source>,
    active: bool,
    target: Option<(Hit, DropDestination)>,
}

#[derive(Default)]
pub(super) struct DragDrop {
    gesture: Option<Gesture>,
}

impl App {
    pub(super) fn drag_armed(&self) -> bool {
        self.drag_drop.gesture.is_some()
    }

    pub(super) fn drag_active(&self) -> bool {
        self.drag_drop.gesture.as_ref().is_some_and(|g| g.active)
    }

    pub(super) fn drag_target_hit(&self) -> Option<Hit> {
        self.drag_drop.gesture.as_ref().filter(|g|g.active)
            .and_then(|g|g.target.as_ref().map(|(hit,_)|*hit))
            .or_else(||self.wayland_drag.hover_hit())
    }

    pub(super) fn drag_ghost(&self) -> Option<((f64, f64), view::EntryArtwork, usize)> {
        let gesture = self.drag_drop.gesture.as_ref().filter(|g| g.active)?;
        let entry = self
            .browser
            .entries
            .iter()
            .find(|e| e.key == gesture.key.0)?;
        Some((
            gesture.pointer,
            observed_entry_artwork(&self.browser, entry),
            gesture.sources.len(),
        ))
    }

    pub(super) fn drag_footer(&self) -> Option<view::FooterStatus<'static>> {
        let Some(gesture)=self.drag_drop.gesture.as_ref().filter(|g|g.active) else{return self.wayland_drag.footer();};
        let (text, warn) = if gesture.target.is_none() {
            ("Перетащите в папку", false)
        } else if self.alt {
            ("Отпустите для копирования (Alt)", false)
        } else {
            ("Отпустите для перемещения", false)
        };
        Some(view::FooterStatus { text, warn })
    }

    pub(super) fn arm_drop(&mut self, hit: Option<Hit>, point: (f64, f64), serial:u32) {
        self.drag_drop.gesture = None;
        if self.wayland_drag.busy() || self.browser.in_trash()
            || self.ctrl
            || self.shift
            || self.logo
            || self.preview.is_some()
            || self.more_open
            || self.context.is_some()
            || self.mutation_pending.is_some()
            || self.copy_group.is_some()
            || self.mutation_worker.is_none()
        {
            return;
        }
        let Some(Hit::Entry(visible)) = hit else {
            return;
        };
        let visible_indices = self.visible();
        let Some(&index) = visible_indices.get(visible) else {
            return;
        };
        let entry = &self.browser.entries[index];
        let Some(from) = self.browser.operation_dir.clone() else {
            return;
        };
        let Some(source) = entry
            .source
            .clone()
            .filter(file_operations::Source::can_drag)
        else {
            return;
        };
        let key = ItemId(entry.key.clone());
        let sources = if self.selection.contains(&entry.key) && self.selection.len() > 1 {
            if self.selection.len() > MAX_COPY_FILES {
                return;
            }
            let Some(chosen) = visible_indices
                .iter()
                .filter_map(|&i| {
                    let item = &self.browser.entries[i];
                    self.selection.contains(&item.key).then_some(item)
                })
                .map(|item| {
                    item.source
                        .as_ref()
                        .filter(|source| source.can_drag())
                        .cloned()
                })
                .collect::<Option<Vec<_>>>()
            else {
                return;
            };
            if chosen.len() != self.selection.len() {
                return;
            }
            chosen
        } else {
            vec![source]
        };
        self.drag_drop.gesture = Some(Gesture {
            origin: point,
            serial,
            pointer: point,
            key,
            from,
            sources,
            active: false,
            target: None,
        });
    }

    fn drop_destination(&self, hit: Option<Hit>) -> Option<(Hit, DropDestination)> {
        let hit = hit?;
        let target = match hit {
            Hit::Entry(visible) => {
                let index = *self.visible().get(visible)?;
                let source = self.browser.entries.get(index)?.source.as_ref()?;
                if !source.can_copy_folder() {
                    return None;
                }
                DropDestination::Child(source.clone())
            }
            Hit::Sidebar(side) => {
                let favorite = match side {
                    Sidebar::Home => DropFavorite::Home,
                    Sidebar::Desktop => DropFavorite::Desktop,
                    Sidebar::Documents => DropFavorite::Documents,
                    Sidebar::Downloads => DropFavorite::Downloads,
                    Sidebar::Trash => return None,
                };
                let current = self.browser.path();
                let same = match favorite {
                    DropFavorite::Home => current.is_empty(),
                    DropFavorite::Desktop => current.len() == 1 && current[0] == "Desktop",
                    DropFavorite::Documents => current.len() == 1 && current[0] == "Documents",
                    DropFavorite::Downloads => current.len() == 1 && current[0] == "Downloads",
                };
                if same {
                    return None;
                }
                DropDestination::Favorite(favorite)
            }
            _ => return None,
        };
        Some((hit, target))
    }

    /// True means the event belongs to an active drag; never also dispatch
    /// the ordinary row click or double click.
    pub(super) fn drag_motion(&mut self, hit: Option<Hit>, point: (f64, f64)) -> bool {
        let Some(mut gesture) = self.drag_drop.gesture.take() else {
            return false;
        };
        if !gesture.active && !past_threshold(gesture.origin, point) {
            self.drag_drop.gesture = Some(gesture);
            return false;
        }
        if self.browser.operation_dir.as_ref() != Some(&gesture.from)
            || self.mutation_pending.is_some()
            || self.copy_group.is_some()
            || self.preview.is_some()
            || self.more_open
            || self.context.is_some()
        {
            self.pressed = None;
            self.pressed_entry = None;
            self.blank_pressed = false;
            self.last_click = None;
            self.dirty = true;
            return true;
        }
        if !gesture.active {
            // Capture the intended object/selected group at press time.
            // If anything in the current listing changed, refuse this gesture.
            if !gesture.sources.iter().all(|source| {
                self.browser
                    .entries
                    .iter()
                    .any(|entry| entry.source.as_ref() == Some(source))
            }) {
                self.pressed = None;
                self.pressed_entry = None;
                self.blank_pressed = false;
                self.last_click = None;
                return true;
            }
            let exact_selection = self.selection.len() == gesture.sources.len()
                && gesture
                    .sources
                    .iter()
                    .all(|source| self.selection.contains(source.key()));
            if !exact_selection {
                if gesture.sources.len() != 1 {
                    self.pressed = None;
                    self.pressed_entry = None;
                    self.blank_pressed = false;
                    self.last_click = None;
                    return true;
                }
                self.selection.replace(gesture.key.clone());
                self.selection_changed();
            }
            self.pressed = None;
            self.pressed_entry = None;
            self.blank_pressed = false;
            self.last_click = None;
            gesture.active = true;
            if self.trace {
                println!("files drag start count={}", gesture.sources.len());
            }
        }
        // Keep existing in-window DnD semantics. Promote to wl_data_device
        // only when the pointer crosses the source surface boundary.
        if point.0<0. || point.1<0. || point.0>=f64::from(self.size.0) || point.1>=f64::from(self.size.1) {
            if self.start_wayland_drag(gesture.from.clone(),gesture.sources.clone(),gesture.serial) {
                self.set_hover(None);self.dirty=true;return true;
            }
        }
        gesture.pointer = point;
        gesture.target = self.drop_destination(hit).filter(|(_,target)|{
            !matches!(target,DropDestination::Child(child) if gesture.sources.iter().any(|s|s==child))
        });
        self.set_hover(gesture.target.as_ref().map(|(hit, _)| *hit));
        self.drag_drop.gesture = Some(gesture);
        self.dirty = true;
        true
    }

    /// Drop only on the same verified target highlighted on the most recent
    /// pointer move. Invalid releases are cancelled, not interpreted as clicks.
    pub(super) fn release_drop(&mut self, hit: Option<Hit>) -> bool {
        let Some(gesture) = self.drag_drop.gesture.take() else {
            return false;
        };
        if !gesture.active {
            return false;
        }
        self.set_hover(None);
        self.dirty = true;
        self.pressed = None;
        self.pressed_entry = None;
        self.blank_pressed = false;
        self.last_click = None;
        let current = self.drop_destination(hit);
        let target = gesture
            .target
            .filter(|target| current.as_ref() == Some(target));
        if self.browser.operation_dir.as_ref() != Some(&gesture.from)
            || self.mutation_pending.is_some()
            || self.copy_group.is_some()
            || self.preview.is_some()
            || self.more_open
            || self.context.is_some()
        {
            return true;
        }
        let Some((_, destination)) = target else {
            if self.trace {
                println!("files drag cancelled");
            }
            return true;
        };
        let request = DropRequest {
            from: gesture.from,
            sources: gesture.sources,
            destination,
            copy: self.alt,
        };
        self.open_feedback = None;
        self.copy_summary = None;
        if self.trace {
            println!(
                "files drag drop count={} copy={}",
                request.sources.len(),
                request.copy
            );
        }
        self.queue_mutation(
            Operation::DropFiles(Box::new(request.clone())),
            MutationIntent::Drop(Box::new(request)),
        );
        true
    }

    pub(super) fn cancel_drop(&mut self) {
        if let Some(gesture) = self.drag_drop.gesture.take() {
            if gesture.active {
                self.pressed = None;
                self.pressed_entry = None;
                self.blank_pressed = false;
                self.last_click = None;
                self.set_hover(None);
                self.dirty = true;
                if self.trace {
                    println!("files drag cancelled");
                }
            }
        }
    }

    pub(super) fn finish_drop(&mut self, request: DropRequest, reply: file_operations::Reply) {
        let completed = reply.batch_done;
        let total = request.sources.len();
        let need_check = reply.outcome == Outcome::NeedsVerification;
        if !request.copy && self.browser.operation_dir.as_ref() == Some(&request.from) {
            for source in request.sources.iter().take(completed) {
                self.browser.record_departed(source);
            }
            if need_check && let Some(source) = request.sources.get(completed) {
                self.browser.invalidate_source(source);
            }
        }
        let displayed = self.browser.operation_dir.as_ref();
        let additions = reply
            .batch_published
            .into_iter()
            .filter(|item| Some(&item.destination) == displayed)
            .map(|item| item.entry)
            .collect();
        self.browser.record_copied_batch(additions);
        // A successful drop into a child/sidebar directory changes that
        // folder's metadata even if it is not the currently displayed
        // destination. Refresh the visible listing so a subsequent explicit
        // drag of that folder uses the newly observed stamp, not the stale
        // stamp from before the transfer. Keep unconfirmed sources invalidated.
        if completed > 0 && !need_check {
            self.browser.refresh_after_drag();
        }
        self.reset_transfer_view();
        self.reconcile_selection();
        self.set_scroll(self.scroll);
        self.mutation_notice = None;
        self.open_feedback = None;
        let partial = completed != total;
        let mut text = format!(
            "{}: {completed} из {total}",
            if request.copy {
                "Скопировано"
            } else {
                "Перемещено"
            }
        );
        if partial {
            text.push_str(match reply.outcome {
                Outcome::AlreadyExists => " · имя уже занято",
                Outcome::CrossDevice => " · другой диск",
                Outcome::DirectoryChanged | Outcome::SourceChanged => {
                    " · папка или файл изменились"
                }
                Outcome::PermissionDenied => " · нет доступа",
                Outcome::NeedsVerification => " · проверьте результат",
                Outcome::Unchanged => " · та же папка",
                _ => " · операция остановлена",
            });
        }
        self.copy_summary = Some((text, partial));
        self.dirty = true;
        self.finish_cross_mutation();
        if self.trace {
            println!(
                "files drag result confirmed={completed} total={total} outcome={:?}",
                reply.outcome
            );
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn threshold_requires_seven_logical_pixels_and_finite_motion() {
        assert!(!past_threshold((10., 10.), (12., 16.)));
        assert!(past_threshold((10., 10.), (17., 10.)));
        assert!(past_threshold((10., 10.), (15., 15.)));
        assert!(!past_threshold((10., 10.), (f64::NAN, 15.)));
    }
}
