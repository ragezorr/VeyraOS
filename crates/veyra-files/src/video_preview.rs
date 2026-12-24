//! Explicit Quick Look video: bounded decoder segments, monotonic presentation,
//! optional local PCM output, cancellable seeks. No idle playback or unbounded
//! media process. The selected source's observed identity is checked by worker.
use super::*;
use crate::video_audio::AudioSink;
use std::{
    collections::VecDeque,
    time::{Duration, Instant},
};

struct Frame {
    image: tiny_skia::Pixmap,
    position_ms: u32,
    segment_has_next: bool,
    pcm: Vec<u8>,
}

#[derive(Default)]
pub(super) struct Playback {
    pub playing: bool,
    pub muted: bool,
    pub audio_failed: bool,
    pending: bool,
    ended: bool,
    resume_on_seek: bool,
    pub scrub: Option<(u16, bool)>,
    frames: VecDeque<Frame>,
    next_ms: Option<u32>,
    deadline: Option<Instant>,
    interval: Duration,
    audio: Option<AudioSink>,
}

impl App {
    pub(super) fn stop_video_preview(&mut self) {
        let muted = self.video_playback.muted;
        if self.video_playback.playing
            || self.video_playback.pending
            || self.video_playback.resume_on_seek
        {
            if let Some(worker) = self.preview_worker.as_ref() {
                worker.cancel_pending();
            }
            self.preview_generation = self.preview_generation.wrapping_add(1);
            self.dirty = true;
        }
        // Dropping the sink cancels and reaps its one local playback helper.
        self.video_playback = Playback {
            muted,
            ..Default::default()
        };
    }

    pub(super) fn toggle_video_preview(&mut self) {
        if self.video_playback.playing {
            self.stop_video_preview();
            if self.trace {
                println!("files video paused");
            }
            return;
        }
        let Some(preview::PreviewContent::Video {
            position_ms, info, ..
        }) = self.quicklook.as_ref()
        else {
            return;
        };
        let start = if self.video_playback.ended
            || info
                .duration_ms
                .is_some_and(|duration| *position_ms >= duration)
        {
            0
        } else {
            *position_ms
        };
        let muted = self.video_playback.muted;
        self.video_playback = Playback {
            playing: true,
            muted,
            ..Default::default()
        };
        self.request_video_segment(start);
        self.dirty = true;
        if self.trace && self.video_playback.playing {
            println!("files video playing second={}", start / 1000);
            println!("files video playing ms={start} muted={muted}");
        }
    }

    pub(super) fn toggle_video_mute(&mut self) {
        if !matches!(self.quicklook, Some(preview::PreviewContent::Video{info,..}) if info.audio) {
            return;
        }
        let was_playing = self.video_playback.playing;
        let muted = !self.video_playback.muted;
        self.stop_video_preview();
        self.video_playback.muted = muted;
        self.dirty = true;
        if self.trace {
            println!("files video muted={muted}");
        }
        // A new segment starts from the currently displayed real timestamp;
        // old PCM and buffered frames cannot leak across a mute transition.
        if was_playing {
            self.toggle_video_preview();
        }
    }

    pub(super) fn seek_video_fraction(&mut self, fraction: u16) {
        let Some(preview::PreviewContent::Video { info, .. }) = self.quicklook.as_ref() else {
            return;
        };
        let Some(duration) = info.duration_ms else {
            return;
        };
        let target = ((u64::from(duration) * u64::from(fraction.min(1000))) / 1000) as u32;
        self.seek_video_to(target, None);
    }

    pub(super) fn begin_video_scrub(&mut self, fraction: u16) {
        if !matches!(self.quicklook,Some(preview::PreviewContent::Video{info,..}) if info.duration_ms.is_some())
        {
            return;
        }
        let resume = self.video_playback.playing;
        self.stop_video_preview();
        self.video_playback.scrub = Some((fraction.min(1000), resume));
        self.dirty = true;
    }
    pub(super) fn update_video_scrub(&mut self, fraction: u16) {
        if let Some((value, _)) = self.video_playback.scrub.as_mut() {
            *value = fraction.min(1000);
            self.dirty = true;
        }
    }
    pub(super) fn finish_video_scrub(&mut self) {
        let Some((fraction, resume)) = self.video_playback.scrub.take() else {
            return;
        };
        if let Some(preview::PreviewContent::Video { info, .. }) = self.quicklook.as_ref() {
            if let Some(duration) = info.duration_ms {
                let target = (u64::from(duration) * u64::from(fraction) / 1000) as u32;
                self.seek_video_to(target, Some(resume));
            }
        }
        self.dirty = true;
    }
    pub(super) fn cancel_video_scrub(&mut self) {
        if let Some((_, resume)) = self.video_playback.scrub.take() {
            if resume {
                self.toggle_video_preview();
            }
            self.dirty = true;
        }
    }

