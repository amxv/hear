//! What the reader makes of time in which nothing, or only digital silence,
//! arrives: silence once a check confirmed it, as the idle rule of
//! [`crate::session`] demands.

use std::cell::Cell;
use std::sync::mpsc::{Receiver, sync_channel};
use std::sync::{Arc, Weak};
use std::time::{Duration, Instant};

use super::reader::Gap;
use crate::error::{HearError, Result};

/// How far delivery may fall behind the clock before the source counts as idle.
/// Longer than any buffer of the three audio systems.
pub(super) const IDLE_AFTER: Duration = Duration::from_millis(200);
/// Idle time left undelivered for audio that is already on its way.
const IDLE_MARGIN: Duration = Duration::from_millis(50);
/// How often a quiet target is checked at first. A check asks the system about
/// every running process, so the longer the target is quiet, the rarer they get.
/// Silence waits for them, so none comes later than this or [`PATIENCE`] says.
const CHECK_INTERVAL: Duration = Duration::from_millis(250);
/// The longest time between two checks.
pub(super) const LONGEST_INTERVAL: Duration = Duration::from_secs(1);
/// The part of the quiet time so far that may pass until the next check.
const PATIENCE: u32 = 8;
/// How long a target may look busy without delivering anything. A player that
/// has just started needs a moment.
const DOUBT_LIMIT: Duration = Duration::from_millis(500);

/// Confirms that a target still exists and its audio service answers. It may
/// take long.
pub(super) type Alive = Arc<dyn Fn() -> Result<()> + Send + Sync>;

/// Confirms that a target from which no sound comes is really silent. It runs on
/// a thread of its own.
pub(super) type Check = Arc<dyn Fn(&Doubt) -> Result<()> + Send + Sync>;

/// What a [`Check`] is asked about.
pub(super) struct Doubt {
    /// Digital silence arrives, not nothing at all.
    #[cfg_attr(not(target_os = "macos"), allow(dead_code))]
    pub zeros: bool,
    /// When the last sound arrived, or the session began.
    #[cfg_attr(not(target_os = "macos"), allow(dead_code))]
    pub last_sound: Instant,
    /// Gone when nobody waits for the answer any more.
    asked: Weak<()>,
    remains: Cell<bool>,
}

impl Doubt {
    /// Says that the target is alive and may still be playing. Nothing is then
    /// confirmed as silence.
    #[cfg_attr(not(target_os = "linux"), allow(dead_code))]
    pub(super) fn remain(&self) {
        self.remains.set(true);
    }

    /// Something else arrived meanwhile, so the answer is not needed.
    #[cfg_attr(not(target_os = "macos"), allow(dead_code))]
    pub(super) fn is_settled(&self) -> bool {
        self.asked.strong_count() == 0
    }
}
/// Silence that a check confirmed, in frames.
#[derive(Default)]
pub(super) struct Confirmed {
    /// Frames that were held back.
    pub held: u64,
    /// Frames for time in which nothing arrived.
    pub idle: u64,
}

/// A check in progress.
struct Pending {
    started: Instant,
    /// Whether nothing at all arrived when it started. Frames end such a check.
    about_idle: bool,
    /// Frames held back when it started, which it can confirm.
    held: u64,
    /// Whether the target is certainly quiet.
    answer: Receiver<Result<bool>>,
    _asked: Arc<()>,
}

/// Decides how many frames of silence stand for time in which a live target
/// delivered nothing, and confirms silence that was held back.
pub(super) struct Idle {
    rate: u32,
    /// The moment of frame zero.
    origin: Instant,
    last_sound: Instant,
    check: Check,
    /// Set while the source counts as idle.
    pub idle: bool,
    /// Set once a check found the target alive in this idle time. Before that,
    /// hear itself may have been held up while the source played.
    pub confirmed: bool,
    /// Since when the checks cannot say that the target is quiet.
    doubted: Option<Instant>,
    /// Set while hear cannot vouch for time that has not been delivered yet,
    /// because it was held up itself.
    pub unwatched: bool,
    next_check: Instant,
    pending: Option<Pending>,
}

impl Idle {
    pub(super) fn new(rate: u32, check: Check) -> Self {
        let now = Instant::now();
        Idle {
            rate,
            origin: now,
            last_sound: now,
            check,
            idle: false,
            confirmed: false,
            doubted: None,
            unwatched: false,
            next_check: now,
            pending: None,
        }
    }

    /// How long the next check may wait. A target in doubt is soon asked again.
    pub(super) fn interval(&self, now: Instant) -> Duration {
        if self.doubted.is_some() {
            return CHECK_INTERVAL;
        }
        let quiet = now.saturating_duration_since(self.last_sound);
        (quiet / PATIENCE).clamp(CHECK_INTERVAL, LONGEST_INTERVAL)
    }

