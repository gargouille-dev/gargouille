//! What several modules' tests need: the fakes the app runs on, and driving its window.

mod app;
mod desktop;
mod frame;
mod inbox;
mod items;
mod llm;
mod review;
mod sessions;
mod settings;
mod source;
mod updates;
mod vault;
mod views;
mod window;

pub use self::app::*;
pub use self::desktop::*;
pub use self::frame::*;
pub use self::inbox::*;
pub use self::items::*;
pub use self::llm::*;
pub use self::review::*;
pub use self::sessions::*;
pub use self::settings::*;
pub use self::source::*;
pub use self::updates::*;
pub use self::vault::*;
pub use self::views::*;
pub use self::window::*;
