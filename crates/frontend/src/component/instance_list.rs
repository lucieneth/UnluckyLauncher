use std::sync::Arc;

use bridge::{instance::InstanceStatus, message::MessageToBackend};
use gpui::{prelude::*, *};
use gpui_component::{
    ActiveTheme, Icon, Sizable, StyledExt, button::ButtonVariants, h_flex, separator::Separator, table::{Column, ColumnSort, TableDelegate, TableState}, v_flex
};
use indexmap::IndexMap;

use super::fluid_menu::{Align, FluidPopover, MenuRow, Placement, menu_rows};
use crate::component::controls::Button;
use crate::{
    component::{clipped_element::AnimatedClippedElement, reorderable::{Reorderable, ReorderableDragInfo, ReorderableState, SimpleDragPreview}, responsive_grid::ResponsiveGrid}, entity::{
        DataEntities, instance::{InstanceAddedEvent, InstanceEntry, InstanceModifiedEvent, InstanceRemovedEvent}
    }, icon::UnluckyIcon, interface_config::InterfaceConfig, pages::quickplay::render_compact_launch_progress, png_render_cache, root, ui
};

pub struct InstanceList {
    columns: Vec<Column>,
    items: Vec<InstanceEntry>,
    reorderable_state: Entity<ReorderableState>,
    data: DataEntities,
    /// Show only the instances marked as modpacks
    modpacks_only: bool,
    _instance_added_subscription: Subscription,
    _instance_removed_subscription: Subscription,
    _instance_modified_subscription: Subscription,
}

impl InstanceList {
    pub fn create_table(data: &DataEntities, window: &mut Window, cx: &mut App) -> Entity<TableState<Self>> {
        let instances = data.instances.clone();
        let items = instances.read(cx).entries.values().filter_map(|i| {
            let entry = i.read(cx).clone();
            if entry.name == schema::quickplay::INSTANCE_NAME {
                None
            } else {
                Some(entry)
            }
        }).collect();
        cx.new(|cx| {
            let _instance_added_subscription = cx.subscribe::<_, InstanceAddedEvent>(&instances, |table: &mut TableState<InstanceList>, _, event, cx| {
                if event.instance.name == schema::quickplay::INSTANCE_NAME {
                    return;
                }
                table.delegate_mut().items.insert(0, event.instance.clone());
                cx.notify();
            });
            let _instance_removed_subscription = cx.subscribe::<_, InstanceRemovedEvent>(&instances, |table, _, event, cx| {
                table.delegate_mut().items.retain(|instance| {
                    instance.id != event.id
                });
                cx.notify();
            });
            let _instance_modified_subscription = cx.subscribe::<_, InstanceModifiedEvent>(&instances, |table, _, event, cx| {
                if let Some(entry) = table.delegate_mut().items.iter_mut().find(|entry| entry.id == event.instance.id) {
                    *entry = event.instance.clone();
                    cx.notify();
                }
            });
            let instance_list = Self {
                columns: vec![
                    Column::new("controls", "")
                        .width(150.)
                        .fixed_left()
                        .movable(false)
                        .resizable(false),
                    Column::new("name", t::instance::name())
                        .width(150.)
                        .fixed_left()
                        .sortable()
                        .resizable(true),
                    Column::new("version", t::instance::version())
                        .width(150.)
                        .fixed_left()
                        .sortable()
                        .resizable(true),
                    Column::new("loader", t::instance::modloader())
                        .width(150.)
                        .fixed_left()
                        .resizable(true),
                ],
                items,
                reorderable_state: ReorderableState::new(window, cx),
                data: data.clone(),
                modpacks_only: false,
                _instance_added_subscription,
                _instance_removed_subscription,
                _instance_modified_subscription,
            };
            TableState::new(instance_list, window, cx)
        })
    }

    /// The same cards for the modpacks page
    pub fn create_modpack_table(data: &DataEntities, window: &mut Window, cx: &mut App) -> Entity<TableState<Self>> {
        let table = Self::create_table(data, window, cx);
        table.update(cx, |table, _| table.delegate_mut().modpacks_only = true);
        table
    }

