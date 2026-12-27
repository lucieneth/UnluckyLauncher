use std::{collections::BTreeSet, sync::Arc};

use bridge::instance::InstanceID;
use enumset::EnumSet;
use gpui::{prelude::*, *};
use gpui_component::{
    ActiveTheme, Icon, Sizable, button::{ButtonCustomVariant, ButtonVariant, ButtonVariants}, h_flex, input::{InputEvent, InputState}, v_flex
};
use schema::{curseforge::{CurseforgeClassId, CurseforgeModLoaderType, CurseforgeSortField}, loader::Loader, modrinth::{ModrinthProjectType, ModrinthSearchIndex}};
use ustr::Ustr;

use crate::deck::pad::OnPress;
use crate::component::controls::{Button, Checkbox, Input};
use crate::{
    component::{depth::{CardHover, lift, top_highlight}, fluid_menu::{Align, FluidMenu, Placement}, motion::{SlidingHighlight, TabSwitch}, section::{control_height, switch_bar, switch_tab}}, entity::DataEntities, icon::UnluckyIcon, interface_config::InterfaceConfig, pages::{curseforge_page::CurseforgeSearchPage, modrinth_page::ModrinthSearchPage, page::Page}, root, ui::PageType,
};

/// The orders that both providers can sort by
const SORT_OPTIONS: [(ModrinthSearchIndex, CurseforgeSortField); 3] = [
    (ModrinthSearchIndex::Relevance, CurseforgeSortField::Popularity),
    (ModrinthSearchIndex::Downloads, CurseforgeSortField::Downloads),
    (ModrinthSearchIndex::Updated, CurseforgeSortField::LastUpdated),
];

/// As tall as the large search field between them

const LOADERS: [Loader; 4] = [Loader::Fabric, Loader::Forge, Loader::NeoForge, Loader::Quilt];

/// The loaders to search for: a mod can be for another loader that the selected one also runs, a modpack can't
pub(crate) fn searched_loaders(kind: StoreKind, selected: EnumSet<Loader>) -> EnumSet<Loader> {
    if kind != StoreKind::Mod {
        return selected;
    }
    LOADERS.into_iter().filter(|other| selected.iter().any(|loader| loader.runs_mods_for(*other))).collect()
}

/// How a provider narrows its results down to a category
#[derive(Clone, Copy)]
enum CategoryFilter<T> {
    Id(T),
    /// The provider has no such category, search for the word instead
    Keyword(&'static str),
}

use CategoryFilter::{Id, Keyword};

/// What a store sells. The kinds of a [`StoreGroup`] are tabs of one page, they all look and work the same.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum StoreKind {
    Modpack,
    Mod,
    Resourcepack,
    Datapack,
    Shader,
}

/// The kinds that share one page in the sidebar, each as a tab of it. Modpacks are added from the Modded page.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum StoreGroup {
    Gameplay,
    Visuals,
}

impl StoreGroup {
    pub const ALL: [StoreGroup; 2] = [StoreGroup::Gameplay, StoreGroup::Visuals];

    pub fn title(self) -> &'static str {
        match self {
            StoreGroup::Gameplay => t::sidebar::gameplay(),
            StoreGroup::Visuals => t::sidebar::visuals(),
        }
    }

    pub fn icon(self) -> UnluckyIcon {
        match self {
            StoreGroup::Gameplay => UnluckyIcon::Puzzle,
            StoreGroup::Visuals => UnluckyIcon::Palette,
        }
    }

    pub fn kinds(self) -> [StoreKind; 2] {
        match self {
            StoreGroup::Gameplay => [StoreKind::Mod, StoreKind::Datapack],
            StoreGroup::Visuals => [StoreKind::Resourcepack, StoreKind::Shader],
        }
    }

    /// The tab that was open the last time
    pub fn last_kind(self, cx: &App) -> StoreKind {
        let config = InterfaceConfig::get(cx);
        let last = match self {
            StoreGroup::Gameplay => config.store_gameplay_tab,
            StoreGroup::Visuals => config.store_visuals_tab,
        };
        last.filter(|kind| kind.group() == Some(self)).unwrap_or(self.kinds()[0])
    }
}

impl StoreKind {
    pub fn group(self) -> Option<StoreGroup> {
        StoreGroup::ALL.into_iter().find(|group| group.kinds().contains(&self))
    }

    /// Opens this tab the next time that its group is chosen in the sidebar
    pub fn remember(self, cx: &mut App) {
        let Some(group) = self.group() else { return };
        let config = InterfaceConfig::get_mut(cx);
        match group {
            StoreGroup::Gameplay => config.store_gameplay_tab = Some(self),
            StoreGroup::Visuals => config.store_visuals_tab = Some(self),
        }
    }

