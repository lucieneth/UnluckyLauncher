use gpui::{prelude::*, *};
use gpui_component::button::ButtonVariants;

use crate::component::controls::Button;
use crate::{icon::UnluckyIcon, root, ui::PageType};

/// Below this window width only the icon fits next to the other controls
const LABELS_MIN_WIDTH: Pixels = px(1240.);

/// Pages that list instances offer to import more of them in the title bar
#[derive(IntoElement)]
pub(crate) struct InstanceTools {
    /// The page that lists the instances, to go back to
    pub list_page: PageType,
}

impl RenderOnce for InstanceTools {
    fn render(self, window: &mut Window, _: &mut App) -> impl IntoElement {
        let show_label = window.viewport_size().width >= LABELS_MIN_WIDTH;
        let label = t::import::label();
        Button::new("import-instances")
            .ghost()
            .icon(UnluckyIcon::Download)
            .when_else(show_label, |this| this.label(label), |this| this.tooltip(label))
            .on_click(move |_, window, cx| root::switch_page(PageType::Import, std::slice::from_ref(&self.list_page), window, cx))
    }
}