    fn visible_items(&self) -> impl Iterator<Item = &InstanceEntry> {
        self.items.iter().filter(|item| !self.modpacks_only || item.configuration.is_modpack)
    }

    /// The page that an instance opened from here goes back to
    fn list_page(&self) -> ui::PageType {
        if self.modpacks_only { ui::PageType::Modpacks } else { ui::PageType::Quickplay }
    }

    /// The items are only replaced when an instance is modified, which leaves out its launch and playtime
    fn current(&self, item: &InstanceEntry, cx: &App) -> InstanceEntry {
        self.data.instances.read(cx).entries.get(&item.id).map_or_else(|| item.clone(), |entry| entry.read(cx).clone())
    }

    pub fn render_cards(&self, cx: &mut App) -> AnyElement {
        let mut by_group = IndexMap::<Option<Arc<str>>, Vec<AnyElement>>::default();

        for (position, item) in self.visible_items().enumerate() {
            let group = item.configuration.group.clone();
            let rendered = crate::component::motion::stagger_in(div().child(self.render_card(item, cx)),
                format!("instance-card-{}", item.id.index), position).into_any_element();
            by_group.entry(group).or_default().push(rendered);
        }

        let size = Size::new(
            gpui::AvailableSpace::MinContent,
            gpui::AvailableSpace::MinContent
        );
        if by_group.len() == 1 {
            ResponsiveGrid::new(size).size_full().gap_4().children(by_group.into_iter().next().unwrap().1).into_any_element()
        } else {
            let size_without_no_group = if by_group.contains_key(&None) {
                by_group.len() - 1
            } else {
                by_group.len()
            };

            let ordering = &InterfaceConfig::get(cx).instance_group_order;

            by_group.sort_by_cached_key(|group_name, _| if let Some(group_name) = group_name {
                ordering.iter().position(|ordering_name| ordering_name == group_name).map(|v| v+1).unwrap_or(0)
            } else {
                std::usize::MAX
            });

            if size_without_no_group == 1 {
                v_flex()
                    .w_full()
                    .gap_2()
                    .children(by_group.into_iter().map(|(group_name, children)| {
                        let group_name = group_name.clone().map(SharedString::from).unwrap_or("No Group".into());
                        Self::render_card_group(group_name, children, cx, None)
                    }))
                    .into_any_element()
            } else {
                if !cx.has_active_drag() {
                    self.reorderable_state.update(cx, |state, cx| {
                        let Some((from, to)) = state.take_reorder() else {
                            return;
                        };

                        // Move element
                        let Some((key, value)) = by_group.shift_remove_index(from) else {
                            return
                        };
                        by_group.shift_insert(to, key, value);

                        // Update ordering
                        let order = &mut InterfaceConfig::get_mut(cx).instance_group_order;
                        reorder_visible(order, by_group.keys().flatten().cloned().collect());
                    });
                }

                let no_group_children = by_group.swap_remove(&None);

                let reorderable = Reorderable::new(&self.reorderable_state, by_group.len(), cx, move |render_index, info, _, cx| {
                    let Some((group_name, children)) = by_group.get_index_mut(render_index) else {
                        return div().into_any_element();
                    };
                    let Some(group_name) = group_name.clone().map(SharedString::from) else {
                        return div().into_any_element();
                    };
                    Self::render_card_group(group_name, std::mem::take(children), cx, Some(info))
                }).w_full().v_flex().gap_2().into_any_element();

                v_flex()
                    .w_full()
                    .gap_2()
                    .child(reorderable)
                    .when_some(no_group_children, |this, no_group_children| {
                        this.child(Self::render_card_group("No Group".into(), no_group_children, cx, None))
                    })
                    .into_any_element()
            }
        }
    }

