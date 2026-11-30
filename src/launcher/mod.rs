//! Canoe's application launcher, `canoe --launcher`.
//!
//! It runs in a process of its own, as a client of the compositor like any
//! other launcher, so that reading desktop entries and icons, which any
//! program the user installs can provide, happens outside the compositor.

pub mod apps;
pub mod launch;
pub mod matcher;
pub mod model;
pub mod view;