    pub(super) fn step_video_seek(&mut self, next: bool) {
        let Some(preview::PreviewContent::Video {
            position_ms,
            has_next,
            ..
        }) = self.quicklook.as_ref()
        else {
            return;
        };
        let step = preview::VIDEO_STEP * 1000;
        if next && !*has_next {
            return;
        }
        let target = if next {
            position_ms.saturating_add(step)
        } else {
            position_ms.saturating_sub(step)
        };
        self.seek_video_to(target, None);
    }

    fn observed_video(&self) -> Option<(file_operations::Directory, file_operations::Source)> {
        let index = self
            .preview
            .filter(|i| !self.details && self.quick_look_indices().contains(i))?;
        self.browser
            .operation_dir
            .clone()
            .zip(self.browser.entries.get(index)?.source.clone())
    }

    fn seek_video_to(&mut self, mut target: u32, resume_override: Option<bool>) {
        let Some(preview::PreviewContent::Video { info, .. }) = self.quicklook.as_ref() else {
            return;
        };
        let info = *info;
        let resume = resume_override.unwrap_or(self.video_playback.playing);
        // A duration is the end boundary, not necessarily a frame timestamp;
        // seek to the last representable interval rather than past EOF.
        if let Some(duration) = info.duration_ms {
            let interval = 1000u32.div_ceil(info.fps.max(1));
            target = target.min(duration.saturating_sub(interval.max(1)));
        }
        target = target.min(preview::VIDEO_MAX_MS);
        let Some((directory, source)) = self.observed_video() else {
            return;
        };
        self.stop_video_preview();
        if let Some(worker) = self.preview_worker.as_ref() {
            self.preview_generation = self.preview_generation.wrapping_add(1);
            worker.request_video_seek(self.preview_generation, directory, source, target, info);
            self.video_playback.resume_on_seek = resume;
            self.set_preview_content(preview::PreviewContent::Loading);
            if self.trace {
                println!("files video seek ms={target}");
            }
        }
    }

    fn request_video_segment(&mut self, position_ms: u32) {
        let Some(preview::PreviewContent::Video { info, .. }) = self.quicklook.as_ref() else {
            self.stop_video_preview();
            return;
        };
        let mut info = *info;
        // Repeat actual decoded samples for very low-frame-rate sources so
        // audio is fed in <=125ms chunks. Higher rates stay near source rate
        // rounded/capped at 24 to bound memory and CPU.
        info.fps = info.fps.clamp(8, preview::MAX_MOTION_FPS);
        if let Some((worker, (directory, source))) =
            self.preview_worker.as_ref().zip(self.observed_video())
        {
            self.preview_generation = self.preview_generation.wrapping_add(1);
            worker.request_motion_at(
                self.preview_generation,
                directory,
                source,
                position_ms,
                info,
                !self.video_playback.muted && !self.video_playback.audio_failed,
            );
            self.video_playback.pending = true;
        } else {
            self.stop_video_preview();
        }
    }

    pub(super) fn receive_preview_content(&mut self, content: preview::PreviewContent) {
        if self.video_playback.playing && self.video_playback.pending {
            self.video_playback.pending = false;
            let preview::PreviewContent::Video {
                motion: Some(motion),
                has_next,
                info,
                ..
            } = content
            else {
                self.stop_video_preview();
                if self.trace {
                    println!("files video unavailable");
                }
                return;
            };
            if motion.frames.is_empty()
                || motion.frames.len() > 24
                || !(8..=24).contains(&motion.fps)
                || motion.next_ms.is_some_and(|ms| ms <= motion.start_ms)
                || self.video_playback.frames.len() + motion.frames.len() > 36
                || motion.pcm.len() > 384_000
                || motion.pcm.len() % preview::AUDIO_STRIDE != 0
            {
                self.stop_video_preview();
                return;
            }
            let start = motion.start_ms;
            let count = motion.frames.len();
            let fps = motion.fps;
            let was_empty = self.video_playback.frames.is_empty();
            self.video_playback.interval = Duration::from_nanos(1_000_000_000 / u64::from(fps));
            self.video_playback.next_ms = motion.next_ms;
            let pcm = motion.pcm;
            if self.trace && !pcm.is_empty() {
                println!("files video audio pcm_bytes={}", pcm.len());
            }
            if info.audio
                && !self.video_playback.muted
                && !self.video_playback.audio_failed
                && pcm.is_empty()
            {
                self.video_playback.audio_failed = true;
                self.video_playback.audio = None;
                if self.trace {
                    println!("files video audio unavailable");
                }
            }
            self.video_playback
                .frames
                .extend(motion.frames.into_iter().enumerate().map(|(i, image)| {
                    let sample = |n: usize| {
                        ((n * preview::AUDIO_RATE as usize) / fps as usize) * preview::AUDIO_STRIDE
                    };
                    let from = sample(i).min(pcm.len());
                    let until = sample(i + 1).min(pcm.len());
                    Frame {
                        image,
                        position_ms: start.saturating_add((i as u32) * 1000 / fps),
                        segment_has_next: has_next,
                        pcm: pcm[from..until].to_vec(),
                    }
                }));
            if was_empty {
                self.video_playback.deadline = Some(Instant::now());
            }
            if self.trace {
                println!(
                    "files video segment second={} frames={count} fps={fps}",
                    start / 1000
                );
                println!("files video segment ms={start}");
            }
            self.dirty = true;
            return;
        }
        let resume = std::mem::take(&mut self.video_playback.resume_on_seek);
        self.set_preview_content(content);
        if resume && matches!(self.quicklook, Some(preview::PreviewContent::Video { .. })) {
            self.toggle_video_preview();
        }
    }