    pub fn title(self) -> &'static str {
        match self {
            StoreKind::Modpack => t::modpacks::browse(),
            StoreKind::Mod => t::sidebar::mods(),
            StoreKind::Resourcepack => t::sidebar::resource_packs(),
            StoreKind::Datapack => t::sidebar::datapacks(),
            StoreKind::Shader => t::sidebar::shaders(),
        }
    }

    pub fn icon(self) -> UnluckyIcon {
        match self {
            StoreKind::Modpack => UnluckyIcon::Archive,
            StoreKind::Mod => UnluckyIcon::Puzzle,
            StoreKind::Resourcepack => UnluckyIcon::Palette,
            StoreKind::Datapack => UnluckyIcon::CodeXml,
            StoreKind::Shader => UnluckyIcon::Sun,
        }
    }

    fn search_placeholder(self) -> &'static str {
        match self {
            StoreKind::Modpack => t::instance::content::search::modpack(),
            StoreKind::Mod => t::instance::content::search::mod_(),
            StoreKind::Resourcepack => t::instance::content::search::resourcepack(),
            StoreKind::Datapack => t::instance::content::search::datapack(),
            StoreKind::Shader => t::instance::content::search::shader(),
        }
    }

    pub fn modrinth_project_type(self) -> ModrinthProjectType {
        match self {
            StoreKind::Modpack => ModrinthProjectType::Modpack,
            StoreKind::Mod => ModrinthProjectType::Mod,
            StoreKind::Resourcepack => ModrinthProjectType::Resourcepack,
            StoreKind::Datapack => ModrinthProjectType::Datapack,
            StoreKind::Shader => ModrinthProjectType::Shader,
        }
    }

    pub fn curseforge_class_id(self) -> CurseforgeClassId {
        match self {
            StoreKind::Modpack => CurseforgeClassId::Modpack,
            StoreKind::Mod => CurseforgeClassId::Mod,
            StoreKind::Resourcepack => CurseforgeClassId::Resourcepack,
            StoreKind::Datapack => CurseforgeClassId::Datapack,
            StoreKind::Shader => CurseforgeClassId::Shader,
        }
    }

    pub fn has_loaders(self) -> bool {
        matches!(self, StoreKind::Modpack | StoreKind::Mod)
    }

    /// Whether files of this kind usually work with a single Minecraft version
    pub fn needs_matching_version(self) -> bool {
        matches!(self, StoreKind::Modpack | StoreKind::Mod | StoreKind::Datapack)
    }

    /// The launcher cannot pick a file by itself for datapacks, they go into a world that has to be chosen
    pub fn can_install_latest(self) -> bool {
        self != StoreKind::Datapack
    }

    fn sections(self) -> &'static [Section] {
        match self {
            StoreKind::Modpack => MODPACK_SECTIONS,
            StoreKind::Mod => MOD_SECTIONS,
            StoreKind::Resourcepack => RESOURCEPACK_SECTIONS,
            StoreKind::Datapack => DATAPACK_SECTIONS,
            StoreKind::Shader => SHADER_SECTIONS,
        }
    }

    /// What to call a CurseForge category on a card: the same as in the filters when it is one of them,
    /// otherwise the name CurseForge gives it. Nothing for the catch-all category.
    pub(crate) fn curseforge_badge(self, id: u32, name: &str) -> Option<SharedString> {
        let choice = self.sections().iter()
            .flat_map(|section| section.choices)
            .find(|choice| matches!(choice.curseforge, Id(choice_id) if choice_id == id));
        if let Some(choice) = choice {
            return Some((choice.label)().into());
        }
        let label = match name {
            "Miscellaneous" => return None,
            "Adventure" => modrinth_label("adventure"),
            "Fantasy" => modrinth_label("fantasy"),
            "Library" => modrinth_label("library"),
            "Magic" => modrinth_label("magic"),
            "Mod Support" => modrinth_label("modded"),
            "Tech" => modrinth_label("technology"),
            "Utility" => modrinth_label("utility"),
            _ => return Some(SharedString::from(name.to_owned())),
        };
        Some(label.into())
    }
}

/// Choices on different axes narrow the results down together
#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
enum Axis {
    Category,
    Resolution,
    Performance,
    Feature,
}

impl Axis {
    /// A project has one style or resolution to look for, but it can be asked for several features
    fn allows_several(self) -> bool {
        self == Axis::Feature
    }
}

/// A titled group of choices in the filter panel
struct Section {
    title: fn() -> &'static str,
    axis: Axis,
    /// CurseForge does not have such information at all, so the section is hidden there
    modrinth_only: bool,
    choices: &'static [Choice],
}

struct Choice {
    label: fn() -> &'static str,
    modrinth: CategoryFilter<&'static str>,
    curseforge: CategoryFilter<u32>,
}

const fn category(
    label: fn() -> &'static str,
    modrinth: CategoryFilter<&'static str>,
    curseforge: CategoryFilter<u32>,
) -> Choice {
    Choice { label, modrinth, curseforge }
}

/// A choice named after its Modrinth category
macro_rules! named {
    ($id:literal, $curseforge:expr) => {
        category(|| modrinth_label($id), Id($id), $curseforge)
    };
    // For sections that CurseForge does not have
    ($id:literal) => {
        category(|| modrinth_label($id), Id($id), Keyword($id))
    };
}

const fn section(title: fn() -> &'static str, axis: Axis, choices: &'static [Choice]) -> Section {
    Section { title, axis, modrinth_only: false, choices }
}

const fn modrinth_section(title: fn() -> &'static str, axis: Axis, choices: &'static [Choice]) -> Section {
    Section { title, axis, modrinth_only: true, choices }
}

const MODPACK_SECTIONS: &[Section] = &[section(t::instance::content::categories, Axis::Category, &[
        category(|| modrinth_label("adventure"), Id("adventure"), Id(4475)),
        category(t::instance::content::modpack_category::exploration, Keyword("exploration"), Id(4476)),
        category(|| modrinth_label("combat"), Id("combat"), Id(4483)),
        category(|| modrinth_label("challenging"), Id("challenging"), Id(9243)),
        category(t::instance::content::modpack_category::hardcore, Keyword("hardcore"), Id(4479)),
        category(t::instance::content::modpack_category::horror, Keyword("horror"), Id(7418)),
        category(|| modrinth_label("kitchen-sink"), Id("kitchen-sink"), Id(4482)),
        category(|| modrinth_label("lightweight"), Id("lightweight"), Id(4481)),
        category(|| modrinth_label("magic"), Id("magic"), Id(4473)),
        category(t::instance::content::modpack_category::minigame, Keyword("minigame"), Id(4477)),
        category(|| modrinth_label("multiplayer"), Id("multiplayer"), Id(4484)),
        category(|| modrinth_label("optimization"), Id("optimization"), Keyword("optimization")),
        category(|| modrinth_label("quests"), Id("quests"), Id(4478)),
        category(|| "Sci-fi", Keyword("sci-fi"), Id(4474)),
        category(|| "Skyblock", Keyword("skyblock"), Id(4736)),
        category(|| modrinth_label("technology"), Id("technology"), Id(4472)),
        category(|| "Vanilla+", Keyword("vanilla+"), Id(5128)),
])];

