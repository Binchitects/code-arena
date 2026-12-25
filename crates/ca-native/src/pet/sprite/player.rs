//! When which frame of a strip is shown: bouts of movement with a rest after each, and nothing at all once the
//! character has rested long enough. All of it is worked out from the strip, so one timer is armed at a time, and none
//! while the character stands.

use std::time::Duration;

use ca_pets::Play;
use ca_pets::state::State;

/// How much the character moves.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Motion {
    /// It stands in the one picture made for that.
    Still,
    /// It moves when its state changes and stands then: the system was not asked whether motion is reduced, or could
    /// not say.
    Once,
    Calm,
    Lively,
}

impl Motion {
    /// What `pet.motion` says, unless the window or the system asks for less. `system`: whether the system says that
    /// motion is reduced, where it says anything.
    pub fn of(setting: &str, window_still: bool, system: Option<bool>) -> Motion {
        match (setting, system) {
            _ if window_still => Motion::Still,
            ("still", _) | (_, Some(true)) => Motion::Still,
            (_, None) => Motion::Once,
            ("lively", _) => Motion::Lively,
            _ => Motion::Calm,
        }
    }

    /// The least a frame stays: five a second, or ten.
    fn least(self) -> u32 {
        if self == Motion::Lively { 100 } else { 200 }
    }

    /// How long a state that goes on moves at a time, and how long it rests after.
    fn bout(self) -> (u32, u32) {
        if self == Motion::Lively { (12_000, 3_000) } else { (5_000, 8_000) }
    }
}

/// What is known of the person's wish for less motion. `system`: what the system says, where it says anything.
/// `folder`: the workbench's own switch is set by the folder's settings file, which stands over the person's: what
/// they asked for is not known then, and that is as if nobody could be asked.
pub fn known(system: Option<bool>, folder: bool) -> Option<bool> {
    match system {
        Some(true) => Some(true),
        _ if folder => None,
        said => said,
    }
}

/// How many bouts there are in a state in which nothing happens: after them it stands until something does, and wakes
/// nobody through the night.
fn bouts(state: State) -> Option<u32> {
    match state {
        State::Idle => Some(12),
        State::Sleeping => Some(3),
        _ => None,
    }
}

/// A strip being played.
#[derive(Clone, Debug, PartialEq)]
pub struct Player {
    /// One bout: the frames in their order, and how long each stays.
    bout: Vec<(usize, u32)>,
    still: usize,
    /// How long it stands after a bout; none: for good.
    rest: Option<u32>,
    left: Option<u32>,
    /// The next frame of the bout.
    at: usize,
}

impl Player {
    pub fn new(ms: &[u32], play: Play, still: usize, state: State, motion: Motion) -> Player {
        let mut once: Vec<(usize, u32)> = Vec::new();
        for (i, ms) in ms.iter().copied().enumerate() {
            match once.last_mut() {
                // The one before has not been seen long enough: this one's time is added to its own.
                Some((_, stays)) if *stays < motion.least() => *stays += ms,
                _ => once.push((i, ms)),
            }
        }
        if let Some((_, stays)) = once.last_mut() {
            *stays = (*stays).max(motion.least());
        }
        let length: u32 = once.iter().map(|(_, ms)| ms).sum();
        let (moves, rests) = motion.bout();
        let times = if play == Play::Loop { (moves / length.max(1)).clamp(1, 100) } else { 1 };
        let bout = if motion == Motion::Still || ms.len() < 2 { Vec::new() } else { once.repeat(times as usize) };
        let rest = (play != Play::Once && motion != Motion::Once).then_some(rests);
        Player { bout, still, rest, left: bouts(state), at: 0 }
    }