    fn render_card_group(group_name: SharedString, children: Vec<AnyElement>, cx: &mut App, drag_info: Option<ReorderableDragInfo>) -> AnyElement {
        let size = Size::new(
            gpui::AvailableSpace::MinContent,
            gpui::AvailableSpace::MinContent
        );

        let open = !InterfaceConfig::get(cx).instance_groups_closed.contains(&group_name);

        v_flex()
            .child(h_flex()
                .pb_1()
                .gap_2()
                .when_some(drag_info, |this, drag_info| {
                    this.child(drag_info.create_grip(cx, {
                        let group_name = group_name.clone();
                        move |_: &ReorderableDragInfo, _, _, cx| {
                            cx.new(|_| SimpleDragPreview {
                                name: group_name.clone()
                            })
                        }
                    }))
                })
                .child(group_name.clone())
                .child(h_flex()
                    .child(Button::new((group_name.clone(), 0x23B40E19))
                        .ghost()
                        .small()
                        .icon(UnluckyIcon::Menu))
                    .child(Button::new((group_name.clone(), 0x23B40E18))
                        .ghost()
                        .small()
                        .icon(if open { UnluckyIcon::ChevronDown } else { UnluckyIcon::ChevronLeft })
                        .on_click({
                            let group_name = group_name.clone();
                            move |_, _, cx| {
                                if open {
                                    InterfaceConfig::get_mut(cx).instance_groups_closed.insert(group_name.clone());
                                } else {
                                    InterfaceConfig::get_mut(cx).instance_groups_closed.remove(&group_name);
                                }
                            }
                        })))
            )
            .child(Separator::horizontal().pb_2())
            .child(AnimatedClippedElement::new(
                (group_name, 0x23B40E17).into(),
                open,
                move |amount| {
                    ResponsiveGrid::new(size).size_full().gap_4().children(children).opacity(amount).into_any_element()
                }
            ))
            .into_any_element()
    }

    pub fn instance_count(&self) -> usize {
        self.visible_items().count()
    }

    /// The most recently played instance (or the first one), shown in the hero section.
    fn hero_instance(&self) -> Option<&InstanceEntry> {
        self.visible_items()
            .max_by_key(|item| item.playtime.last_played_unix_ms.unwrap_or(i64::MIN))
    }

    pub fn render_hero(&self, cx: &mut App) -> Option<AnyElement> {
        let item = self.hero_instance()?;
        let index = item.id.index;

        let icon = render_instance_icon(item, 80, cx).into_any_element();
        let loader_and_version = format!(
            "{} {}",
            item.configuration.loader.pretty_name(),
            item.configuration.minecraft_version.as_str(),
        );
        let playtime = crate::pages::instance::quickplay_subpage::format_playtime(item.playtime.total_secs);

        let play_button = super::depth::glow(
            render_play_button(item, usize::MAX - index, self.data.clone()).large().min_w_32(),
            cx.theme().radius, cx);
        let view_button = Button::new(("hero-view", index))
            .large()
            .outline()
            .label(t::instance::view())
            .on_click({
                let name = item.name.clone();
                let list_page = self.list_page();
                move |_, window, cx| {
                    root::switch_page(ui::PageType::InstancePage { name: name.clone() },
                        std::slice::from_ref(&list_page), window, cx);
                }
            });

        let art = instance_art(item, true, cx.theme().radius_lg, cx);
        let theme = cx.theme();
        Some(h_flex()
            .w_full()
            .relative()
            .min_h(px(244.))
            .p_8()
            .gap_6()
            .items_center()
            .rounded(theme.radius_lg)
            .overflow_hidden()
            .border_1()
            .border_color(theme.border)
            .shadow(super::depth::shadows(0.6))
            .child(art)
            .child(super::depth::top_highlight(theme.radius_lg))
            .child(div().absolute().inset_0().rounded(theme.radius_lg)
                .bg(linear_gradient(90.,
                    linear_color_stop(rgb(0x101530).opacity(0.94), 0.),
                    linear_color_stop(rgb(0x201344).opacity(0.06), 0.88))))
            .child(div()
                .p_3()
                .rounded(theme.radius_lg)
                .border_1()
                .border_color(gpui::white().opacity(0.22))
                .bg(gpui::white().opacity(0.12))
                .child(icon))
            .child(v_flex()
                .flex_1()
                .min_w_0()
                .gap_2()
                .when(item.playtime.last_played_unix_ms.is_some(), |this| this.child(div()
                    .text_xs()
                    .font_semibold()
                    .text_color(gpui::white().opacity(0.7))
                    .child(t::instance::last_played().to_uppercase())))
                .child(div()
                    .font_family(crate::interface_config::HEADING_FONT)
                    .font_weight(FontWeight::BOLD)
                    .text_size(rems(2.25))
                    .line_height(rems(2.5))
                    .text_color(gpui::white())
                    .truncate()
                    .child(item.name.clone()))
                .child(h_flex()
                    .gap_4()
                    .text_sm()
                    .text_color(gpui::white().opacity(0.8))
                    .child(h_flex().gap_1p5().child(Icon::new(UnluckyIcon::Layers).small()).child(loader_and_version))
                    .child(h_flex().gap_1p5()
                        .child(Icon::new(UnluckyIcon::Clock).small())
                        .child(playtime)))
                .child(h_flex().pt_3().gap_3().child(play_button).child(view_button)))
            .into_any_element())
    }