const MOD_SECTIONS: &[Section] = &[
    section(t::store::section::gameplay, Axis::Category, &[
        named!("adventure", Id(422)),
        named!("equipment", Id(434)),
        named!("magic", Id(419)),
        named!("technology", Id(412)),
        category(|| "Redstone", Keyword("redstone"), Id(4558)),
        named!("storage", Id(420)),
        named!("food", Id(436)),
        named!("mobs", Keyword("mobs")),
        named!("transportation", Keyword("transport")),
        named!("economy", Keyword("economy")),
        named!("minigame", Keyword("minigame")),
        named!("game-mechanics", Keyword("mechanics")),
        named!("cursed", Keyword("cursed")),
    ]),
    section(t::store::section::world, Axis::Category, &[
        named!("worldgen", Id(406)),
        named!("decoration", Id(424)),
        category(t::store::category::maps, Keyword("map"), Id(423)),
    ]),
    section(t::store::section::tools, Axis::Category, &[
        named!("optimization", Id(6814)),
        named!("utility", Id(5191)),
        named!("library", Id(421)),
        named!("management", Id(435)),
        named!("social", Keyword("chat")),
    ]),
];

/// Modrinth sorts datapacks into the same categories as mods. CurseForge searches for the words.
const DATAPACK_SECTIONS: &[Section] = &[
    section(t::store::section::gameplay, Axis::Category, &[
        named!("adventure", Keyword("adventure")),
        named!("equipment", Keyword("equipment")),
        named!("magic", Keyword("magic")),
        named!("technology", Keyword("technology")),
        named!("storage", Keyword("storage")),
        named!("food", Keyword("food")),
        named!("mobs", Keyword("mobs")),
        named!("transportation", Keyword("transport")),
        named!("economy", Keyword("economy")),
        named!("minigame", Keyword("minigame")),
        named!("game-mechanics", Keyword("mechanics")),
        named!("cursed", Keyword("cursed")),
    ]),
    section(t::store::section::world, Axis::Category, &[
        named!("worldgen", Keyword("generation")),
        named!("decoration", Keyword("decoration")),
    ]),
    section(t::store::section::tools, Axis::Category, &[
        named!("optimization", Keyword("optimization")),
        named!("utility", Keyword("utility")),
        named!("library", Keyword("library")),
        named!("management", Keyword("server")),
        named!("social", Keyword("chat")),
    ]),
];

const RESOURCEPACK_SECTIONS: &[Section] = &[
    section(t::store::section::style, Axis::Category, &[
        named!("vanilla-like", Id(403)),
        named!("simplistic", Keyword("simple")),
        named!("realistic", Id(400)),
        named!("themed", Keyword("theme")),
        category(t::store::category::medieval, Keyword("medieval"), Id(402)),
        category(t::store::category::modern, Keyword("modern"), Id(401)),
        category(|| "Steampunk", Keyword("steampunk"), Id(399)),
        category(t::store::category::animated, Keyword("animated"), Id(404)),
        named!("decoration", Keyword("decoration")),
        named!("combat", Keyword("pvp")),
        named!("tweaks", Keyword("tweaks")),
        named!("utility", Keyword("utility")),
        named!("modded", Id(4465)),
        named!("cursed", Keyword("cursed")),
    ]),
    section(t::store::section::resolution, Axis::Resolution, &[
        named!("8x-", Keyword("8x")),
        named!("16x", Id(393)),
        named!("32x", Id(394)),
        named!("48x", Keyword("48x")),
        named!("64x", Id(395)),
        named!("128x", Id(396)),
        named!("256x", Id(397)),
        named!("512x+", Id(398)),
    ]),
    modrinth_section(t::store::section::contents, Axis::Feature, &[
        named!("audio"),
        named!("blocks"),
        named!("core-shaders"),
        named!("entities"),
        named!("environment"),
        named!("equipment"),
        named!("fonts"),
        named!("gui"),
        named!("items"),
        named!("locale"),
        named!("models"),
    ]),
];

const SHADER_SECTIONS: &[Section] = &[
    section(t::store::section::style, Axis::Category, &[
        named!("vanilla-like", Id(6555)),
        named!("realistic", Id(6553)),
        named!("semi-realistic", Keyword("semi-realistic")),
        named!("fantasy", Id(6554)),
        named!("cartoon", Keyword("cartoon")),
        named!("cursed", Keyword("cursed")),
    ]),
    modrinth_section(t::store::section::performance, Axis::Performance, &[
        named!("potato"),
        named!("low"),
        named!("medium"),
        named!("high"),
        named!("screenshot"),
    ]),
    modrinth_section(t::store::section::effects, Axis::Feature, &[
        named!("atmosphere"),
        named!("bloom"),
        named!("colored-lighting"),
        named!("foliage"),
        named!("path-tracing"),
        named!("pbr"),
        named!("reflections"),
        named!("shadows"),
    ]),
];

/// A choice in the filter panel: its axis, the index of its section and its index in there
type Selected = (Axis, usize, usize);

fn sort_label(index: usize) -> &'static str {
    t::modrinth::sort::get(SORT_OPTIONS[index].0.as_str()).unwrap_or("missing_translation")
}

fn modrinth_label(id: &str) -> &'static str {
    t::modrinth::category::get(id, true).unwrap_or("missing_translation")
}

/// The search text and the categories to send to Modrinth, which finds projects that have all of them
fn modrinth_query(search: &str, choices: &[&Choice]) -> (Arc<str>, Vec<&'static str>) {
    let mut search = search.to_owned();
    let mut categories = Vec::new();
    for choice in choices {
        match choice.modrinth {
            Id(id) => categories.push(id),
            Keyword(word) => push_word(&mut search, word),
        }
    }
    (search.into(), categories)
}

/// The search text and the category to send to CurseForge. It would find projects with any of several
/// categories, so only the first one is sent and the others are searched for as words.
fn curseforge_query(search: &str, choices: &[&Choice]) -> (Arc<str>, Option<u32>) {
    let mut search = search.to_owned();
    let mut category = None;
    for choice in choices {
        match (choice.curseforge, choice.modrinth) {
            (Id(id), _) if category.is_none() => category = Some(id),
            (Keyword(word), _) | (Id(_), Id(word) | Keyword(word)) => push_word(&mut search, word.trim_end_matches(['+', '-'])),
        }
    }
    (search.into(), category)
}

fn push_word(search: &mut String, word: &str) {
    if !search.is_empty() {
        search.push(' ');
    }
    search.push_str(word);
}

