//! The sleep timer: the film ends by itself after a while or with the episode, and if wanted the computer sleeps too.
use crate::player::Player;
use crate::settings::Settings;
use std::time::{Duration, Instant};

#[derive(Clone, Copy, PartialEq, Debug, Default)]
pub enum When {
    #[default]
    Off,
    At(Instant),
    /// With the film that is playing.
    End,
}

pub const MINUTES: [u64; 5] = [15, 30, 45, 60, 90];
/// The sound goes down over the last seconds.
const FADE: f32 = 12.0;
/// Time to change one's mind before the computer sleeps.
const GRACE: u64 = 30;

#[derive(Default)]
pub struct Sleep {
    pub when: When,
    /// The computer goes to sleep then.
    pub nap: Option<Instant>,
}

impl Sleep {
    pub fn set(&mut self, when: When, p: &mut Player) {
        (self.when, self.nap) = (when, None);
        p.fade = 1.0;
        p.last_one = when == When::End;
        p.say(match when {
            When::Off => "Sleep timer off".to_string(),
            When::At(_) => format!("Sleep timer: {} min", self.minutes()),
            When::End => "Sleep timer: until the end of this film".into(),
        });
    }

    pub fn left(&self) -> Option<Duration> {
        match self.when {
            When::At(t) => Some(t.saturating_duration_since(Instant::now())),
            _ => None,
        }
    }

    fn minutes(&self) -> u64 {
        self.left().map_or(0, |l| l.as_secs().div_ceil(60))
    }

    /// In a few words, for a button or a menu.
    pub fn short(&self) -> String {
        match self.when {
            When::Off => "Off".into(),
            When::At(_) => format!("{} min", self.minutes()),
            When::End => "Until the end".into(),
        }
    }

    /// One further, round and round, for the controller.
    pub fn turn(&mut self, d: i32, p: &mut Player) {
        let n = MINUTES.len() as i32 + 2;
        let now = match self.when {
            When::Off => 0,
            When::At(_) => 1 + MINUTES.iter().position(|m| *m >= self.minutes()).unwrap_or(MINUTES.len() - 1) as i32,
            When::End => n - 1,
        };
        let next = (now + d).rem_euclid(n);
        let when = if next == 0 { When::Off } else if next == n - 1 { When::End } else { after(MINUTES[next as usize - 1]) };
        self.set(when, p);
    }

    /// Something is to be shown that changes.
    pub fn close(&self) -> bool {
        self.nap.is_some() || self.left().is_some_and(|l| l < Duration::from_secs(60))
    }

    /// Looks whether it is time. Returns true when the computer should sleep now.
    pub fn step(&mut self, p: &mut Player, s: &Settings) -> bool {
        if !s.sleep_timer && (self.when != When::Off || self.nap.is_some()) {
            (self.when, self.nap, p.fade, p.last_one) = (When::Off, None, 1.0, false);
        }
        let over = match self.when {
            When::Off => false,
            When::End => std::mem::take(&mut p.ended),
            When::At(_) => {
                let left = self.left().unwrap_or_default().as_secs_f32();
                p.fade = (left / FADE).min(1.0);
                left <= 0.0
            }
        };
        if over {
            if p.media.is_some() {
                p.paused = true;
                p.update(s, 60.0, 1); // silent before the sound is turned up again
            }
            (self.when, p.fade, p.last_one) = (When::Off, 1.0, false);
            if s.sleep_pc {
                self.nap = Some(Instant::now() + Duration::from_secs(GRACE));
            } else {
                p.say("Sleep timer: good night. Your place is remembered.");
            }
        }
        if self.nap.is_some_and(|t| Instant::now() >= t) {
            self.nap = None;
            return true;
        }
        false
    }
}

pub fn after(minutes: u64) -> When {
    When::At(Instant::now() + Duration::from_secs(minutes * 60))
}

/// Windows lets only those send the computer to sleep who ask for the right to do it.
pub fn computer() {
    use windows::core::w;
    use windows::Win32::Foundation::{CloseHandle, HANDLE};
    use windows::Win32::Security::*;
    use windows::Win32::System::{Power::SetSuspendState, Threading::{GetCurrentProcess, OpenProcessToken}};
    unsafe {
        let mut token = HANDLE::default();
        if OpenProcessToken(GetCurrentProcess(), TOKEN_ADJUST_PRIVILEGES | TOKEN_QUERY, &mut token).is_ok() {
            let mut t = TOKEN_PRIVILEGES { PrivilegeCount: 1, ..Default::default() };
            t.Privileges[0].Attributes = SE_PRIVILEGE_ENABLED;
            if LookupPrivilegeValueW(None, w!("SeShutdownPrivilege"), &mut t.Privileges[0].Luid).is_ok() {
                let _ = AdjustTokenPrivileges(token, false, Some(&t), 0, None, None);
            }
            let _ = CloseHandle(token);
        }
        let _ = SetSuspendState(false, false, false);
    }
}
