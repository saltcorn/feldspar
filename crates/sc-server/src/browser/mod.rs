//! The headless browser behind the coding agent's `view_app` (TODO §7b) and
//! the checklists' `browser.*` steps (TODO-checklists C2), and `pdf.render`'s
//! renderer (TODO-pdf §7).
//!
//! - [`detect`] finds the binary at boot.
//! - [`snapshot`] renders a page's accessibility tree for the model.
//! - `keys` makes the events of a pressed key or chord.
//! - [`locate`] finds the elements a stable locator names in that tree.

mod detect;
mod driver;
mod keys;
pub mod locate;
pub mod snapshot;

pub use driver::{ChromiumDriver, DriverConfig, install_pdf_renderer};

pub use detect::{BROWSER_NAMES, check_browser_sandbox, detect_browser};