    /// The frame to show now, and how long until this is asked again; none: it stands, and nothing need be asked.
    pub fn next(&mut self) -> (usize, Option<Duration>) {
        if let Some((frame, ms)) = self.bout.get(self.at) {
            self.at += 1;
            return (*frame, Some(Duration::from_millis(u64::from(*ms))));
        }
        self.at = 0;
        let more = self.left.is_none_or(|n| n > 1);
        self.left = self.left.map(|n| n.saturating_sub(1));
        let rest = self.rest.filter(|_| more && !self.bout.is_empty());
        (self.still, rest.map(|ms| Duration::from_millis(u64::from(ms))))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// All it shows until it stands for good, `most` steps at the most.
    fn run(p: &mut Player, most: usize) -> Vec<(usize, u64)> {
        let mut out = Vec::new();
        while out.len() < most {
            let (frame, wait) = p.next();
            out.push((frame, wait.map_or(0, |d| d.as_millis() as u64)));
            if wait.is_none() {
                break;
            }
        }
        out
    }

    #[test]
    fn the_least_motion_anyone_asks_for_is_had() {
        assert_eq!(Motion::of("lively", true, Some(false)), Motion::Still);
        assert_eq!(Motion::of("lively", false, Some(true)), Motion::Still);
        assert_eq!(Motion::of("still", false, Some(false)), Motion::Still);
        assert_eq!(Motion::of("lively", false, None), Motion::Once);
        assert_eq!(Motion::of("lively", false, Some(false)), Motion::Lively);
        assert_eq!(Motion::of("calm", false, Some(false)), Motion::Calm);
        // A folder's file that turns the workbench's switch back says nothing of what the person asked for.
        assert_eq!(Motion::of("lively", false, known(Some(false), true)), Motion::Once);
        assert_eq!(Motion::of("lively", false, known(Some(true), true)), Motion::Still);
        assert_eq!(Motion::of("lively", false, known(Some(false), false)), Motion::Lively);
        assert_eq!(known(None, false), None);
    }

    #[test]
    fn standing_still_is_one_frame_and_no_timer() {
        let mut p = Player::new(&[200, 200, 200], Play::Loop, 2, State::Working, Motion::Still);
        assert_eq!(run(&mut p, 9), [(2, 0)]);
        // A strip of one frame has nothing to play either.
        assert_eq!(run(&mut Player::new(&[200], Play::Loop, 0, State::Working, Motion::Lively), 9), [(0, 0)]);
    }

    #[test]
    fn played_once_it_stands_then_in_the_picture_made_for_that() {
        let mut p = Player::new(&[200, 300, 400], Play::Once, 1, State::Asks, Motion::Calm);
        assert_eq!(run(&mut p, 9), [(0, 200), (1, 300), (2, 400), (1, 0)]);
    }

    #[test]
    fn no_more_than_five_frames_a_second_calm_and_ten_lively() {
        let frames = |motion| run(&mut Player::new(&[100; 4], Play::Once, 0, State::Done, motion), 9);
        assert_eq!(frames(Motion::Calm), [(0, 200), (2, 200), (0, 0)]);
        assert_eq!(frames(Motion::Lively), [(0, 100), (1, 100), (2, 100), (3, 100), (0, 0)]);
    }

    #[test]
    fn work_goes_on_in_bouts_and_idling_ends_in_standing_for_good() {
        let mut p = Player::new(&[500, 500], Play::Loop, 0, State::Working, Motion::Calm);
        let steps = run(&mut p, 1000);
        assert_eq!(steps.len(), 1000, "as long as the work");
        assert_eq!(
            steps[..11].iter().map(|(_, ms)| *ms).collect::<Vec<_>>(),
            [500, 500, 500, 500, 500, 500, 500, 500, 500, 500, 8000]
        );
        let mut p = Player::new(&[500, 200], Play::Rest, 0, State::Sleeping, Motion::Calm);
        assert_eq!(run(&mut p, 1000).len(), 9, "three bouts of two frames, each with its rest");
        // Where the system does not say, only the change of state is played.
        let mut p = Player::new(&[500, 200], Play::Rest, 0, State::Idle, Motion::Once);
        assert_eq!(run(&mut p, 1000), [(0, 500), (1, 200), (0, 0)]);
    }
}
