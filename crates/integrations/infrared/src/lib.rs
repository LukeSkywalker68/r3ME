//! Infrared for r3cui: a device that has no other way in. Its keys are learned from its own remote, held at a dock or a
//! blaster, and learned again whenever one does not take; the remote's own lamp, a dock or a blaster sends them.
//!
//! A TV box of channels can go by the codes that an activity of the original screen has for it instead (`Driver::activities`).
//!
//! What a key sends is kept as text (`r3cui_sdk::infrared::Code`): as the dock heard it, or as Pronto hex from a blaster.
//! The remote's own infrared comes from its core, which the app hands over (`Driver::infrared`); a Global Caché blaster is
//! spoken to directly, since the remote can send with one but not learn.

pub mod blaster;
pub mod burst;
pub mod driver;
pub mod local;
#[cfg(feature = "testing")]
pub mod testing;
mod through;
