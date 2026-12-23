use gpui::{prelude::*, *};
use gpui_component::{button::{Button, ButtonVariants}, h_flex};

use crate::{icon::UnluckyIcon, root, ui::PageType};

/// Below this window width only the icons fit next to the other controls
const LABELS_MIN_WIDTH: Pixels = px(1240.);

/// Import and syncing work on instances, so the pages that list instances offer them in the title bar
#[derive(IntoElement)]
pub(crate) struct InstanceTools {
    /// The page that lists the instances, to go back to
    pub list_page: PageType,
}

impl RenderOnce for InstanceTools {
    fn render(self, window: &mut Window, _: &mut App) -> impl IntoElement {
        let show_labels = window.viewport_size().width >= LABELS_MIN_WIDTH;
        let tool = |id: &'static str, icon: UnluckyIcon, label: &'static str, page: PageType| {
            let list_page = self.list_page.clone();
            Button::new(id)
                .ghost()
                .icon(icon)
                .when_else(show_labels, |this| this.label(label), |this| this.tooltip(label))
                .on_click(move |_, window, cx| root::switch_page(page.clone(), std::slice::from_ref(&list_page), window, cx))
        };
        h_flex()
            .flex_none()
            .gap_1()
            .child(tool("import-instances", UnluckyIcon::Download, t::import::label(), PageType::Import))
            .child(tool("sync-instances", UnluckyIcon::RefreshCcw, t::instance::sync::label(), PageType::Syncing))
    }
}
