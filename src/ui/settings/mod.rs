//! Settings-window building blocks: rows, groups, pages, navigation and validation.

mod editing;
mod group;
mod links;
mod navigation;
mod page;
mod preview;
mod row;
mod validation;
mod window;

pub use group::*;
pub use links::*;
pub use navigation::*;
pub use page::*;
pub use preview::*;
pub use row::*;
pub use validation::*;
pub use window::*;

mod shortcut;
pub use shortcut::*;