/// Projects of one kind to add from Modrinth or CurseForge, with one search field and one set of filters for both
pub struct StorePage {
    kind: StoreKind,
    install_for: Option<InstanceID>,
    data: DataEntities,
    kind_highlight: SlidingHighlight,
    tab_switch: TabSwitch,
    modrinth: Entity<ModrinthSearchPage>,
    curseforge: Entity<CurseforgeSearchPage>,
    search_state: Entity<InputState>,
    filter_menu: FluidMenu,
    source_highlight: SlidingHighlight,
    loaders: EnumSet<Loader>,
    sort: usize,
    selected: BTreeSet<Selected>,
    /// The Minecraft version of the instance that the store was opened for
    instance_version: Option<Ustr>,
    can_install_latest: bool,
    _search_input_subscription: Subscription,
}

impl StorePage {
    pub fn new(kind: StoreKind, install_for: Option<InstanceID>, data: &DataEntities, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let search_state = cx.new(|cx| {
            InputState::new(window, cx).placeholder(kind.search_placeholder()).clean_on_escape()
        });
        let _search_input_subscription = cx.subscribe_in(&search_state, window, |page: &mut Self, _, event: &InputEvent, _, cx| {
            if let InputEvent::Change = event {
                page.apply_filters(cx);
            }
        });

        let configuration = install_for
            .and_then(|id| data.instances.read(cx).entries.get(&id))
            .map(|entry| entry.read(cx).configuration.clone());

        Self {
            kind,
            install_for,
            data: data.clone(),
            kind_highlight: SlidingHighlight::default(),
            tab_switch: TabSwitch::default(),
            modrinth: cx.new(|cx| ModrinthSearchPage::new(kind, install_for, data, cx)),
            curseforge: cx.new(|cx| CurseforgeSearchPage::new(kind, install_for, data, cx)),
            search_state,
            filter_menu: FluidMenu::default(),
            source_highlight: SlidingHighlight::default(),
            loaders: EnumSet::empty(),
            sort: 0,
            selected: BTreeSet::new(),
            instance_version: configuration.as_ref().map(|configuration| configuration.minecraft_version),
            can_install_latest: kind.can_install_latest()
                && configuration.is_some_and(|configuration| configuration.loader != Loader::Vanilla),
            _search_input_subscription,
        }
    }

    /// Goes to another tab of the group. The search and the order stay, the other filters belong to one kind.
    pub fn set_kind(&mut self, kind: StoreKind, window: &mut Window, cx: &mut Context<Self>) {
        if self.kind == kind {
            return;
        }
        self.kind = kind;
        self.modrinth = cx.new(|cx| ModrinthSearchPage::new(kind, self.install_for, &self.data, cx));
        self.curseforge = cx.new(|cx| CurseforgeSearchPage::new(kind, self.install_for, &self.data, cx));
        self.search_state.update(cx, |search, cx| search.set_placeholder(kind.search_placeholder(), window, cx));
        self.filter_menu.close(window, cx);
        self.loaders = EnumSet::empty();
        self.selected.clear();
        self.can_install_latest = kind.can_install_latest()
            && self.install_for
                .and_then(|id| self.data.instances.read(cx).entries.get(&id))
                .is_some_and(|entry| entry.read(cx).configuration.loader != Loader::Vanilla);
        self.apply_filters(cx);
    }

    /// The choices in use. What only Modrinth knows about is left out for CurseForge.
    fn active_choices(&self, curseforge: bool) -> impl Iterator<Item = (Selected, &'static Choice)> {
        let sections = self.kind.sections();
        self.selected.iter().filter_map(move |selected| {
            let section = &sections[selected.1];
            (!curseforge || !section.modrinth_only).then(|| (*selected, &section.choices[selected.2]))
        })
    }

    fn apply_filters(&mut self, cx: &mut Context<Self>) {
        let (modrinth_sort, curseforge_sort) = SORT_OPTIONS[self.sort];
        let search = self.search_state.read(cx).text().to_string();
        let search = search.trim();
        let choices = |curseforge| self.active_choices(curseforge).map(|(_, choice)| choice).collect::<Vec<_>>();
        let (modrinth_search, modrinth_categories) = modrinth_query(search, &choices(false));
        let (curseforge_search, curseforge_category) = curseforge_query(search, &choices(true));

        self.modrinth.update(cx, |page, cx| {
            page.set_filter_loaders(self.loaders, cx);
            page.set_filter_categories(modrinth_categories, cx);
            page.set_search(modrinth_search, cx);
            page.set_sort_option(modrinth_sort, cx);
            cx.notify();
        });
        self.curseforge.update(cx, |page, cx| {
            page.set_filter_loaders(self.loaders, cx);
            page.set_filter_category(curseforge_category, cx);
            page.set_search(curseforge_search, cx);
            page.set_sort_field(curseforge_sort, cx);
            cx.notify();
        });
        cx.notify();
    }

    /// How many filters differ from what the page starts with
    fn active_filters(&self, cx: &App) -> usize {
        let curseforge = InterfaceConfig::get(cx).store_source_curseforge;
        self.loaders.len() + usize::from(self.sort != 0) + self.active_choices(curseforge).count()
    }

    fn clear_filters(&mut self, cx: &mut Context<Self>) {
        self.loaders = EnumSet::empty();
        self.sort = 0;
        self.selected.clear();
        self.apply_filters(cx);
    }

    fn toggle_loader(&mut self, loader: Loader, cx: &mut Context<Self>) {
        if !self.loaders.remove(loader) {
            self.loaders.insert(loader);
        }
        self.apply_filters(cx);
    }

    fn set_sort(&mut self, sort: usize, cx: &mut Context<Self>) {
        self.sort = sort;
        self.apply_filters(cx);
    }

    /// Choosing a chosen one again turns it off
    fn toggle_choice(&mut self, selected: Selected, cx: &mut Context<Self>) {
        if !self.selected.remove(&selected) {
            if !selected.0.allows_several() {
                self.selected.retain(|other| other.0 != selected.0);
            }
            self.selected.insert(selected);
        }
        self.apply_filters(cx);
    }