    fn render_card(&self, item: &InstanceEntry, cx: &mut App) -> AnyElement {
        let item = &self.current(item, cx);
        let index = item.id.index;
        let loader_and_version = format!(
            "{} {}",
            item.configuration.loader.pretty_name(),
            item.configuration.minecraft_version.as_str(),
        );

        let icon = render_instance_icon(item, 28, cx);

        let play_button = match &item.launch {
            Some(launch) => render_compact_launch_progress(launch, item.id).flex_1().into_any_element(),
            None => render_play_button(item, index, self.data.clone()).flex_1().small().into_any_element(),
        };

        let menu = {
            let instance = item.clone();
            let data = self.data.clone();
            FluidPopover::new(("menu", index), Placement::new(Align::End),
                move |menu, _, _| Button::new(("menu", index)).ghost().small().icon(UnluckyIcon::Menu).on_click(menu.on_click()),
                move |menu, _, cx| {
                    let (id, name) = (instance.id, instance.name.clone());
                    menu_rows(menu, vec![
                        MenuRow::new(t::instance::cover::choose(), move |_, window, cx| {
                            crate::modals::choose_cover::open(&instance, window, cx);
                        }),
                        MenuRow::new(t::instance::group::move_to(), move |_, window, cx| {
                            crate::modals::move_instance_to_group::open_move_instance_to_group_modal(id,
                                name.clone(), data.instances.clone(), data.backend_handle.clone(), window, cx);
                        }),
                    ], cx)
                })
        };

        let art = instance_art(item, false, cx.theme().radius_lg, cx);
        let theme = cx.theme();
        let playtime = crate::pages::instance::quickplay_subpage::format_playtime(item.playtime.total_secs);
        let radius = theme.radius_lg;
        let card_id = ElementId::NamedInteger("instance-card".into(), index as u64);
        let hover = super::depth::CardHover::default();
        let veil = super::depth::ArtVeil { hover: hover.clone(), radius };
        let card = v_flex()
            .flex_1()
            .w_full()
            .min_w_64()
            .rounded(radius)
            .border_1()
            .border_color(theme.border)
            .bg(theme.popover)
            .child(div()
                .relative()
                .h(px(124.))
                .w_full()
                .rounded_tl(radius)
                .rounded_tr(radius)
                .overflow_hidden()
                .child(art)
                .child(veil)
                .child(div().absolute().left_2().bottom_2().rounded(theme.radius).p_1().bg(gpui::black().opacity(0.45)).child(icon))
                .child(div().absolute().right_2().top_2().rounded(theme.radius).bg(gpui::black().opacity(0.55)).child(menu)))
            .child(v_flex()
                .p_3()
                .gap_3()
                .child(v_flex()
                    .truncate()
                    .w_full()
                    .child(div().font_semibold().truncate().child(item.name.clone()))
                    .child(h_flex()
                        .justify_between()
                        .text_xs()
                        .text_color(theme.muted_foreground)
                        .child(loader_and_version)
                        .child(playtime)))
                .child(h_flex()
                    .gap_2()
                    .child(play_button)
                    .child(Button::new(("view", index)).flex_1().small().outline().label(t::instance::view()).on_click({
                        let name = item.name.clone();
                        let list_page = self.list_page();
                        move |_, window, cx| {
                            root::switch_page(ui::PageType::InstancePage { name: name.clone() },
                                std::slice::from_ref(&list_page), window, cx);
                        }
                    }))))
            .child(super::depth::top_highlight(radius));
        super::depth::lift(card_id, card).hover(hover).into_any_element()
    }
}