    /// hear itself was held up just now. What the target played meanwhile is not
    /// known, and a check that began before cannot tell.
    pub(super) fn held_up(&mut self) {
        self.unwatched = true;
        self.pending = None;
        // A check vouches for the time until shortly before it began.
        self.next_check = Instant::now() + IDLE_MARGIN;
    }

    /// Something else than silence was delivered for what a check is asked about.
    pub(super) fn forget_check(&mut self) {
        self.pending = None;
    }

    /// Audio arrived up to `position`. Queues may still hold some from before hear
    /// was held up, so only what has caught up with the clock ends the doubt.
    pub(super) fn arrived(&mut self, position: u64) {
        self.unwatched &= self.behind(Instant::now(), position) >= self.limit();
    }

    /// The delay after which the source counts as idle, in frames.
    fn limit(&self) -> u64 {
        (IDLE_AFTER.as_secs_f64() * f64::from(self.rate)) as u64
    }

    /// Frames missing between `position` and the clock at `moment`.
    fn behind(&self, moment: Instant, position: u64) -> u64 {
        let elapsed = moment.saturating_duration_since(self.origin);
        ((elapsed.as_secs_f64() * f64::from(self.rate)) as u64).saturating_sub(position)
    }

    /// Audio arrived. It proves the target alive, so the rest of an idle time
    /// before it is silence, unless the checks doubted that for long. `None` when
    /// the source was not idle.
    pub(super) fn resumed(&mut self, frames: u64, position: u64) -> Option<Gap> {
        self.pending = None;
        self.last_sound = Instant::now();
        let doubted = self.doubted;
        match self.interrupted(frames, position)? {
            Gap::Silence(missing)
                if missing > 0 && doubted.is_some_and(|since| since.elapsed() >= DOUBT_LIMIT) =>
            {
                Some(Gap::Lost(missing))
            }
            gap => Some(gap),
        }
    }

    /// Frames arrived that prove nothing. Returns the idle time before them.
    pub(super) fn interrupted(&mut self, frames: u64, position: u64) -> Option<Gap> {
        self.confirmed = false;
        self.doubted = None;
        if !std::mem::take(&mut self.idle) {
            return None;
        }
        // A check in progress was asked about a source that delivers nothing.
        self.pending = None;
        let missing = self.behind(Instant::now(), position + frames);
        Some(Gap::Silence(missing))
    }

    /// No audio arrived after `position` except `held` frames held back. Returns
    /// the silence confirmed since the last call, or why the target is gone.
    pub(super) fn waiting(&mut self, position: u64, held: u64) -> Result<Confirmed> {
        let now = Instant::now();
        let limit = self.limit();
        if !self.idle && self.behind(now, position + held) >= limit {
            self.idle = true;
            if !self.unwatched {
                self.next_check = now;
            }
        }
        if let Some(pending) = &self.pending
            && let Ok(result) = pending.answer.try_recv()
        {
            let Pending {
                started,
                about_idle,
                held,
                ..
            } = *pending;
            self.pending = None;
            if !result? {
                self.doubted.get_or_insert(now);
                return Ok(Confirmed::default());
            }
            self.doubted = None;
            self.confirmed |= about_idle;
            let until = started.checked_sub(IDLE_MARGIN).unwrap_or(started);
            return Ok(Confirmed {
                held,
                idle: if about_idle {
                    self.behind(until, position + held)
                } else {
                    0
                },
            });
        }
        if !self.idle && held < limit {
            return Ok(Confirmed::default());
        }
        if self.pending.is_none() && now >= self.next_check {
            self.next_check = now + self.interval(now);
            let (sender, answer) = sync_channel(1);
            let check = Arc::clone(&self.check);
            let asked = Arc::new(());
            let doubt = Doubt {
                zeros: !self.idle,
                last_sound: self.last_sound,
                asked: Arc::downgrade(&asked),
                remains: Cell::new(false),
            };
            std::thread::Builder::new()
                .name("hear-check".to_owned())
                .spawn(move || {
                    let _ = sender.send(check(&doubt).map(|()| !doubt.remains.get()));
                })
                .map_err(|error| HearError::io("Cannot check the source", &error))?;
            self.pending = Some(Pending {
                started: now,
                about_idle: self.idle,
                held,
                answer,
                _asked: asked,
            });
        }
        Ok(Confirmed::default())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn checks_get_rarer_the_longer_a_target_is_quiet() {
        let mut idle = Idle::new(1000, Arc::new(|_| Ok(())));
        let after = |idle: &Idle, seconds| {
            let interval = idle.interval(idle.last_sound + Duration::from_secs(seconds));
            interval.as_millis()
        };
        assert_eq!(
            [0, 2, 4, 8, 600].map(|s| after(&idle, s)),
            [250, 250, 500, 1000, 1000]
        );
        idle.doubted = Some(Instant::now());
        assert_eq!(after(&idle, 600), 250);
    }
}