    fn render_clear_button(&self, id: &'static str, page: &Entity<Self>, window: &Window, cx: &App) -> Stateful<Div> {
        let foreground = cx.theme().foreground;
        div()
            .id(id)
            .text_sm()
            .text_color(cx.theme().muted_foreground)
            .cursor_pointer()
            .hover(move |this| this.text_color(foreground))
            .child(t::instance::content::clear_filters())
            .on_press(window.listener_for(page, |page, _, _, cx| page.clear_filters(cx)))
    }

    fn render_filter_panel(&self, page: &Entity<Self>, window: &Window, cx: &App) -> AnyElement {
        let muted = cx.theme().muted_foreground;
        let curseforge = InterfaceConfig::get(cx).store_source_curseforge;
        let section = |title: &'static str, chips: Vec<Button>| {
            v_flex()
                .gap_2()
                .child(div().text_xs().font_weight(FontWeight::SEMIBOLD).text_color(muted).child(title))
                .child(h_flex().w_full().flex_wrap().gap_1p5().children(chips))
        };
        let chip = |id: ElementId, label: &'static str, selected: bool| {
            Button::new(id)
                .small()
                .label(label)
                .when(selected, |this| this.primary().icon(UnluckyIcon::Check))
                .when(!selected, |this| this.outline())
        };

        let loaders = LOADERS.iter().enumerate().map(|(index, loader)| {
            let loader = *loader;
            chip(("loader", index).into(), loader.pretty_name(), self.loaders.contains(loader))
                .on_click(window.listener_for(page, move |page, _, _, cx| page.toggle_loader(loader, cx)))
        }).collect();
        let sort = (0..SORT_OPTIONS.len()).map(|index| {
            chip(("sort", index).into(), sort_label(index), self.sort == index)
                .on_click(window.listener_for(page, move |page, _, _, cx| page.set_sort(index, cx)))
        }).collect();
        let sections = self.kind.sections().iter().enumerate()
            .filter(|(_, section)| !curseforge || !section.modrinth_only)
            .map(|(section_index, group)| {
                let chips = group.choices.iter().enumerate().map(|(index, choice)| {
                    let selected = (group.axis, section_index, index);
                    let id = ElementId::from((SharedString::new_static("choice"), section_index * 100 + index));
                    chip(id, (choice.label)(), self.selected.contains(&selected))
                        .on_click(window.listener_for(page, move |page, _, _, cx| page.toggle_choice(selected, cx)))
                }).collect();
                section((group.title)(), chips)
            });

        v_flex()
            .w_full()
            .p_4()
            .gap_4()
            .child(h_flex()
                .justify_between()
                .child(div().font_weight(FontWeight::SEMIBOLD).child(t::instance::content::filters()))
                // Kept in the layout, so that the panel does not change its size with the first filter
                .child(if self.active_filters(cx) == 0 {
                    div().invisible().text_sm().child(t::instance::content::clear_filters()).into_any_element()
                } else {
                    self.render_clear_button("clear-filters", page, window, cx).into_any_element()
                }))
            .when(self.kind.has_loaders(), |this| this.child(section(t::instance::loader(), loaders)))
            .child(section(t::instance::content::sort(), sort))
            .children(sections)
            .into_any_element()
    }

    /// The kinds that share this page. The launcher does the switching, so that it also works with back and forward.
    fn render_kind_switch(&self, cx: &App) -> Option<Div> {
        let group = self.kind.group()?;
        let tabs = group.kinds().into_iter().enumerate().map(|(index, kind)| {
            switch_tab(&self.kind_highlight, index, self.kind == kind, kind.icon(), kind.title(), cx.theme())
                .on_press_tab("store", self.kind == kind, move |_, window, cx| {
                    let config = InterfaceConfig::get(cx);
                    let PageType::Store { installing_for, .. } = &config.main_page else { return };
                    let page = PageType::Store { kind, installing_for: installing_for.clone() };
                    let path = config.page_path.clone();
                    root::switch_page(page, &path, window, cx);
                })
        }).collect::<Vec<_>>();
        Some(switch_bar(&self.kind_highlight, cx.theme()).children(tabs))
    }

    /// Switches between the two stores. The search and the filters stay as they are.
    fn render_source_switch(&self, cx: &mut Context<Self>) -> Div {
        let curseforge = InterfaceConfig::get(cx).store_source_curseforge;
        let tabs = [
            (false, UnluckyIcon::Compass, t::modrinth::name()),
            (true, UnluckyIcon::Anvil, t::curseforge::name()),
        ].map(|(is_curseforge, icon, label)| {
            switch_tab(&self.source_highlight, usize::from(is_curseforge), curseforge == is_curseforge, icon, label, cx.theme())
                .on_press(cx.listener(move |_, _, _, cx| {
                    InterfaceConfig::get_mut(cx).store_source_curseforge = is_curseforge;
                    cx.notify();
                }))
        });
        switch_bar(&self.source_highlight, cx.theme()).children(tabs)
    }

    /// The store in use on the Deck, where there is no room for both. Pressing it goes to the other one.
    fn render_source_button(&self, cx: &mut Context<Self>) -> Button {
        let curseforge = InterfaceConfig::get(cx).store_source_curseforge;
        let (icon, label) = if curseforge {
            (UnluckyIcon::Anvil, t::curseforge::name())
        } else {
            (UnluckyIcon::Compass, t::modrinth::name())
        };
        Button::new("store-source")
            .outline()
            .h(control_height())
            .px_4()
            .bg(cx.theme().popover)
            .icon(icon)
            .label(label)
            .on_click(cx.listener(|_, _, _, cx| {
                let config = InterfaceConfig::get_mut(cx);
                config.store_source_curseforge = !config.store_source_curseforge;
                cx.notify();
            }))
    }

    /// The button that the filter panel flows out of
    fn render_filter_button(&self, cx: &App) -> Stateful<Div> {
        let theme = cx.theme();
        let open = self.filter_menu.is_open();
        let hover = theme.secondary_hover;
        let count = self.active_filters(cx);
        h_flex()
            .id("open-store-filters")
            .h(control_height())
            .px_4()
            .gap_2()
            .rounded(theme.radius)
            .border_1()
            .cursor_pointer()
            .text_sm()
            // While it is open the menu draws the surface around the button
            .map(|this| if open {
                this.border_color(theme.transparent)
            } else {
                this.border_color(theme.border).bg(theme.popover).hover(move |this| this.bg(hover))
            })
            .child(Icon::new(UnluckyIcon::SlidersHorizontal).small())
            .child(t::instance::content::filters())
            .when(count > 0, |this| this.child(h_flex()
                .justify_center()
                .min_w_5()
                .h_5()
                .px_1()
                .rounded_full()
                .bg(theme.primary)
                .text_color(theme.primary_foreground)
                .text_xs()
                .child(count.to_string())))
            .on_press(self.filter_menu.on_click())
    }

    /// The filters in use, each removable without opening the panel
    fn render_active_filters(&self, page: &Entity<Self>, window: &Window, cx: &App) -> Option<Div> {
        if self.active_filters(cx) == 0 {
            return None;
        }
        let theme = cx.theme();
        let (accent, foreground) = (theme.primary, theme.foreground);
        let chip = |id: ElementId, label: &'static str| {
            h_flex()
                .id(id)
                .pl_2p5()
                .pr_1p5()
                .py_0p5()
                .gap_1()
                .rounded_full()
                .border_1()
                .border_color(accent.opacity(0.5))
                .bg(theme.popover)
                .text_sm()
                .text_color(foreground)
                .cursor_pointer()
                .hover(move |this| this.border_color(accent))
                .child(label)
                .child(Icon::new(UnluckyIcon::Close).size_3p5().text_color(theme.muted_foreground))
        };

        Some(h_flex()
            .flex_wrap()
            .gap_1p5()
            .children(LOADERS.into_iter().enumerate().filter(|(_, loader)| self.loaders.contains(*loader)).map(|(index, loader)| {
                chip(("active-loader", index).into(), loader.pretty_name())
                    .on_press(window.listener_for(page, move |page, _, _, cx| page.toggle_loader(loader, cx)))
            }))
            .children((self.sort != 0).then(|| {
                chip("active-sort".into(), sort_label(self.sort))
                    .on_press(window.listener_for(page, |page, _, _, cx| page.set_sort(0, cx)))
            }))
            .children(self.active_choices(InterfaceConfig::get(cx).store_source_curseforge).enumerate().map(|(index, (selected, choice))| {
                chip(("active-choice", index).into(), (choice.label)())
                    .on_press(window.listener_for(page, move |page, _, _, cx| page.toggle_choice(selected, cx)))
            }))
            .child(self.render_clear_button("clear-active-filters", page, window, cx).pl_1p5()))
    }

    /// What to install, when the store was opened for an instance
    fn render_install_options(&self, cx: &mut Context<Self>) -> Option<Div> {
        let version = self.instance_version.filter(|_| self.kind.needs_matching_version());
        if version.is_none() && !self.can_install_latest {
            return None;
        }
        let config = InterfaceConfig::get(cx);
        let (filter_version, install_latest) = (config.content_filter_version, config.content_install_latest);
        Some(h_flex()
            .flex_none()
            .gap_4()
            .children(version.map(|version| Checkbox::new("filter-version")
                .label(t::store::only_version(version.as_str()))
                .checked(filter_version)
                .on_click(cx.listener(|page, value, _, cx| {
                    InterfaceConfig::get_mut(cx).content_filter_version = *value;
                    page.modrinth.update(cx, |page, cx| page.reload(cx));
                    page.curseforge.update(cx, |page, cx| page.reload(cx));
                    cx.notify();
                }))))
            .children(self.can_install_latest.then(|| Checkbox::new("install-latest")
                .label(t::instance::content::install::latest())
                .tooltip(t::instance::content::install::always_latest())
                .checked(install_latest)
                .on_click(cx.listener(|_, value, _, cx| {
                    InterfaceConfig::get_mut(cx).content_install_latest = *value;
                    cx.notify();
                })))))
    }
}

