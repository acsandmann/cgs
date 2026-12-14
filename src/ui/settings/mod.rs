//! Settings-window building blocks: rows, groups, pages, navigation and validation.

mod editing;
mod group;
mod navigation;
mod page;
mod row;
mod validation;
mod window;

pub use group::*;
pub use navigation::*;
pub use page::*;
pub use row::*;
pub use validation::*;
pub use window::*;

mod shortcut;
pub use shortcut::*;