/// Put the groups on this page in their new order. Groups that are only on the other page keep their place.
fn reorder_visible(order: &mut Vec<Arc<str>>, visible: Vec<Arc<str>>) {
    let mut next = visible.iter().cloned();
    for slot in order.iter_mut().filter(|name| visible.contains(name)) {
        if let Some(name) = next.next() {
            *slot = name;
        }
    }
    order.extend(next);
}

/// The instance's own screenshot when it has one, otherwise a stable bundled panorama.
pub(crate) fn instance_art(item: &InstanceEntry, hero: bool, radius: Pixels, cx: &mut App) -> AnyElement {
    let width = if hero { super::covers::HERO_WIDTH } else { super::covers::CARD_WIDTH };
    let round = move |img: Img| img
        .absolute().inset_0().size_full().object_fit(ObjectFit::Cover)
        .rounded_tl(radius).rounded_tr(radius)
        .when(hero, |img| img.rounded_bl(radius).rounded_br(radius));

    if let Some(path) = super::covers::cover_path(item, cx) {
        if let Some(image) = super::covers::thumbnail(&path, width, cx) {
            let id = SharedString::from(format!("cover-{}-{}", hero, path.display()));
            let reduced = cx.reduce_motion();
            return round(gpui::img(image))
                .with_animation(ElementId::Name(id),
                    Animation::new(if reduced { std::time::Duration::from_millis(1) } else { super::motion::SWAP })
                        .with_easing(super::motion::ease_out),
                    |img, t| img.opacity(t))
                .into_any_element();
        }
    }

    let name = &item.name;
    let index = name.bytes().fold(0usize, |n, b| n.wrapping_mul(31).wrapping_add(b as usize));
    let offset = if hero { 0 } else { 1 };
    let backdrops = super::backdrop::BACKDROPS;
    let path = backdrops[(index % backdrops.len() + offset) % backdrops.len()];
    round(gpui::img(ImageSource::Resource(Resource::Embedded(path.into())))).into_any_element()
}

/// Instance icon (custom PNG or fallback SVG) at the given pixel size.
pub(crate) fn render_instance_icon(item: &InstanceEntry, size: u32, cx: &mut App) -> AnyElement {
    let size_px = px(size as f32);
    if let Some(icon) = item.icon.clone() {
        let transform = png_render_cache::ImageTransformation::Resize { width: size, height: size };
        png_render_cache::render_with_transform(icon, transform, cx)
            .rounded(cx.theme().radius).size(size_px).min_w(size_px).min_h(size_px).into_any_element()
    } else {
        let icon_path = item.configuration.instance_fallback_icon
            .map(|s| s.as_str())
            .unwrap_or("icons/box.svg");
        Icon::default().path(icon_path).size(size_px).min_w(size_px).min_h(size_px)
            .text_color(gpui::white().opacity(0.9)).into_any_element()
    }
}

/// Placeholder banner colours derived from the instance name, until instances can have a banner image.
/// Hues stay in the purple-blue-teal range so cards match the Unlucky theme.
pub(crate) fn banner_colors(name: &str) -> (Hsla, Hsla) {
    let hash = name.bytes().fold(0u32, |acc, b| acc.wrapping_mul(31).wrapping_add(b as u32));
    let hue = 0.50 + (hash % 1000) as f32 / 1000.0 * 0.30;
    (hsla(hue, 0.55, 0.32, 1.0), hsla((hue + 0.08) % 1.0, 0.60, 0.16, 1.0))
}

impl TableDelegate for InstanceList {
    fn columns_count(&self, _cx: &App) -> usize {
        self.columns.len()
    }

    fn rows_count(&self, _cx: &App) -> usize {
        self.items.len()
    }

