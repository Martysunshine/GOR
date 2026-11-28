//! Pause, resume, single step and per-frame stepping over an [`Engine`].
//!
//! Pausing changes only *when* ticks are computed, never *what* they contain,
//! and is never written to the event log (decision D-12). The same manifest
//! therefore gives the same events and recording however it is driven.

use crate::engine::Engine;
use crate::error::SimError;

/// Drives an [`Engine`]. Starts paused.
#[derive(Debug)]
pub struct RunController {
    engine: Engine,
    paused: bool,
}

impl RunController {
    /// Wrap `engine`, paused at whatever tick it is on (tick 0 for a new engine).
    pub fn new(engine: Engine) -> Self {
        Self { engine, paused: true }
    }

    pub fn engine(&self) -> &Engine {
        &self.engine
    }

    /// Stop the run early (see [`Engine::stop_early`]).
    pub fn stop_early(&mut self) {
        self.engine.stop_early();
    }

    pub fn is_paused(&self) -> bool {
        self.paused
    }

    pub fn pause(&mut self) {
        self.paused = true;
    }

    pub fn resume(&mut self) {
        self.paused = false;
    }

    /// Advance exactly one tick, whether paused or not. `false` if the run is finished.
    pub fn step(&mut self) -> bool {
        self.engine.advance().is_ok()
    }

    /// One display frame: unless paused, advance up to `ticks_per_frame` ticks
    /// (fewer if the run finishes). Returns how many ticks were advanced.
    /// Playback speed is only this number; it never changes a tick's content.
    pub fn frame(&mut self, ticks_per_frame: u32) -> u32 {
        if self.paused {
            return 0;
        }
        let mut advanced = 0;
        while advanced < ticks_per_frame && self.engine.advance().is_ok() {
            advanced += 1;
        }
        advanced
    }

    /// Rebuild the engine from the same manifest: tick 0, paused.
    pub fn reset(&mut self) -> Result<(), SimError> {
        self.engine = self.engine.restarted()?;
        self.paused = true;
        Ok(())
    }

    /// Give the engine back.
    pub fn into_engine(self) -> Engine {
        self.engine
    }
}
