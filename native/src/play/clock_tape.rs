//! The work a played place's clocks took in (the emulator's clock tape: the work charged to the work clock at each of its
//! readings), kept with the run's input log and given back by a profile's replay. Every clock a script reads (`os.clock`,
//! `elapsedTime`, `tick`, `os.time` / `DateTime.now`, `GetServerTimeNow`, `wait`'s and `delay`'s), a frame's stretch, the
//! Heartbeat's and the other steps' dt and when a wait ends follow from it; the window's own engine calls between frames,
//! and a warm cache, make a replay's own work differ, so without it the replay's clocks differ in their last bits (and
//! a GUI slid by them); given back, they are the run's.
//!
//! Each logged frame keeps both sides' amounts (`[client, server]`) in order, as the differences of their f64 bit
//! patterns, the first from 0: exact, and mostly zeros. The place's opening (its mount and fast boot) keeps its own
//! ([`super::profile::Segment::open_clocks`]).
//!
//! `R_INTERFACE_PLAY_CLOCKS=0`: none kept. A replay that reads its clocks more or fewer times than the run in a frame names that
//! frame ([`Play::clock_difference`]).

use std::rc::Rc;

use crate::engine::{ClockTapeStart, Engine, scheduler::ClockTape};

use super::Play;

/// A frame's clock work, the client's then the server's, bit-delta encoded ([`encode`])
pub type Sides = [Vec<i64>; 2];

/// Whether a window keeps its clocks (`R_INTERFACE_PLAY_CLOCKS=0`: no)
pub fn enabled() -> bool {
    std::env::var("R_INTERFACE_PLAY_CLOCKS").as_deref() != Ok("0")
}

/// No reads on either side (a logged frame leaves its clocks out then)
pub fn is_empty(sides: &Sides) -> bool {
    sides.iter().all(Vec::is_empty)
}

/// The values as differences of their bit patterns, the first from 0
pub fn encode(values: &[f64]) -> Vec<i64> {
    let mut last = 0u64;
    values
        .iter()
        .map(|value| {
            let bits = value.to_bits();
            let delta = bits.wrapping_sub(last) as i64;
            last = bits;
            delta
        })
        .collect()
}

/// [`encode`]'s values again, bit for bit
pub fn decode(deltas: &[i64]) -> Vec<f64> {
    let mut last = 0u64;
    deltas
        .iter()
        .map(|delta| {
            last = last.wrapping_add(*delta as u64);
            f64::from_bits(last)
        })
        .collect()
}

/// How a place's engines start their tapes: keeping their reads, or (`given`, a replay) giving back the run's reads of its
/// opening
pub fn start(given: Option<&Sides>) -> ClockTapeStart {
    match given {
        Some([client, server]) => ClockTapeStart::Replay { client: decode(client), server: decode(server) },
        None if enabled() => ClockTapeStart::Record,
        None => ClockTapeStart::Off,
    }
}

impl Play {
    /// The client's engine and the loopback server's
    fn clock_engines(&self) -> [Option<Rc<Engine>>; 2] {
        [Some(self.host.engine.clone()), self.host.engine.peer_server().map(|(_, engine)| engine)]
    }

    /// The reads since the last take, both sides', kept (a run); in a replay, whether the reads given matched the reads made
    /// ([`Play::clock_difference`])
    pub(super) fn take_clocks(&mut self) -> Sides {
        let mut sides = Sides::default();
        for (index, engine) in self.clock_engines().into_iter().enumerate() {
            let Some(engine) = engine else { continue };
            let (left, short) = {
                let mut state = engine.state.borrow_mut();
                let short = std::mem::take(&mut state.sched.clock_tape_short);
                match &mut state.sched.clock_tape {
                    ClockTape::Record(values) => {
                        sides[index] = encode(&std::mem::take(values));
                        (0, short)
                    }
                    ClockTape::Replay(values) => {
                        let left = values.len();
                        values.clear();
                        (left, short)
                    }
                    ClockTape::Off => (0, 0),
                }
            };
            if (left > 0 || short > 0) && self.clock_difference.is_none() {
                let side = if index == 0 { "the client" } else { "the server" };
                self.clock_difference = Some(if short > 0 {
                    format!("{side} read its clocks {short} more times than the run did")
                } else {
                    format!("{side} read its clocks {left} fewer times than the run did")
                });
            }
        }
        sides
    }

    /// A replayed frame's reads, given to both sides before it steps (its evals and input included)
    pub fn give_clocks(&mut self, sides: &Sides) {
        for (index, engine) in self.clock_engines().into_iter().enumerate() {
            if let Some(engine) = engine {
                engine.state.borrow_mut().sched.clock_tape = ClockTape::Replay(decode(&sides[index]).into());
            }
        }
    }

    /// The first difference between the clock reads given back and those made, since the last asked
    pub fn clock_difference(&mut self) -> Option<String> {
        self.clock_difference.take()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_encoding_keeps_every_bit() {
        let values = [0.0, 1.5, 1.5000000000000002, 1.4, -3.25, f64::MAX, 1796720400.123];
        let deltas = encode(&values);
        assert_eq!(decode(&deltas).iter().map(|value| value.to_bits()).collect::<Vec<_>>(), values.iter().map(|value| value.to_bits()).collect::<Vec<_>>());
        // (a clock that moves little takes little room)
        let clock = encode(&[12.5, 12.5, 12.500001]);
        assert_eq!(clock[1], 0);
        assert!(clock[2].abs() < 1 << 33, "{clock:?}");
    }

    #[test]
    fn a_replay_starts_from_the_runs_opening() {
        let sides: Sides = [encode(&[1.0, 2.0]), encode(&[3.0])];
        assert_eq!(start(Some(&sides)), ClockTapeStart::Replay { client: vec![1.0, 2.0], server: vec![3.0] });
    }
}
