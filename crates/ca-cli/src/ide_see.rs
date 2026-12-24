//! One window the person chooses, looked at when they ask: its picture shown to them before it is sent. Nothing here
//! yet, and no message is taken; its messages begin with `see_`.
//!
//! One of the IDE's areas: `ide_ext` says how an area joins the driver.

use crate::ide_ext::Area;

/// This area in the driver.
pub struct Here;

impl Area for Here {}
