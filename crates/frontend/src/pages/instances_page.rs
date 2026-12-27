use bridge::handle::BackendHandle;
use gpui::{prelude::*, *};
use crate::component::controls::Button;
use crate::component::select::{Select, SelectDelegate, SelectEvent, SelectItem, SelectState};
use gpui_component::{
    ActiveTheme, IndexPath, button::ButtonVariants, h_flex, v_flex, table::{DataTable, TableState}
};
use strum::IntoEnumIterator;

use crate::{
    component::{instance_list::InstanceList, instance_tools::InstanceTools, named_dropdown::{NamedDropdown, NamedDropdownItem}}, entity::{DataEntities, instance::InstanceEntries, metadata::FrontendMetadata}, icon::UnluckyIcon, interface_config::{InstancesViewMode, InterfaceConfig}, ui::PageType,
};

/// The height of a row and of the header of the list
const ROW_HEIGHT: f32 = 32.;
/// A longer list scrolls inside of the page
const LIST_MAX_HEIGHT: f32 = 560.;

/// The instance manager on the Java page
pub struct InstancesSection {
    instance_table: Entity<TableState<InstanceList>>,
    view_dropdown: Entity<SelectState<NamedDropdown<InstancesViewMode>>>,

    metadata: Entity<FrontendMetadata>,
    instances: Entity<InstanceEntries>,

    backend_handle: BackendHandle,
}

impl InstancesSection {
    pub fn new(data: &DataEntities, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let instance_table = InstanceList::create_table(data, window, cx);
        let view_dropdown = cx.new(|cx| {
            let items = InstancesViewMode::iter().map(|view| {
                NamedDropdownItem { name: view.name(), item: view }
            }).collect::<Vec<_>>();
            let current_view = InterfaceConfig::get(cx).instances_view_mode;
            let row = items.iter().position(|v| v.item == current_view).unwrap_or(0);
            let delegate = NamedDropdown::new(items);
            SelectState::new(delegate, Some(IndexPath::new(row)), window, cx)
        });
        cx.subscribe(&view_dropdown, |_, _, event: &SelectEvent<NamedDropdown<InstancesViewMode>>, cx| {
            let SelectEvent::Confirm(Some(view)) = event else {
                return;
            };
            InterfaceConfig::get_mut(cx).instances_view_mode = *view;
        }).detach();

        Self {
            instance_table,
            view_dropdown,
            metadata: data.metadata.clone(),
            instances: data.instances.clone(),
            backend_handle: data.backend_handle.clone(),
        }
    }
}

impl InstancesSection {
    fn render_controls(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let create_instance = Button::new("create_instance")
            .primary()
            .icon(UnluckyIcon::Plus)
            .label(t::instance::create())
            .on_click(cx.listener(|this, _, window, cx| {
                crate::modals::create_instance::open_create_instance(this.metadata.clone(), this.instances.clone(),
                    this.backend_handle.clone(), window, cx);
            }));
        // wrapping in div makes it not take up the full space of the header
        let select_view = div()
            .child(Select::new(&self.view_dropdown).title_prefix(format!("{}: ", t::instance::view_mode())));

        h_flex().flex_wrap().gap_3().child(select_view)
            .child(InstanceTools { list_page: PageType::Quickplay })
            .child(create_instance)
    }
}

impl Render for InstancesSection {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let count = self.instance_table.read(cx).delegate().instance_count();
        let heading = crate::component::section::section_header(
            UnluckyIcon::Box, t::instance::title(), Some(count), cx.theme(),
        );
        let instances = match InterfaceConfig::get(cx).instances_view_mode {
            InstancesViewMode::Cards => {
                self.instance_table.update(cx, |table, cx| table.delegate().render_cards(cx))
            },
            InstancesViewMode::List => {
                // The table only draws the rows that fit, so it needs a height of its own.
                let height = ((count + 1) as f32 * ROW_HEIGHT + 2.).min(LIST_MAX_HEIGHT);
                div().w_full().h(px(height)).child(DataTable::new(&self.instance_table)).into_any_element()
            },
        };

        v_flex()
            .w_full()
            .gap_3()
            .child(h_flex()
                .w_full()
                .flex_wrap()
                .justify_between()
                .gap_3()
                .child(heading)
                .child(self.render_controls(cx)))
            .child(instances)
    }
}

#[derive(Default)]
pub struct VersionList {
    pub versions: Vec<SharedString>,
    pub matched_versions: Vec<SharedString>,
}

impl SelectDelegate for VersionList {
    type Item = SharedString;

    fn items_count(&self, _section: usize) -> usize {
        self.matched_versions.len()
    }

    fn item(&self, ix: IndexPath) -> Option<&Self::Item> {
        self.matched_versions.get(ix.row)
    }

    fn position<V>(&self, value: &V) -> Option<IndexPath>
    where
        Self::Item: crate::component::select::SelectItem<Value = V>,
        V: PartialEq,
    {
        for (ix, item) in self.matched_versions.iter().enumerate() {
            if item.value() == value {
                return Some(IndexPath::default().row(ix));
            }
        }

        None
    }

    fn perform_search(&mut self, query: &str, _window: &mut Window, _: &mut App) -> Task<()> {
        let lower_query = query.to_lowercase();

        self.matched_versions = self
            .versions
            .iter()
            .filter(|item| item.to_lowercase().starts_with(&lower_query))
            .cloned()
            .collect();

        Task::ready(())
    }
}