    fn column(&self, col_ix: usize, _cx: &App) -> gpui_component::table::Column {
        self.columns[col_ix].clone()
    }

    fn perform_sort(
        &mut self,
        col_ix: usize,
        sort: gpui_component::table::ColumnSort,
        _window: &mut Window,
        _cx: &mut Context<TableState<Self>>,
    ) {
        if let Some(col) = self.columns.get_mut(col_ix) {
            match col.key.as_ref() {
                "name" => self.items.sort_by(|a, b| match sort {
                    ColumnSort::Descending => lexical_sort::natural_lexical_cmp(&a.name, &b.name).reverse(),
                    _ => lexical_sort::natural_lexical_cmp(&a.name, &b.name),
                }),
                "version" => self.items.sort_by(|a, b| match sort {
                    ColumnSort::Descending => lexical_sort::natural_lexical_cmp(&a.configuration.minecraft_version, &b.configuration.minecraft_version).reverse(),
                    _ => lexical_sort::natural_lexical_cmp(&a.configuration.minecraft_version, &b.configuration.minecraft_version),
                }),
                _ => {},
            }
        }
    }

    fn render_td(&mut self, row_ix: usize, col_ix: usize, _window: &mut Window, cx: &mut Context<TableState<Self>>) -> impl IntoElement {
        let item = &self.items[row_ix];
        if let Some(col) = self.columns.get(col_ix) {
            match col.key.as_ref() {
                "name" => item.name.clone().into_any_element(),
                "version" => item.configuration.minecraft_version.as_str().into_any_element(),
                "controls" => {
                    let item = &self.current(item, cx);
                    if let Some(launch) = &item.launch {
                        return render_compact_launch_progress(launch, item.id).size_full().into_any_element();
                    }
                    let play_button = render_play_button(item, row_ix, self.data.clone());

                    h_flex()
                        .size_full()
                        .gap_2()
                        .border_r_4()
                        .child(play_button.w_1_2().small())
                        .child(Button::new("view").w_1_2().small().label(t::instance::view()).on_click({
                            let name = item.name.clone();
                            move |_, window, cx| {
                                root::switch_page(ui::PageType::InstancePage { name: name.clone() },
                                    &[ui::PageType::Quickplay], window, cx);
                            }
                        }))
                        .into_any_element()
                },
                "loader" => item.configuration.loader.pretty_name().into_any_element(),
                _ => t::common::unknown().into_any_element(),
            }
        } else {
            t::common::unknown().into_any_element()
        }
    }
}

pub(crate) fn render_play_button(item: &InstanceEntry, index: usize, data: DataEntities) -> Button {
    let name = item.name.clone();
    let id = item.id;
    match item.status {
        InstanceStatus::NotRunning => {
            Button::new(("start_instance", index))
                .primary()
                .icon(UnluckyIcon::Play)
                .label(t::instance::play())
                .on_click(
                move |_, window, cx| {
                    root::start_instance(id, name.clone(), None, &data, window, cx);
                },
            )
        },
        InstanceStatus::Launching => {
            Button::new(("launching", index))
                .loading(true)
                .label("...")
        },
        InstanceStatus::Stopping => {
            Button::new(("launching", index))
                .danger()
                .label("...")
        },
        InstanceStatus::Running => {
            Button::new(("kill_instance", index))
                .danger()
                .label(t::instance::kill())
                .on_click({
                    let backend_handle = data.backend_handle.clone();
                    move |_, _, _| {
                        backend_handle.send(MessageToBackend::KillInstance { id });
                    }
                })
        },
    }
}

#[cfg(test)]
mod tests {
    use core::prelude::v1::test;

    use super::*;

    #[test]
    fn reordering_keeps_groups_of_the_other_page() {
        let names = |names: &[&str]| names.iter().map(|name| Arc::from(*name)).collect::<Vec<Arc<str>>>();
        let mut order = names(&["a", "hidden", "b"]);
        reorder_visible(&mut order, names(&["b", "new", "a"]));
        assert_eq!(order, names(&["b", "hidden", "new", "a"]));
    }
}
