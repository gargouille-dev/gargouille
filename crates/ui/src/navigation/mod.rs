//! How a user finds their way: tabs, the sidebar, toolbars, panels.

mod choosing;
mod found;
mod frame;
mod grouped;
mod list_box;
mod outline;
mod panel;
mod rail;
mod region_scroll;
mod selection_bar;
mod sidebar;
mod structure;
mod tabs;
mod title_bar;
mod tree;
mod view_switch;

pub use choosing::{Choice, ChosenChange, OptionFocus};
pub(crate) use found::Part;
pub use found::{Found, FoundPage, FoundState};
pub use frame::{AppFrame, Document, DocumentHead, SidePanel, SidePanelWidth};
pub use grouped::{GroupedList, ListGroup};
pub use list_box::{ListBox, ListOption, ListScroll};
pub(crate) use list_box::{offered_menu_keys, rows_scrollbar};
pub(crate) use outline::{Outline, Step};
pub use panel::PanelHeader;
pub use rail::{Rail, RailItem};
pub use region_scroll::RegionScroll;
pub use selection_bar::SelectionBar;
pub use sidebar::{Sidebar, SidebarGroup, SidebarItem};
pub use structure::{Breadcrumb, Collapsible, Resizable, StatusBar, Toolbar};
pub use tabs::{Tab, TabBar, TabVariant};
pub use title_bar::{TitleBar, TitleBarMode, WindowControlLabels};
pub use tree::{Tree, TreeEvent, TreeRow, TreeState};
pub use view_switch::ViewSwitch;