impl Page for StorePage {
    fn controls(&mut self, _window: &mut Window, _cx: &mut Context<Self>) -> impl IntoElement {
        gpui::Empty
    }

    fn scrollable(&self, _cx: &App) -> bool {
        false
    }
}

impl Render for StorePage {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let curseforge = InterfaceConfig::get(cx).store_source_curseforge;
        let kind_switch = self.render_kind_switch(cx);
        let source_switch = self.render_source_switch(cx);
        let page = cx.entity();
        let layer = {
            let placement = Placement::new(Align::End).width(px(480.));
            self.filter_menu.layer(placement, window, cx, |_, window, cx| self.render_filter_panel(&page, window, cx))
        };
        let filters = div()
            .relative()
            .flex_none()
            .child(self.filter_menu.tab())
            .child(self.filter_menu.trigger(0, self.render_filter_button(cx)))
            .children(layer);

        let active_filters = self.render_active_filters(&page, window, cx);
        let install_options = self.render_install_options(cx);

        let kind = self.kind.group().and_then(|group| group.kinds().iter().position(|kind| *kind == self.kind)).unwrap_or(0);
        let results = if curseforge { self.curseforge.clone().into() } else { self.modrinth.clone().into() };
        let results = self.tab_switch.render(results, kind * 2 + usize::from(curseforge), window, cx);

        let deck = crate::deck::is_active(cx);
        let search = Input::new(&self.search_state)
            .search()
            .prefix(Icon::new(UnluckyIcon::Search).small())
            .large()
            .h(control_height())
            .bg(cx.theme().popover);

        v_flex()
            .flex_1()
            .min_h_0()
            .size_full()
            .gap_3()
            .pt_3()
            .pl_3()
            // Lines up with the title on the Deck, where all controls are in one row
            .when(deck, |this| this.pl_4().pr_1())
            .map(|this| if deck {
                this.child(h_flex().pr_3().gap_2()
                    .children(kind_switch)
                    .child(div().flex_1().min_w_0().child(search))
                    .child(self.render_source_button(cx))
                    .child(filters))
            } else {
                this.children(kind_switch.map(|switch| h_flex().pr_3().child(switch)))
                    .child(h_flex().pr_3().gap_2().child(source_switch).child(div().flex_1().min_w_0().child(search)).child(filters))
            })
            .children((active_filters.is_some() || install_options.is_some()).then(|| h_flex()
                .pr_3()
                .gap_4()
                .items_start()
                .child(div().flex_1().min_w_0().children(active_filters))
                .children(install_options)))
            .child(results)
    }
}

