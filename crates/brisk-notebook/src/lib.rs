//! Jupyter notebooks: the `.ipynb` file ([`model`]), what Brisk draws of cell outputs
//! ([`output`]) and the kernel cells run in ([`kernel`]).

pub mod kernel;
pub mod model;
pub mod output;

pub use kernel::{Event, Kernel};
pub use model::{Cell, CellKind, Notebook};
pub use output::Shown;