    pub(super) fn video_preview_timeout(&self) -> i32 {
        if !self.video_playback.playing
            || (self.video_playback.frames.is_empty() && self.video_playback.pending)
        {
            return -1;
        }
        let Some(deadline) = self.video_playback.deadline else {
            return -1;
        };
        let time = deadline.saturating_duration_since(Instant::now());
        if time.is_zero() {
            0
        } else {
            (time.as_millis() + 1).min(i32::MAX as u128) as i32
        }
    }

    pub(super) fn drive_video_preview(&mut self) {
        if !self.video_playback.playing {
            return;
        }
        if !self.focused || self.preview.is_none() || self.details || self.lifecycle.is_closed() {
            self.stop_video_preview();
            return;
        }
        let state = &mut self.video_playback;
        if !state.frames.is_empty() {
            let now = Instant::now();
            let mut deadline = state.deadline.unwrap_or(now);
            if now >= deadline {
                while state.frames.len() > 1 && deadline + state.interval <= now {
                    // Late video frames and their matching PCM are dropped
                    // together, never replayed out of sync.
                    state.frames.pop_front();
                    deadline += state.interval;
                }
                if let Some(frame) = state.frames.pop_front() {
                    if !state.muted && !state.audio_failed && !frame.pcm.is_empty() {
                        if state.audio.is_none() {
                            state.audio = AudioSink::start();
                        }
                        if !state
                            .audio
                            .as_ref()
                            .is_some_and(|sink| sink.submit(frame.pcm))
                        {
                            state.audio = None;
                            state.audio_failed = true;
                            if self.trace {
                                println!("files video audio output unavailable");
                            }
                        }
                    }
                    if let Some(preview::PreviewContent::Video {
                        image,
                        second,
                        position_ms,
                        has_next,
                        info,
                        ..
                    }) = self.quicklook.as_mut()
                    {
                        let advanced = *second != frame.position_ms / 1000;
                        *image = frame.image;
                        *position_ms = frame.position_ms;
                        *second = frame.position_ms / 1000;
                        *has_next = info.duration_ms.map_or(frame.segment_has_next, |d| {
                            frame.position_ms.saturating_add(preview::VIDEO_STEP * 1000) < d
                        });
                        if self.trace && advanced {
                            println!("files video frame second={}", *second);
                        }
                        self.dirty = true;
                    }
                    state.deadline = Some(deadline + state.interval);
                }
            }
        }
        // Prefetch up to half a second ahead. Each request/source is pinned;
        // one request in flight and at most 36 queued frames across segments.
        if state.frames.len() <= 12 && !state.pending {
            if let Some(next) = state.next_ms.take() {
                self.request_video_segment(next);
            } else if state.frames.is_empty()
                && state.deadline.is_none_or(|due| Instant::now() >= due)
            {
                state.playing = false;
                state.ended = true;
                state.deadline = None;
                state.audio = None;
                if let Some(preview::PreviewContent::Video {
                    position_ms,
                    second,
                    info,
                    ..
                }) = self.quicklook.as_mut()
                {
                    if let Some(duration) = info.duration_ms {
                        *position_ms = duration;
                        *second = duration / 1000;
                    }
                }
                self.dirty = true;
                if self.trace {
                    println!("files video ended");
                }
            }
        }
    }
}