/// Every row of a results list has this height, loading ones too, since the list measures only the first.
const CARD_HEIGHT: f32 = 140.;
const DECK_CARD_HEIGHT: f32 = 132.;

fn card_height(cx: &App) -> Pixels {
    px(if crate::deck::is_active(cx) { DECK_CARD_HEIGHT } else { CARD_HEIGHT })
}

/// One result of either provider
#[derive(IntoElement)]
pub(crate) struct ProjectCard {
    pub index: usize,
    pub image: Img,
    pub name: SharedString,
    pub author: SharedString,
    pub description: SharedString,
    pub downloads: SharedString,
    /// Loaders or categories, and the newest Minecraft version
    pub badges: Vec<SharedString>,
    pub action: Button,
    pub action_variant: ButtonVariant,
    pub on_open: Option<Box<dyn Fn(&mut Window, &mut App)>>,
}

impl ProjectCard {
    /// Larger text and the action in the corner instead of the badges, which the project's own page has too.
    fn render_deck(self, cx: &App) -> AnyElement {
        // The icon says what the number is, which leaves room for the author
        let downloads = SharedString::from(self.downloads.split(' ').next().unwrap_or_default().to_owned());
        let theme = cx.theme();
        let muted = theme.muted_foreground;
        let hover = CardHover::default();
        let content = h_flex()
            .id(("open-project", self.index))
            .size_full()
            .p(px(14.))
            .gap(px(14.))
            .items_start()
            .when_some(self.on_open, |this, on_open| this.cursor_pointer().on_press(move |_, window, cx| on_open(window, cx)))
            .child(self.image.rounded_lg().size(px(64.)).min_w(px(64.)).min_h(px(64.)))
            .child(v_flex()
                .flex_1()
                .min_w_0()
                .child(h_flex()
                    .w_full()
                    .gap_2()
                    .items_start()
                    .child(v_flex()
                        .flex_1()
                        .min_w_0()
                        .child(div().w_full().truncate().text_size(px(21.)).line_height(px(26.)).font_weight(FontWeight::SEMIBOLD).child(self.name))
                        .child(h_flex()
                            .w_full()
                            .gap_2()
                            .text_size(px(16.))
                            .line_height(px(22.))
                            .text_color(muted)
                            .child(div().min_w_0().truncate().child(self.author))
                            .child(h_flex().flex_none().gap_1()
                                .child(Icon::new(UnluckyIcon::Download).size(px(14.)))
                                .child(downloads))))
                    .child(div().flex_none()
                        .child(CardAction { button: self.action.h(px(44.)).px_3(), variant: self.action_variant, hover: hover.clone() })))
                .child(div()
                    .mt(px(6.))
                    .w_full()
                    .text_size(px(18.))
                    .line_height(px(23.))
                    .line_clamp(2)
                    .text_ellipsis()
                    .child(self.description)));
        let card = div()
            .relative()
            .w_full()
            .h(card_height(cx))
            .rounded(theme.radius_lg)
            .bg(theme.popover)
            .border_1()
            .child(content)
            .child(top_highlight(theme.radius_lg));
        div().pr_3().pt_3().child(lift(("project-card", self.index), card).hover(hover)).into_any_element()
    }
}

impl RenderOnce for ProjectCard {
    fn render(self, _: &mut Window, cx: &mut App) -> impl IntoElement {
        if crate::deck::is_active(cx) {
            return self.render_deck(cx);
        }
        let theme = cx.theme();
        let muted = theme.muted_foreground;
        let hover = CardHover::default();

        // The version comes last and stays whole; when space runs out the others are shortened
        let last_badge = self.badges.len().saturating_sub(1);
        let badges = self.badges.into_iter().enumerate().map(|(index, badge)| div()
            .map(|this| if index == last_badge { this.flex_none() } else { this.min_w_0().truncate() })
            .px_1p5()
            .py_0p5()
            .rounded(theme.radius)
            .bg(theme.secondary)
            .text_xs()
            .text_color(theme.secondary_foreground)
            .child(badge));

        let content = h_flex()
            .id(("open-project", self.index))
            .size_full()
            .p_3()
            .gap_3()
            .items_start()
            .when_some(self.on_open, |this, on_open| this.cursor_pointer().on_press(move |_, window, cx| on_open(window, cx)))
            .child(self.image.rounded_lg().size_16().min_w_16().min_h_16())
            .child(v_flex()
                .flex_1()
                .min_w_0()
                .h_full()
                .child(div().w_full().truncate().font_weight(FontWeight::SEMIBOLD).line_height(px(20.)).child(self.name))
                .child(h_flex()
                    .w_full()
                    .gap_2()
                    .text_xs()
                    .line_height(px(16.))
                    .text_color(muted)
                    .child(div().min_w_0().truncate().child(self.author))
                    .child(h_flex().flex_none().gap_1()
                        .child(Icon::new(UnluckyIcon::Download).size_3())
                        .child(self.downloads)))
                .child(div()
                    .mt_1p5()
                    .w_full()
                    .text_sm()
                    .line_height(px(18.))
                    .line_clamp(2)
                    .text_ellipsis()
                    .child(self.description))
                .child(div().flex_1())
                .child(h_flex()
                    .w_full()
                    .gap_2()
                    .justify_between()
                    .child(h_flex().flex_1().min_w_0().overflow_hidden().gap_1().children(badges))
                    .child(CardAction { button: self.action, variant: self.action_variant, hover: hover.clone() })));

        let card = div()
            .relative()
            .w_full()
            .h(card_height(cx))
            .rounded(theme.radius_lg)
            .bg(theme.popover)
            .border_1()
            .child(content)
            .child(top_highlight(theme.radius_lg));
        div().pr_3().pt_3().child(lift(("project-card", self.index), card).hover(hover)).into_any_element()
    }
}

