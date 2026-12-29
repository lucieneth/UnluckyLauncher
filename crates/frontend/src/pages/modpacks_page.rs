use gpui::{prelude::*, *};
use gpui_component::{
    ActiveTheme, Icon, button::ButtonVariants, h_flex, table::TableState, v_flex
};

use crate::deck::pad::OnPress;
use crate::component::controls::Button;
use crate::{
    component::{depth::{lift, top_highlight}, fluid_menu::{Align, FluidMenu, FluidPopover, Placement}, instance_list::InstanceList, instance_tools::InstanceTools, section::section_header}, entity::DataEntities, icon::UnluckyIcon, interface_config::InterfaceConfig, modals::create_instance::open_create_modpack, pages::{page::Page, store_page::StoreKind}, root, ui::PageType,
};

/// The ways to get a modpack
#[derive(Clone, Copy)]
enum AddModpack {
    Create,
    Modrinth,
    Curseforge,
    Github,
}

impl AddModpack {
    const ALL: [Self; 4] = [Self::Create, Self::Modrinth, Self::Curseforge, Self::Github];

    fn icon(self) -> UnluckyIcon {
        match self {
            Self::Create => UnluckyIcon::Plus,
            Self::Modrinth => UnluckyIcon::Compass,
            Self::Curseforge => UnluckyIcon::Anvil,
            Self::Github => UnluckyIcon::Github,
        }
    }

    fn title(self) -> &'static str {
        match self {
            Self::Create => t::modpacks::create(),
            Self::Modrinth => t::modrinth::name(),
            Self::Curseforge => t::curseforge::name(),
            Self::Github => t::github::name(),
        }
    }

    fn description(self) -> &'static str {
        match self {
            Self::Create => t::modpacks::create_desc(),
            Self::Modrinth => t::modpacks::modrinth_desc(),
            Self::Curseforge => t::modpacks::curseforge_desc(),
            Self::Github => t::modpacks::github_desc(),
        }
    }

    fn run(self, data: &DataEntities, window: &mut Window, cx: &mut App) {
        let curseforge = match self {
            Self::Create => return open_create_modpack(data, window, cx),
            Self::Modrinth => false,
            Self::Curseforge => true,
            Self::Github => return crate::modals::add_github_pack::open_add_github_pack(data.backend_handle.clone(), window, cx),
        };
        InterfaceConfig::get_mut(cx).store_source_curseforge = curseforge;
        root::switch_page(PageType::Store { kind: StoreKind::Modpack, installing_for: None }, &[PageType::Modpacks], window, cx);
    }

    fn render_icon(self, cx: &App) -> Div {
        let theme = cx.theme();
        h_flex()
            .flex_none()
            .justify_center()
            .size_9()
            .rounded(theme.radius)
            .bg(theme.primary.opacity(0.18))
            .text_color(theme.primary)
            .child(Icon::new(self.icon()).size_4())
    }

    fn render_text(self, cx: &App) -> Div {
        v_flex()
            .flex_1()
            .min_w_0()
            .gap_0p5()
            .child(div().text_sm().font_weight(FontWeight::SEMIBOLD).child(self.title()))
            .child(div().text_xs().text_color(cx.theme().muted_foreground).child(self.description()))
    }
}

/// The instances marked as modpacks, and the way to more of them
pub struct ModpacksPage {
    data: DataEntities,
    instance_table: Entity<TableState<InstanceList>>,
    _instance_table_subscription: Subscription,
}

impl ModpacksPage {
    pub fn new(data: &DataEntities, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let instance_table = InstanceList::create_modpack_table(data, window, cx);
        let _instance_table_subscription = cx.observe(&instance_table, |_, _, cx| cx.notify());
        Self { data: data.clone(), instance_table, _instance_table_subscription }
    }

    fn render_add_menu(data: &DataEntities, menu: &FluidMenu, cx: &App) -> Div {
        let theme = cx.theme();
        let accent = theme.accent;
        v_flex().w_full().p_1p5().gap_0p5().children(AddModpack::ALL.into_iter().enumerate().map(|(index, choice)| {
            let (data, menu) = (data.clone(), menu.clone());
            h_flex()
                .id(("add-modpack-row", index))
                .w_full()
                .p_2()
                .gap_3()
                .rounded(theme.radius)
                .cursor_pointer()
                .hover(move |this| this.bg(accent))
                .child(choice.render_icon(cx))
                .child(choice.render_text(cx))
                .on_press(move |_, window, cx| {
                    menu.close(window, cx);
                    choice.run(&data, window, cx);
                })
        }))
    }

