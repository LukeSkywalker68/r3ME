//! Activities for r3cui: the ones the user set up in the remote's own web configurator, for its original screen. The
//! remote's core still keeps them and runs their steps, which the app hands over (`Driver::activities`); here they are
//! inputs to pick, and power to turn them off.

mod board;
pub mod driver;
mod playing;
#[cfg(feature = "testing")]
pub mod testing;