/// The main action stays quiet until the pointer is over its card, so a page full of cards does not shout.
#[derive(IntoElement)]
struct CardAction {
    button: Button,
    variant: ButtonVariant,
    hover: CardHover,
}

impl RenderOnce for CardAction {
    fn render(self, _: &mut Window, cx: &mut App) -> impl IntoElement {
        let quiet = self.variant == ButtonVariant::Primary && !self.hover.is_hovered();
        let button = if crate::deck::is_active(cx) { self.button } else { self.button.small() };
        if quiet {
            let theme = cx.theme();
            button.custom(ButtonCustomVariant::new(cx)
                .color(theme.primary)
                .foreground(theme.foreground)
                .hover(theme.primary)
                .active(theme.primary_active))
        } else {
            button.with_variant(self.variant)
        }
    }
}

/// How many loading cards fill a page before its first results
pub(crate) const LOADING_CARDS: usize = 12;

/// Takes the place of a [`ProjectCard`] that is still loading
pub(crate) fn loading_card(index: usize, cx: &App) -> Div {
    div().pr_3().pt_3().child(crate::component::skeleton::result_card(index, cx)
        .h(card_height(cx))
        .bg(cx.theme().popover.opacity(0.6)))
}

/// Two cards in every row. The last one can be alone, and stays as wide as the others.
pub(crate) fn card_rows(cards: Vec<Div>) -> Vec<Div> {
    let mut cards = cards.into_iter();
    std::iter::from_fn(|| {
        let first = cards.next()?;
        let cell = || div().flex_1().min_w_0();
        Some(h_flex().w_full().items_start().child(cell().child(first)).child(cell().children(cards.next())))
    }).collect()
}

/// The loaders a project exists for, then the newest Minecraft version it supports
pub(crate) fn loader_badges<'a>(
    loaders: impl Iterator<Item = CurseforgeModLoaderType>,
    versions: impl Iterator<Item = &'a str>,
) -> Vec<SharedString> {
    let mut badges: Vec<SharedString> = Vec::new();
    for loader in loaders.filter(|loader| *loader != CurseforgeModLoaderType::Any) {
        let name = SharedString::from(loader.pretty_name());
        if !badges.contains(&name) {
            badges.push(name);
        }
    }
    badges.extend(newest_release(versions).map(|version| SharedString::from(version.to_owned())));
    badges
}

/// The first few categories, then the newest Minecraft version, for projects that do not depend on a loader
pub(crate) fn category_badges<'a>(
    categories: impl Iterator<Item = SharedString>,
    versions: impl Iterator<Item = &'a str>,
) -> Vec<SharedString> {
    categories.take(3)
        .chain(newest_release(versions).map(|version| SharedString::from(version.to_owned())))
        .collect()
}

/// The newest release among Minecraft versions; snapshots and other names are left out
pub(crate) fn newest_release<'a>(versions: impl IntoIterator<Item = &'a str>) -> Option<&'a str> {
    versions.into_iter()
        .filter_map(|version| {
            let parts = version.split('.').map(|part| part.parse::<u32>().ok()).collect::<Option<Vec<_>>>()?;
            (parts.len() > 1).then_some((parts, version))
        })
        .max()
        .map(|(_, version)| version)
}

#[cfg(test)]
mod tests {
    use core::prelude::v1::test;

    use super::{Axis, StoreGroup, StoreKind, curseforge_query, modrinth_query, newest_release};

    #[test]
    fn curseforge_categories_are_named_like_the_filters() {
        assert_eq!(StoreKind::Resourcepack.curseforge_badge(393, "16x").as_deref(), Some("16x"));
        assert_eq!(
            StoreKind::Resourcepack.curseforge_badge(400, "Photo Realistic").as_deref(),
            Some(super::modrinth_label("realistic")),
        );
        assert_eq!(StoreKind::Datapack.curseforge_badge(1, "Tech").as_deref(), Some(super::modrinth_label("technology")));
        assert_eq!(StoreKind::Datapack.curseforge_badge(1, "Something new").as_deref(), Some("Something new"));
        assert_eq!(StoreKind::Datapack.curseforge_badge(1, "Miscellaneous"), None);
    }

    /// The choices with these Modrinth categories, in the order the page would send them
    fn choices(kind: StoreKind, ids: &[&str]) -> Vec<&'static super::Choice> {
        let mut choices: Vec<_> = kind.sections().iter()
            .flat_map(|section| section.choices.iter().map(|choice| (section.axis, choice)))
            .filter(|(_, choice)| matches!(choice.modrinth, super::Id(id) if ids.contains(&id)))
            .collect();
        choices.sort_by_key(|(axis, _)| *axis);
        choices.into_iter().map(|(_, choice)| choice).collect()
    }

    #[test]
    fn second_curseforge_category_is_searched_as_a_word() {
        let choices = choices(StoreKind::Resourcepack, &["realistic", "512x+"]);
        assert_eq!(modrinth_query("stone", &choices), ("stone".into(), vec!["realistic", "512x+"]));
        assert_eq!(curseforge_query("stone", &choices), ("stone 512x".into(), Some(400)));
    }

    #[test]
    fn missing_curseforge_category_is_searched_as_a_word() {
        let choices = choices(StoreKind::Datapack, &["worldgen"]);
        assert_eq!(modrinth_query("", &choices), ("".into(), vec!["worldgen"]));
        assert_eq!(curseforge_query("", &choices), ("generation".into(), None));
    }

    #[test]
    fn every_modrinth_category_has_a_name() {
        for kind in StoreGroup::ALL.into_iter().flat_map(StoreGroup::kinds).chain([StoreKind::Modpack]) {
            for section in kind.sections() {
                assert!(!section.modrinth_only || section.axis != Axis::Category);
                for choice in section.choices {
                    assert_ne!((choice.label)(), "missing_translation");
                }
            }
        }
    }

    #[test]
    fn newest_release_compares_numbers_and_skips_snapshots() {
        assert_eq!(newest_release(["1.9.4", "1.21.1", "24w14a", "1.20", "1.22-pre1"]), Some("1.21.1"));
        assert_eq!(newest_release(["1.21.11", "26.1"]), Some("26.1"));
        assert_eq!(newest_release(["Forge", "24w14a"]), None);
    }
}