    /// The same choices over the whole width of the Deck, each large enough to be the target of a thumb
    fn render_deck_empty(&self, cx: &App) -> AnyElement {
        let theme = cx.theme();
        let radius = theme.radius_lg;
        let choices = AddModpack::ALL.into_iter().enumerate().map(|(index, choice)| {
            let data = self.data.clone();
            let card = v_flex()
                .relative()
                .size_full()
                .p(px(22.))
                .rounded(radius)
                .border_1()
                .border_color(theme.border)
                .bg(theme.popover)
                .child(h_flex()
                    .flex_none()
                    .justify_center()
                    .size(px(68.))
                    .rounded(px(16.))
                    .bg(theme.primary.opacity(0.18))
                    .text_color(theme.primary)
                    .child(Icon::new(choice.icon()).size(px(34.))))
                .child(div().flex_1())
                .child(div().text_size(px(24.)).line_height(px(32.)).font_weight(FontWeight::SEMIBOLD).child(choice.title()))
                .child(div().mt_1().text_size(px(18.)).line_height(px(25.)).text_color(theme.muted_foreground).child(choice.description()))
                .child(top_highlight(radius));
            div()
                .id(("empty-add-modpack", index))
                .flex_1()
                .min_w_0()
                .h_full()
                .cursor_pointer()
                .child(lift(("empty-add-modpack-card", index), card))
                .on_press(move |_, window, cx| choice.run(&data, window, cx))
        });

        v_flex()
            .size_full()
            .p_6()
            .gap_6()
            .child(h_flex().w_full().h(px(310.)).items_stretch().gap(px(14.)).children(choices))
            .child(v_flex()
                .w_full()
                .flex_1()
                .min_h_0()
                .items_center()
                .justify_center()
                .gap_2()
                .p_4()
                .rounded(radius)
                .border_1()
                .border_dashed()
                .border_color(theme.border)
                .text_center()
                .child(div()
                    .font_family(crate::interface_config::HEADING_FONT)
                    .font_weight(FontWeight::BOLD)
                    .text_size(px(26.))
                    .child(t::modpacks::empty()))
                .child(div().max_w(px(640.)).text_size(px(18.)).line_height(px(25.)).text_color(theme.muted_foreground).child(t::modpacks::empty_desc())))
            .into_any_element()
    }

    /// Without any modpack the choices of the menu are the page itself
    fn render_empty(&self, cx: &App) -> AnyElement {
        if crate::deck::is_active(cx) {
            return self.render_deck_empty(cx);
        }
        let theme = cx.theme();
        let radius = theme.radius_lg;
        let choices = AddModpack::ALL.into_iter().enumerate().map(|(index, choice)| {
            let data = self.data.clone();
            let card = v_flex()
                .relative()
                .size_full()
                .p_4()
                .gap_3()
                .rounded(radius)
                .border_1()
                .border_color(theme.border)
                .bg(theme.popover)
                .child(choice.render_icon(cx))
                .child(choice.render_text(cx))
                .child(top_highlight(radius));
            div()
                .id(("empty-add-modpack", index))
                .flex_1()
                .min_w_0()
                .cursor_pointer()
                .child(lift(("empty-add-modpack-card", index), card))
                .on_press(move |_, window, cx| choice.run(&data, window, cx))
        });

        v_flex()
            .size_full()
            .p_6()
            .gap_6()
            .items_center()
            .justify_center()
            .child(v_flex()
                .items_center()
                .gap_2()
                .max_w(px(520.))
                .text_center()
                .child(Icon::new(UnluckyIcon::Archive).size_8().text_color(theme.primary))
                .child(div()
                    .font_family(crate::interface_config::HEADING_FONT)
                    .font_weight(FontWeight::BOLD)
                    .text_xl()
                    .child(t::modpacks::empty()))
                .child(div().text_sm().text_color(theme.muted_foreground).child(t::modpacks::empty_desc())))
            .child(h_flex().w_full().max_w(px(1000.)).items_stretch().gap_3().children(choices))
            .into_any_element()
    }
}

impl Page for ModpacksPage {
    fn controls(&mut self, _window: &mut Window, _cx: &mut Context<Self>) -> impl IntoElement {
        let data = self.data.clone();
        let add_modpack = FluidPopover::new("add-modpack", Placement::new(Align::Start).width(px(340.)),
            |menu, _, _| Button::new("add-modpack-button")
                .primary()
                .icon(UnluckyIcon::Plus)
                .label(t::modpacks::add())
                .on_click(menu.on_click()),
            move |menu, _, cx| Self::render_add_menu(&data, menu, cx));

        h_flex().gap_3().child(add_modpack).child(InstanceTools { list_page: PageType::Modpacks })
    }

    fn scrollable(&self, cx: &App) -> bool {
        self.instance_table.read(cx).delegate().instance_count() > 0
    }
}

impl Render for ModpacksPage {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let count = self.instance_table.read(cx).delegate().instance_count();
        if count == 0 {
            return self.render_empty(cx);
        }

        let (hero, cards) = self.instance_table.update(cx, |table, cx| {
            let delegate = table.delegate();
            (delegate.render_hero(cx), delegate.render_cards(cx))
        });
        let heading = section_header(UnluckyIcon::Archive, t::modpacks::mine(), Some(count), cx.theme());
        v_flex()
            .size_full()
            .p_6()
            .gap_6()
            .children(hero)
            .child(v_flex().gap_3().child(heading).child(cards))
            .into_any_element()
    }
}
